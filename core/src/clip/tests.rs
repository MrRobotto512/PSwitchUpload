//! The clip reader against clips written here byte by byte, and against real PS5 clips when a
//! folder of them is at hand (`CLIP_SAMPLES`, else /target/work-clip/samples): those are private
//! and never part of the source.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// A file of pieces at their places, nothing in between: as large as a test likes.
struct Sparse {
    size: u64,
    pieces: Vec<(u64, Vec<u8>)>,
    reads: Arc<AtomicU64>,
    bytes: Arc<AtomicU64>,
    /// The most one answer holds: a source that gives less than asked.
    most: usize,
}

impl Source for Sparse {
    fn size(&self) -> u64 {
        self.size
    }
    fn read(&mut self, at: u64, len: usize) -> Result<Vec<u8>, String> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        let len = (len.min(self.most) as u64).min(self.size.saturating_sub(at)) as usize;
        assert!(len <= 4 << 20, "a read of {len} bytes");
        self.bytes.fetch_add(len as u64, Ordering::Relaxed);
        let mut out = vec![0u8; len];
        for (start, data) in &self.pieces {
            let (a, b) = (at.max(*start), (at + len as u64).min(start + data.len() as u64));
            if a < b {
                out[(a - at) as usize..(b - at) as usize].copy_from_slice(&data[(a - start) as usize..(b - start) as usize]);
            }
        }
        Ok(out)
    }
}

struct Counted {
    clip: Clip,
    bytes: Arc<AtomicU64>,
}

fn sparse(size: u64, pieces: Vec<(u64, Vec<u8>)>, most: usize) -> Result<Counted, String> {
    let (reads, bytes) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    let clip = Clip::open(Box::new(Sparse { size, pieces, reads, bytes: bytes.clone(), most }))?;
    Ok(Counted { clip, bytes })
}

fn open(file: Vec<u8>) -> Result<Clip, String> {
    sparse(file.len() as u64, vec![(0, file)], usize::MAX).map(|c| c.clip)
}

fn all(c: &mut Clip) -> Vec<Packet> {
    let mut out = Vec::new();
    while let Some(p) = c.next().expect("a packet") {
        out.push(p);
        assert!(out.len() < 100_000, "the clip does not end");
    }
    out
}

fn same(got: &[Packet], want: &[Packet]) {
    assert_eq!(got.len(), want.len(), "how many packets");
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        assert_eq!((g.video, g.pts_us, g.key), (w.video, w.pts_us, w.key), "packet {i}");
        assert!(g.data == w.data, "packet {i}'s bytes");
    }
}

// ---- a WebM writer

fn id(i: u32) -> Vec<u8> {
    i.to_be_bytes().iter().copied().skip_while(|b| *b == 0).collect()
}

/// A size in the fewest bytes, or in eight.
fn size(n: u64, wide: bool) -> Vec<u8> {
    let len = if wide { 8 } else { (1..8).find(|l| n < (1u64 << (7 * l)) - 1).unwrap_or(8) };
    let v = n | 1u64 << (7 * len);
    v.to_be_bytes()[8 - len..].to_vec()
}

fn el(i: u32, body: &[u8]) -> Vec<u8> {
    [id(i), size(body.len() as u64, false), body.to_vec()].concat()
}

fn num(i: u32, v: u64) -> Vec<u8> {
    let b: Vec<u8> = v.to_be_bytes().iter().copied().skip_while(|b| *b == 0).collect();
    el(i, if b.is_empty() { &[0] } else { &b })
}

fn num8(i: u32, v: u64) -> Vec<u8> {
    el(i, &v.to_be_bytes())
}

#[derive(Clone)]
struct W {
    cues: bool,
    /// The cue list behind the clusters, found through the seek list.
    cues_last: bool,
    /// The segment and the clusters do not say how long they are.
    open_sizes: bool,
    /// Pictures in block groups instead of simple blocks.
    groups: bool,
    /// The first cluster's time in ms.
    start: u64,
    /// The sound of a cluster in one laced block: 1 Xiph, 2 fixed, 3 EBML.
    lace: u8,
    /// A hole of this many bytes before the first cluster.
    gap: u64,
    frame: usize,
    clusters: usize,
    codec: &'static str,
    sound: &'static str,
    /// Without the VP9 settings in the track.
    bare: bool,
}

impl Default for W {
    fn default() -> Self {
        W { cues: true, cues_last: false, open_sizes: false, groups: false, start: 0, lace: 0, gap: 0, frame: 600, clusters: 8, codec: "V_VP9", sound: "A_OPUS", bare: false }
    }
}

struct Made {
    pieces: Vec<(u64, Vec<u8>)>,
    size: u64,
    want: Vec<Packet>,
}

impl Made {
    fn file(&self) -> Vec<u8> {
        assert_eq!(self.pieces.len(), 1);
        self.pieces[0].1.clone()
    }
    fn open(&self) -> Clip {
        sparse(self.size, self.pieces.clone(), usize::MAX).expect("opens").clip
    }
    /// The key pictures: their time in ms and where they are in `want`.
    fn keys(&self) -> Vec<(u64, usize)> {
        self.want.iter().enumerate().filter(|(_, p)| p.video && p.key).map(|(i, p)| ((p.pts_us / 1000) as u64, i)).collect()
    }
}

const DELAY_US: i64 = 6_500;

