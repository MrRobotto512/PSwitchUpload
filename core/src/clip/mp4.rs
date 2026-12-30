//! MP4: H.264 pictures and AAC sound, the PS5's other way to save a clip.
use super::{to_us, Audio, AudioCodec, Colour, Info, Packet, Reader, Video, VideoCodec, DAMAGED};

/// The index of a clip (`moov`): a table row or two for each picture and sound packet.
const MOOV_MAX: u64 = 256 << 20;
/// 60 pictures a second for a day and a half.
const SAMPLES_MAX: usize = 8_000_000;
const TOP_BOXES_MAX: usize = 4096;

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?))
}
fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}
fn be64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at.checked_add(8)?)?.try_into().ok()?))
}

/// The boxes in a piece of memory, as (kind, body). Ends at the first that does not fit.
fn boxes(b: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut i = 0usize;
    std::iter::from_fn(move || {
        let mut size = u64::from(be32(b, i)?);
        let kind: [u8; 4] = b.get(i + 4..i + 8)?.try_into().ok()?;
        let mut head = 8usize;
        if size == 1 {
            size = be64(b, i + 8)?;
            head = 16;
        } else if size == 0 {
            size = (b.len() - i) as u64;
        }
        if size < head as u64 {
            return None;
        }
        let end = i.checked_add(usize::try_from(size).ok()?)?;
        let body = b.get(i + head..end)?;
        i = end;
        Some((kind, body))
    })
}

fn find<'a>(b: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(b).find(|(k, _)| k == kind).map(|(_, v)| v)
}

/// A table of rows of `row` bytes after a version word and a count: the rows that are really there.
fn rows<'a>(b: &'a [u8], row: usize) -> impl Iterator<Item = &'a [u8]> {
    let said = be32(b, 4).unwrap_or(0) as usize;
    let have = b.len().saturating_sub(8) / row;
    b.get(8..).unwrap_or(&[]).chunks_exact(row).take(said.min(have))
}

/// One track's pictures or packets, in the order they are decoded.
struct Samples {
    at: Vec<u64>,
    size: Vec<u32>,
    /// When each is decoded and when it is shown, in microseconds.
    dts: Vec<i64>,
    pts: Vec<i64>,
    key: Vec<bool>,
    /// From the first decoding time to the end of the last sample.
    span_us: i64,
}

