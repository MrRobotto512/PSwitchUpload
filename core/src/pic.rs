//! The PS5's screenshots and thumbnails as pictures the app can draw: a JPEG or JPEG XR file
//! held in memory comes out as RGB, made smaller to fit where it is shown.
//!
//! JPEG is decoded by `zune-jpeg`, at a reduced size where that is enough. JPEG XR with 8 bits a
//! colour is decoded by the `jpeg-xr` crate; HDR JPEG XR by Microsoft's jxrlib
//! (`third_party/jxrlib`, C, behind `c/jxr_glue.c`) when the `jxrlib` feature is on: see `jxr`.
//! Either way the file's header is checked here first. The colours of an HDR capture are brought
//! down to a normal screen's as ps5upload does it
//! (client/src-tauri/src/commands/screenshot_convert.rs).

/// RGB, 8 bits each, rows from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bitmap {
    pub w: u32,
    pub h: u32,
    pub rgb: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Jpeg,
    Jxr,
}

/// No picture wider or taller than this is decoded: a 4K capture is 3840 x 2160.
pub const MAX_SIDE: u32 = 8192;

/// What the file is, by its first bytes.
pub fn kind(data: &[u8]) -> Option<Kind> {
    if data.len() >= 3 && data[..3] == [0xff, 0xd8, 0xff] {
        return Some(Kind::Jpeg);
    }
    // "II", 0xBC, then the container's version: jxrlib reads 0 and 1.
    if data.len() >= 4 && data[..3] == [b'I', b'I', 0xbc] && data[3] <= 1 {
        return Some(Kind::Jxr);
    }
    None
}

/// The picture's width and height, from its header alone.
pub fn size(data: &[u8]) -> Option<(u32, u32)> {
    match kind(data)? {
        Kind::Jpeg => jpeg_size(data),
        Kind::Jxr => jxr_head(data).ok().map(|h| (h.w, h.h)),
    }
}

/// Decodes the picture and makes it smaller (never larger) to fit `max_w` x `max_h`, keeping
/// its shape. The error is a sentence for the person.
pub fn decode(data: &[u8], max_w: u32, max_h: u32) -> Result<Bitmap, String> {
    if max_w == 0 || max_h == 0 {
        return Err("There is no room to show the picture.".into());
    }
    match kind(data) {
        Some(Kind::Jpeg) => jpeg(data, max_w, max_h),
        Some(Kind::Jxr) => jxr(data, max_w, max_h),
        None => Err("This is not a picture the app can show (JPEG or JPEG XR).".into()),
    }
}

const DAMAGED: &str = "The picture is damaged or was not read whole.";
const TOO_LARGE: &str = "The picture is too large to show.";
const NO_MEMORY: &str = "There is not enough memory to show the picture.";

/// The size a `w` x `h` picture is shown at in a `max_w` x `max_h` box.
fn fit(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if w <= max_w && h <= max_h {
        return (w, h);
    }
    let (w64, h64, mw, mh) = (u64::from(w), u64::from(h), u64::from(max_w), u64::from(max_h));
    if w64 * mh >= h64 * mw {
        // The width is what stops it.
        (max_w, (((h64 * mw + w64 / 2) / w64) as u32).clamp(1, max_h))
    } else {
        ((((w64 * mh + h64 / 2) / h64) as u32).clamp(1, max_w), max_h)
    }
}

/// A buffer of zeros, or `None` when there is no memory for it (a 4K picture takes tens of MiB).
fn zeros<T: Clone + Default>(n: usize) -> Option<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).ok()?;
    v.resize(n, T::default());
    Some(v)
}

// ---- making a picture smaller

/// For each pixel of the smaller side: which pixels of the larger side it is made of, and how
/// much of each, in 4096ths that add up to 4096.
struct Taps {
    start: Vec<u32>,
    at: Vec<u32>,
    weights: Vec<u16>,
}

impl Taps {
    fn new(from: u32, to: u32) -> Self {
        let (from64, to64) = (u64::from(from), u64::from(to));
        let mut t = Taps { start: Vec::with_capacity(to as usize), at: Vec::with_capacity(to as usize + 1), weights: Vec::new() };
        for x in 0..to64 {
            // In units of 1/`to` of a source pixel: source pixel i is [i*to, (i+1)*to), this one
            // [x*from, (x+1)*from).
            let (lo, hi) = (x * from64, (x + 1) * from64);
            let (first, last) = (lo / to64, (hi - 1) / to64);
            t.start.push(first as u32);
            t.at.push(t.weights.len() as u32);
            let (mine, mut sum) = (t.weights.len(), 0u32);
            for i in first..=last {
                let part = (hi.min((i + 1) * to64) - lo.max(i * to64)) * 4096 / from64;
                t.weights.push(part as u16);
                sum += part as u32;
            }
            // What rounding left over goes to the largest share.
            let most = (mine..t.weights.len()).max_by_key(|i| t.weights[*i]).unwrap_or(mine);
            t.weights[most] += (4096 - sum) as u16;
        }
        t.at.push(t.weights.len() as u32);
        t
    }

    fn of(&self, i: usize) -> (usize, &[u16]) {
        (self.start[i] as usize, &self.weights[self.at[i] as usize..self.at[i + 1] as usize])
    }
}

/// Takes the rows of a picture one after another and averages them into a smaller one: each
/// pixel of the result is the mean of the area it covers.
struct Shrink {
    from: (u32, u32),
    to: (u32, u32),
    xs: Taps,
    ys: Taps,
    row: Vec<u32>,
    sum: Vec<u32>,
    /// The next row to come in, and the row of the result being added up.
    y: u32,
    d: u32,
    out: Vec<u8>,
}

impl Shrink {
    fn new(from: (u32, u32), to: (u32, u32)) -> Result<Self, String> {
        let n = to.0 as usize * 3;
        let out = Vec::new();
        let mut s = Shrink { from, to, xs: Taps::new(from.0, to.0), ys: Taps::new(from.1, to.1), row: Vec::new(), sum: Vec::new(), y: 0, d: 0, out };
        s.row = zeros(n).ok_or(NO_MEMORY)?;
        s.sum = zeros(n).ok_or(NO_MEMORY)?;
        s.out.try_reserve_exact(n * to.1 as usize).map_err(|_| NO_MEMORY)?;
        Ok(s)
    }

    /// One row of `from.0` RGB pixels.
    fn push(&mut self, rgb: &[u8]) {
        if self.y >= self.from.1 || rgb.len() < self.from.0 as usize * 3 {
            return;
        }
        if self.from == self.to {
            self.out.extend_from_slice(&rgb[..self.from.0 as usize * 3]);
            self.y += 1;
            return;
        }
        for x in 0..self.to.0 as usize {
            let (first, ws) = self.xs.of(x);
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            for (px, w) in rgb[first * 3..].chunks_exact(3).zip(ws) {
                let w = u32::from(*w);
                r += u32::from(px[0]) * w;
                g += u32::from(px[1]) * w;
                b += u32::from(px[2]) * w;
            }
            self.row[x * 3..x * 3 + 3].copy_from_slice(&[r, g, b]);
        }
        // A row can be the last of one row of the result and the first of the next.
        while self.d < self.to.1 {
            let (first, ws) = self.ys.of(self.d as usize);
            let Some(k) = (self.y as usize).checked_sub(first) else { break };
            if let Some(w) = ws.get(k) {
                let w = u32::from(*w);
                for (s, v) in self.sum.iter_mut().zip(&self.row) {
                    *s += v * w;
                }
            }
            if k + 1 < ws.len() {
                break;
            }
            // 255 * 4096 * 4096 and the half for rounding still fit 32 bits.
            self.out.extend(self.sum.iter().map(|s| ((s + (1 << 23)) >> 24) as u8));
            self.sum.fill(0);
            self.d += 1;
        }
        self.y += 1;
    }

    fn done(self) -> Result<Bitmap, String> {
        if self.out.len() != self.to.0 as usize * self.to.1 as usize * 3 {
            return Err(DAMAGED.into());
        }
        Ok(Bitmap { w: self.to.0, h: self.to.1, rgb: self.out })
    }
}

// ---- JPEG