fn webm(o: &W) -> Made {
    let picture = |c: usize, n: usize, key: bool| -> Vec<u8> {
        let mut d = if key { vec![0x82, 0x49, 0x83, 0x42, c as u8, n as u8] } else { vec![0x86, c as u8, n as u8] };
        d.resize(o.frame + c % 3, (c * 7 + n) as u8);
        d
    };
    let sound = |c: usize, n: usize| -> Vec<u8> {
        let mut d = vec![0xF8, c as u8, n as u8];
        d.resize(30 + n, 0x33);
        d
    };
    let block = |track: u8, rel: i16, flags: u8, data: &[u8]| [vec![0x80 | track], rel.to_be_bytes().to_vec(), vec![flags], data.to_vec()].concat();
    let mut want = Vec::new();
    let mut clusters: Vec<(u64, Vec<u8>)> = Vec::new();
    for c in 0..o.clusters {
        let time = o.start + c as u64 * 100;
        let at = |rel: i64| (c as i64 * 100 + rel) * 1000;
        let mut body = num(0xE7, time);
        let say = |want: &mut Vec<Packet>, rel: i64, n: usize| {
            let d = sound(c, n);
            want.push(Packet { video: false, pts_us: at(rel) - DELAY_US, key: true, data: d.clone() });
            d
        };
        if o.lace != 0 {
            let frames: Vec<Vec<u8>> = (0..5).map(|n| say(&mut want, n as i64 * 20, if o.lace == 2 { 0 } else { n })).collect();
            let mut d = vec![4u8];
            for (i, f) in frames[..4].iter().enumerate() {
                match o.lace {
                    1 => d.push(f.len() as u8),
                    3 if i == 0 => d.extend(size(f.len() as u64, false)),
                    // The difference from the one before, in one byte: 0x80 with 63 added.
                    3 => d.push(0x80 | (f.len() as i64 - frames[i - 1].len() as i64 + 63) as u8),
                    _ => {}
                }
            }
            d.extend(frames.concat());
            body.extend(el(0xA3, &block(2, 0, 0x80 | o.lace << 1, &d)));
        }
        for (n, rel) in [0i64, 17, 33, 50, 67, 83].into_iter().enumerate() {
            if o.lace == 0 && n < 5 {
                body.extend(el(0xA3, &block(2, n as i16 * 20, 0x80, &say(&mut want, n as i64 * 20, n))));
            }
            let key = n == 0 && c % 2 == 0;
            let d = picture(c, n, key);
            want.push(Packet { video: true, pts_us: at(rel), key, data: d.clone() });
            if o.groups {
                let mut g = el(0xA1, &block(1, rel as i16, 0, &d));
                if !key {
                    g.extend(el(0xFB, &[0xFF]));
                }
                body.extend(el(0xA0, &g));
            } else {
                body.extend(el(0xA3, &block(1, rel as i16, if key { 0x80 } else { 0 }, &d)));
            }
        }
        let c = if o.open_sizes { [id(0x1F43_B675), vec![0xFF], body].concat() } else { el(0x1F43_B675, &body) };
        clusters.push((time, c));
    }
    let head = el(0x1A45_DFA3, &el(0x4282, b"webm"));
    let info = el(0x1549_A966, &[num(0x2A_D7B1, 1_000_000), el(0x4489, &(o.clusters as f64 * 100.0).to_be_bytes())].concat());
    let video = [num(0xB0, 1920), num(0xBA, 1088), num(0x54AA, 8), el(0x55B0, &[num(0x55B1, 9), num(0x55BA, 16), num(0x55BB, 9), num(0x55B9, 1)].concat())].concat();
    let mut picture_track = [num(0xD7, 1), num(0x83, 1), el(0x86, o.codec.as_bytes()), num(0x23_E383, 16_683_333), el(0xE0, &video)].concat();
    if !o.bare {
        picture_track.extend(el(0x63A2, &[1, 1, 0, 2, 1, 41, 3, 1, 8, 4, 1, 1]));
    }
    let opus_head = [b"OpusHead".to_vec(), vec![1, 2, 0x38, 0x01, 0x80, 0xBB, 0, 0, 0, 0, 0]].concat();
    let sound_track = [num(0xD7, 2), num(0x83, 2), el(0x86, o.sound.as_bytes()), num(0x56AA, 6_500_000), el(0xE1, &[el(0xB5, &48000f32.to_be_bytes()), num(0x9F, 2)].concat()), el(0x63A2, &opus_head)].concat();
    let tracks = el(0x1654_AE6B, &[el(0xAE, &picture_track), el(0xAE, &sound_track)].concat());
    // The cue list has the same length wherever its clusters are, so it can be written twice.
    let cue_list = |places: &[u64]| {
        let points: Vec<u8> = clusters.iter().zip(places).enumerate().filter(|(c, _)| c % 2 == 0).flat_map(|(_, ((time, _), place))| el(0xBB, &[num8(0xB3, *time), el(0xB7, &[num(0xF7, 1), num8(0xF1, *place)].concat())].concat())).collect();
        el(0x1C53_BB6B, &points)
    };
    let hole = if o.gap > 0 { [id(0xEC), size(o.gap, true)].concat() } else { Vec::new() };
    let cues_len = cue_list(&vec![0; clusters.len()]).len() as u64;
    let seek_len = if o.cues_last { el(0x114D_9B74, &el(0x4DBB, &[el(0x53AB, &id(0x1C53_BB6B)), num8(0x53AC, 0)].concat())).len() as u64 } else { 0 };
    let before = seek_len + info.len() as u64 + tracks.len() as u64 + if o.cues && !o.cues_last { cues_len } else { 0 } + hole.len() as u64 + o.gap;
    let mut places = Vec::new();
    let mut p = before;
    for (_, c) in &clusters {
        places.push(p);
        p += c.len() as u64;
    }
    let cues = cue_list(&places);
    let mut first = Vec::new();
    if o.cues_last {
        first.extend(el(0x114D_9B74, &el(0x4DBB, &[el(0x53AB, &id(0x1C53_BB6B)), num8(0x53AC, p)].concat())));
    }
    first.extend(info);
    first.extend(tracks);
    if o.cues && !o.cues_last {
        first.extend(&cues);
    }
    first.extend(hole);
    let mut second: Vec<u8> = clusters.iter().flat_map(|c| c.1.clone()).collect();
    if o.cues_last {
        second.extend(&cues);
    }
    let all = first.len() as u64 + o.gap + second.len() as u64;
    let segment = if o.open_sizes { [id(0x1853_8067), vec![1, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]].concat() } else { [id(0x1853_8067), size(all, true)].concat() };
    let start = [head, segment, first].concat();
    let size = start.len() as u64 + o.gap + second.len() as u64;
    let pieces = if o.gap == 0 { vec![(0, [start, second].concat())] } else { vec![(start.len() as u64 + o.gap, second), (0, start)] };
    Made { pieces, size, want }
}

#[test]
fn a_webm_comes_out_in_its_own_order() {
    let m = webm(&W::default());
    let mut c = m.open();
    let i = c.info().clone();
    assert_eq!((i.video.codec, i.video.width, i.video.height, i.video.crop), (VideoCodec::Vp9, 1920, 1080, [0, 0, 0, 8]));
    assert_eq!((i.video.profile, i.video.bits), (0, 8));
    assert_eq!(i.video.colour, Colour { primaries: 9, transfer: 16, matrix: 9, full_range: false });
    assert!(i.video.colour.hdr());
    assert!((i.video.fps - 59.94).abs() < 0.01, "{}", i.video.fps);
    let a = i.audio.expect("sound");
    // 6.5 ms at 48 kHz, which is also what the OpusHead says (0x138).
    assert_eq!((a.codec, a.rate, a.channels, a.skip), (AudioCodec::Opus, 48_000, 2, 312));
    assert!(a.config.starts_with(b"OpusHead"));
    assert_eq!(i.duration_ms, 800);
    same(&all(&mut c), &m.want);
    assert_eq!(c.next(), Ok(None));
    assert_eq!(c.sound_note(), None);
}

