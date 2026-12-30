//! WebM (Matroska): VP9 pictures and Opus sound, as the PS5 writes its clips.
use std::collections::VecDeque;

use super::{opus_packet_us, to_us, Audio, AudioCodec, Colour, Info, Packet, Reader, Video, VideoCodec, DAMAGED, PIECE_MAX};

const EBML: u32 = 0x1A45_DFA3;
const SEGMENT: u32 = 0x1853_8067;
const SEEK_HEAD: u32 = 0x114D_9B74;
const SEEK: u32 = 0x4DBB;
const SEEK_ID: u32 = 0x53AB;
const SEEK_POSITION: u32 = 0x53AC;
const INFO: u32 = 0x1549_A966;
const TIMECODE_SCALE: u32 = 0x2A_D7B1;
const DURATION: u32 = 0x4489;
const TRACKS: u32 = 0x1654_AE6B;
const TRACK_ENTRY: u32 = 0xAE;
const TRACK_NUMBER: u32 = 0xD7;
const TRACK_TYPE: u32 = 0x83;
const CODEC_ID: u32 = 0x86;
const CODEC_PRIVATE: u32 = 0x63A2;
const DEFAULT_DURATION: u32 = 0x23_E383;
const CODEC_DELAY: u32 = 0x56AA;
const VIDEO: u32 = 0xE0;
const PIXEL_WIDTH: u32 = 0xB0;
const PIXEL_HEIGHT: u32 = 0xBA;
const CROP_BOTTOM: u32 = 0x54AA;
const CROP_TOP: u32 = 0x54BB;
const CROP_LEFT: u32 = 0x54CC;
const CROP_RIGHT: u32 = 0x54DD;
const COLOUR: u32 = 0x55B0;
const MATRIX: u32 = 0x55B1;
const RANGE: u32 = 0x55B9;
const TRANSFER: u32 = 0x55BA;
const PRIMARIES: u32 = 0x55BB;
const AUDIO: u32 = 0xE1;
const CHANNELS: u32 = 0x9F;
const CLUSTER: u32 = 0x1F43_B675;
const TIMECODE: u32 = 0xE7;
const POSITION: u32 = 0xA7;
const PREV_SIZE: u32 = 0xAB;
const SIMPLE_BLOCK: u32 = 0xA3;
const BLOCK_GROUP: u32 = 0xA0;
const BLOCK: u32 = 0xA1;
const REFERENCE_BLOCK: u32 = 0xFB;
const CUES: u32 = 0x1C53_BB6B;
const CUE_POINT: u32 = 0xBB;
const CUE_TIME: u32 = 0xB3;
const CUE_TRACK_POSITIONS: u32 = 0xB7;
const CUE_TRACK: u32 = 0xF7;
const CUE_CLUSTER_POSITION: u32 = 0xF1;
const TAGS: u32 = 0x1254_C367;
const ATTACHMENTS: u32 = 0x1941_A469;
const CHAPTERS: u32 = 0x1043_A770;
const VOID: u32 = 0xEC;
const CRC32: u32 = 0xBF;

/// What a cluster of unknown size ends at.
const TOP: [u32; 8] = [CLUSTER, CUES, SEEK_HEAD, INFO, TRACKS, TAGS, ATTACHMENTS, CHAPTERS];

/// Tracks, Info and the seek list are small; the cue list grows with the clip.
const SMALL_MAX: u64 = 4 << 20;
const CUES_MAX: u64 = 32 << 20;
const CUE_POINTS_MAX: usize = 1 << 20;
/// Elements in a row that are neither a picture nor sound before the file counts as damaged.
const IDLE_MAX: u32 = 200_000;

struct Head {
    id: u32,
    /// `None`: not known, the element runs until something of its parent's level comes.
    size: Option<u64>,
    len: u64,
}

/// A number of EBML's variable length; `keep` leaves the length marker in (element ids).
fn vint(b: &[u8], keep: bool, max: usize) -> Option<(u64, usize)> {
    let first = *b.first()?;
    let n = first.leading_zeros() as usize + 1;
    if n > max || b.len() < n {
        return None;
    }
    let mut v = if keep { u64::from(first) } else { u64::from(first) & ((1u64 << (8 - n)) - 1) };
    for x in &b[1..n] {
        v = v << 8 | u64::from(*x);
    }
    Some((v, n))
}