/// Width and height from the frame header, without decoding anything.
fn jpeg_size(data: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    loop {
        // Any number of 0xFF may stand before a marker.
        while *data.get(i)? == 0xff && *data.get(i + 1)? == 0xff {
            i += 1;
        }
        if *data.get(i)? != 0xff {
            return None;
        }
        let m = *data.get(i + 1)?;
        i += 2;
        match m {
            // Markers that stand alone.
            0x01 | 0xd0..=0xd8 => continue,
            // The picture's data, or its end, before any frame header.
            0xd9 | 0xda => return None,
            _ => {}
        }
        let len = usize::from(u16::from_be_bytes([*data.get(i)?, *data.get(i + 1)?]));
        if len < 2 {
            return None;
        }
        // The frame headers: every 0xC0 to 0xCF but the tables (C4, CC) and the reserved C8.
        if (0xc0..=0xcf).contains(&m) && !matches!(m, 0xc4 | 0xc8 | 0xcc) {
            let f = data.get(i + 2..i + 7)?;
            let (h, w) = (u32::from(u16::from_be_bytes([f[1], f[2]])), u32::from(u16::from_be_bytes([f[3], f[4]])));
            return (w > 0 && h > 0).then_some((w, h));
        }
        i += len;
    }
}

fn jpeg(data: &[u8], max_w: u32, max_h: u32) -> Result<Bitmap, String> {
    use zune_jpeg::zune_core::bytestream::ZCursor;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    use zune_jpeg::{JpegDecoder, JpegScale};

    let (w, h) = jpeg_size(data).ok_or(DAMAGED)?;
    // A JPEG ends with its end marker (the PS5 writes nothing after it). The decoder would show
    // the top of one that was cut short.
    let end = data.iter().rposition(|b| *b != 0).unwrap_or(0);
    if data.len() - end > 16 || end < 1 || data[end - 1..=end] != [0xff, 0xd9] {
        return Err(DAMAGED.into());
    }
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(TOO_LARGE.into());
    }
    let to = fit(w, h, max_w, max_h);
    // The decoder leaves out the detail a smaller picture has no use for: the smallest of its
    // sizes that is still at least as large as what is shown.
    let scales = [
        (JpegScale::Eighth, 1, 8),
        (JpegScale::Quarter, 2, 8),
        (JpegScale::ThreeEighths, 3, 8),
        (JpegScale::Half, 4, 8),
        (JpegScale::FiveEighths, 5, 8),
        (JpegScale::ThreeQuarters, 6, 8),
        (JpegScale::SevenEighths, 7, 8),
    ];
    let scale = scales.iter().find(|(_, n, d)| (w * n).div_ceil(*d) >= to.0 && (h * n).div_ceil(*d) >= to.1).map(|s| s.0);
    let options = DecoderOptions::default()
        .set_max_width(MAX_SIDE as usize)
        .set_max_height(MAX_SIDE as usize)
        .jpeg_set_out_colorspace(ColorSpace::RGB)
        .jpeg_set_scale(scale);
    // The decoder is written not to panic on a damaged file; should it, that is an error too.
    let decoded = std::panic::catch_unwind(|| {
        let mut d = JpegDecoder::new_with_options(ZCursor::new(data), options);
        d.decode_headers().map_err(|_| DAMAGED)?;
        let (dw, dh) = d.output_dimensions().ok_or(DAMAGED)?;
        let rgb = d.decode().map_err(|_| DAMAGED)?;
        Ok::<_, &str>((dw, dh, rgb))
    });
    let (dw, dh, rgb) = decoded.map_err(|_| DAMAGED)??;
    if dw == 0 || dh == 0 || dw > MAX_SIDE as usize || dh > MAX_SIDE as usize || rgb.len() != dw * dh * 3 {
        return Err(DAMAGED.into());
    }
    let from = (dw as u32, dh as u32);
    // A reduced size may be a pixel off what was worked out; never make it larger again.
    let to = (to.0.min(from.0), to.1.min(from.1));
    if from == to {
        return Ok(Bitmap { w: to.0, h: to.1, rgb });
    }
    let mut s = Shrink::new(from, to)?;
    for row in rgb.chunks_exact(dw * 3) {
        s.push(row);
    }
    s.done()
}

// ---- JPEG XR

/// What the container says, checked against the file's length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct JxrHead {
    w: u32,
    h: u32,
    /// The pixel format (`format_code`), and where the last byte of its id is.
    format: u8,
    format_at: usize,
    /// Where the two tags of a separate plane for what shows through the picture are, when the
    /// file has one.
    alpha: Option<[usize; 2]>,
    /// Where the colours' data ends.
    end: usize,
}

/// The first 15 bytes of nearly every pixel format's id; the last byte tells them apart.
const FORMAT_ID: [u8; 15] = [0x24, 0xc3, 0xdd, 0x6f, 0x03, 0x4e, 0xfe, 0x4b, 0xb1, 0x85, 0x3d, 0x77, 0x76, 0x8d, 0xc9];

/// The four pixel formats with ids of their own (JXRGlue.h): 32bppRGB, 32bppRGBA, 32bppPRGBA
/// and 96bppRGBFloat, with the number each goes by here.
const OTHER_IDS: [([u8; 16], u8); 4] = [
    ([0x95, 0x6b, 0x8c, 0xd9, 0xfe, 0x3e, 0xd6, 0x47, 0xbb, 0x25, 0xeb, 0x17, 0x48, 0xab, 0x0c, 0xf1], 0xf1),
    ([0x2d, 0xad, 0xc7, 0xf5, 0x8d, 0x6a, 0xdd, 0x43, 0xa7, 0xa8, 0xa2, 0x99, 0x35, 0x26, 0x1a, 0xe9], 0xe9),
    ([0x50, 0xa6, 0xc4, 0x3c, 0x27, 0xa5, 0x37, 0x4d, 0xa9, 0x16, 0x31, 0x42, 0xc7, 0xeb, 0xed, 0xba], 0xba),
    ([0x8f, 0xd7, 0xfe, 0xe3, 0xdb, 0xe8, 0xcf, 0x4a, 0x84, 0xc1, 0xe9, 0x7f, 0x61, 0x36, 0xb3, 0x27], 0xf7),
];

/// A pixel format's id as one number: its last byte for the common ones (none of which ends in
/// 0xb0 or more), and a number of its own for each of the other four.
fn format_code(id: &[u8]) -> Option<u8> {
    if id.len() != 16 {
        return None;
    }
    if id[..15] == FORMAT_ID {
        return (id[15] < 0xb0).then_some(id[15]);
    }
    OTHER_IDS.iter().find(|(other, _)| other == id).map(|o| o.1)
}

/// Reads the container (a TIFF-like list of tags) and refuses whatever points outside the file,
/// so that a decoder is only given files whose parts are where the header says.
fn jxr_head(data: &[u8]) -> Result<JxrHead, String> {
    let u16_at = |at: usize| data.get(at..at.checked_add(2)?).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |at: usize| data.get(at..at.checked_add(4)?).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if kind(data) != Some(Kind::Jxr) {
        return Err(DAMAGED.into());
    }
    let ifd = u32_at(4).ok_or(DAMAGED)? as usize;
    let n = usize::from(u16_at(ifd).ok_or(DAMAGED)?);
    if ifd < 8 || n == 0 || n > 512 || data.len() < ifd + 2 + n * 12 {
        return Err(DAMAGED.into());
    }
    let (mut w, mut h, mut format, mut image) = (0u32, 0u32, None, (0u32, None));
    let (mut alpha, mut alpha_at) = (None, [0usize; 2]);
    for i in 0..n {
        let e = ifd + 2 + i * 12;
        let (tag, form, count, raw) = (u16_at(e).ok_or(DAMAGED)?, u16_at(e + 2).ok_or(DAMAGED)?, u32_at(e + 4).ok_or(DAMAGED)?, u32_at(e + 8).ok_or(DAMAGED)?);
        // One number, as a byte, a short or a long.
        let number = match (form, count) {
            (1, 1) => Some(raw & 0xff),
            (3, 1) => Some(raw & 0xffff),
            (4, 1) => Some(raw),
            _ => None,
        };
        match tag {
            0xbc01 => {
                // 16 bytes somewhere in the file: the pixel format's id.
                let at = raw as usize;
                let id = (form == 1 && count == 16).then(|| data.get(at..at.checked_add(16)?)).flatten().ok_or(DAMAGED)?;
                format = Some((format_code(id).ok_or(DAMAGED)?, at + 15));
            }
            0xbc80 => w = number.ok_or(DAMAGED)?,
            0xbc81 => h = number.ok_or(DAMAGED)?,
            0xbcc0 => image.0 = number.ok_or(DAMAGED)?,
            0xbcc1 => image.1 = Some(number.ok_or(DAMAGED)?),
            0xbcc2 => (alpha, alpha_at[0]) = (Some(number.ok_or(DAMAGED)?), e),
            0xbcc3 => alpha_at[1] = e,
            _ => {}
        }
    }
    let (format, format_at) = format.ok_or(DAMAGED)?;
    if w == 0 || h == 0 {
        return Err(DAMAGED.into());
    }
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(TOO_LARGE.into());
    }
    // The picture's data lies whole inside the file. (A count of 0 means "to the end".)
    let (from, len) = (image.0 as usize, image.1.ok_or(DAMAGED)? as usize);
    if from < 8 || from >= data.len() || from.checked_add(len).is_none_or(|end| end > data.len()) {
        return Err(DAMAGED.into());
    }
    // What is seen through the picture is of no use on a screen and is not decoded. The PS5
    // writes the file's length as that plane's size, so only its start is looked at.
    if alpha.is_some_and(|a| a as usize > data.len()) {
        return Err(DAMAGED.into());
    }
    let alpha = alpha.filter(|a| *a != 0 && alpha_at[1] != 0).map(|_| alpha_at);
    Ok(JxrHead { w, h, format, format_at, alpha, end: from + len })
}