#[test]
fn a_webm_cut_out_of_a_longer_recording_begins_at_zero() {
    let m = webm(&W { start: 101_602, ..W::default() });
    let mut c = m.open();
    same(&all(&mut c), &m.want);
    assert_eq!(c.seek(250).unwrap(), 200);
}

#[test]
fn a_webm_that_does_not_say_its_sizes() {
    for cues in [true, false] {
        let m = webm(&W { open_sizes: true, cues, ..W::default() });
        let mut c = m.open();
        same(&all(&mut c), &m.want);
        assert_eq!(c.seek(450).unwrap(), 400);
        same(&all(&mut c), &m.want[m.keys()[2].1..]);
    }
}

#[test]
fn block_groups_say_what_is_a_key_picture() {
    let m = webm(&W { groups: true, ..W::default() });
    same(&all(&mut m.open()), &m.want);
}

#[test]
fn laced_sound_comes_apart_with_its_times() {
    for lace in [1, 2, 3] {
        let m = webm(&W { lace, ..W::default() });
        same(&all(&mut m.open()), &m.want);
    }
}

#[test]
fn the_first_picture_says_what_the_track_left_out() {
    let m = webm(&W { bare: true, ..W::default() });
    let c = m.open();
    assert_eq!((c.info().video.profile, c.info().video.bits), (0, 8));
    assert_eq!(vp9_first(&[0x92, 0x49, 0x83, 0x42, 0x80]), Some((2, 12)));
    assert_eq!(vp9_first(&[0x92, 0x49, 0x83, 0x42, 0x00]), Some((2, 10)));
    assert_eq!(vp9_first(&[0x82, 0x49, 0x83, 0x42, 0x00]), Some((0, 8)));
    // Not a key picture: only the profile is there.
    assert_eq!(vp9_first(&[0x96, 0, 0, 0, 0]), Some((2, 0)));
    assert_eq!(vp9_first(&[0x12]), None);
}

fn vp9_first(d: &[u8]) -> Option<(u32, u32)> {
    webm::vp9_frame(d)
}

/// Every time in the clip: the answer is the last key picture at or before it, and what follows
/// is the file from there on.
fn seeks_everywhere(m: &Made, step: u64, most_bytes: Option<u64>) {
    let keys = m.keys();
    let last = keys.last().unwrap().0 + 300;
    let mut t = 0;
    while t <= last {
        let k = keys.iter().rev().find(|k| k.0 <= t).unwrap_or(&keys[0]);
        let mut c = sparse(m.size, m.pieces.clone(), usize::MAX).expect("opens");
        let opened = c.bytes.load(Ordering::Relaxed);
        assert_eq!(c.clip.seek(t), Ok(k.0), "seek to {t} ms");
        let first = c.clip.next().unwrap().expect("a picture");
        assert!(first == m.want[k.1], "the first packet after seeking to {t} ms");
        if let Some(most) = most_bytes {
            let used = c.bytes.load(Ordering::Relaxed) - opened;
            assert!(used <= most, "seeking to {t} ms read {used} bytes");
        }
        // Twice in a row, and back again, lands in the same place.
        assert_eq!(c.clip.seek(t), Ok(k.0));
        same(&all(&mut c.clip), &m.want[k.1..]);
        assert_eq!(c.clip.seek(0), Ok(keys[0].0));
        same(&all(&mut c.clip), &m.want[keys[0].1..]);
        t += step;
    }
}

#[test]
fn seeking_a_webm_by_its_list_of_key_pictures() {
    seeks_everywhere(&webm(&W::default()), 37, None);
    seeks_everywhere(&webm(&W { groups: true, start: 5000, ..W::default() }), 90, None);
}

#[test]
fn seeking_a_webm_that_lists_no_key_pictures() {
    // Large enough for halving to be more than a walk from the start.
    let o = W { cues: false, frame: 3000, clusters: 60, ..W::default() };
    seeks_everywhere(&webm(&o), 173, None);
    seeks_everywhere(&webm(&W { open_sizes: true, ..o }), 331, None);
}

#[test]
fn the_list_of_key_pictures_behind_the_clusters() {
    let m = webm(&W { cues_last: true, frame: 3000, clusters: 40, ..W::default() });
    // One block holds the picture and the list here; the point is that the list is found.
    seeks_everywhere(&m, 410, None);
}

#[test]
fn a_webm_larger_than_four_gigabytes() {
    for cues in [true, false] {
        let m = webm(&W { gap: 5 << 30, frame: 3000, clusters: 30, cues, ..W::default() });
        assert!(m.size > 5 << 30);
        let c = sparse(m.size, m.pieces.clone(), usize::MAX).expect("opens");
        assert!(c.bytes.load(Ordering::Relaxed) <= 2 * BLOCK as u64, "opening read {} bytes", c.bytes.load(Ordering::Relaxed));
        same(&all(&mut m.open()), &m.want);
        // With the list a seek is a block or two; without it, halving 5 GiB of nothing takes more.
        seeks_everywhere(&m, 700, cues.then_some(3 * BLOCK as u64));
    }
}

#[test]
fn a_webm_of_another_kind_is_refused_with_its_name() {
    let e = sparse_err(webm(&W { codec: "V_AV1", ..W::default() }));
    assert!(e.contains("V_AV1"), "{e}");
    let m = webm(&W { sound: "A_VORBIS", ..W::default() });
    let mut c = m.open();
    assert!(c.info().audio.is_none());
    assert!(c.sound_note().is_some_and(|n| n.contains("A_VORBIS")));
    let pictures: Vec<Packet> = m.want.iter().filter(|p| p.video).cloned().collect();
    same(&all(&mut c), &pictures);
}

fn sparse_err(m: Made) -> String {
    match sparse(m.size, m.pieces, usize::MAX) {
        Ok(_) => panic!("it opened"),
        Err(e) => e,
    }
}

// ---- an MP4 writer

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    [((body.len() + 8) as u32).to_be_bytes().to_vec(), kind.to_vec(), body.to_vec()].concat()
}

fn full(kind: &[u8; 4], version: u8, body: &[u8]) -> Vec<u8> {
    bx(kind, &[vec![version, 0, 0, 0], body.to_vec()].concat())
}