impl Samples {
    fn build(stbl: &[u8], timescale: u32, shift: i64, delay_us: i64) -> Result<Samples, String> {
        if timescale == 0 {
            return Err(DAMAGED.into());
        }
        let stsz = find(stbl, b"stsz").ok_or(DAMAGED)?;
        let fixed = be32(stsz, 4).ok_or(DAMAGED)?;
        let mut n = be32(stsz, 8).ok_or(DAMAGED)? as usize;
        if fixed == 0 {
            n = n.min(stsz.len().saturating_sub(12) / 4);
        }
        if n > SAMPLES_MAX {
            return Err("The clip is too long to be played here.".into());
        }
        let size_of = |i: usize| if fixed != 0 { fixed } else { be32(stsz, 12 + 4 * i).unwrap_or(0) };
        let chunks: Vec<u64> = match (find(stbl, b"stco"), find(stbl, b"co64")) {
            (_, Some(b)) => rows(b, 8).filter_map(|r| be64(r, 0)).collect(),
            (Some(b), _) => rows(b, 4).filter_map(|r| be32(r, 0)).map(u64::from).collect(),
            _ => return Err(DAMAGED.into()),
        };
        // Where each sample lies: the chunks' places, and how many samples each chunk holds.
        let runs: Vec<(u32, u32)> = find(stbl, b"stsc").map_or(Vec::new(), |b| rows(b, 12).filter_map(|r| Some((be32(r, 0)?, be32(r, 4)?))).collect());
        let (mut at, mut size) = (Vec::with_capacity(n), Vec::with_capacity(n));
        let mut reached = 1u64;
        'all: for (i, (first, per)) in runs.iter().enumerate() {
            let until = runs.get(i + 1).map_or(chunks.len() as u64 + 1, |r| u64::from(r.0));
            let mut c = u64::from(*first);
            // The runs go forward through the chunks: one that goes back ends the table, so no
            // chunk is walked twice.
            if c < reached {
                break;
            }
            reached = until.max(c);
            while c < until {
                let Some(mut off) = chunks.get((c - 1) as usize).copied() else { break 'all };
                for _ in 0..*per {
                    if at.len() >= n {
                        break 'all;
                    }
                    let s = size_of(at.len());
                    at.push(off);
                    size.push(s);
                    off = off.saturating_add(u64::from(s));
                }
                c += 1;
            }
        }
        let n = at.len();
        // When: each sample's length, and for pictures out of order how much later they are shown.
        let us = |ticks: i64| to_us(i128::from(ticks), 1_000_000, i128::from(timescale)).saturating_add(delay_us);
        let (mut dts, mut t, mut last) = (Vec::with_capacity(n), 0i64, 1i64);
        if let Some(b) = find(stbl, b"stts") {
            'stts: for r in rows(b, 8) {
                let (count, delta) = (be32(r, 0).unwrap_or(0), i64::from(be32(r, 4).unwrap_or(0)));
                last = delta;
                for _ in 0..count {
                    if dts.len() >= n {
                        break 'stts;
                    }
                    dts.push(t);
                    t = t.saturating_add(delta);
                }
            }
        }
        while dts.len() < n {
            dts.push(t);
            t = t.saturating_add(last);
        }
        let mut pts: Vec<i64> = dts.iter().map(|d| us(d.saturating_sub(shift))).collect();
        if let Some(b) = find(stbl, b"ctts") {
            let mut i = 0usize;
            'ctts: for r in rows(b, 8) {
                let (count, off) = (be32(r, 0).unwrap_or(0), i64::from(be32(r, 4).unwrap_or(0) as i32));
                for _ in 0..count {
                    if i >= n {
                        break 'ctts;
                    }
                    pts[i] = us(dts[i].saturating_add(off).saturating_sub(shift));
                    i += 1;
                }
            }
        }
        let span_us = to_us(i128::from(t), 1_000_000, i128::from(timescale));
        let dts: Vec<i64> = dts.into_iter().map(|d| us(d.saturating_sub(shift))).collect();
        // Without a list of key pictures, every sample is one.
        let key = match find(stbl, b"stss") {
            None => vec![true; n],
            Some(b) => {
                let mut k = vec![false; n];
                for r in rows(b, 4) {
                    if let Some(x) = be32(r, 0).and_then(|i| k.get_mut((i as usize).wrapping_sub(1))) {
                        *x = true;
                    }
                }
                k
            }
        };
        Ok(Samples { at, size, dts, pts, key, span_us })
    }
}

/// What a track says outside its tables.
struct Trak<'a> {
    handler: [u8; 4],
    timescale: u32,
    stbl: &'a [u8],
    /// The first edit: where in the track's own time the clip begins.
    shift: i64,
    /// And how long the clip waits before this track begins, in the movie's time.
    delay: u64,
}

fn trak(b: &[u8]) -> Option<Trak<'_>> {
    let mdia = find(b, b"mdia")?;
    let mdhd = find(mdia, b"mdhd")?;
    let timescale = if *mdhd.first()? == 1 { be32(mdhd, 20)? } else { be32(mdhd, 12)? };
    let handler: [u8; 4] = find(mdia, b"hdlr")?.get(8..12)?.try_into().ok()?;
    let stbl = find(find(mdia, b"minf")?, b"stbl")?;
    let (mut shift, mut delay) = (0i64, 0u64);
    if let Some(elst) = find(b, b"edts").and_then(|e| find(e, b"elst")) {
        let v1 = *elst.first()? == 1;
        let entry = |i: usize| -> Option<(u64, i64)> {
            if v1 {
                Some((be64(elst, 8 + 20 * i)?, be64(elst, 16 + 20 * i)? as i64))
            } else {
                Some((u64::from(be32(elst, 8 + 12 * i)?), i64::from(be32(elst, 12 + 12 * i)? as i32)))
            }
        };
        let count = be32(elst, 4).unwrap_or(0);
        let mut first = if count > 0 { entry(0) } else { None };
        // An empty edit first: the track starts late. The edit after it says where.
        if let Some((length, -1)) = first {
            delay = length;
            first = if count > 1 { entry(1) } else { None };
        }
        if let Some((_, start)) = first.filter(|e| e.1 > 0) {
            shift = start;
        }
    }
    Some(Trak { handler, timescale, stbl, shift, delay })
}