fn head_in(b: &[u8]) -> Option<Head> {
    let (id, a) = vint(b, true, 4)?;
    let (size, c) = vint(b.get(a..)?, false, 8)?;
    let unknown = size == (1u64 << (7 * c)) - 1;
    Some(Head { id: id as u32, size: (!unknown).then_some(size), len: (a + c) as u64 })
}

/// The children of an element held in memory, as (id, body). Ends at the first that does not fit.
fn children(b: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    let mut i = 0usize;
    std::iter::from_fn(move || {
        let h = head_in(b.get(i..)?)?;
        let from = i + h.len as usize;
        let to = match h.size {
            Some(s) => from.checked_add(usize::try_from(s).ok()?)?,
            None => b.len(),
        };
        let body = b.get(from..to)?;
        i = to;
        Some((h.id, body))
    })
}

fn uint(b: &[u8]) -> u64 {
    b.iter().take(8).fold(0, |v, x| v << 8 | u64::from(*x))
}

fn float(b: &[u8]) -> f64 {
    match b.len() {
        4 => f64::from(f32::from_be_bytes([b[0], b[1], b[2], b[3]])),
        8 => f64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
        _ => 0.0,
    }
}

#[derive(Default)]
struct Track {
    number: u64,
    kind: u64,
    codec: String,
    private: Vec<u8>,
    default_ns: u64,
    delay_ns: Option<u64>,
    width: u64,
    height: u64,
    /// Left, top, right, bottom.
    crop: [u64; 4],
    colour: Colour,
    channels: u64,
}

/// The profile and the bits a sample of a VP9 track, from its settings (the `vpcC` features:
/// id, length, value).
fn vp9_private(p: &[u8]) -> (Option<u32>, Option<u32>) {
    let (mut profile, mut bits, mut i) = (None, None, 0usize);
    while let (Some(id), Some(len)) = (p.get(i), p.get(i + 1)) {
        let v = p.get(i + 2).copied().map(u32::from);
        match (id, len) {
            (1, 1) => profile = v,
            (3, 1) => bits = v,
            _ => {}
        }
        i += 2 + usize::from(*len);
    }
    (profile, bits)
}

/// From the start of a WebM file alone, without reading on: whether its pictures are more than
/// the Switch's video decoder takes (more than 8 bits a colour, or made for an HDR screen).
/// `None`: this is not the start of a WebM file, or its tracks are not in it.
pub(super) fn start_deep(b: &[u8]) -> Option<bool> {
    let at = |pos: usize| b.get(pos..).and_then(head_in);
    let h = at(0).filter(|h| h.id == EBML)?;
    let mut pos = usize::try_from(h.len.checked_add(h.size?)?).ok()?;
    // Into the segment: everything else is inside it.
    loop {
        let h = at(pos)?;
        pos = pos.checked_add(h.len as usize)?;
        if h.id == SEGMENT {
            break;
        }
        pos = pos.checked_add(usize::try_from(h.size?).ok()?)?;
    }
    // (the picture track's number, what its settings say)
    let mut track: Option<(u64, bool)> = None;
    for _ in 0..4096 {
        let Some(h) = at(pos) else { break };
        let body = pos + h.len as usize;
        match h.id {
            TRACKS => {
                let all = tracks(b.get(body..body.checked_add(usize::try_from(h.size?).ok()?)?)?);
                let v = all.iter().find(|t| t.kind == 1)?;
                let (profile, bits) = vp9_private(&v.private);
                track = Some((v.number, v.colour.hdr() || bits.is_some_and(|n| n > 8) || profile.is_some_and(|p| p >= 2)));
            }
            // The first picture says what the track's settings may have left out. Its start is
            // enough, the rest of it need not be here.
            CLUSTER | BLOCK_GROUP => {
                pos = body;
                continue;
            }
            SIMPLE_BLOCK | BLOCK => {
                let (number, deep) = track?;
                let d = b.get(body..)?;
                let (n, len) = vint(d, false, 8)?;
                if n == number {
                    // The track, two bytes of time, one of flags, then the picture.
                    let first = vp9_frame(d.get(len + 3..)?);
                    return Some(deep || first.is_some_and(|(profile, bits)| profile >= 2 || bits > 8));
                }
            }
            _ => {}
        }
        let Some(size) = h.size else { break };
        let Some(next) = usize::try_from(size).ok().and_then(|s| body.checked_add(s)) else { break };
        pos = next;
    }
    track.map(|t| t.1)
}