fn table(kind: &[u8; 4], rows: &[Vec<u32>]) -> Vec<u8> {
    let mut b = (rows.len() as u32).to_be_bytes().to_vec();
    for r in rows {
        for v in r {
            b.extend(v.to_be_bytes());
        }
    }
    full(kind, 0, &b)
}

#[derive(Clone)]
struct M {
    moov_last: bool,
    co64: bool,
    /// Pictures shown in another order than they are decoded.
    ctts: bool,
    stss: bool,
    /// The first edit of each track: where its own time begins.
    v_shift: u32,
    a_shift: u32,
    /// The sound waits this long (in the movie's 1000 ticks a second) before it begins.
    a_wait: u32,
    /// Version 1 of the edit list: 64-bit.
    wide_edits: bool,
    nal: usize,
    video: [u8; 4],
    sound: [u8; 4],
    /// A hole of this many bytes at the start of the data.
    gap: u64,
    colr: bool,
    /// The tables are empty and the samples in pieces after them.
    pieces: bool,
}

impl Default for M {
    fn default() -> Self {
        M { moov_last: false, co64: false, ctts: false, stss: true, v_shift: 0, a_shift: 0, a_wait: 0, wide_edits: false, nal: 4, video: *b"avc1", sound: *b"mp4a", gap: 0, colr: false, pieces: false }
    }
}

const SPS: [u8; 4] = [0x67, 1, 2, 3];
const PPS: [u8; 3] = [0x68, 9, 8];
const PICTURES: usize = 30;
const SOUNDS: usize = 24;
const V_CHUNKS: [usize; 4] = [10, 10, 6, 4];
const A_CHUNKS: [usize; 3] = [8, 8, 8];
const CTTS: [u32; 4] = [2002, 4004, 1001, 1001];