/// The SPS and PPS of an `avcC` as Annex B, and how many bytes say each NAL unit's length.
fn avcc(b: &[u8]) -> Option<(Vec<u8>, usize)> {
    let nal = usize::from(*b.get(4)? & 3) + 1;
    let mut out = Vec::new();
    let mut i = 5usize;
    for mask in [0x1f, 0xff] {
        let count = *b.get(i)? & mask;
        i += 1;
        for _ in 0..count {
            let len = usize::from(be16(b, i)?);
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(b.get(i + 2..i + 2 + len)?);
            i += 2 + len;
        }
    }
    Some((out, nal))
}

/// A picture as the file has it (each NAL unit behind its length) as Annex B.
fn annex_b(d: &[u8], nal: usize, before: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(d.len() + before.len() + 16);
    out.extend_from_slice(before);
    let mut i = 0usize;
    while i < d.len() {
        let len = d.get(i..i + nal)?.iter().fold(0usize, |v, x| v << 8 | usize::from(*x));
        i += nal;
        let unit = d.get(i..i.checked_add(len)?)?;
        if !unit.is_empty() {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(unit);
        }
        i += len;
    }
    Some(out)
}

/// The length of an MPEG-4 descriptor: seven bits a byte, up to four bytes.
fn descriptor(b: &[u8], i: &mut usize) -> Option<(u8, usize)> {
    let tag = *b.get(*i)?;
    *i += 1;
    let mut len = 0usize;
    for _ in 0..4 {
        let x = *b.get(*i)?;
        *i += 1;
        len = len << 7 | usize::from(x & 0x7f);
        if x & 0x80 == 0 {
            break;
        }
    }
    Some((tag, len))
}

/// The decoder's settings in an `esds`: what kind of sound it is, and its AudioSpecificConfig.
fn esds(b: &[u8]) -> Option<(u8, Vec<u8>)> {
    let mut i = 4usize;
    let (tag, _) = descriptor(b, &mut i)?;
    if tag != 3 {
        return None;
    }
    let flags = *b.get(i + 2)?;
    i += 3;
    if flags & 0x80 != 0 {
        i += 2;
    }
    if flags & 0x40 != 0 {
        i += 1 + usize::from(*b.get(i)?);
    }
    if flags & 0x20 != 0 {
        i += 2;
    }
    let (tag, _) = descriptor(b, &mut i)?;
    if tag != 4 {
        return None;
    }
    let kind = *b.get(i)?;
    i += 13;
    let (tag, len) = descriptor(b, &mut i)?;
    if tag != 5 || len > 256 {
        return None;
    }
    Some((kind, b.get(i..i + len)?.to_vec()))
}

/// The sampling rate and channels an AudioSpecificConfig names.
fn asc(c: &[u8]) -> Option<(u32, u32)> {
    const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];
    let mut at = 0usize;
    let mut bits = |n: usize| -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            v = v << 1 | u32::from(*c.get(at / 8)? >> (7 - at % 8) & 1);
            at += 1;
        }
        Some(v)
    };
    if bits(5)? == 31 {
        bits(6)?;
    }
    let rate = match bits(4)? {
        15 => bits(24)?,
        i => *RATES.get(i as usize)?,
    };
    let channels = match bits(4)? {
        7 => 8,
        n => n,
    };
    Some((rate, channels))
}

fn kind_name(kind: &[u8; 4]) -> String {
    let known = match kind {
        b"hvc1" | b"hev1" => "H.265",
        b"av01" => "AV1",
        b"vp09" => "VP9",
        b"mp4v" => "MPEG-4",
        _ => "",
    };
    let code: String = kind.iter().map(|c| if c.is_ascii_graphic() { *c as char } else { '?' }).collect();
    if known.is_empty() { code } else { format!("{known} ({code})") }
}

