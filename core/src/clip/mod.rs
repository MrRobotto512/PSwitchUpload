//! A PS5 video clip, read where it lies: the file is asked for in pieces, never as a whole, and
//! its compressed pictures and sound come out in playing order.
//!
//! Two kinds: WebM (VP9 with Opus, what the PS5 writes unless told otherwise) and MP4 (H.264 with
//! AAC, its other choice). Nothing here decodes; `Packet`s go to the decoders as they are.
//!
//! The file comes over a network from a console, so nothing in it is believed: sizes are checked
//! against the file and against fixed ceilings before anything is allocated, and every loop moves
//! forward or ends.
mod mp4;
mod webm;

#[cfg(test)]
mod tests;

/// Range reads of the file; blocking. A short answer only at the end of the file.
pub trait Source: Send {
    fn size(&self) -> u64;
    fn read(&mut self, at: u64, len: usize) -> Result<Vec<u8>, String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    Vp9,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioCodec {
    Aac,
    Opus,
}

/// How the picture's numbers are to be read, in the code numbers of ISO/IEC 23091-2 (the ones
/// H.264, VP9 and both containers use). 0 and 2: the file does not say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Colour {
    /// 1: BT.709. 9: BT.2020.
    pub primaries: u32,
    /// 1: BT.709. 16: PQ (HDR10). 18: HLG.
    pub transfer: u32,
    /// 1: BT.709. 9: BT.2020.
    pub matrix: u32,
    pub full_range: bool,
}