/// How a pixel format's bytes are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    Gray8,
    /// Ready for a screen: 8 bits each, red or blue first.
    Sdr8 { bgr: bool },
    /// HDR as the PS5 captures it: whole numbers in the PQ curve, Rec.2020 colours.
    Pq10,
    Pq16,
    /// HDR as Windows captures it: linear light, Rec.709 colours, 1.0 is a normal screen's white.
    Float,
    Half,
}

/// The layout and the bytes one pixel takes, by the format's number (`format_code`).
fn layout(format: u8) -> Option<(Layout, usize)> {
    Some(match format {
        0x08 => (Layout::Gray8, 1),
        0x0c => (Layout::Sdr8 { bgr: true }, 3),
        0x0d => (Layout::Sdr8 { bgr: false }, 3),
        0x0e | 0x0f | 0x10 => (Layout::Sdr8 { bgr: true }, 4),
        0xf1 | 0xe9 | 0xba => (Layout::Sdr8 { bgr: false }, 4),
        0x14 => (Layout::Pq10, 4),
        0x15 => (Layout::Pq16, 6),
        0x16 => (Layout::Pq16, 8),
        0xf7 => (Layout::Float, 12),
        0x1b | 0x19 | 0x1a => (Layout::Float, 16),
        0x3b => (Layout::Half, 6),
        0x42 | 0x3a => (Layout::Half, 8),
        _ => return None,
    })
}

const NOT_THIS_KIND: &str = "This kind of JPEG XR picture cannot be shown.";

/// Two decoders. Pictures with 8 bits a colour, which is what a PS5 writes when HDR is off, go
/// to the `jpeg-xr` crate: Rust without `unsafe`, so a damaged file is an error and nothing
/// worse. It has no smaller sizes, so the whole picture is decoded and then made smaller. HDR
/// pictures (10 bits and more), which that crate does not read, go to jxrlib when the `jxrlib`
/// feature is on. jxrlib is fast and decodes at a half to a sixteenth directly, but it is C that
/// trusts its input: one wrong byte in a picture's data can crash it (c/test/fuzz.c). With
/// `jxrlib-8bit` it decodes the 8-bit pictures too: several times faster, and no longer safe.
fn jxr(data: &[u8], max_w: u32, max_h: u32) -> Result<Bitmap, String> {
    let head = jxr_head(data)?;
    let (how, bytes) = layout(head.format).ok_or(NOT_THIS_KIND)?;
    let to = fit(head.w, head.h, max_w, max_h);
    let plain = matches!(how, Layout::Gray8 | Layout::Sdr8 { .. });
    if plain && !cfg!(feature = "jxrlib-8bit") {
        return jxr_plain(data, &head, to);
    }
    jxr_lib(data, &head, how, bytes, to)
}

/// The most pixels of an 8-bit JPEG XR picture: `jpeg-xr` works on the whole picture at once
/// and takes about 15 bytes a pixel while it does (127 MiB for a 4K capture).
const PLAIN_PIXELS: u64 = 3840 * 2160;

/// An 8-bit picture through the `jpeg-xr` crate.
fn jxr_plain(data: &[u8], head: &JxrHead, to: (u32, u32)) -> Result<Bitmap, String> {
    if u64::from(head.w) * u64::from(head.h) > PLAIN_PIXELS {
        return Err(TOO_LARGE.into());
    }
    // Three planes of colour, padded to whole blocks of 16; a fourth for what shows through.
    let blocks = u64::from(head.w.div_ceil(16)) * u64::from(head.h.div_ceil(16)) * 256;
    let limits = jpeg_xr::Limits { max_pixels: PLAIN_PIXELS, max_work: blocks * 4 };
    let run = |bytes: &[u8]| std::panic::catch_unwind(|| jpeg_xr::decode(bytes, &limits)).unwrap_or(Err(jpeg_xr::Error::Invalid("the decoder gave up")));
    // Without the plane for what shows through, which would be decoded only to be thrown away
    // (a third of the time and a quarter of the memory): the file is told to be a picture
    // without one. Its colours are the same.
    let opaque = match (head.alpha, head.format) {
        (Some(tags), 0x0f) => {
            let mut copy = Vec::new();
            copy.try_reserve_exact(data.len()).map_err(|_| NO_MEMORY)?;
            copy.extend_from_slice(data);
            // 32bppBGRA becomes 32bppBGR: the ids differ in their last byte.
            copy[head.format_at] = 0x0e;
            for at in tags {
                // A tag no reader knows.
                copy[at..at + 2].copy_from_slice(&0xbcffu16.to_le_bytes());
            }
            Some(copy)
        }
        _ => None,
    };
    let image = match opaque.as_deref().map(run) {
        Some(Ok(i)) => i,
        // As the file is, when it did not take that.
        _ => run(data).map_err(|e| match e {
            jpeg_xr::Error::Limit => TOO_LARGE,
            jpeg_xr::Error::Unsupported(_) => NOT_THIS_KIND,
            _ => DAMAGED,
        })?,
    };
    let n = image.layout.channels();
    if (image.width, image.height) != (head.w, head.h) || image.data.len() != head.w as usize * head.h as usize * n {
        return Err(DAMAGED.into());
    }
    let mut s = Shrink::new((head.w, head.h), to)?;
    if n == 3 {
        for row in image.data.chunks_exact(head.w as usize * 3) {
            s.push(row);
        }
    } else {
        let mut line: Vec<u8> = zeros(head.w as usize * 3).ok_or(NO_MEMORY)?;
        for row in image.data.chunks_exact(head.w as usize * n) {
            for (o, p) in line.chunks_exact_mut(3).zip(row.chunks_exact(n)) {
                // Grey is one byte for all three; of four, the last is not a colour.
                o.copy_from_slice(&[p[0], p[n.min(3) / 2], p[n.min(3) - 1]]);
            }
            s.push(&line);
        }
    }
    s.done()
}

#[cfg(not(feature = "jxrlib"))]
fn jxr_lib(_: &[u8], _: &JxrHead, _: Layout, _: usize, _: (u32, u32)) -> Result<Bitmap, String> {
    Err("HDR pictures in JPEG XR cannot be shown.".into())
}

#[cfg(feature = "jxrlib")]
#[repr(C)]
#[derive(Default)]
struct JxrInfo {
    w: u32,
    h: u32,
    bits: u32,
    format: [u8; 16],
}

#[cfg(feature = "jxrlib")]
extern "C" {
    fn ps5nx_jxr_info(data: *const u8, len: usize, info: *mut JxrInfo) -> i32;
    #[allow(clippy::too_many_arguments)]
    fn ps5nx_jxr_decode(data: *const u8, len: usize, shift: u32, out: *mut u8, stride: u32, rows: u32, w: *mut u32, h: *mut u32) -> i32;
}

/// jxrlib is not known to be safe from two threads at once.
#[cfg(feature = "jxrlib")]
static JXR: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Room beyond the picture in the buffer jxrlib writes to, in pixels and in rows: it works in
/// blocks of 16 x 16.
#[cfg(feature = "jxrlib")]
const SPARE: u32 = 16;