fn mp4(o: &M) -> Made {
    // The samples, as the file has them and as they are to come out.
    let units = |i: usize| -> [Vec<u8>; 2] {
        let mut a = vec![if i % 10 == 0 { 0x65 } else { 0x41 }, i as u8];
        a.resize(22, 0xAA);
        [a, vec![0x06, i as u8, 0x55, 0x55]]
    };
    let v_raw: Vec<Vec<u8>> = (0..PICTURES).map(|i| units(i).iter().flat_map(|u| [(u.len() as u32).to_be_bytes()[4 - o.nal..].to_vec(), u.clone()].concat()).collect()).collect();
    let a_raw: Vec<Vec<u8>> = (0..SOUNDS).map(|j| [vec![0x21, j as u8], vec![0x10; 20 + j % 7]].concat()).collect();
    let us = |ticks: i64, scale: i64| (i128::from(ticks) * 1_000_000 / i128::from(scale)) as i64;
    let key = |i: usize| !o.stss || i % 10 == 0;
    let v_dts = |i: usize| us(i as i64 * 1001 - i64::from(o.v_shift), 60_000);
    let v_pts = |i: usize| us(i as i64 * 1001 + if o.ctts { i64::from(CTTS[i % 4]) } else { 0 } - i64::from(o.v_shift), 60_000);
    let a_at = |j: usize| us(j as i64 * 1024 - i64::from(o.a_shift), 48_000) + i64::from(o.a_wait) * 1000;
    let v_out = |i: usize| {
        let mut d = Vec::new();
        if key(i) {
            d.extend([&[0, 0, 0, 1][..], &SPS, &[0, 0, 0, 1], &PPS].concat());
        }
        for u in units(i) {
            d.extend([vec![0, 0, 0, 1], u].concat());
        }
        Packet { video: true, pts_us: v_pts(i), key: key(i), data: d }
    };
    let (mut want, mut i, mut j) = (Vec::new(), 0, 0);
    while i < PICTURES || j < SOUNDS {
        if j >= SOUNDS || (i < PICTURES && v_dts(i) < a_at(j)) {
            want.push(v_out(i));
            i += 1;
        } else {
            want.push(Packet { video: false, pts_us: a_at(j), key: true, data: a_raw[j].clone() });
            j += 1;
        }
    }
    // The data: a chunk of pictures, a chunk of sound, and so on.
    let (mut data, mut v_at, mut a_at_chunk, mut vi, mut aj) = (Vec::new(), Vec::new(), Vec::new(), 0, 0);
    for c in 0..V_CHUNKS.len() {
        v_at.push(data.len() as u64);
        for s in &v_raw[vi..vi + V_CHUNKS[c]] {
            data.extend(s);
        }
        vi += V_CHUNKS[c];
        if let Some(n) = A_CHUNKS.get(c) {
            a_at_chunk.push(data.len() as u64);
            for s in &a_raw[aj..aj + n] {
                data.extend(s);
            }
            aj += n;
        }
    }
    let edits = |shift: u32, wait: u32| {
        let mut rows: Vec<(u64, i64)> = Vec::new();
        if wait > 0 {
            rows.push((u64::from(wait), -1));
        }
        if shift > 0 || wait > 0 {
            rows.push((500, i64::from(shift)));
        }
        if rows.is_empty() {
            return Vec::new();
        }
        let mut b = (rows.len() as u32).to_be_bytes().to_vec();
        for (length, start) in rows {
            if o.wide_edits {
                b.extend([length.to_be_bytes().to_vec(), start.to_be_bytes().to_vec(), vec![0, 1, 0, 0]].concat());
            } else {
                b.extend([(length as u32).to_be_bytes().to_vec(), (start as i32).to_be_bytes().to_vec(), vec![0, 1, 0, 0]].concat());
            }
        }
        bx(b"edts", &full(b"elst", u8::from(o.wide_edits), &b))
    };
    let offsets = |at: &[u64], base: u64| {
        if o.co64 {
            let mut b = (at.len() as u32).to_be_bytes().to_vec();
            for a in at {
                b.extend((a + base).to_be_bytes());
            }
            full(b"co64", 0, &b)
        } else {
            table(b"stco", &at.iter().map(|a| vec![(a + base) as u32]).collect::<Vec<_>>())
        }
    };
    let moov = |base: u64| -> Vec<u8> {
        let none = o.pieces;
        let avcc = [vec![1, 77, 0, 42, 0xFC | (o.nal as u8 - 1), 0xE1, 0, SPS.len() as u8], SPS.to_vec(), vec![1, 0, PPS.len() as u8], PPS.to_vec()].concat();
        let mut entry = vec![0u8; 78];
        entry[7] = 1;
        entry[24..28].copy_from_slice(&[0x07, 0x80, 0x04, 0x38]);
        entry.extend(bx(b"avcC", &avcc));
        if o.colr {
            entry.extend(bx(b"colr", &[b"nclx".to_vec(), vec![0, 9, 0, 16, 0, 9, 0x80]].concat()));
        }
        let mut v_stbl = full(b"stsd", 0, &[vec![0, 0, 0, 1], bx(&o.video, &entry)].concat());
        v_stbl.extend(table(b"stts", &if none { vec![] } else { vec![vec![PICTURES as u32, 1001]] }));
        if o.ctts && !none {
            v_stbl.extend(table(b"ctts", &(0..PICTURES).map(|i| vec![1, CTTS[i % 4]]).collect::<Vec<_>>()));
        }
        v_stbl.extend(table(b"stsc", &if none { vec![] } else { vec![vec![1, 10, 1], vec![3, 6, 1], vec![4, 4, 1]] }));
        // Every picture has the same size: said once.
        v_stbl.extend(full(b"stsz", 0, &[(v_raw[0].len() as u32).to_be_bytes(), (if none { 0 } else { PICTURES as u32 }).to_be_bytes()].concat()));
        v_stbl.extend(offsets(if none { &[] } else { &v_at }, base));
        if o.stss {
            v_stbl.extend(table(b"stss", &[vec![1], vec![11], vec![21]]));
        }
        let config = [vec![0x03, 25, 0, 1, 0, 0x04, 17, 0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x05, 2, 0x11, 0x90, 0x06, 1, 2]].concat();
        let mut sound = vec![0u8; 28];
        sound[7] = 1;
        sound[17] = 2;
        sound[19] = 16;
        sound[24..26].copy_from_slice(&48_000u16.to_be_bytes());
        sound.extend(full(b"esds", 0, &config));
        let mut a_stbl = full(b"stsd", 0, &[vec![0, 0, 0, 1], bx(&o.sound, &sound)].concat());
        a_stbl.extend(table(b"stts", &[vec![SOUNDS as u32, 1024]]));
        a_stbl.extend(table(b"stsc", &[vec![1, 8, 1]]));
        a_stbl.extend(full(b"stsz", 0, &[vec![0, 0, 0, 0], (SOUNDS as u32).to_be_bytes().to_vec(), a_raw.iter().flat_map(|s| (s.len() as u32).to_be_bytes()).collect()].concat()));
        a_stbl.extend(offsets(&a_at_chunk, base));
        let track = |handler: &[u8; 4], scale: u32, length: u32, stbl: &[u8], edits: Vec<u8>| {
            let mdhd = full(b"mdhd", 0, &[[0u8; 8].to_vec(), scale.to_be_bytes().to_vec(), length.to_be_bytes().to_vec(), vec![0; 4]].concat());
            let hdlr = full(b"hdlr", 0, &[vec![0; 4], handler.to_vec(), vec![0; 13]].concat());
            let mdia = bx(b"mdia", &[mdhd, hdlr, bx(b"minf", &bx(b"stbl", stbl))].concat());
            bx(b"trak", &[full(b"tkhd", 0, &[0; 80]), edits, mdia].concat())
        };
        let mvhd = full(b"mvhd", 0, &[[0u8; 8].to_vec(), 1000u32.to_be_bytes().to_vec(), 500u32.to_be_bytes().to_vec(), vec![0; 80]].concat());
        let pieces = if o.pieces { bx(b"mvex", &full(b"trex", 0, &[0; 20])) } else { Vec::new() };
        bx(b"moov", &[mvhd, track(b"vide", 60_000, 30_030, &v_stbl, edits(o.v_shift, 0)), track(b"soun", 48_000, 24_576, &a_stbl, edits(o.a_shift, o.a_wait)), pieces].concat())
    };
    let ftyp = bx(b"ftyp", b"isom\0\0\0\0isomavc1");
    let whole = o.gap + data.len() as u64;
    let mdat_head = if o.gap > 0 || o.co64 { [vec![0, 0, 0, 1], b"mdat".to_vec(), (whole + 16).to_be_bytes().to_vec()].concat() } else { [((whole + 8) as u32).to_be_bytes().to_vec(), b"mdat".to_vec()].concat() };
    let index_len = moov(0).len() as u64;
    let base = ftyp.len() as u64 + if o.moov_last { 0 } else { index_len } + mdat_head.len() as u64 + o.gap;
    let index = moov(base);
    let mut tail = data;
    if o.pieces {
        tail.extend(bx(b"moof", &[0; 16]));
    }
    let start = if o.moov_last {
        tail.extend(&index);
        [ftyp, mdat_head].concat()
    } else {
        [ftyp, index, mdat_head].concat()
    };
    assert_eq!(start.len() as u64 + o.gap, base);
    let size = base + tail.len() as u64;
    let pieces = if o.gap == 0 { vec![(0, [start, tail].concat())] } else { vec![(base, tail), (0, start)] };
    Made { pieces, size, want }
}

#[test]
fn an_mp4_comes_out_by_time_with_its_pictures_as_annex_b() {
    let m = mp4(&M::default());
    let mut c = m.open();
    let i = c.info().clone();
    assert_eq!((i.video.codec, i.video.width, i.video.height, i.video.crop), (VideoCodec::H264, 1920, 1080, [0; 4]));
    assert_eq!((i.video.profile, i.video.bits, i.video.colour), (77, 8, Colour::default()));
    assert!((i.video.fps - 59.94).abs() < 0.01, "{}", i.video.fps);
    assert_eq!(i.audio, Some(Audio { codec: AudioCodec::Aac, rate: 48_000, channels: 2, config: vec![0x11, 0x90], skip: 0 }));
    assert_eq!(i.duration_ms, 512);
    let got = all(&mut c);
    same(&got, &m.want);
    // The first key picture, whole: both parameter sets, then both of its units.
    assert_eq!(got[1].data[..20], [0, 0, 0, 1, 0x67, 1, 2, 3, 0, 0, 0, 1, 0x68, 9, 8, 0, 0, 0, 1, 0x65]);
    assert_eq!((got.iter().filter(|p| p.video).count(), got.iter().filter(|p| !p.video).count()), (PICTURES, SOUNDS));
    assert_eq!(got.iter().filter(|p| p.video && p.key).count(), 3);
}

#[test]
fn the_index_behind_the_data_and_every_way_to_say_where_things_are() {
    for (moov_last, co64, nal) in [(true, false, 4), (false, true, 4), (true, true, 2), (false, false, 1)] {
        let m = mp4(&M { moov_last, co64, nal, ..M::default() });
        same(&all(&mut m.open()), &m.want);
    }
}