pub(crate) struct Mp4 {
    r: Reader,
    pub info: Info,
    pub note: Option<String>,
    v: Samples,
    a: Option<Samples>,
    vi: usize,
    ai: usize,
    /// Bytes of each NAL unit's length, and the SPS and PPS for the key pictures.
    nal: usize,
    sets: Vec<u8>,
}

impl Mp4 {
    pub fn open(mut r: Reader) -> Result<Mp4, String> {
        // The index is one of the file's outer boxes, before the data or after it.
        let (mut pos, mut moov, mut pieces) = (0u64, None, false);
        for _ in 0..TOP_BOXES_MAX {
            let h = r.peek(pos, 16)?;
            let (Some(size), Some(kind)) = (be32(&h, 0), h.get(4..8)) else { break };
            let (size, head) = match size {
                1 => (be64(&h, 8).ok_or(DAMAGED)?, 16),
                0 => (r.size() - pos, 8),
                s => (u64::from(s), 8),
            };
            if size < head {
                return Err(DAMAGED.into());
            }
            if kind == b"moov" {
                moov = Some((pos + head, size - head));
                break;
            }
            pieces |= kind == b"moof";
            let Some(next) = pos.checked_add(size) else { break };
            pos = next;
        }
        let Some((at, len)) = moov else {
            return Err("The clip has no index: it is damaged, or was still being written.".into());
        };
        if len > MOOV_MAX {
            return Err("The clip is too long to be played here.".into());
        }
        let moov = r.big(at, len)?;
        // A clip saved in pieces says so in its index, whose own tables are then empty.
        pieces |= find(&moov, b"mvex").is_some();
        let movie_scale = find(&moov, b"mvhd").and_then(|m| if *m.first()? == 1 { be32(m, 20) } else { be32(m, 12) }).unwrap_or(0);
        let traks: Vec<Trak> = boxes(&moov).filter(|(k, _)| k == b"trak").filter_map(|(_, b)| trak(b)).take(64).collect();
        let build = |t: &Trak| Samples::build(t.stbl, t.timescale, t.shift, to_us(i128::from(t.delay), 1_000_000, i128::from(movie_scale)));
        // The pictures: the first video track, which has to be H.264.
        let vt = traks.iter().find(|t| &t.handler == b"vide").ok_or("The clip has no video in it.")?;
        let stsd = find(vt.stbl, b"stsd").ok_or(DAMAGED)?;
        let (kind, entry) = boxes(stsd.get(8..).ok_or(DAMAGED)?).next().ok_or(DAMAGED)?;
        if &kind != b"avc1" && &kind != b"avc3" {
            return Err(format!("This clip's video is {}, which cannot be played here: only H.264 in MP4.", kind_name(&kind)));
        }
        let (width, height) = (be16(entry, 24).ok_or(DAMAGED)?, be16(entry, 26).ok_or(DAMAGED)?);
        let inner = entry.get(78..).ok_or(DAMAGED)?;
        let config = find(inner, b"avcC").ok_or(DAMAGED)?;
        let (sets, nal) = avcc(config).ok_or(DAMAGED)?;
        let profile = u32::from(config.get(1).copied().unwrap_or(0));
        // What the picture's numbers mean, when the clip says (`colr` of the kind `nclx`).
        let colour = find(inner, b"colr").filter(|c| c.starts_with(b"nclx")).map_or(Colour::default(), |c| Colour {
            primaries: u32::from(be16(c, 4).unwrap_or(0)),
            transfer: u32::from(be16(c, 6).unwrap_or(0)),
            matrix: u32::from(be16(c, 8).unwrap_or(0)),
            full_range: c.get(10).is_some_and(|b| b & 0x80 != 0),
        });
        let v = build(vt)?;
        if v.at.is_empty() {
            return Err(if pieces { "This clip is saved in pieces (a fragmented MP4), which cannot be played here.".into() } else { "The clip has no pictures in it.".to_string() });
        }
        let fps = if v.span_us > 0 { (v.at.len() as f64 * 1e6 / v.span_us as f64) as f32 } else { 0.0 };
        // The sound: the first sound track, when it is AAC.
        let (mut a, mut audio, mut note) = (None, None, None);
        if let Some(at) = traks.iter().find(|t| &t.handler == b"soun") {
            let entry = find(at.stbl, b"stsd").and_then(|s| boxes(s.get(8..)?).next());
            let known = entry.filter(|(k, _)| k == b"mp4a").and_then(|(_, e)| {
                // The settings follow the entry's own fields, whose length depends on its version.
                let (kind, config) = [28usize, 44, 64].iter().find_map(|skip| {
                    let inner = e.get(*skip..)?;
                    find(inner, b"esds").or_else(|| find(find(inner, b"wave")?, b"esds")).and_then(esds)
                })?;
                // MPEG-4 AAC, or MPEG-2 AAC in its three profiles.
                if !matches!(kind, 0x40 | 0x66 | 0x67 | 0x68) || config.is_empty() {
                    return None;
                }
                let said = (be32(e, 24).unwrap_or(0) >> 16, u32::from(be16(e, 16).unwrap_or(0)));
                let (rate, channels) = asc(&config).filter(|c| c.0 > 0 && c.1 > 0).unwrap_or(said);
                Some(Audio { codec: AudioCodec::Aac, rate, channels, config, skip: 0 })
            });
            match known {
                Some(k) => {
                    let s = build(at)?;
                    if !s.at.is_empty() {
                        (a, audio) = (Some(s), Some(k));
                    }
                }
                None => {
                    let kind = entry.map_or(String::from("unknown"), |(k, _)| kind_name(&k));
                    note = Some(format!("This clip's sound is {kind}, which cannot be played here: only AAC in MP4."));
                }
            }
        }
        let end = |s: &Samples| s.dts.first().copied().unwrap_or(0).saturating_add(s.span_us);
        let duration = end(&v).max(a.as_ref().map_or(0, end)).max(0);
        // The High 10 profiles and above are the ones with more than 8 bits a sample.
        let bits = if matches!(profile, 110 | 122 | 244) { 10 } else { 8 };
        let video = Video { codec: VideoCodec::H264, width: u32::from(width), height: u32::from(height), fps, crop: [0; 4], profile, bits, colour };
        let info = Info { video, audio, duration_ms: (duration / 1000) as u64 };
        Ok(Mp4 { r, info, note, v, a, vi: 0, ai: 0, nal, sets })
    }