/// Decodes with jxrlib into the file's own pixel format, at the smallest of its sizes that is
/// enough: `(width, height, bytes a row, the rows)`.
#[cfg(feature = "jxrlib")]
fn jxr_raw(data: &[u8], head: &JxrHead, bytes: usize, to: (u32, u32)) -> Result<(u32, u32, usize, Vec<u8>), String> {
    // Whole, or a half, quarter, eighth or sixteenth of it.
    let shift = (0..=4u32).rev().find(|s| head.w.div_ceil(1 << s) >= to.0 && head.h.div_ceil(1 << s) >= to.1).unwrap_or(0);
    let (dw, dh) = (head.w.div_ceil(1 << shift), head.h.div_ceil(1 << shift));
    let stride = (dw + SPARE) as usize * bytes;
    let rows = dh + SPARE;
    let mut raw: Vec<u8> = zeros(stride * rows as usize).ok_or(NO_MEMORY)?;
    let _one = JXR.lock().unwrap_or_else(|e| e.into_inner());
    let mut info = JxrInfo::default();
    // SAFETY: `data` is a live slice of `len` bytes, read only; `info` is a live struct.
    if unsafe { ps5nx_jxr_info(data.as_ptr(), data.len(), &mut info) } != 0 {
        return Err(DAMAGED.into());
    }
    // jxrlib must see what the header check saw, or the buffer is not the right one.
    if (info.w, info.h, format_code(&info.format), info.bits as usize) != (head.w, head.h, Some(head.format), bytes * 8) {
        return Err(DAMAGED.into());
    }
    let (mut w, mut h) = (0u32, 0u32);
    // SAFETY: `raw` holds `rows` rows of `stride` bytes; the glue refuses a picture that would
    // not fit them.
    let rc = unsafe { ps5nx_jxr_decode(data.as_ptr(), data.len(), shift, raw.as_mut_ptr(), stride as u32, rows, &mut w, &mut h) };
    if rc != 0 || (w, h) != (dw, dh) {
        return Err(if rc == -4 { NO_MEMORY } else { DAMAGED }.into());
    }
    Ok((dw, dh, stride, raw))
}

/// A picture through jxrlib: the HDR ones, and with `jxrlib-8bit` the others too.
#[cfg(feature = "jxrlib")]
fn jxr_lib(data: &[u8], head: &JxrHead, how: Layout, bytes: usize, to: (u32, u32)) -> Result<Bitmap, String> {
    let (dw, dh, stride, raw) = jxr_raw(data, head, bytes, to)?;
    let to = (to.0.min(dw), to.1.min(dh));
    let mut s = Shrink::new((dw, dh), to)?;
    let mut line: Vec<u8> = zeros(dw as usize * 3).ok_or(NO_MEMORY)?;
    let rows = raw.chunks_exact(stride).take(dh as usize).map(|r| &r[..dw as usize * bytes]);
    match how {
        Layout::Gray8 => {
            for r in rows {
                for (o, v) in line.chunks_exact_mut(3).zip(r) {
                    o.fill(*v);
                }
                s.push(&line);
            }
        }
        Layout::Sdr8 { bgr } => {
            let (ri, bi) = if bgr { (2, 0) } else { (0, 2) };
            for r in rows {
                for (o, p) in line.chunks_exact_mut(3).zip(r.chunks_exact(bytes)) {
                    o.copy_from_slice(&[p[ri], p[1], p[bi]]);
                }
                s.push(&line);
            }
        }
        _ => {
            let hdr = Hdr::new(how);
            // The brightest value anywhere becomes white, so nothing is burnt out.
            let mut peak = 1.0f32;
            for r in rows.clone() {
                for p in r.chunks_exact(bytes) {
                    let c = hdr.linear(p);
                    peak = peak.max(c[0]).max(c[1]).max(c[2]);
                }
            }
            let tone = Tone::new(if peak.is_finite() { peak } else { 1.0 });
            for r in rows {
                for (o, p) in line.chunks_exact_mut(3).zip(r.chunks_exact(bytes)) {
                    let c = hdr.linear(p);
                    o.copy_from_slice(&[tone.to_u8(c[0]), tone.to_u8(c[1]), tone.to_u8(c[2])]);
                }
                s.push(&line);
            }
        }
    }
    s.done()
}

// ---- HDR to a normal screen, as ps5upload's screenshot_convert.rs does it

#[cfg(any(feature = "jxrlib", test))]
use hdr::*;

/// Only jxrlib decodes HDR pictures: without it there is nothing to bring down.
#[cfg(any(feature = "jxrlib", test))]
mod hdr {
    use super::Layout;

    /// SMPTE ST 2084 (PQ): a code in 0..1 to light, as a share of 10000 nits.
    pub(super) fn pq_eotf(n: f32) -> f32 {
        const M1: f32 = 2610.0 / 16384.0;
        const M2: f32 = 2523.0 / 4096.0 * 128.0;
        const C1: f32 = 3424.0 / 4096.0;
        const C2: f32 = 2413.0 / 4096.0 * 32.0;
        const C3: f32 = 2392.0 / 4096.0 * 32.0;
        let np = n.clamp(0.0, 1.0).powf(1.0 / M2);
        let (num, den) = ((np - C1).max(0.0), C2 - C3 * np);
        if den <= 0.0 {
            return 0.0;
        }
        (num / den).powf(1.0 / M1)
    }

    /// Linear Rec.2020 to linear Rec.709.
    pub(super) fn rec2020_to_rec709(c: [f32; 3]) -> [f32; 3] {
        let [r, g, b] = c;
        [1.6605 * r - 0.5876 * g - 0.0728 * b, -0.1246 * r + 1.1329 * g - 0.0083 * b, -0.0182 * r - 0.1006 * g + 1.1187 * b]
    }

    /// Extended Reinhard: 0..`white` to 0..1, with `white` landing on 1.
    pub(super) fn reinhard_ext(c: f32, white: f32) -> f32 {
        (c * (1.0 + c / (white * white))) / (1.0 + c)
    }

    /// Linear light to the sRGB curve.
    pub(super) fn srgb_oetf(c: f32) -> f32 {
        let c = c.clamp(0.0, 1.0);
        if c <= 0.003_130_8 {
            12.92 * c
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        }
    }

    /// An IEEE 754 half as an `f32`.
    pub(super) fn half_to_f32(h: u16) -> f32 {
        let (sign, exp, mant) = (u32::from(h >> 15), u32::from(h >> 10 & 0x1f), u32::from(h & 0x3ff));
        let bits = match exp {
            0 if mant == 0 => 0,
            0 => {
                // Subnormal: shift the top bit up to where a normal number has its hidden one.
                let up = mant.leading_zeros() - 21;
                (113 - up) << 23 | (mant << up & 0x3ff) << 13
            }
            0x1f => 0xff << 23 | mant << 13,
            _ => (exp + 112) << 23 | mant << 13,
        };
        f32::from_bits(sign << 31 | bits)
    }

    /// Reads one HDR pixel as linear Rec.709 light, 1.0 being a normal screen's white (100 nits).
    pub(super) struct Hdr {
        kind: Layout,
        /// For the PQ layouts: each code's light, times 100.
        light: Vec<f32>,
    }

    impl Hdr {
        pub(super) fn new(kind: Layout) -> Self {
            let codes = match kind {
                Layout::Pq10 => 1024,
                Layout::Pq16 => 65536,
                _ => 0,
            };
            let top = (codes as f32 - 1.0).max(1.0);
            Hdr { kind, light: (0..codes).map(|c| pq_eotf(c as f32 / top) * 100.0).collect() }
        }

        pub(super) fn linear(&self, p: &[u8]) -> [f32; 3] {
            let short = |i: usize| u16::from_le_bytes([p[i * 2], p[i * 2 + 1]]);
            let clean = |v: f32| if v.is_finite() { v.max(0.0) } else { 0.0 };
            match self.kind {
                Layout::Pq10 => {
                    // One 32-bit number: red in the top ten bits, then green, then blue
                    // (jxrlib's own RGB101010_RGB48 reads it so).
                    let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                    let l = |s: u32| self.light[(v >> s & 0x3ff) as usize];
                    rec2020_to_rec709([l(20), l(10), l(0)]).map(clean)
                }
                Layout::Pq16 => rec2020_to_rec709([0, 1, 2].map(|i| self.light[usize::from(short(i))])).map(clean),
                Layout::Half => [0, 1, 2].map(|i| clean(half_to_f32(short(i)))),
                _ => [0, 1, 2].map(|i| clean(f32::from_le_bytes([p[i * 4], p[i * 4 + 1], p[i * 4 + 2], p[i * 4 + 3]]))),
            }
        }
    }

    /// Linear light up to `white` as a screen's 8 bits: the tone curve, then sRGB. A table, since a
    /// picture has millions of values: by the square root of the light, which is fine where the
    /// curve is steep.
    pub(super) struct Tone {
        white: f32,
        table: Vec<f32>,
    }

    impl Tone {
        const STEPS: usize = 4096;

        pub(super) fn new(white: f32) -> Self {
            let white = white.max(1.0);
            let table = (0..=Self::STEPS)
                .map(|i| {
                    let t = i as f32 / Self::STEPS as f32;
                    srgb_oetf(reinhard_ext(t * t * white, white)) * 255.0
                })
                .collect();
            Tone { white, table }
        }