#[test]
fn pictures_shown_out_of_order_and_tracks_that_begin_late() {
    let m = mp4(&M { ctts: true, v_shift: 2002, a_shift: 1024, colr: true, ..M::default() });
    let mut c = m.open();
    assert!(c.info().video.colour.hdr() && c.info().video.colour.full_range);
    let got = all(&mut c);
    same(&got, &m.want);
    // The sound's run-up lies before 0, the first picture at it.
    assert_eq!(got.iter().find(|p| !p.video).map(|p| p.pts_us), Some(-21_333));
    assert_eq!(got.iter().find(|p| p.video).map(|p| p.pts_us), Some(0));
    for wide_edits in [false, true] {
        let m = mp4(&M { a_wait: 200, a_shift: 1024, wide_edits, ..M::default() });
        let got = all(&mut m.open());
        same(&got, &m.want);
        assert_eq!(got.iter().find(|p| !p.video).map(|p| p.pts_us), Some(200_000 - 21_333));
    }
}

#[test]
fn without_a_list_every_picture_is_a_key_picture() {
    let m = mp4(&M { stss: false, ..M::default() });
    let got = all(&mut m.open());
    same(&got, &m.want);
    assert!(got.iter().all(|p| p.key));
}

#[test]
fn seeking_an_mp4() {
    for o in [M::default(), M { moov_last: true, ctts: true, v_shift: 2002, ..M::default() }, M { stss: false, a_wait: 100, ..M::default() }] {
        let m = mp4(&o);
        let pictures: Vec<&Packet> = m.want.iter().filter(|p| p.video).collect();
        let sounds: Vec<&Packet> = m.want.iter().filter(|p| !p.video).collect();
        for t in (0..700).step_by(13) {
            let key = pictures.iter().rev().find(|p| p.key && p.pts_us <= t * 1000).or(pictures.iter().find(|p| p.key)).unwrap();
            let mut c = m.open();
            assert_eq!(c.seek(t as u64), Ok((key.pts_us / 1000) as u64), "seek to {t} ms");
            let got = all(&mut c);
            let first = got.iter().find(|p| p.video).expect("a picture");
            assert!(first == *key, "the first picture after seeking to {t} ms");
            // Every picture from there on, and the sound from the packet sounding then.
            assert_eq!(got.iter().filter(|p| p.video).count(), pictures.iter().filter(|p| p.pts_us >= key.pts_us || !o.ctts).filter(|p| pictures.iter().position(|q| q == *p) >= pictures.iter().position(|q| q == key)).count());
            let sounding = sounds.iter().rev().find(|s| s.pts_us <= key.pts_us).unwrap_or(&sounds[0]);
            assert!(got.iter().find(|p| !p.video) == Some(*sounding), "the first sound after seeking to {t} ms");
            assert_eq!(got.iter().filter(|p| !p.video).count(), sounds.len() - sounds.iter().position(|s| s == sounding).unwrap());
        }
    }
}

#[test]
fn an_mp4_larger_than_four_gigabytes() {
    for moov_last in [false, true] {
        let m = mp4(&M { gap: 5 << 30, co64: true, moov_last, ..M::default() });
        assert!(m.size > 5 << 30);
        let mut c = sparse(m.size, m.pieces.clone(), usize::MAX).expect("opens");
        assert!(c.bytes.load(Ordering::Relaxed) <= 2 * BLOCK as u64, "opening read {} bytes", c.bytes.load(Ordering::Relaxed));
        same(&all(&mut c.clip), &m.want);
        assert_eq!(c.clip.seek(400), Ok(333));
        assert!(c.bytes.load(Ordering::Relaxed) <= 3 * BLOCK as u64);
    }
}

#[test]
fn an_mp4_of_another_kind_is_refused_with_its_name() {
    let e = sparse_err(mp4(&M { video: *b"hvc1", ..M::default() }));
    assert!(e.contains("H.265") && e.contains("hvc1"), "{e}");
    let e = sparse_err(mp4(&M { video: *b"av01", ..M::default() }));
    assert!(e.contains("AV1"), "{e}");
    let m = mp4(&M { sound: *b"ac-3", ..M::default() });
    let mut c = m.open();
    assert!(c.info().audio.is_none());
    assert!(c.sound_note().is_some_and(|n| n.contains("ac-3")), "{:?}", c.sound_note());
    assert_eq!(all(&mut c).len(), PICTURES);
    let e = sparse_err(mp4(&M { pieces: true, ..M::default() }));
    assert!(e.contains("pieces"), "{e}");
}

#[test]
fn what_is_not_a_clip() {
    for junk in [Vec::new(), b"hello".to_vec(), vec![0u8; 5000], b"\x89PNG\r\n\x1a\n0000IHDR".to_vec()] {
        assert!(open(junk).is_err());
    }
    // A clip that is only its first bytes.
    assert!(open(mp4(&M::default()).file()[..20].to_vec()).is_err());
    assert!(open(webm(&W::default()).file()[..30].to_vec()).is_err());
}

// ---- the buffer

#[test]
fn playing_through_asks_the_source_once_a_block() {
    let m = webm(&W { frame: 20_000, clusters: 40, ..W::default() });
    let (reads, bytes) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    let mut c = Clip::open(Box::new(Sparse { size: m.size, pieces: m.pieces.clone(), reads: reads.clone(), bytes: bytes.clone(), most: usize::MAX })).unwrap();
    same(&all(&mut c), &m.want);
    let blocks = m.size.div_ceil(BLOCK as u64);
    assert!(blocks > 15);
    assert_eq!(reads.load(Ordering::Relaxed), blocks);
    assert_eq!(bytes.load(Ordering::Relaxed), m.size);
    assert_eq!(c.reads(), blocks);
}

#[test]
fn a_source_that_gives_less_than_asked_is_asked_again() {
    let m = webm(&W::default());
    same(&all(&mut sparse(m.size, m.pieces.clone(), 1000).unwrap().clip), &m.want);
    let m = mp4(&M { moov_last: true, ..M::default() });
    same(&all(&mut sparse(m.size, m.pieces.clone(), 77).unwrap().clip), &m.want);
}

// ---- damage

/// Everything a player does with a clip; whatever the file holds, none of it may panic or go on
/// for ever.
fn exercise(file: Vec<u8>) -> usize {
    let Ok(mut c) = open(file) else { return 0 };
    let mut n = 0;
    for ms in [u64::MAX, 150, 0, 420, 90] {
        for _ in 0..3000 {
            match c.next() {
                Ok(Some(_)) => n += 1,
                _ => break,
            }
        }
        let _ = c.seek(ms);
    }
    let _ = (c.info(), c.sound_note(), c.reads());
    n
}