impl Colour {
    /// A picture for an HDR screen: it looks washed out when shown as it is.
    pub fn hdr(&self) -> bool {
        matches!(self.transfer, 16 | 18)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Video {
    pub codec: VideoCodec,
    /// The picture as it is to be shown.
    pub width: u32,
    pub height: u32,
    /// 0: the file does not say.
    pub fps: f32,
    /// What the decoder gives beyond that and has to be cut off: left, top, right, bottom. (The
    /// PS5's WebM clips are 1088 lines with 8 to cut; H.264 decoders cut by themselves.)
    pub crop: [u32; 4],
    /// H.264: profile_idc (77 Main, 100 High, 110 High 10). VP9: 0 to 3.
    pub profile: u32,
    /// Bits a sample: 8, 10 or 12. 0: not known.
    pub bits: u32,
    pub colour: Colour,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Audio {
    pub codec: AudioCodec,
    pub rate: u32,
    pub channels: u32,
    /// AAC: the AudioSpecificConfig. Opus: the OpusHead.
    pub config: Vec<u8>,
    /// Opus: samples to drop at the start (pre-skip / CodecDelay).
    pub skip: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Info {
    pub video: Video,
    pub audio: Option<Audio>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub video: bool,
    /// When it is to be seen or heard. The first sound packets of a clip can lie before 0: what
    /// they hold is the decoder's run-up.
    pub pts_us: i64,
    pub key: bool,
    /// H.264: one picture as Annex B, with the SPS and PPS before each key picture. VP9, AAC and
    /// Opus: as in the file.
    pub data: Vec<u8>,
}

/// One read of the console's helper carries at most this much (`FS_READ_MAX`), so a block of the
/// buffer is one call.
pub const BLOCK: usize = 262_128;
/// Blocks kept: enough for the pictures and the sound of an MP4 to lie apart.
const KEEP: usize = 8;
/// No picture, sound packet or small table of a clip is larger than this.
pub(crate) const PIECE_MAX: u64 = 64 << 20;

pub(crate) const ENDS: &str = "The clip ends before its data does: it is damaged, or was still being written.";
pub(crate) const DAMAGED: &str = "The clip is damaged and cannot be read.";

struct Kept {
    n: u64,
    data: Vec<u8>,
    used: u64,
}

/// The file behind a few kept blocks: playing in order asks the source once a block, and the
/// small reads of a seek cost a block each.
pub(crate) struct Reader {
    src: Box<dyn Source>,
    size: u64,
    kept: Vec<Kept>,
    clock: u64,
    reads: u64,
}

impl Reader {
    pub fn new(src: Box<dyn Source>) -> Self {
        let size = src.size();
        Reader { src, size, kept: Vec::new(), clock: 0, reads: 0 }
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn reads(&self) -> u64 {
        self.reads
    }

    /// `want` bytes at `at`, fewer only when the source has no more. A short answer is asked
    /// again for the rest.
    fn fetch(&mut self, at: u64, want: usize) -> Result<Vec<u8>, String> {
        let mut out = Vec::with_capacity(want);
        while out.len() < want {
            self.reads += 1;
            let mut got = self.src.read(at + out.len() as u64, want - out.len())?;
            if got.is_empty() {
                break;
            }
            got.truncate(want - out.len());
            out.extend_from_slice(&got);
        }
        Ok(out)
    }

    fn block(&mut self, n: u64) -> Result<usize, String> {
        self.clock += 1;
        if let Some(i) = self.kept.iter().position(|k| k.n == n) {
            self.kept[i].used = self.clock;
            return Ok(i);
        }
        let at = n * BLOCK as u64;
        let want = self.size.saturating_sub(at).min(BLOCK as u64) as usize;
        let data = self.fetch(at, want)?;
        if self.kept.len() >= KEEP {
            if let Some(old) = (0..self.kept.len()).min_by_key(|i| self.kept[*i].used) {
                self.kept.swap_remove(old);
            }
        }
        self.kept.push(Kept { n, data, used: self.clock });
        Ok(self.kept.len() - 1)
    }

    /// Up to `len` bytes at `at`: fewer at the end of the file.
    pub fn peek(&mut self, at: u64, len: usize) -> Result<Vec<u8>, String> {
        let end = at.saturating_add(len as u64).min(self.size);
        if at >= end {
            return Ok(Vec::new());
        }
        if end - at > PIECE_MAX {
            return Err(DAMAGED.into());
        }
        let block = BLOCK as u64;
        let mut out = Vec::with_capacity((end - at) as usize);
        let mut p = at;
        while p < end {
            let n = p / block;
            let i = self.block(n)?;
            let b = &self.kept[i].data;
            let from = (p - n * block) as usize;
            let to = ((end - n * block).min(block) as usize).min(b.len());
            if from >= to {
                // The source had less than it said.
                break;
            }
            out.extend_from_slice(&b[from..to]);
            p = n * block + to as u64;
        }
        Ok(out)
    }

    /// Exactly `len` bytes at `at`.
    pub fn get(&mut self, at: u64, len: u64) -> Result<Vec<u8>, String> {
        if len > PIECE_MAX {
            return Err(DAMAGED.into());
        }
        if at.checked_add(len).is_none_or(|end| end > self.size) {
            return Err(ENDS.into());
        }
        let v = self.peek(at, len as usize)?;
        if v.len() as u64 != len {
            return Err(ENDS.into());
        }
        Ok(v)
    }

    /// A table, `len` bytes at `at`. A large one is read past the kept blocks (it would push
    /// them all out). The caller has put a ceiling on `len`.
    pub fn big(&mut self, at: u64, len: u64) -> Result<Vec<u8>, String> {
        if at.checked_add(len).is_none_or(|end| end > self.size) {
            return Err(ENDS.into());
        }
        if len <= 2 * BLOCK as u64 {
            return self.get(at, len);
        }
        let len = usize::try_from(len).map_err(|_| DAMAGED.to_string())?;
        let mut out = Vec::new();
        out.try_reserve_exact(len).map_err(|_| "The clip's index does not fit in memory.".to_string())?;
        while out.len() < len {
            let piece = self.fetch(at + out.len() as u64, (len - out.len()).min(BLOCK))?;
            if piece.is_empty() {
                return Err(ENDS.into());
            }
            out.extend_from_slice(&piece);
        }
        Ok(out)
    }
}

enum Inner {
    Webm(webm::Webm),
    Mp4(mp4::Mp4),
}

pub struct Clip {
    inner: Inner,
}

/// Whether a clip is one the Switch's video decoder does not take: more than 8 bits a colour, or
/// made for an HDR screen. From the first bytes of its file, where a clip says so; `None` when
/// they do not tell.
pub fn deep_start(start: &[u8]) -> Option<bool> {
    // Only WebM: the PS5's MP4 clips are never in HDR.
    webm::start_deep(start)
}

impl Video {
    /// More than 8 bits a colour, or made for an HDR screen: the Switch's video decoder does not
    /// take it.
    pub fn deep(&self) -> bool {
        self.bits > 8 || self.colour.hdr() || (self.codec == VideoCodec::Vp9 && self.profile >= 2)
    }
}

impl Clip {
    /// Reads the clip's index. `Err`: a sentence for the person.
    pub fn open(src: Box<dyn Source>) -> Result<Clip, String> {
        let mut r = Reader::new(src);
        let head = r.peek(0, 12)?;
        let inner = if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
            Inner::Webm(webm::Webm::open(r)?)
        } else if head.len() >= 8 && matches!(&head[4..8], b"ftyp" | b"moov" | b"mdat" | b"free" | b"skip" | b"wide" | b"styp" | b"uuid") {
            Inner::Mp4(mp4::Mp4::open(r)?)
        } else if head.is_empty() {
            return Err("The clip is empty.".into());
        } else {
            return Err("This is neither a WebM nor an MP4 clip.".into());
        };
        Ok(Clip { inner })
    }

    pub fn info(&self) -> &Info {
        match &self.inner {
            Inner::Webm(w) => &w.info,
            Inner::Mp4(m) => &m.info,
        }
    }

    /// Why the clip plays without sound although it has some: its sound is of a kind this
    /// reader does not hand out.
    pub fn sound_note(&self) -> Option<&str> {
        match &self.inner {
            Inner::Webm(w) => w.note.as_deref(),
            Inner::Mp4(m) => m.note.as_deref(),
        }
    }

    /// The next packet in decoding order, video and sound interleaved by time. `None`: the end.
    pub fn next(&mut self) -> Result<Option<Packet>, String> {
        match &mut self.inner {
            Inner::Webm(w) => w.next(),
            Inner::Mp4(m) => m.next(),
        }
    }

    /// Goes to the last key picture at or before `ms` (the first one after it when there is none
    /// before); returns where that is. Sound follows from there.
    pub fn seek(&mut self, ms: u64) -> Result<u64, String> {
        match &mut self.inner {
            Inner::Webm(w) => w.seek(ms),
            Inner::Mp4(m) => m.seek(ms),
        }
    }

    /// How often the source has been asked so far.
    pub fn reads(&self) -> u64 {
        match &self.inner {
            Inner::Webm(w) => w.reads(),
            Inner::Mp4(m) => m.reads(),
        }
    }
}

/// How long an Opus packet sounds, in microseconds, read from its first bytes (RFC 6716, 3.1).
/// 0 for an empty one.
pub fn opus_packet_us(p: &[u8]) -> i64 {
    let Some(&toc) = p.first() else { return 0 };
    let c = toc >> 3;
    let frame = match c {
        0..=11 => [10_000, 20_000, 40_000, 60_000][(c & 3) as usize],
        12..=15 => [10_000, 20_000][(c & 1) as usize],
        _ => [2_500, 5_000, 10_000, 20_000][(c & 3) as usize],
    };
    let n = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => i64::from(p.get(1).copied().unwrap_or(0) & 0x3f),
    };
    frame * n
}

/// The latest time, in microseconds, that still counts as `ms`: seeking works in whole
/// milliseconds, so that seeking to the place a seek returned lands there again.
pub(crate) fn seek_target(ms: u64) -> i64 {
    i64::try_from(ms).unwrap_or(i64::MAX).min(i64::MAX / 4000).saturating_mul(1000) + 999
}

/// Ticks of `scale` to the second, as microseconds.
pub(crate) fn to_us(ticks: i128, per_tick_num: i128, per_tick_den: i128) -> i64 {
    if per_tick_den == 0 {
        return 0;
    }
    (ticks * per_tick_num / per_tick_den).clamp(i128::from(i64::MIN / 2), i128::from(i64::MAX / 2)) as i64
}