        pub(super) fn to_u8(&self, c: f32) -> u8 {
            let at = (c / self.white).clamp(0.0, 1.0).sqrt() * Self::STEPS as f32;
            let i = (at as usize).min(Self::STEPS - 1);
            let part = at - i as f32;
            (self.table[i] + (self.table[i + 1] - self.table[i]) * part + 0.5) as u8
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_fits_its_box_and_keeps_its_shape() {
        assert_eq!(fit(3840, 2160, 1280, 720), (1280, 720));
        assert_eq!(fit(1920, 1080, 296, 166), (295, 166));
        assert_eq!(fit(1920, 1080, 296, 167), (296, 167));
        // Never larger than it is.
        assert_eq!(fit(100, 50, 1280, 720), (100, 50));
        // Tall, and so thin that a side would round to nothing.
        assert_eq!(fit(1080, 1920, 1280, 720), (405, 720));
        assert_eq!(fit(8000, 2, 100, 100), (100, 1));
        assert_eq!(fit(2, 8000, 100, 100), (1, 100));
    }

    #[test]
    fn the_shares_of_every_pixel_add_up() {
        for (from, to) in [(1920, 296), (3840, 1280), (1080, 166), (7, 3), (5, 5), (8192, 1), (3, 2), (1000, 999)] {
            let t = Taps::new(from, to);
            let mut next = 0usize;
            for i in 0..to as usize {
                let (first, ws) = t.of(i);
                assert_eq!(ws.iter().map(|w| u32::from(*w)).sum::<u32>(), 4096, "{from} to {to}, pixel {i}");
                assert!(!ws.is_empty() && first + ws.len() <= from as usize);
                // No pixel of the larger side is left out.
                assert!(first <= next, "{from} to {to}: a gap before {first}");
                next = first + ws.len();
            }
            assert_eq!(next, from as usize);
        }
    }

    fn shrink(from: (u32, u32), to: (u32, u32), px: impl Fn(u32, u32) -> [u8; 3]) -> Bitmap {
        let mut s = Shrink::new(from, to).unwrap();
        for y in 0..from.1 {
            let row: Vec<u8> = (0..from.0).flat_map(|x| px(x, y)).collect();
            s.push(&row);
        }
        s.done().unwrap()
    }

    #[test]
    fn a_smaller_picture_is_the_mean_of_what_it_covers() {
        // One colour stays that colour, at any size.
        for to in [(1, 1), (3, 2), (7, 5), (16, 9), (17, 9)] {
            let b = shrink((17, 9), to, |_, _| [200, 100, 7]);
            assert_eq!((b.w, b.h), to);
            assert!(b.rgb.chunks(3).all(|p| p == [200, 100, 7]), "{to:?}: {:?}", &b.rgb[..3]);
        }
        // Halves: each pixel is the mean of four.
        let b = shrink((4, 2), (2, 1), |x, y| [(x * 10 + y * 100) as u8, 0, 255]);
        assert_eq!(b.rgb, [55, 0, 255, 75, 0, 255]);
        // Black and white columns, three to two: the middle column is shared.
        let b = shrink((3, 1), (2, 1), |x, _| if x == 1 { [255; 3] } else { [0; 3] });
        assert_eq!(b.rgb, [85, 85, 85, 85, 85, 85]);
        // The same size: nothing changes.
        let b = shrink((5, 4), (5, 4), |x, y| [x as u8, y as u8, 9]);
        assert_eq!(&b.rgb[..6], [0, 0, 9, 1, 0, 9]);
        // White stays white: no sum runs over.
        let b = shrink((8192, 3), (1, 1), |_, _| [255; 3]);
        assert_eq!(b.rgb, [255; 3]);
    }

    #[test]
    fn rows_missing_at_the_end_are_an_error() {
        let mut s = Shrink::new((4, 4), (2, 2)).unwrap();
        s.push(&[0; 12]);
        assert!(s.done().is_err());
    }

    /// A JPEG's first markers with a frame header of this size.
    fn jpeg_head(w: u16, h: u16) -> Vec<u8> {
        let mut v = vec![0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 2, 0xff, 0xff, 0xdb, 0, 3, 9, 0xff, 0xc0, 0, 17, 8];
        v.extend_from_slice(&h.to_be_bytes());
        v.extend_from_slice(&w.to_be_bytes());
        v.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        v
    }

    /// A JPEG XR container that says this much, with `image` bytes of data behind it.
    fn jxr_file(w: u32, h: u32, format: u8, image: usize) -> Vec<u8> {
        let mut v = vec![b'I', b'I', 0xbc, 1, 32, 0, 0, 0];
        v.extend_from_slice(&[0x24, 0xc3, 0xdd, 0x6f, 0x03, 0x4e, 0xfe, 0x4b, 0xb1, 0x85, 0x3d, 0x77, 0x76, 0x8d, 0xc9, format]);
        v.resize(32, 0);
        let tags: [(u16, u16, u32, u32); 5] = [(0xbc01, 1, 16, 8), (0xbc80, 4, 1, w), (0xbc81, 4, 1, h), (0xbcc0, 4, 1, 100), (0xbcc1, 4, 1, image as u32)];
        v.extend_from_slice(&(tags.len() as u16).to_le_bytes());
        for (tag, kind, count, value) in tags {
            v.extend_from_slice(&tag.to_le_bytes());
            v.extend_from_slice(&kind.to_le_bytes());
            v.extend_from_slice(&count.to_le_bytes());
            v.extend_from_slice(&value.to_le_bytes());
        }
        v.resize(100 + image, 0x5a);
        v
    }

    #[test]
    fn the_kind_and_the_size_come_from_the_header() {
        assert_eq!(kind(&jpeg_head(1920, 1080)), Some(Kind::Jpeg));
        assert_eq!(size(&jpeg_head(1920, 1080)), Some((1920, 1080)));
        assert_eq!(size(&jpeg_head(0, 1080)), None);
        let x = jxr_file(3840, 2160, 0x0f, 500);
        assert_eq!(kind(&x), Some(Kind::Jxr));
        assert_eq!(size(&x), Some((3840, 2160)));
        for other in [&b""[..], b"II", b"\x89PNG\r\n\x1a\n", b"II*\0\x08\0\0\0", b"MM\xbc\x01", b"\xff\xd8", b"II\xbc\x02\x20\0\0\0"] {
            assert_eq!(kind(other), None, "{other:?}");
            assert_eq!(size(other), None);
            assert!(decode(other, 100, 100).is_err());
        }
    }

    #[test]
    fn a_header_cut_anywhere_gives_no_size() {
        let (j, x) = (jpeg_head(640, 360), jxr_file(640, 360, 0x0f, 64));
        for n in 0..j.len() - 1 {
            // The size is known as soon as the frame header's first seven bytes are there.
            assert_eq!(size(&j[..n]).is_some(), n >= 23, "{n}");
        }
        for n in 0..x.len() {
            assert_eq!(size(&x[..n]), None, "{n}");
        }
    }

    #[test]
    fn a_container_that_points_outside_the_file_is_refused() {
        assert!(jxr_head(&jxr_file(640, 360, 0x0f, 64)).is_ok());
        // Too large, no size, an unknown id, a list of tags outside the file.
        assert_eq!(jxr_head(&jxr_file(8193, 360, 0x0f, 64)).unwrap_err(), TOO_LARGE);
        assert!(jxr_head(&jxr_file(0, 360, 0x0f, 64)).is_err());
        let mut x = jxr_file(640, 360, 0x0f, 64);
        x[10] ^= 1;
        assert!(jxr_head(&x).is_err());
        for at in [0xffff_fff0u32, 4, 164, 100] {
            let mut x = jxr_file(640, 360, 0x0f, 64);
            x[4..8].copy_from_slice(&at.to_le_bytes());
            assert!(jxr_head(&x).is_err(), "tags at {at}");
        }
        // Every 32-bit value of the tags, replaced by ones that point far away.
        let good = jxr_file(640, 360, 0x0f, 64);
        for tag in 0..5 {
            for value in [0u32, 7, 163, 164, 165, 0x7fff_ffff, 0xffff_ffff] {
                let mut x = good.clone();
                x[34 + tag * 12 + 8..34 + tag * 12 + 12].copy_from_slice(&value.to_le_bytes());
                if let Ok(h) = jxr_head(&x) {
                    // What was accepted lies inside the file.
                    assert!(h.w <= MAX_SIDE && h.h <= MAX_SIDE && h.w > 0 && h.h > 0, "tag {tag} = {value}");
                    let (from, len) = if tag == 3 { (value as usize, 64) } else if tag == 4 { (100, value as usize) } else { (100, 64) };
                    assert!(from + len <= x.len(), "tag {tag} = {value}");
                }
            }
        }
    }

    #[test]
    fn damaged_pictures_are_errors_not_crashes() {
        // Headers with nothing real behind them.
        assert!(decode(&jpeg_head(640, 360), 100, 100).is_err());
        assert!(decode(&jxr_file(640, 360, 0x0f, 64), 100, 100).is_err());
        assert!(decode(&jxr_file(640, 360, 0x44, 64), 100, 100).is_err());
        assert!(decode(&jxr_file(64, 64, 0x0f, 4096), 100, 100).is_err());
        // No room to show it in.
        assert!(decode(&jpeg_head(640, 360), 0, 100).is_err());
        // Noise behind a JPEG's first bytes.
        let mut noise = vec![0xff, 0xd8, 0xff];
        let mut seed = 12345u32;
        for _ in 0..5000 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            noise.push((seed >> 24) as u8);
        }
        assert!(decode(&noise, 100, 100).is_err());
    }