fn clips() -> Vec<Vec<u8>> {
    vec![
        webm(&W::default()).file(),
        webm(&W { open_sizes: true, cues: false, groups: true, ..W::default() }).file(),
        webm(&W { cues_last: true, lace: 3, ..W::default() }).file(),
        webm(&W { lace: 1, bare: true, ..W::default() }).file(),
        mp4(&M::default()).file(),
        mp4(&M { moov_last: true, co64: true, ctts: true, a_wait: 100, wide_edits: true, ..M::default() }).file(),
    ]
}

#[test]
fn a_clip_that_ends_early_never_panics() {
    for file in clips() {
        assert!(exercise(file.clone()) > 0);
        for cut in (0..file.len()).step_by(7) {
            exercise(file[..cut].to_vec());
        }
    }
}

#[test]
fn a_damaged_clip_never_panics() {
    // The same damage every run.
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for file in clips() {
        // The index is where a wrong byte does the most: half of the damage goes there.
        let index = file.windows(4).position(|w| w == b"moov").unwrap_or(0);
        let rounds = std::env::var("CLIP_DAMAGE").ok().and_then(|n| n.parse().ok()).unwrap_or(1500);
        for round in 0..rounds {
            let mut f = file.clone();
            for _ in 0..1 + round % 4 {
                let at = if round % 2 == 0 { index + random() as usize % 1200.min(f.len() - index) } else { random() as usize % f.len() };
                f[at] = match random() % 4 {
                    0 => 0xFF,
                    1 => 0,
                    2 => f[at].wrapping_add(1),
                    _ => random() as u8,
                };
            }
            exercise(f);
        }
    }
}

#[test]
fn tables_that_promise_more_than_the_file_has() {
    // Counts and sizes of four thousand million in every table of an MP4's index, one at a time.
    let file = mp4(&M::default()).file();
    for kind in [&b"stsz"[..], b"stco", b"stsc", b"stts", b"stss", b"stsd", b"elst", b"mdhd", b"avcC", b"esds"] {
        let Some(at) = file.windows(4).position(|w| w == kind) else { continue };
        for word in 0..4 {
            let mut f = file.clone();
            f[at + 4 + word * 4..at + 8 + word * 4].copy_from_slice(&[0xFF; 4]);
            exercise(f);
        }
    }
    // And an element of a WebM that says it is as long as an element can be.
    let file = webm(&W::default()).file();
    for at in (0..file.len().min(700)).step_by(3) {
        let mut f = file.clone();
        f.splice(at..at + 1, [0x01, 0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE]);
        exercise(f);
    }
}

#[test]
fn how_long_an_opus_packet_sounds() {
    assert_eq!(opus_packet_us(&[0xF8]), 20_000);
    assert_eq!(opus_packet_us(&[0xF9]), 40_000);
    assert_eq!(opus_packet_us(&[0xFB, 0x03]), 60_000);
    assert_eq!(opus_packet_us(&[0x00]), 10_000);
    assert_eq!(opus_packet_us(&[0xE0]), 2_500);
    assert_eq!(opus_packet_us(&[]), 0);
}

// ---- real clips, when there are some

struct Disk(std::fs::File, u64);

impl Source for Disk {
    fn size(&self) -> u64 {
        self.1
    }
    fn read(&mut self, at: u64, len: usize) -> Result<Vec<u8>, String> {
        use std::io::{Read, Seek, SeekFrom};
        let mut b = vec![0; len];
        self.0.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
        let mut n = 0;
        while n < len {
            match self.0.read(&mut b[n..]).map_err(|e| e.to_string())? {
                0 => break,
                k => n += k,
            }
        }
        b.truncate(n);
        Ok(b)
    }
}

fn sample(name: &str) -> Option<(Clip, u64)> {
    let dir = std::env::var("CLIP_SAMPLES").unwrap_or("/target/work-clip/samples".into());
    let Ok(f) = std::fs::File::open(format!("{dir}/{name}")) else {
        eprintln!("{name}: not here, skipped");
        return None;
    };
    let size = f.metadata().unwrap().len();
    Some((Clip::open(Box::new(Disk(f, size))).expect("opens"), size))
}

/// What holds for any clip: times in order, a key picture first, and seeks that land on key
/// pictures whose time is the answer.
fn real(name: &str, pictures: usize, sounds: usize, keys: usize) {
    let Some((mut c, size)) = sample(name) else { return };
    let opened = c.reads();
    let got = all(&mut c);
    let blocks = size.div_ceil(BLOCK as u64);
    println!("{name}: {size} bytes in {blocks} blocks, {opened} read(s) to open, {} to play it through", c.reads());
    assert!(c.reads() <= blocks + 1, "{} reads for {blocks} blocks", c.reads());
    let v: Vec<&Packet> = got.iter().filter(|p| p.video).collect();
    let a: Vec<&Packet> = got.iter().filter(|p| !p.video).collect();
    assert_eq!((v.len(), a.len(), v.iter().filter(|p| p.key).count()), (pictures, sounds, keys));
    assert!(v[0].key && v[0].pts_us == 0);
    assert!(v.windows(2).all(|w| w[0].pts_us < w[1].pts_us), "the pictures' times go forward");
    assert!(a.windows(2).all(|w| w[0].pts_us < w[1].pts_us), "the sound's times go forward");
    assert!(got.iter().all(|p| !p.data.is_empty()));
    // Sound and pictures stay together: never more than half a second apart in the order they come.
    let mut last = [0i64; 2];
    for p in &got {
        last[usize::from(p.video)] = p.pts_us;
        assert!((last[0] - last[1]).abs() < 600_000, "sound at {} and picture at {}", last[0], last[1]);
    }
    let length = c.info().duration_ms;
    assert!((v.last().unwrap().pts_us / 1000 - length as i64).abs() < 100, "the length {length} ms");
    let key_times: Vec<u64> = v.iter().filter(|p| p.key).map(|p| (p.pts_us / 1000) as u64).collect();
    for t in (0..length + 500).step_by(137).chain(key_times.iter().copied()) {
        let before = c.reads();
        let at = c.seek(t).unwrap();
        assert_eq!(Some(&at), key_times.iter().rev().find(|k| **k <= t), "seek to {t} ms");
        let first = loop {
            let p = c.next().unwrap().expect("a picture");
            if p.video {
                break p;
            }
        };
        assert!(first.key && (first.pts_us / 1000) as u64 == at);
        assert!(first == **v.iter().find(|p| p.pts_us == first.pts_us).unwrap(), "the same picture as when played through");
        assert!(c.reads() - before <= 4, "seeking to {t} ms took {} reads", c.reads() - before);
    }
    // From a seek to the end: the same packets as a straight run gives.
    c.seek(key_times[key_times.len() / 2]).unwrap();
    let rest = all(&mut c);
    let from = got.iter().position(|p| p.video && (p.pts_us / 1000) as u64 == key_times[key_times.len() / 2]).unwrap();
    assert_eq!(rest.iter().filter(|p| p.video).count(), got[from..].iter().filter(|p| p.video).count());
    assert!(rest.iter().filter(|p| p.video).eq(got[from..].iter().filter(|p| p.video)));
}