    pub fn reads(&self) -> u64 {
        self.r.reads()
    }

    pub fn next(&mut self) -> Result<Option<Packet>, String> {
        let picture = self.v.dts.get(self.vi).copied();
        let sound = self.a.as_ref().and_then(|a| a.dts.get(self.ai).copied());
        // Whichever is due first; the sound when both are, so it is never late.
        let video = match (picture, sound) {
            (None, None) => return Ok(None),
            (Some(p), Some(s)) => p < s,
            (p, _) => p.is_some(),
        };
        if video {
            let i = self.vi;
            self.vi += 1;
            let raw = self.r.get(self.v.at[i], u64::from(self.v.size[i]))?;
            let key = self.v.key[i];
            let data = annex_b(&raw, self.nal, if key { &self.sets } else { &[] }).ok_or(DAMAGED)?;
            Ok(Some(Packet { video: true, pts_us: self.v.pts[i], key, data }))
        } else {
            let (i, a) = (self.ai, self.a.as_ref().ok_or(DAMAGED)?);
            self.ai += 1;
            let data = self.r.get(a.at[i], u64::from(a.size[i]))?;
            Ok(Some(Packet { video: false, pts_us: a.pts[i], key: true, data }))
        }
    }

    pub fn seek(&mut self, ms: u64) -> Result<u64, String> {
        let target = super::seek_target(ms);
        let keys = || (0..self.v.at.len()).filter(|i| self.v.key[*i]);
        // The last key picture shown at or before then; before the first one, the first.
        let Some(i) = keys().take_while(|i| self.v.pts[*i] <= target).last().or_else(|| keys().next()) else {
            return Err("The clip has no picture to start from.".into());
        };
        self.vi = i;
        let at = self.v.pts[i];
        if let Some(a) = &self.a {
            // The packet that is sounding at that moment.
            self.ai = a.pts.partition_point(|p| *p <= at).saturating_sub(1);
        }
        Ok(u64::try_from(at / 1000).unwrap_or(0))
    }
}