    #[test]
    fn hdr_colours_come_down_as_in_ps5upload() {
        // PQ's reference points: black, 10000 nits, and code 0.5081 for 100 nits.
        assert!(pq_eotf(0.0).abs() < 1e-6);
        assert!((pq_eotf(1.0) - 1.0).abs() < 1e-3);
        assert!((pq_eotf(0.5081) - 0.01).abs() < 1e-3);
        // White stays without colour.
        let w = rec2020_to_rec709([1.0, 1.0, 1.0]);
        assert!(w.iter().all(|c| (c - 1.0).abs() < 0.01), "{w:?}");
        // The brightest value lands on white, and the curve never falls.
        assert!((reinhard_ext(8.0, 8.0) - 1.0).abs() < 1e-5);
        assert_eq!((srgb_oetf(0.0) * 255.0 + 0.5) as u8, 0);
        assert_eq!((srgb_oetf(1.0) * 255.0 + 0.5) as u8, 255);
        assert!((i32::from((srgb_oetf(0.5) * 255.0 + 0.5) as u8) - 188).abs() <= 1);
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0xc000), -2.0);
        assert_eq!(half_to_f32(0), 0.0);
        assert_eq!(half_to_f32(0x0001), 2.0f32.powi(-24));
        assert_eq!(half_to_f32(0x03ff), 1023.0 * 2.0f32.powi(-24));
        assert!(half_to_f32(0x7c00).is_infinite());
        // The table gives what the curve gives, to within one step of 255.
        for white in [1.0f32, 2.5, 10.0, 100.0] {
            let t = Tone::new(white);
            let mut last = 0u8;
            for i in 0..=2000 {
                let c = white * i as f32 / 2000.0;
                let (got, want) = (t.to_u8(c), (srgb_oetf(reinhard_ext(c, white)) * 255.0 + 0.5) as u8);
                assert!((i32::from(got) - i32::from(want)).abs() <= 1, "white {white}, light {c}: {got} for {want}");
                assert!(got >= last);
                last = got;
            }
            assert_eq!((t.to_u8(0.0), t.to_u8(white), t.to_u8(white * 3.0), t.to_u8(-1.0)), (0, 255, 255, 0));
        }
    }

    #[test]
    fn hdr_pixels_are_read_in_the_right_order() {
        // 10 bits each in one number: red on top. A pure red in Rec.2020 is mostly red in
        // Rec.709 too.
        let hdr = Hdr::new(Layout::Pq10);
        let red = hdr.linear(&(0x3ffu32 << 20).to_le_bytes());
        assert!(red[0] > 100.0 && red[1] == 0.0 && red[2] == 0.0, "{red:?}");
        let blue = hdr.linear(&0x3ffu32.to_le_bytes());
        assert!(blue[2] > 100.0 && blue[0] == 0.0, "{blue:?}");
        // 16 bits each, red first; code 0.5081 is a normal screen's white.
        let hdr = Hdr::new(Layout::Pq16);
        let code = ((0.5081f32 * 65535.0) as u16).to_le_bytes();
        let white = hdr.linear(&[code[0], code[1], code[0], code[1], code[0], code[1]]);
        assert!(white.iter().all(|c| (c - 1.0).abs() < 0.05), "{white:?}");
        let hdr = Hdr::new(Layout::Half);
        assert_eq!(hdr.linear(&[0, 0x3c, 0, 0x40, 0, 0, 0, 0x3c]), [1.0, 2.0, 0.0]);
        let hdr = Hdr::new(Layout::Float);
        let mut p = Vec::new();
        for v in [0.25f32, -3.0, f32::NAN, 1.0] {
            p.extend_from_slice(&v.to_le_bytes());
        }
        // Less than nothing, and what is no number, are black.
        assert_eq!(hdr.linear(&p), [0.25, 0.0, 0.0]);
    }

    #[test]
    fn every_layout_names_its_bytes() {
        for (format, bytes) in [(0x08u8, 1), (0x0c, 3), (0x0d, 3), (0x0f, 4), (0xe9, 4), (0x14, 4), (0x15, 6), (0x16, 8), (0xf7, 12), (0x19, 16), (0x3b, 6), (0x3a, 8)] {
            assert_eq!(layout(format).map(|l| l.1), Some(bytes), "{format:#x}");
        }
        // CMYK, YCC and the rest: not shown.
        for format in [0x00u8, 0x1c, 0x27, 0x44, 0x48, 0x3d, 0x12, 0x1d] {
            assert_eq!(layout(format), None, "{format:#x}");
        }
        // An id is known whole, or not at all.
        let mut id = [0u8; 16];
        id[..15].copy_from_slice(&FORMAT_ID);
        id[15] = 0x0f;
        assert_eq!(format_code(&id), Some(0x0f));
        id[15] = 0xf1;
        assert_eq!(format_code(&id), None);
        assert_eq!(format_code(&OTHER_IDS[3].0), Some(0xf7));
        assert_eq!(format_code(&OTHER_IDS[3].0[..15]), None);
        let mut other = OTHER_IDS[1].0;
        other[0] ^= 1;
        assert_eq!(format_code(&other), None);
    }

    // ---- pictures written by jxrlib's own encoder (c/test/make.c), 100 x 60 each

    macro_rules! picture {
        ($name:literal) => {
            &include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/", $name, ".jxr"))[..]
        };
    }

    const PW: u32 = 100;
    const PH: u32 = 60;

    /// The colour make.c gave each pixel, 0 to 1: red rises to the right, green downwards, blue
    /// falls to the right, and the corners are pure red, green, blue and white.
    fn px(x: u32, y: u32) -> [f32; 3] {
        let r = x as f32 / (PW - 1) as f32;
        match (x < 10, x >= PW - 10, y < 10, y >= PH - 10) {
            (true, _, true, _) => [1.0, 0.0, 0.0],
            (_, true, true, _) => [0.0, 1.0, 0.0],
            (true, _, _, true) => [0.0, 0.0, 1.0],
            (_, true, _, true) => [1.0, 1.0, 1.0],
            _ => [r, y as f32 / (PH - 1) as f32, 1.0 - r],
        }
    }

    fn px8(x: u32, y: u32) -> [u8; 3] {
        px(x, y).map(|c| (c * 255.0 + 0.5) as u8)
    }

    /// The whole picture as make.c made it, 8 bits a colour.
    fn whole8(grey: bool) -> Vec<u8> {
        (0..PH).flat_map(|y| (0..PW).flat_map(move |x| if grey { [px8(x, y)[0]; 3] } else { px8(x, y) })).collect()
    }

    /// The largest difference between two pictures of the same size.
    fn apart(a: &[u8], b: &[u8]) -> i32 {
        assert_eq!(a.len(), b.len());
        a.iter().zip(b).map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs()).max().unwrap_or(0)
    }

    fn head_of(file: &[u8]) -> (JxrHead, Layout, usize) {
        let head = jxr_head(file).unwrap();
        let (how, bytes) = layout(head.format).unwrap();
        (head, how, bytes)
    }

    #[test]
    fn pictures_without_loss_come_out_as_they_went_in() {
        let all = [
            ("gray8", picture!("gray8"), true),
            ("bgr24", picture!("bgr24"), false),
            ("rgb24", picture!("rgb24"), false),
            ("bgra32", picture!("bgra32"), false),
            ("rgba32", picture!("rgba32"), false),
        ];
        for (name, file, grey) in all {
            assert_eq!(size(file), Some((PW, PH)), "{name}");
            let want = whole8(grey);
            // Through `decode`, and through each decoder by itself.
            let b = decode(file, 1280, 720).unwrap();
            assert_eq!((b.w, b.h), (PW, PH), "{name}");
            assert_eq!(apart(&b.rgb, &want), 0, "{name}");
            let (head, how, bytes) = head_of(file);
            assert_eq!(jxr_plain(file, &head, (PW, PH)).unwrap().rgb, want, "{name} by jpeg-xr");
            if cfg!(feature = "jxrlib") {
                assert_eq!(jxr_lib(file, &head, how, bytes, (PW, PH)).unwrap().rgb, want, "{name} by jxrlib");
            }
        }
        // What shows through the picture is a plane of its own in this one, and is left out.
        assert!(jxr_head(picture!("bgra32")).unwrap().alpha.is_some());
        assert!(jxr_head(picture!("bgr24")).unwrap().alpha.is_none());
    }

    #[test]
    fn a_picture_with_loss_is_the_same_from_both_decoders() {
        let file = picture!("bgr24-lossy");
        let (head, how, bytes) = head_of(file);
        let a = jxr_plain(file, &head, (PW, PH)).unwrap();
        // 650 bytes for 18000: close to what went in, not the same.
        assert!(apart(&a.rgb, &whole8(false)) > 0);
        let mean: i64 = a.rgb.iter().zip(whole8(false)).map(|(a, b)| (i64::from(*a) - i64::from(b)).abs()).sum::<i64>() / a.rgb.len() as i64;
        assert!(mean < 8, "{mean}");
        if cfg!(feature = "jxrlib") {
            let b = jxr_lib(file, &head, how, bytes, (PW, PH)).unwrap();
            assert!(apart(&a.rgb, &b.rgb) <= 2, "{}", apart(&a.rgb, &b.rgb));
        }
    }

    #[test]
    fn a_smaller_picture_is_made_from_the_whole_one() {
        let file = picture!("bgra32");
        for to in [(50, 30), (33, 20), (25, 15), (7, 4), (1, 1)] {
            let b = decode(file, to.0, to.1).unwrap();
            assert_eq!((b.w, b.h), to);
            let want = shrink((PW, PH), to, px8);
            // jxrlib's own smaller sizes (`jxrlib-8bit`) are not a plain mean, least of all at
            // the hard edges of the corner squares.
            let slack = if cfg!(feature = "jxrlib-8bit") { 255 } else { 0 };
            assert!(apart(&b.rgb, &want.rgb) <= slack, "{to:?}");
        }
        // The shape is kept: a box of another shape is not filled.
        let b = decode(file, 40, 40).unwrap();
        assert_eq!((b.w, b.h), (40, 24));
    }

    /// jxrlib's own smaller sizes (a half to a sixteenth) show the same picture: no colours
    /// swapped, nothing shifted or cut off. They are not a plain mean, so they are compared
    /// loosely, and away from the hard edges of the corner squares.
    #[cfg(feature = "jxrlib")]
    #[test]
    fn the_smaller_sizes_of_jxrlib_show_the_same_picture() {
        for (name, file) in [("bgra32", picture!("bgra32")), ("bgr24", picture!("bgr24"))] {
            let (head, how, bytes) = head_of(file);
            for shift in 1..=4u32 {
                // A block of 2^shift pixels each way becomes one; the last one of a row or a
                // column may be a part of a block.
                let step = 1 << shift;
                let to = (PW.div_ceil(step), PH.div_ceil(step));
                let (dw, dh, _, _) = jxr_raw(file, &head, bytes, to).unwrap();
                assert_eq!((dw, dh), to, "{name} at 1/{step}");
                let b = jxr_lib(file, &head, how, bytes, to).unwrap();
                assert_eq!((b.w, b.h), to);
                let (mut worst, mut n) = (0, 0);
                for y in 0..to.1 {
                    for x in 0..to.0 {
                        // The middle of the picture, where the colours change evenly.
                        if !(16..PW - 16 - step).contains(&(x * step)) || !(16..PH - 16 - step).contains(&(y * step)) {
                            continue;
                        }
                        let mut sum = [0u32; 3];
                        for (sx, sy) in (0..step * step).map(|i| (x * step + i % step, y * step + i / step)) {
                            let c = px8(sx, sy);
                            sum = [sum[0] + u32::from(c[0]), sum[1] + u32::from(c[1]), sum[2] + u32::from(c[2])];
                        }
                        let want = sum.map(|s| ((s + step * step / 2) / (step * step)) as u8);
                        let at = ((y * to.0 + x) * 3) as usize;
                        worst = worst.max(apart(&b.rgb[at..at + 3], &want));
                        n += 1;
                    }
                }
                // A half and a quarter are the mean of their blocks. An eighth and a sixteenth are
                // the picture's coarse layers as they are stored, which sit a little to one side.
                let slack = if shift <= 2 { 6 } else { 5 + 3 * step as i32 / 2 };
                assert!(n > 0 && worst <= slack, "{name} at 1/{step}: off by {worst} in {n} pixels");
            }
        }
    }

    /// jxrlib writes only the picture: the spare room around it in the buffer stays as it was.
    #[cfg(feature = "jxrlib")]
    #[test]
    fn jxrlib_stays_inside_the_picture() {
        for file in [picture!("bgra32"), picture!("rgb48"), picture!("rgbafloat128"), picture!("gray8")] {
            let (head, _, bytes) = head_of(file);
            for shift in 0..=4u32 {
                let (dw, dh) = (PW.div_ceil(1 << shift), PH.div_ceil(1 << shift));
                let stride = (dw + SPARE) as usize * bytes;
                let rows = dh + SPARE;
                let mut raw = vec![0xa5u8; stride * rows as usize];
                let (mut w, mut h) = (0, 0);
                let _one = JXR.lock().unwrap_or_else(|e| e.into_inner());
                // SAFETY: as in `jxr_raw`.
                let rc = unsafe { ps5nx_jxr_decode(file.as_ptr(), file.len(), shift, raw.as_mut_ptr(), stride as u32, rows, &mut w, &mut h) };
                assert_eq!((rc, w, h), (0, dw, dh), "format {:#x} shift {shift}", head.format);
                for (y, row) in raw.chunks_exact(stride).enumerate() {
                    let used = if y < dh as usize { dw as usize * bytes } else { 0 };
                    assert!(row[used..].iter().all(|b| *b == 0xa5), "format {:#x} shift {shift}: row {y} written past {used}", head.format);
                }
                // A buffer too small for it is refused, not written to.
                // SAFETY: the glue checks the room before it decodes.
                let rc = unsafe { ps5nx_jxr_decode(file.as_ptr(), file.len(), shift, raw.as_mut_ptr(), (dw as usize * bytes - 1) as u32, rows, &mut w, &mut h) };
                assert_eq!(rc, -2);
                // SAFETY: the same.
                let rc = unsafe { ps5nx_jxr_decode(file.as_ptr(), file.len(), shift, raw.as_mut_ptr(), stride as u32, dh - 1, &mut w, &mut h) };
                assert_eq!(rc, -2);
            }
        }
    }

    /// HDR pictures, whose every value is known, come down to a screen's colours as the
    /// functions above say: the bytes of each layout are read in the right order.
    #[cfg(feature = "jxrlib")]
    #[test]
    fn hdr_pictures_come_down_to_a_screens_colours() {
        // PQ codes up to 0.75 of the full range; linear light up to 4 times white.
        let pq10 = |c: [f32; 3]| rec2020_to_rec709(c.map(|v| pq_eotf((v * 767.0 + 0.5).floor() / 1023.0) * 100.0)).map(|v| v.max(0.0));
        let pq16 = |c: [f32; 3]| rec2020_to_rec709(c.map(|v| pq_eotf((v * 49151.0 + 0.5).floor() / 65535.0) * 100.0)).map(|v| v.max(0.0));
        let lin = |c: [f32; 3]| c.map(|v| v * 4.0);
        let cases: [(&str, &[u8], &dyn Fn([f32; 3]) -> [f32; 3], i32); 7] = [
            ("rgb101010", picture!("rgb101010"), &pq10, 1),
            ("rgb48", picture!("rgb48"), &pq16, 1),
            ("rgba64", picture!("rgba64"), &pq16, 1),
            ("rgbhalf48", picture!("rgbhalf48"), &lin, 1),
            ("rgbahalf64", picture!("rgbahalf64"), &lin, 1),
            // Floats are kept with fewer bits than they have.
            ("rgbfloat96", picture!("rgbfloat96"), &lin, 2),
            ("rgbafloat128", picture!("rgbafloat128"), &lin, 2),
        ];
        for (name, file, light, slack) in cases {
            assert_eq!(size(file), Some((PW, PH)), "{name}");
            let b = decode(file, 1280, 720).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!((b.w, b.h), (PW, PH), "{name}");
            let all: Vec<[f32; 3]> = (0..PH).flat_map(|y| (0..PW).map(move |x| (x, y))).map(|(x, y)| light(px(x, y))).collect();
            let peak = all.iter().flatten().fold(1.0f32, |a, b| a.max(*b));
            let tone = Tone::new(peak);
            let want: Vec<u8> = all.iter().flat_map(|c| c.map(|v| tone.to_u8(v))).collect();
            assert!(apart(&b.rgb, &want) <= slack, "{name}: off by {}", apart(&b.rgb, &want));
            // The corner squares: red is red, blue is blue, white is the brightest there is.
            let at = |x: u32, y: u32| &b.rgb[((y * PW + x) * 3) as usize..][..3];
            assert!(at(4, 4)[0] > 150 && at(4, 4)[2] < 60, "{name}: red is {:?}", at(4, 4));
            assert!(at(4, PH - 5)[2] > 150 && at(4, PH - 5)[0] < 60, "{name}: blue is {:?}", at(4, PH - 5));
            // (A pure colour of the wider Rec.2020 is brighter than white in one channel.)
            let white = at(PW - 5, PH - 5);
            assert!(white.iter().all(|c| *c >= 240 && c.abs_diff(white[0]) <= 2), "{name}: white is {white:?}");
            // Smaller, straight from jxrlib: still the same picture.
            let small = decode(file, 50, 30).unwrap();
            assert_eq!((small.w, small.h), (50, 30), "{name}");
            let mid = &small.rgb[((15 * 50 + 25) * 3) as usize..][..3];
            let full = at(50, 30);
            assert!(apart(mid, full) <= 14, "{name}: the middle is {mid:?} small and {full:?} whole");
        }
    }

    #[cfg(not(feature = "jxrlib"))]
    #[test]
    fn hdr_pictures_are_refused_without_jxrlib() {
        assert!(decode(picture!("rgb48"), 100, 100).is_err());
    }

    /// A deterministic source of numbers for the damage below.
    #[cfg(not(feature = "jxrlib-8bit"))]
    fn dice(seed: &mut u64) -> usize {
        *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (*seed >> 33) as usize
    }

    #[test]
    fn a_picture_cut_short_is_an_error() {
        // Every length short of the whole, for an 8-bit picture and (its header stops them all
        // before jxrlib sees them) for an HDR one.
        for file in [picture!("bgr24"), picture!("rgb48")] {
            for n in 0..file.len() {
                assert!(decode(&file[..n], 100, 60).is_err(), "cut to {n} of {}", file.len());
            }
        }
        // With what shows through at the end, the file may end anywhere in that: the colours
        // are whole. Before it, never.
        let file = picture!("bgra32");
        let colours = jxr_head(file).unwrap().end;
        assert!(colours > 5000 && colours + 5000 < file.len());
        for n in 0..file.len() {
            assert_eq!(decode(&file[..n], 100, 60).is_ok(), n >= colours, "cut to {n}");
        }
    }

    // Not with `jxrlib-8bit`: jxrlib crashes on the first of these, and takes the tests with it.
    #[cfg(not(feature = "jxrlib-8bit"))]
    #[test]
    fn a_damaged_8_bit_picture_is_a_picture_or_an_error() {
        // One to three wrong bytes anywhere, half of the time among the headers. The decoder
        // for these pictures has no `unsafe`: nothing worse than an error can come of it.
        let mut seed = 2026u64;
        for file in [picture!("bgra32"), picture!("bgr24-lossy"), picture!("gray8")] {
            let (mut pictures, mut errors) = (0, 0);
            for round in 0..4000 {
                let mut d = file.to_vec();
                for _ in 0..1 + dice(&mut seed) % 3 {
                    let at = if dice(&mut seed) % 2 == 0 { dice(&mut seed) % d.len().min(400) } else { dice(&mut seed) % d.len() };
                    d[at] = dice(&mut seed) as u8;
                }
                // HDR is jxrlib's: a wrong byte that makes this an HDR picture is not tried.
                if jxr_head(&d).is_ok_and(|h| !matches!(layout(h.format), Some((Layout::Gray8 | Layout::Sdr8 { .. }, _)) | None)) {
                    continue;
                }
                let to = if round % 2 == 0 { (100, 60) } else { (30, 30) };
                match decode(&d, to.0, to.1) {
                    Ok(b) => {
                        assert!(b.w >= 1 && b.h >= 1 && b.w <= to.0 && b.h <= to.1 && b.rgb.len() == (b.w * b.h * 3) as usize);
                        pictures += 1;
                    }
                    Err(_) => errors += 1,
                }
            }
            assert!(pictures > 0 && errors > 0, "{pictures} pictures, {errors} errors");
        }
    }

    // ---- real captures, when they are there (they are the person's own and are not kept here)

    fn sample(name: &str) -> Option<Vec<u8>> {
        let dir = std::env::var("PIC_SAMPLES").unwrap_or_else(|_| "/target/work-pic/samples".into());
        std::fs::read(std::path::Path::new(&dir).join(name)).ok()
    }

    #[test]
    fn real_captures_decode_to_the_sizes_the_app_shows() {
        let mut seen = 0;
        for (name, kind_, whole) in [
            ("shot.jpg", Kind::Jpeg, (3840, 2160)),
            ("shot.jxr", Kind::Jxr, (3840, 2160)),
            ("thumb-shot.jpg.jpeg", Kind::Jpeg, (1920, 1080)),
            ("thumb-shot.jxr.jxr", Kind::Jxr, (1920, 1080)),
            ("thumb-vid.webm.jpeg", Kind::Jpeg, (1920, 1080)),
            ("thumb-vid.mp4.jpeg", Kind::Jpeg, (1920, 1080)),
        ] {
            let Some(file) = sample(name) else { continue };
            seen += 1;
            assert_eq!((kind(&file), size(&file)), (Some(kind_), Some(whole)), "{name}");
            let big = decode(&file, 1280, 720).unwrap();
            assert_eq!((big.w, big.h, big.rgb.len()), (1280, 720, 1280 * 720 * 3), "{name}");
            let small = decode(&file, 296, 166).unwrap();
            assert_eq!((small.w, small.h), (295, 166), "{name}");
            // The same picture at both sizes: the mean colour of each quarter agrees.
            for (qx, qy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let mean = |b: &Bitmap| {
                    let (mut sum, mut n) = ([0u64; 3], 0u64);
                    for y in qy * b.h / 2..(qy + 1) * b.h / 2 {
                        for x in qx * b.w / 2..(qx + 1) * b.w / 2 {
                            let p = &b.rgb[((y * b.w + x) * 3) as usize..][..3];
                            sum = [sum[0] + u64::from(p[0]), sum[1] + u64::from(p[1]), sum[2] + u64::from(p[2])];
                            n += 1;
                        }
                    }
                    sum.map(|s| (s / n) as i32)
                };
                let (a, b) = (mean(&big), mean(&small));
                assert!((0..3).all(|i| (a[i] - b[i]).abs() <= 3), "{name}, quarter {qx},{qy}: {a:?} and {b:?}");
            }
            // Cut short anywhere in its first nine tenths: an error.
            for n in (0..file.len() * 9 / 10).step_by(file.len() / 97 + 1) {
                assert!(decode(&file[..n], 296, 166).is_err(), "{name} cut to {n}");
            }
        }
        if seen == 0 {
            eprintln!("no real captures in PIC_SAMPLES: nothing was compared");
        }
    }

    /// Both JPEG XR decoders give the same pixels for a real capture, whole; and jxrlib's own
    /// smaller sizes show the same picture as the whole one made smaller.
    #[cfg(feature = "jxrlib")]
    #[test]
    fn both_decoders_agree_on_real_captures() {
        for name in ["thumb-shot.jxr.jxr", "shot.jxr"] {
            let Some(file) = sample(name) else { continue };
            let (head, how, bytes) = head_of(&file);
            let whole = (head.w, head.h);
            let a = jxr_plain(&file, &head, whole).unwrap();
            let b = jxr_lib(&file, &head, how, bytes, whole).unwrap();
            assert_eq!(apart(&a.rgb, &b.rgb), 0, "{name}");
            let to = fit(head.w, head.h, 296, 166);
            let (a, b) = (jxr_plain(&file, &head, to).unwrap(), jxr_lib(&file, &head, how, bytes, to).unwrap());
            let mean: i64 = a.rgb.iter().zip(&b.rgb).map(|(a, b)| (i64::from(*a) - i64::from(*b)).abs()).sum::<i64>() / a.rgb.len() as i64;
            assert!(mean <= 3, "{name}: the small pictures differ by {mean} on average");
        }
    }
}