#[test]
fn a_real_ps5_clip_as_webm() {
    real("vid.webm", 163, 136, 6);
    if let Some((c, _)) = sample("vid.webm") {
        let v = &c.info().video;
        assert_eq!((v.codec, v.width, v.height, v.crop, v.profile, v.bits), (VideoCodec::Vp9, 1920, 1080, [0, 0, 0, 8], 0, 8));
        assert!(!v.colour.hdr());
        assert_eq!(c.info().audio.as_ref().map(|a| (a.codec, a.rate, a.channels, a.skip)), Some((AudioCodec::Opus, 48_000, 2, 120)));
    }
}

#[test]
fn a_real_ps5_clip_as_webm_in_hdr() {
    real("vid2.webm", 887, 739, 30);
    if let Some((c, _)) = sample("vid2.webm") {
        let v = &c.info().video;
        assert_eq!((v.profile, v.bits, v.colour.transfer, v.colour.primaries), (2, 10, 16, 9));
        assert!(v.colour.hdr());
    }
}

#[test]
fn a_real_ps5_clip_as_mp4() {
    // 890 pictures and 695 sound packets by the file's own tables; 30 key pictures in its list.
    real("vid.mp4", 890, 695, 30);
    if let Some((mut c, _)) = sample("vid.mp4") {
        let v = c.info().video.clone();
        assert_eq!((v.codec, v.width, v.height, v.profile, v.bits), (VideoCodec::H264, 1920, 1080, 77, 8));
        assert!((v.fps - 59.94).abs() < 0.01);
        assert_eq!(c.info().audio.as_ref().map(|a| (a.codec, a.rate, a.channels, a.config.clone())), Some((AudioCodec::Aac, 48_000, 2, vec![0x11, 0x90])));
        // Every picture is Annex B, and the key pictures begin with the SPS.
        while let Some(p) = c.next().unwrap() {
            if p.video {
                assert_eq!(p.data[..4], [0, 0, 0, 1]);
                assert_eq!(p.data[4] & 0x1f == 7, p.key);
            }
        }
    }
}

/// A real clip with a few of its bytes changed.
struct Patched {
    base: Arc<Vec<u8>>,
    changed: Vec<(usize, u8)>,
}

impl Source for Patched {
    fn size(&self) -> u64 {
        self.base.len() as u64
    }
    fn read(&mut self, at: u64, len: usize) -> Result<Vec<u8>, String> {
        let from = (at as usize).min(self.base.len());
        let to = from.saturating_add(len).min(self.base.len());
        let mut out = self.base[from..to].to_vec();
        for (p, b) in &self.changed {
            if (from..to).contains(p) {
                out[p - from] = *b;
            }
        }
        Ok(out)
    }
}

#[test]
fn damaged_real_clips_never_panic() {
    let dir = std::env::var("CLIP_SAMPLES").unwrap_or("/target/work-clip/samples".into());
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for name in ["vid.webm", "vid.mp4", "vid2.webm"] {
        let Ok(file) = std::fs::read(format!("{dir}/{name}")) else {
            eprintln!("{name}: not here, skipped");
            continue;
        };
        let base = Arc::new(file);
        let (mut opened, mut packets) = (0, 0u64);
        for round in 0..600 {
            // In the index and the first data, where a wrong byte reaches furthest; some anywhere.
            let changed = (0..1 + round % 3).map(|_| (random() as usize % if round % 5 == 0 { base.len() } else { 12_000 }, random() as u8)).collect();
            let Ok(mut c) = Clip::open(Box::new(Patched { base: base.clone(), changed })) else { continue };
            opened += 1;
            for ms in [3000, 0, u64::MAX] {
                for _ in 0..40 {
                    match c.next() {
                        Ok(Some(_)) => packets += 1,
                        _ => break,
                    }
                }
                let _ = c.seek(ms);
            }
        }
        println!("{name}: 600 damaged copies, {opened} still opened, {packets} packets read from them");
    }
}

#[test]
fn a_clip_can_be_read_on_another_thread() {
    fn sendable<T: Send>(_: &T) {}
    let m = webm(&W::default());
    let mut c = m.open();
    sendable(&c);
    let got = std::thread::spawn(move || all(&mut c)).join().unwrap();
    same(&got, &m.want);
}

#[test]
fn the_first_bytes_of_a_clip_tell_whether_it_is_in_hdr() {
    let start = |name: &str| {
        let mut d = std::fs::read(format!("{}/../test/captures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        d.truncate(4096);
        d
    };
    assert_eq!(super::deep_start(&start("clip1.webm")), Some(false));
    assert_eq!(super::deep_start(&start("clip3-hdr.webm")), Some(true));
    // An MP4 clip, something that is not a clip, or too little of one: nothing is said.
    assert_eq!(super::deep_start(&start("clip2.mp4")), None);
    assert_eq!(super::deep_start(&[0x1A, 0x45, 0xDF, 0xA3]), None);
    assert_eq!(super::deep_start(b"not a clip at all"), None);
    assert_eq!(super::deep_start(&[]), None);
    // Starts of clips from a real PS5, when there are some (PS5NX_REAL_STARTS: a folder of
    // *-sdr.start and *-hdr.start files).
    if let Some(dir) = std::env::var_os("PS5NX_REAL_STARTS") {
        let mut n = 0;
        for f in std::fs::read_dir(dir).unwrap().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            if let Some(hdr) = name.strip_suffix(".start").map(|s| s.ends_with("-hdr")) {
                assert_eq!(super::deep_start(&std::fs::read(f.path()).unwrap()), Some(hdr), "{name}");
                n += 1;
            }
        }
        assert!(n > 0);
        eprintln!("real starts looked at: {n}");
    }
}