/// The same from the first bytes of a VP9 picture; the bits only from a key picture.
pub(super) fn vp9_frame(d: &[u8]) -> Option<(u32, u32)> {
    let mut at = 0usize;
    let mut bits = |n: usize| -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            v = v << 1 | u32::from(*d.get(at / 8)? >> (7 - at % 8) & 1);
            at += 1;
        }
        Some(v)
    };
    if bits(2)? != 2 {
        return None;
    }
    let profile = bits(1)? | bits(1)? << 1;
    if profile == 3 {
        bits(1)?;
    }
    // Shows an earlier picture again, or is not a key picture: no more is said here.
    if bits(1)? == 1 || bits(1)? == 1 {
        return Some((profile, if profile < 2 { 8 } else { 0 }));
    }
    bits(2)?;
    if bits(24)? != 0x49_8342 {
        return None;
    }
    let depth = if profile < 2 { 8 } else if bits(1)? == 1 { 12 } else { 10 };
    Some((profile, depth))
}

fn tracks(b: &[u8]) -> Vec<Track> {
    let mut out = Vec::new();
    for (id, e) in children(b) {
        if id != TRACK_ENTRY || out.len() >= 64 {
            continue;
        }
        let mut t = Track { channels: 1, ..Default::default() };
        for (id, v) in children(e) {
            match id {
                TRACK_NUMBER => t.number = uint(v),
                TRACK_TYPE => t.kind = uint(v),
                CODEC_ID => t.codec = String::from_utf8_lossy(&v[..v.len().min(32)]).trim_end_matches('\0').to_string(),
                CODEC_PRIVATE => t.private = v[..v.len().min(1 << 16)].to_vec(),
                DEFAULT_DURATION => t.default_ns = uint(v),
                CODEC_DELAY => t.delay_ns = Some(uint(v)),
                VIDEO => {
                    for (id, v) in children(v) {
                        match id {
                            PIXEL_WIDTH => t.width = uint(v),
                            PIXEL_HEIGHT => t.height = uint(v),
                            CROP_LEFT => t.crop[0] = uint(v),
                            CROP_TOP => t.crop[1] = uint(v),
                            CROP_RIGHT => t.crop[2] = uint(v),
                            CROP_BOTTOM => t.crop[3] = uint(v),
                            COLOUR => {
                                let n = |v: &[u8]| u32::try_from(uint(v)).unwrap_or(0);
                                for (id, v) in children(v) {
                                    match id {
                                        MATRIX => t.colour.matrix = n(v),
                                        TRANSFER => t.colour.transfer = n(v),
                                        PRIMARIES => t.colour.primaries = n(v),
                                        RANGE => t.colour.full_range = uint(v) == 2,
                                        _ => {}
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                AUDIO => {
                    for (id, v) in children(v) {
                        if id == CHANNELS {
                            t.channels = uint(v);
                        }
                    }
                }
                _ => {}
            }
        }
        out.push(t);
    }
    out
}

/// The frames of a laced block: several in one, with their sizes in front.
fn laces(d: &[u8], kind: u8) -> Option<Vec<&[u8]>> {
    let n = usize::from(*d.first()?) + 1;
    let mut i = 1usize;
    let mut sizes: Vec<usize> = Vec::with_capacity(n);
    match kind {
        // Xiph: each size as a run of 255s and a last byte.
        1 => {
            for _ in 0..n - 1 {
                let mut s = 0usize;
                loop {
                    let x = *d.get(i)?;
                    i += 1;
                    s += usize::from(x);
                    if x != 255 {
                        break;
                    }
                }
                sizes.push(s);
            }
        }
        // All the same size.
        2 => {
            let all = d.len() - 1;
            if all % n != 0 {
                return None;
            }
            sizes.resize(n - 1, all / n);
        }
        // EBML: the first size, then each as the difference from the one before.
        _ => {
            let mut last = 0i64;
            for k in 0..n - 1 {
                let (v, len) = vint(d.get(i..)?, false, 8)?;
                i += len;
                last = if k == 0 { v as i64 } else { last.checked_add(v as i64 - ((1i64 << (7 * len - 1)) - 1))? };
                sizes.push(usize::try_from(last).ok()?);
            }
        }
    }
    let mut out = Vec::with_capacity(n);
    for s in sizes {
        out.push(d.get(i..i.checked_add(s)?)?);
        i += s;
    }
    out.push(d.get(i..)?);
    Some(out)
}

/// Inside a cluster: where it ends when the file says, and its time.
#[derive(Clone, Copy)]
struct Cl {
    end: Option<u64>,
    time: u64,
}

/// A block's own first bytes.
struct Blk {
    track: u64,
    pts_us: i64,
    flags: u8,
    data_at: u64,
    data_len: u64,
}

enum Step {
    /// A picture or sound block: the element's place, the cluster it lies in, and whether
    /// nothing before it is needed to decode it.
    Block { at: u64, cl: Cl, blk: Blk, key: bool },
    Other,
    End,
}

pub(crate) struct Webm {
    r: Reader,
    pub info: Info,
    pub note: Option<String>,
    /// Nanoseconds to a tick of the file's clock.
    scale: u64,
    /// Where the segment's body ends, and its first cluster.
    end: u64,
    first: u64,
    video: u64,
    audio: Option<u64>,
    v_frame_us: i64,
    a_frame_us: i64,
    /// What the sound's times are ahead by (CodecDelay).
    delay_us: i64,
    /// The file's own time of the first picture: a clip cut out of a longer recording does not
    /// begin at 0, and here it does.
    start_us: i64,
    /// Key pictures the file lists: their time and their cluster's place.
    cues: Vec<(i64, u64)>,
    pos: u64,
    cluster: Option<Cl>,
    queue: VecDeque<Packet>,
    done: bool,
}

impl Webm {
    fn head(&mut self, at: u64) -> Result<Option<Head>, String> {
        let b = self.r.peek(at, 12)?;
        if b.is_empty() {
            return Ok(None);
        }
        match head_in(&b) {
            Some(h) => Ok(Some(h)),
            // A few bytes left over at the very end are not an element.
            None if b.len() < 12 => Ok(None),
            None => Err(DAMAGED.into()),
        }
    }

    /// The body of a small element.
    fn body(&mut self, at: u64, h: &Head, max: u64) -> Result<Vec<u8>, String> {
        let size = h.size.ok_or(DAMAGED)?;
        if size > max {
            return Err(DAMAGED.into());
        }
        self.r.big(at + h.len, size)
    }

    pub fn open(r: Reader) -> Result<Webm, String> {
        let mut w = Webm {
            r,
            info: Info { video: Video { codec: VideoCodec::Vp9, width: 0, height: 0, fps: 0.0, crop: [0; 4], profile: 0, bits: 0, colour: Colour::default() }, audio: None, duration_ms: 0 },
            note: None,
            scale: 1_000_000,
            end: 0,
            first: 0,
            video: 0,
            audio: None,
            v_frame_us: 0,
            a_frame_us: 0,
            delay_us: 0,
            start_us: 0,
            cues: Vec::new(),
            pos: 0,
            cluster: None,
            queue: VecDeque::new(),
            done: false,
        };
        let not = "This is not a WebM clip.";
        let h = w.head(0)?.ok_or(not)?;
        if h.id != EBML {
            return Err(not.into());
        }
        let mut pos = h.len.checked_add(h.size.ok_or(DAMAGED)?).ok_or(DAMAGED)?;
        // The segment: everything else is inside it.
        let seg = loop {
            let h = w.head(pos)?.ok_or(not)?;
            if h.id == SEGMENT {
                let body = pos + h.len;
                w.end = h.size.and_then(|s| body.checked_add(s)).map_or(w.r.size(), |e| e.min(w.r.size()));
                break body;
            }
            if h.id != VOID && h.id != CRC32 {
                return Err(not.into());
            }
            pos = (pos + h.len).checked_add(h.size.ok_or(DAMAGED)?).ok_or(DAMAGED)?;
        };
        // What stands before the first cluster: the clip's clock, its tracks, and where to seek.
        let (mut found, mut duration, mut listed) = (Vec::new(), 0.0f64, Vec::new());
        let (mut have_tracks, mut have_cues) = (false, false);
        let mut elsewhere: Vec<(u32, u64)> = Vec::new();
        pos = seg;
        for _ in 0..4096 {
            if pos >= w.end {
                break;
            }
            let Some(h) = w.head(pos)? else { break };
            match h.id {
                CLUSTER => {
                    w.first = pos;
                    break;
                }
                INFO => {
                    for (id, v) in children(&w.body(pos, &h, SMALL_MAX)?) {
                        match id {
                            TIMECODE_SCALE => w.scale = uint(v),
                            DURATION => duration = float(v),
                            _ => {}
                        }
                    }
                }
                TRACKS => {
                    found = tracks(&w.body(pos, &h, SMALL_MAX)?);
                    have_tracks = true;
                }
                CUES => {
                    let b = w.body(pos, &h, CUES_MAX)?;
                    listed = cue_points(&b);
                    have_cues = true;
                }
                SEEK_HEAD => {
                    for (id, s) in children(&w.body(pos, &h, SMALL_MAX)?) {
                        if id != SEEK {
                            continue;
                        }
                        let (mut what, mut at) = (0u32, None);
                        for (id, v) in children(s) {
                            match id {
                                SEEK_ID => what = uint(v) as u32,
                                SEEK_POSITION => at = seg.checked_add(uint(v)),
                                _ => {}
                            }
                        }
                        if let Some(at) = at.filter(|_| (what == CUES || what == TRACKS) && elsewhere.len() < 16) {
                            // Looked at below, when it was not on the way.
                            elsewhere.push((what, at));
                        }
                    }
                }
                _ => {}
            }
            let Some(size) = h.size else { break };
            pos = (pos + h.len).checked_add(size).ok_or(DAMAGED)?;
        }
        // Tracks or cues behind the clusters, where the seek list says they are.
        for (wanted, at) in elsewhere {
            if (wanted == TRACKS && have_tracks) || (wanted == CUES && have_cues) || at >= w.end {
                continue;
            }
            let Ok(Some(h)) = w.head(at) else { continue };
            if h.id != wanted {
                continue;
            }
            if wanted == TRACKS {
                found = tracks(&w.body(at, &h, SMALL_MAX)?);
                have_tracks = true;
            } else if let Ok(b) = w.body(at, &h, CUES_MAX) {
                listed = cue_points(&b);
                have_cues = true;
            }
        }
        if w.scale == 0 {
            return Err(DAMAGED.into());
        }
        if w.first == 0 {
            return Err("The clip has no pictures in it.".into());
        }
        let pictures: Vec<&Track> = found.iter().filter(|t| t.kind == 1).collect();
        let Some(v) = pictures.iter().find(|t| t.codec == "V_VP9") else {
            return Err(match pictures.first() {
                Some(t) => format!("This clip's video is {}, which cannot be played here: only VP9 in WebM.", t.codec),
                None => "The clip has no video in it.".into(),
            });
        };
        w.video = v.number;
        w.v_frame_us = to_us(i128::from(v.default_ns), 1, 1000);
        let dim = |n: u64| u32::try_from(n).unwrap_or(0);
        let crop = v.crop.map(dim);
        let (profile, bits) = vp9_private(&v.private);
        w.info.video = Video {
            codec: VideoCodec::Vp9,
            width: dim(v.width).saturating_sub(crop[0].saturating_add(crop[2])),
            height: dim(v.height).saturating_sub(crop[1].saturating_add(crop[3])),
            fps: if v.default_ns > 0 { (1e9 / v.default_ns as f64) as f32 } else { 0.0 },
            crop,
            profile: profile.unwrap_or(0),
            bits: bits.unwrap_or(0),
            colour: v.colour,
        };
        let sounds: Vec<&Track> = found.iter().filter(|t| t.kind == 2).collect();
        match sounds.iter().find(|t| t.codec == "A_OPUS") {
            Some(a) => {
                let head = a.private.starts_with(b"OpusHead") && a.private.len() >= 19;
                let pre_skip = if head { u32::from(u16::from_le_bytes([a.private[10], a.private[11]])) } else { 0 };
                let channels = if head { u32::from(a.private[9]) } else { u32::try_from(a.channels).unwrap_or(2) };
                w.audio = Some(a.number);
                w.a_frame_us = to_us(i128::from(a.default_ns), 1, 1000);
                w.delay_us = to_us(i128::from(a.delay_ns.unwrap_or(0)), 1, 1000);
                // Opus always comes out at 48 kHz, whatever went in.
                let skip = a.delay_ns.map_or(pre_skip, |ns| u32::try_from(u128::from(ns) * 48 / 1_000_000).unwrap_or(pre_skip));
                w.info.audio = Some(Audio { codec: AudioCodec::Opus, rate: 48_000, channels: channels.clamp(1, 8), config: a.private.clone(), skip });
            }
            None => {
                if let Some(t) = sounds.first() {
                    w.note = Some(format!("This clip's sound is {}, which cannot be played here: only Opus in WebM.", t.codec));
                }
            }
        }
        if duration.is_finite() && duration > 0.0 {
            w.info.duration_ms = (duration * w.scale as f64 / 1e6).min(1e15) as u64;
        }
        // The first picture: its time is the clip's 0, and it says what the track's settings left out.
        w.pos = w.first;
        for _ in 0..4096 {
            match w.walk()? {
                Step::Block { blk, .. } if blk.track == w.video => {
                    w.start_us = blk.pts_us;
                    if profile.is_none() || bits.is_none() {
                        let d = w.r.get(blk.data_at, blk.data_len.min(16))?;
                        // A laced block has its frames' sizes in front.
                        if let Some((p, b)) = vp9_frame(&d).filter(|_| blk.flags & 6 == 0) {
                            w.info.video.profile = profile.unwrap_or(p);
                            w.info.video.bits = bits.unwrap_or(b);
                        }
                    }
                    break;
                }
                Step::End => break,
                _ => {}
            }
        }
        (w.pos, w.cluster) = (w.first, None);
        // The cues of the picture track, or all of them when none name it.
        let start = w.start_us;
        let scale = i128::from(w.scale);
        let (first, end, video) = (w.first, w.end, w.video);
        let place = |(t, track, p): &(u64, u64, u64)| {
            let at = seg.checked_add(*p).filter(|at| *at >= first && *at < end)?;
            Some((*track, (to_us(i128::from(*t), scale, 1000).saturating_sub(start), at)))
        };
        let all: Vec<(u64, (i64, u64))> = listed.iter().filter_map(place).collect();
        let own: Vec<(i64, u64)> = all.iter().filter(|c| c.0 == video).map(|c| c.1).collect();
        w.cues = if own.is_empty() { all.into_iter().map(|c| c.1).collect() } else { own };
        w.cues.sort_unstable();
        w.pos = w.first;
        Ok(w)
    }

    pub fn reads(&self) -> u64 {
        self.r.reads()
    }

    fn us(&self, ticks: i128) -> i64 {
        to_us(ticks, i128::from(self.scale), 1000).saturating_sub(self.start_us)
    }

    fn blk(&mut self, at: u64, size: u64, time: u64) -> Result<Blk, String> {
        if size > PIECE_MAX {
            return Err(DAMAGED.into());
        }
        let b = self.r.get(at, size.min(12))?;
        let (track, n) = vint(&b, false, 8).ok_or(DAMAGED)?;
        let rest = b.get(n..n + 3).ok_or(DAMAGED)?;
        let rel = i16::from_be_bytes([rest[0], rest[1]]);
        let head = n as u64 + 3;
        Ok(Blk { track, pts_us: self.us(i128::from(time) + i128::from(rel)), flags: rest[2], data_at: at + head, data_len: size - head })
    }

    /// One element further. Blocks come back with their first bytes read and their data not.
    fn walk(&mut self) -> Result<Step, String> {
        if self.pos >= self.end {
            return Ok(Step::End);
        }
        if self.cluster.is_some_and(|c| c.end.is_some_and(|e| self.pos >= e)) {
            self.cluster = None;
        }
        let at = self.pos;
        let Some(h) = self.head(at)? else { return Ok(Step::End) };
        let body = at + h.len;
        let after = |size: Option<u64>| size.and_then(|s| body.checked_add(s)).ok_or(DAMAGED.to_string());
        let Some(cl) = self.cluster else {
            if h.id == CLUSTER {
                self.cluster = Some(Cl { end: h.size.and_then(|s| body.checked_add(s)), time: 0 });
                self.pos = body;
                return Ok(Step::Other);
            }
            // Something else of the segment's: past it, or the end when it does not say how long it is.
            let Some(size) = h.size else { return Ok(Step::End) };
            self.pos = body.checked_add(size).ok_or(DAMAGED)?;
            return Ok(Step::Other);
        };
        match h.id {
            TIMECODE => {
                let size = h.size.filter(|s| *s <= 8).ok_or(DAMAGED)?;
                let time = uint(&self.r.get(body, size)?);
                self.cluster = Some(Cl { time, ..cl });
                self.pos = body + size;
                Ok(Step::Other)
            }
            SIMPLE_BLOCK => {
                let size = h.size.ok_or(DAMAGED)?;
                let blk = self.blk(body, size, cl.time)?;
                self.pos = after(h.size)?;
                let key = blk.flags & 0x80 != 0;
                Ok(Step::Block { at, cl, blk, key })
            }
            BLOCK_GROUP => {
                let end = after(h.size)?;
                if end - body > PIECE_MAX {
                    return Err(DAMAGED.into());
                }
                let (mut p, mut block, mut refers) = (body, None, false);
                for _ in 0..64 {
                    if p >= end {
                        break;
                    }
                    let Some(c) = self.head(p)? else { break };
                    let size = c.size.ok_or(DAMAGED)?;
                    match c.id {
                        BLOCK => block = Some((p + c.len, size)),
                        REFERENCE_BLOCK => refers = true,
                        _ => {}
                    }
                    p = (p + c.len).checked_add(size).ok_or(DAMAGED)?;
                }
                self.pos = end;
                match block {
                    Some((b, size)) if b.checked_add(size).is_some_and(|e| e <= end) => {
                        let blk = self.blk(b, size, cl.time)?;
                        Ok(Step::Block { at, cl, blk, key: !refers })
                    }
                    Some(_) => Err(DAMAGED.into()),
                    None => Ok(Step::Other),
                }
            }
            // A cluster of unknown size ends where the next thing of the segment's begins.
            id if TOP.contains(&id) => {
                self.cluster = None;
                Ok(Step::Other)
            }
            _ => {
                self.pos = after(h.size)?;
                Ok(Step::Other)
            }
        }
    }

    /// Reads a block's data and puts its packets in the queue.
    fn emit(&mut self, blk: Blk, key: bool) -> Result<(), String> {
        let video = blk.track == self.video;
        if !video && Some(blk.track) != self.audio {
            return Ok(());
        }
        let data = self.r.get(blk.data_at, blk.data_len)?;
        let pts = if video { blk.pts_us } else { blk.pts_us.saturating_sub(self.delay_us) };
        // Every Opus packet stands alone.
        let key = key || !video;
        let lacing = blk.flags >> 1 & 3;
        if lacing == 0 {
            self.queue.push_back(Packet { video, pts_us: pts, key, data });
            return Ok(());
        }
        let mut t = pts;
        for f in laces(&data, lacing).ok_or(DAMAGED)? {
            self.queue.push_back(Packet { video, pts_us: t, key, data: f.to_vec() });
            t = t.saturating_add(match (video, self.a_frame_us) {
                (true, _) => self.v_frame_us,
                (false, 0) => opus_packet_us(f),
                (false, d) => d,
            });
        }
        Ok(())
    }

    pub fn next(&mut self) -> Result<Option<Packet>, String> {
        let mut idle = 0;
        loop {
            if let Some(p) = self.queue.pop_front() {
                return Ok(Some(p));
            }
            if self.done {
                return Ok(None);
            }
            match self.walk()? {
                Step::End => self.done = true,
                Step::Block { blk, key, .. } => self.emit(blk, key)?,
                Step::Other => {}
            }
            idle += 1;
            if idle > IDLE_MAX {
                return Err(DAMAGED.into());
            }
        }
    }

    /// Looks for the start of a cluster from `from` on, before `until`: its place and its time.
    fn resync(&mut self, from: u64, until: u64) -> Result<Option<(u64, i64)>, String> {
        const MARK: [u8; 4] = [0x1F, 0x43, 0xB6, 0x75];
        let mut p = from;
        while p < until {
            let want = (until - p).min(64 * 1024) as usize + 3;
            let b = self.r.peek(p, want)?;
            if b.len() < 4 {
                break;
            }
            for i in 0..b.len() - 3 {
                let at = p + i as u64;
                if at >= until {
                    return Ok(None);
                }
                if b[i..i + 4] == MARK {
                    if let Some(t) = self.cluster_time(at)? {
                        return Ok(Some((at, t)));
                    }
                }
            }
            p += (b.len() - 3) as u64;
        }
        Ok(None)
    }

    /// The time of the cluster at `at`, when a cluster really starts there.
    fn cluster_time(&mut self, at: u64) -> Result<Option<i64>, String> {
        let Some(h) = self.head(at)? else { return Ok(None) };
        if h.id != CLUSTER {
            return Ok(None);
        }
        let mut p = at + h.len;
        for _ in 0..8 {
            let Ok(Some(c)) = self.head(p) else { return Ok(None) };
            let Some(size) = c.size else { return Ok(None) };
            match c.id {
                TIMECODE if size <= 8 => {
                    let Ok(b) = self.r.get(p + c.len, size) else { return Ok(None) };
                    return Ok(Some(self.us(i128::from(uint(&b)))));
                }
                CRC32 | VOID | POSITION | PREV_SIZE => {}
                _ => return Ok(None),
            }
            let Some(next) = (p + c.len).checked_add(size) else { return Ok(None) };
            p = next;
        }
        Ok(None)
    }

    /// A cluster that begins at or before `target`, found by halving the file: for clips that
    /// list no key pictures.
    fn bisect(&mut self, target: i64) -> Result<u64, String> {
        let (mut lo, mut hi, mut best) = (self.first, self.end, self.first);
        for _ in 0..64 {
            if hi <= lo || hi - lo < 4096 {
                break;
            }
            let mid = lo + (hi - lo) / 2;
            match self.resync(mid, hi)? {
                Some((p, t)) if t <= target => {
                    best = p;
                    lo = p + 1;
                }
                _ => hi = mid,
            }
        }
        Ok(best)
    }

    /// From the cluster at `from`: the last key picture at or before `target`, else the first
    /// after it. Reads no picture, only where each one is. `listed`: `from` is where the file's
    /// own list has the key picture for `target`, so the first one found is it.
    fn scan(&mut self, from: u64, target: i64, listed: bool) -> Result<Option<(u64, Cl, i64)>, String> {
        (self.pos, self.cluster, self.done) = (from, None, false);
        self.queue.clear();
        let mut best = None;
        loop {
            match self.walk()? {
                Step::End => return Ok(best),
                Step::Block { at, cl, blk, key } if blk.track == self.video => {
                    if blk.pts_us > target {
                        if best.is_some() {
                            return Ok(best);
                        }
                        if key {
                            return Ok(Some((at, cl, blk.pts_us)));
                        }
                    } else if key {
                        best = Some((at, cl, blk.pts_us));
                        if listed {
                            return Ok(best);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub fn seek(&mut self, ms: u64) -> Result<u64, String> {
        // The whole millisecond counts, so that seeking to an answer gives that answer again.
        let target = super::seek_target(ms);
        let listed = self.cues.partition_point(|c| c.0 <= target);
        let mut found = None;
        if listed > 0 {
            // The file's own list. One that points somewhere wrong is no reason to fail.
            found = self.scan(self.cues[listed - 1].1, target, true).ok().flatten();
        }
        if found.is_none() {
            // Before the first listed key picture the clip's start is the place; without a list,
            // or with a wrong one, a cluster that begins at or before `target`.
            let mut from = if listed == 0 && !self.cues.is_empty() { self.first } else { self.bisect(target)? };
            found = self.scan(from, target, false)?;
            // A cluster need not begin with a key picture: when the first one found lies after
            // `target`, or there is none, the one wanted is in a cluster further back.
            for _ in 0..16 {
                if from <= self.first || found.is_some_and(|f| f.2 <= target) {
                    break;
                }
                let Some(time) = self.cluster_time(from)? else { break };
                let back = self.bisect(time.saturating_sub(1))?;
                if back >= from {
                    break;
                }
                from = back;
                found = self.scan(from, target, false)?;
            }
        }
        let Some((at, cl, pts)) = found else {
            self.done = true;
            return Err("The clip has no picture to start from.".into());
        };
        (self.pos, self.cluster, self.done) = (at, Some(cl), false);
        self.queue.clear();
        Ok(u64::try_from(pts / 1000).unwrap_or(0))
    }
}

/// The cue list as (time in ticks, track, cluster's place in the segment).
fn cue_points(b: &[u8]) -> Vec<(u64, u64, u64)> {
    let mut out = Vec::new();
    for (id, p) in children(b) {
        if id != CUE_POINT {
            continue;
        }
        let (mut time, from) = (0, out.len());
        for (id, v) in children(p) {
            match id {
                CUE_TIME => time = uint(v),
                CUE_TRACK_POSITIONS => {
                    let (mut track, mut at) = (0, None);
                    for (id, v) in children(v) {
                        match id {
                            CUE_TRACK => track = uint(v),
                            CUE_CLUSTER_POSITION => at = Some(uint(v)),
                            _ => {}
                        }
                    }
                    if let Some(at) = at {
                        if out.len() < CUE_POINTS_MAX {
                            out.push((0, track, at));
                        }
                    }
                }
                _ => {}
            }
        }
        // The time may stand after the places it is for.
        for c in &mut out[from..] {
            c.0 = time;
        }
    }
    out
}
