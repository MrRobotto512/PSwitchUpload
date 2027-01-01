//! Software drawing: shapes, icons and text on one 1280 x 720 picture. The Switch's own fonts
//! are parsed glyph by glyph as they are needed.
use std::collections::HashMap;

use crate::lang::{tr, RAW};

pub const W: usize = 1280;
pub const H: usize = 720;

/// 0xRRGGBB.
pub type Rgb = u32;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

impl Rect {
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    pub fn grow(&self, d: f32) -> Rect {
        rect(self.x - d, self.y - d, self.w + 2.0 * d, self.h + 2.0 * d)
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn mid_x(&self) -> f32 {
        self.x + self.w / 2.0
    }
    pub fn mid_y(&self) -> f32 {
        self.y + self.h / 2.0
    }
}

/// Coverage by signed area: every edge adds what it covers of its cells, a running sum per row
/// gives the shape.
struct Mask {
    w: usize,
    h: usize,
    acc: Vec<f32>,
}

impl Mask {
    fn new(w: usize, h: usize) -> Self {
        Mask { w, h, acc: vec![0.0; w * h + w + 2] }
    }

    fn line(&mut self, p0: (f32, f32), p1: (f32, f32)) {
        if p0.1 == p1.1 {
            return;
        }
        let (dir, p0, p1) = if p0.1 < p1.1 { (1.0, p0, p1) } else { (-1.0, p1, p0) };
        let dxdy = (p1.0 - p0.0) / (p1.1 - p0.1);
        let mut x = p0.0;
        if p0.1 < 0.0 {
            x -= p0.1 * dxdy;
        }
        let max = self.w as f32;
        for y in p0.1.max(0.0) as usize..self.h.min(p1.1.max(0.0).ceil() as usize) {
            let row = y * self.w;
            let dy = ((y + 1) as f32).min(p1.1) - (y as f32).max(p0.1);
            let xnext = x + dxdy * dy;
            let d = dy * dir;
            let (x0, x1) = if x < xnext { (x, xnext) } else { (xnext, x) };
            let (x0, x1) = (x0.clamp(0.0, max), x1.clamp(0.0, max));
            let x0f = x0.floor();
            let i = row + x0f as usize;
            let x1c = x1.ceil();
            if x1c <= x0f + 1.0 {
                let m = 0.5 * (x0 + x1) - x0f;
                self.acc[i] += d - d * m;
                self.acc[i + 1] += d * m;
            } else {
                let s = 1.0 / (x1 - x0);
                let f = x0 - x0f;
                let a0 = 0.5 * s * (1.0 - f) * (1.0 - f);
                let g = x1 - x1c + 1.0;
                let am = 0.5 * s * g * g;
                let n = (x1c - x0f) as usize;
                self.acc[i] += d * a0;
                if n == 2 {
                    self.acc[i + 1] += d * (1.0 - a0 - am);
                } else {
                    let a1 = s * (1.5 - f);
                    self.acc[i + 1] += d * (a1 - a0);
                    for k in 2..n - 1 {
                        self.acc[i + k] += d * s;
                    }
                    let a2 = a1 + (n - 3) as f32 * s;
                    self.acc[i + n - 1] += d * (1.0 - a2 - am);
                }
                self.acc[i + n] += d * am;
            }
            x = xnext;
        }
    }

    fn finish(self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.w * self.h);
        // The sum runs on over the row ends: an edge past the right side leaves nothing over.
        let mut sum = 0.0f32;
        for a in &self.acc[..self.w * self.h] {
            sum += a;
            out.push((sum.abs().min(1.0) * 255.0 + 0.5) as u8);
        }
        out
    }
}

/// Collects a glyph's or an icon's outline, scaled and moved.
struct Pen<'a> {
    m: &'a mut Mask,
    sx: f32,
    sy: f32,
    ox: f32,
    oy: f32,
    start: (f32, f32),
    at: (f32, f32),
}

impl Pen<'_> {
    fn map(&self, x: f32, y: f32) -> (f32, f32) {
        (x * self.sx + self.ox, y * self.sy + self.oy)
    }
    fn to(&mut self, p: (f32, f32)) {
        self.m.line(self.at, p);
        self.at = p;
    }
}

impl ttf_parser::OutlineBuilder for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.at = self.map(x, y);
        self.start = self.at;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.map(x, y);
        self.to(p);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, b, c) = (self.at, self.map(x1, y1), self.map(x, y));
        let bend = (a.0 - 2.0 * b.0 + c.0).abs() + (a.1 - 2.0 * b.1 + c.1).abs();
        let n = (bend.sqrt() * 1.5).ceil().clamp(1.0, 16.0);
        for i in 1..=n as u32 {
            let (t, u) = (i as f32 / n, 1.0 - i as f32 / n);
            let f = |a: f32, b: f32, c: f32| u * u * a + 2.0 * u * t * b + t * t * c;
            self.to((f(a.0, b.0, c.0), f(a.1, b.1, c.1)));
        }
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, b, c, d) = (self.at, self.map(x1, y1), self.map(x2, y2), self.map(x, y));
        for i in 1..=12u32 {
            let (t, u) = (i as f32 / 12.0, 1.0 - i as f32 / 12.0);
            let f = |a: f32, b: f32, c: f32, d: f32| u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d;
            self.to((f(a.0, b.0, c.0, d.0), f(a.1, b.1, c.1, d.1)));
        }
    }
    fn close(&mut self) {
        let s = self.start;
        self.to(s);
    }
}

struct Glyph {
    w: i32,
    h: i32,
    left: i32,
    top: i32,
    adv: f32,
    cov: Vec<u8>,
}

#[derive(Default)]
pub struct Fonts {
    faces: Vec<ttf_parser::Face<'static>>,
    /// By character and size in quarter pixels.
    cache: HashMap<(char, u16), Glyph>,
    bytes: usize,
}

impl Fonts {
    pub fn new(data: Vec<&'static [u8]>) -> Self {
        let faces = data.into_iter().filter_map(|d| ttf_parser::Face::parse(d, 0).ok()).collect();
        Fonts { faces, ..Default::default() }
    }

    fn glyph(&mut self, c: char, size: f32) -> &Glyph {
        let key = (c, (size * 4.0) as u16);
        if self.bytes > 4 << 20 {
            // A long listing in many scripts: start the cache over.
            self.cache.clear();
            self.bytes = 0;
        }
        if !self.cache.contains_key(&key) {
            let g = self.make(c, size);
            self.bytes += g.cov.len() + 64;
            self.cache.insert(key, g);
        }
        &self.cache[&key]
    }

    fn make(&self, c: char, size: f32) -> Glyph {
        let none = |adv| Glyph { w: 0, h: 0, left: 0, top: 0, adv, cov: Vec::new() };
        let found = self.faces.iter().find_map(|f| f.glyph_index(c).map(|g| (f, g)));
        let Some((f, g)) = found.or_else(|| self.faces.first().and_then(|f| f.glyph_index('?').map(|g| (f, g)))) else {
            return none(size * 0.5);
        };
        let s = size / f32::from(f.units_per_em());
        let adv = f32::from(f.glyph_hor_advance(g).unwrap_or(0)) * s;
        let Some(b) = f.glyph_bounding_box(g) else { return none(adv) };
        let left = (f32::from(b.x_min) * s).floor() - 1.0;
        let top = (f32::from(b.y_max) * s).ceil() + 1.0;
        let w = ((f32::from(b.x_max) * s).ceil() + 1.0 - left).clamp(1.0, 400.0) as usize;
        let h = (top - (f32::from(b.y_min) * s).floor() + 1.0).clamp(1.0, 400.0) as usize;
        let mut m = Mask::new(w, h);
        let mut p = Pen { m: &mut m, sx: s, sy: -s, ox: -left, oy: top, start: (0.0, 0.0), at: (0.0, 0.0) };
        f.outline_glyph(g, &mut p);
        Glyph { w: w as i32, h: h as i32, left: left as i32, top: top as i32, adv, cov: m.finish() }
    }

    /// How wide `s` is in the chosen language.
    pub fn width(&mut self, s: &str, size: f32) -> f32 {
        self.wide(&tr(s), size)
    }

    /// How wide `s` is as it stands.
    fn wide(&mut self, s: &str, size: f32) -> f32 {
        s.chars().filter(|c| *c != RAW).map(|c| self.glyph(c, size).adv).sum()
    }

    /// `s` in the chosen language, cut to fit `max`, in the middle: the end of a file name says
    /// what it is.
    pub fn fit(&mut self, s: &str, size: f32, max: f32) -> String {
        let s = tr(s);
        done(self.cut(s.trim_start_matches(RAW), size, max))
    }

    fn cut(&mut self, s: &str, size: f32, max: f32) -> String {
        if self.wide(s, size) <= max {
            return s.to_string();
        }
        let room = (max - self.wide("…", size)).max(0.0);
        let c: Vec<char> = s.chars().collect();
        let (mut a, mut b, mut w) = (0, c.len(), 0.0);
        while a < b {
            // Two at the front for each at the back.
            let front = a <= 2 * (c.len() - b);
            let next = if front { c[a] } else { c[b - 1] };
            w += self.glyph(next, size).adv;
            if w > room {
                break;
            }
            if front { a += 1 } else { b -= 1 }
        }
        c[..a].iter().chain(&['…']).chain(&c[b..]).collect()
    }

    /// `s` in the chosen language, in lines no wider than `max`.
    pub fn wrap(&mut self, s: &str, size: f32, max: f32) -> Vec<String> {
        let s = tr(s);
        let mut out = Vec::new();
        for para in s.trim_start_matches(RAW).split('\n') {
            let mut line = String::new();
            for word in para.split(' ') {
                let word = &self.cut(word, size, max);
                let next = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
                if self.wide(&next, size) > max && !line.is_empty() {
                    out.push(done(std::mem::replace(&mut line, word.to_string())));
                } else {
                    line = next;
                }
            }
            out.push(done(line));
        }
        out
    }
}

/// A text that is in the chosen language already: it is not put into it a second time.
fn done(s: String) -> String {
    if crate::lang::get() == crate::lang::Lang::English { s } else { format!("{RAW}{s}") }
}

pub struct Canvas {
    /// Bytes R, G, B, A; the colours are already multiplied by A.
    pub px: Vec<u32>,
    clip: (i32, i32, i32, i32),
    pub fonts: Fonts,
    icons: HashMap<(*const u8, u32), Vec<u8>>,
    portal: Option<crate::portal::Portal>,
}

fn blend(dst: &mut u32, c: Rgb, a: u32) {
    if a == 0 {
        return;
    }
    let (r, g, b) = (c >> 16 & 255, c >> 8 & 255, c & 255);
    if a >= 255 {
        *dst = 0xff00_0000 | b << 16 | g << 8 | r;
        return;
    }
    let mix = |d: u32, s: u32| (d * (255 - a) + s * a + 127) / 255;
    let d = *dst;
    *dst = mix(d >> 24, 255) << 24 | mix(d >> 16 & 255, b) << 16 | mix(d >> 8 & 255, g) << 8 | mix(d & 255, r);
}

impl Canvas {
    pub fn new(fonts: Fonts) -> Self {
        Canvas { px: vec![0xff00_0000; W * H], clip: (0, 0, W as i32, H as i32), fonts, icons: HashMap::new(), portal: None }
    }

    pub fn clip(&mut self, r: Option<Rect>) {
        self.clip = match r {
            None => (0, 0, W as i32, H as i32),
            Some(r) => ((r.x as i32).max(0), (r.y as i32).max(0), (r.right() as i32).min(W as i32), (r.bottom() as i32).min(H as i32)),
        };
    }

    pub fn clear(&mut self, c: Rgb) {
        let mut v = 0;
        blend(&mut v, c, 255);
        self.px.fill(v);
    }

    /// Nothing at all: what is drawn next goes over the game.
    pub fn clear_through(&mut self) {
        self.px.fill(0);
    }

    /// The way into the game, over the whole screen; `t` in seconds.
    pub fn portal(&mut self, s: crate::portal::Scene, t: f32) {
        self.portal.get_or_insert_default().draw(&mut self.px, s, t);
    }

    /// Dims everything drawn so far, under a dialog.
    pub fn dim(&mut self, a: u32) {
        for p in &mut self.px {
            blend(p, 0, a);
        }
    }

    fn cover(&mut self, r: Rect, mut f: impl FnMut(f32, f32) -> f32, c: Rgb, solid: Option<Rect>) {
        let (x0, x1) = ((r.x.floor() as i32).max(self.clip.0), (r.right().ceil() as i32).min(self.clip.2));
        let (y0, y1) = ((r.y.floor() as i32).max(self.clip.1), (r.bottom().ceil() as i32).min(self.clip.3));
        for y in y0..y1 {
            for x in x0..x1 {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let a = if solid.is_some_and(|s| s.has(fx, fy)) { 1.0 } else { f(fx, fy) };
                blend(&mut self.px[y as usize * W + x as usize], c, (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u32);
            }
        }
    }

    pub fn round(&mut self, r: Rect, rad: f32, c: Rgb) {
        self.shade(r, rad, c, 1.0);
    }

    pub fn shade(&mut self, r: Rect, rad: f32, c: Rgb, alpha: f32) {
        if r.w <= 0.0 || r.h <= 0.0 {
            return;
        }
        let rad = rad.min(r.w / 2.0).min(r.h / 2.0);
        let solid = (alpha >= 1.0).then(|| r.grow(-rad.max(1.0)));
        self.cover(r, |x, y| (0.5 - edge(r, rad, x, y)) * alpha, c, solid);
    }

    pub fn ring(&mut self, r: Rect, rad: f32, width: f32, c: Rgb) {
        self.cover(r, |x, y| {
            let d = edge(r, rad, x, y);
            (0.5 - d).min(d + width + 0.5)
        }, c, None);
    }

    /// Draws text with its baseline at `y`; returns where it ends.
    pub fn text(&mut self, x: f32, y: f32, size: f32, c: Rgb, s: &str) -> f32 {
        let mut pen = x;
        let clip = self.clip;
        let s = tr(s);
        for ch in s.chars().filter(|c| *c != RAW) {
            let g = self.fonts.glyph(ch, size);
            let (gx, gy) = (pen.round() as i32 + g.left, y.round() as i32 - g.top);
            for row in (clip.1 - gy).max(0)..g.h.min(clip.3 - gy) {
                for col in (clip.0 - gx).max(0)..g.w.min(clip.2 - gx) {
                    let a = g.cov[(row * g.w + col) as usize];
                    blend(&mut self.px[(gy + row) as usize * W + (gx + col) as usize], c, u32::from(a));
                }
            }
            pen += g.adv;
        }
        pen
    }

    /// Text centred on `y`, by the height of its capitals.
    pub fn label(&mut self, x: f32, y: f32, size: f32, c: Rgb, s: &str) -> f32 {
        self.text(x, y + size * 0.36, size, c, s)
    }
    pub fn label_right(&mut self, right: f32, y: f32, size: f32, c: Rgb, s: &str) -> f32 {
        let w = self.fonts.width(s, size);
        self.label(right - w, y, size, c, s);
        w
    }
    pub fn label_mid(&mut self, x: f32, y: f32, size: f32, c: Rgb, s: &str) {
        let w = self.fonts.width(s, size);
        self.label(x - w / 2.0, y, size, c, s);
    }

    /// A picture of `w` x `h` pixels, three bytes each (R, G, B), with its top left corner at (x, y).
    pub fn picture(&mut self, x: i32, y: i32, w: u32, h: u32, rgb: &[u8]) {
        let (w, h) = (w as i32, h as i32);
        if w <= 0 || h <= 0 || rgb.len() < w as usize * h as usize * 3 {
            return;
        }
        for row in (self.clip.1 - y).max(0)..h.min(self.clip.3 - y) {
            let from = &rgb[(row * w) as usize * 3..];
            let to = &mut self.px[(y + row) as usize * W..];
            for col in (self.clip.0 - x).max(0)..w.min(self.clip.2 - x) {
                let p = &from[col as usize * 3..col as usize * 3 + 3];
                to[(x + col) as usize] = 0xff00_0000 | u32::from(p[2]) << 16 | u32::from(p[1]) << 8 | u32::from(p[0]);
            }
        }
    }

    /// An outline of `M`, `L`, `C` and `Z` in a square of `unit`, drawn `size` wide.
    pub fn icon(&mut self, path: &'static str, unit: f32, x: f32, y: f32, size: f32, c: Rgb) {
        let n = size.ceil() as usize;
        let cov = self.icons.entry((path.as_ptr(), size.to_bits())).or_insert_with(|| {
            let mut m = Mask::new(n, n);
            let mut p = Pen { m: &mut m, sx: size / unit, sy: size / unit, ox: 0.0, oy: 0.0, start: (0.0, 0.0), at: (0.0, 0.0) };
            trace(path, &mut p);
            m.finish()
        });
        let (x, y) = (x.round() as i32, y.round() as i32);
        for (i, a) in cov.iter().enumerate() {
            let (px, py) = (x + (i % n) as i32, y + (i / n) as i32);
            if px >= self.clip.0 && px < self.clip.2 && py >= self.clip.1 && py < self.clip.3 {
                blend(&mut self.px[py as usize * W + px as usize], c, u32::from(*a));
            }
        }
    }
}

/// The distance to a rounded rectangle's edge; negative inside.
fn edge(r: Rect, rad: f32, x: f32, y: f32) -> f32 {
    let qx = (x - r.x - r.w / 2.0).abs() - r.w / 2.0 + rad;
    let qy = (y - r.y - r.h / 2.0).abs() - r.h / 2.0 + rad;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rad
}

fn trace(path: &str, p: &mut Pen) {
    use ttf_parser::OutlineBuilder as _;
    let mut words = path.split_whitespace().peekable();
    while let Some(op) = words.next() {
        let mut n = || words.next().and_then(|w| w.parse::<f32>().ok()).unwrap_or(0.0);
        match op {
            "M" => p.move_to(n(), n()),
            "L" => p.line_to(n(), n()),
            "C" => p.curve_to(n(), n(), n(), n(), n(), n()),
            _ => p.close(),
        }
    }
}

pub mod icons {
    pub const FOLDER: &str = "M 2 6.5 C 2 5.1 3.1 4 4.5 4 L 9 4 L 11.4 6.5 L 19.5 6.5 C 20.9 6.5 22 7.6 22 9 L 22 17.5 C 22 18.9 20.9 20 19.5 20 L 4.5 20 C 3.1 20 2 18.9 2 17.5 Z";
    pub const FILE: &str = "M 5 4 C 5 2.9 5.9 2 7 2 L 13 2 L 13 8 L 19 8 L 19 20 C 19 21.1 18.1 22 17 22 L 7 22 C 5.9 22 5 21.1 5 20 Z M 14.6 2.3 L 18.7 6.4 L 14.6 6.4 Z";
    pub const DRIVE: &str = "M 5.5 4 L 18.5 4 L 21.6 12.5 L 2.4 12.5 Z M 2 14 L 22 14 L 22 18 C 22 19.1 21.1 20 20 20 L 4 20 C 2.9 20 2 19.1 2 18 Z M 16.2 16 L 16.2 18 L 19 18 L 19 16 Z";
    pub const UP: &str = "M 12 3 L 20 11 L 14 11 L 14 21 L 10 21 L 10 11 L 4 11 Z";
    pub const DOWN: &str = "M 12 21 L 4 13 L 10 13 L 10 3 L 14 3 L 14 13 L 20 13 Z";
    pub const CHECK: &str = "M 9.4 18.2 L 3.6 12.4 L 5.8 10.2 L 9.4 13.8 L 18.2 5 L 20.4 7.2 Z";
    pub const PLUS: &str = "M 10.4 4 L 13.6 4 L 13.6 10.4 L 20 10.4 L 20 13.6 L 13.6 13.6 L 13.6 20 L 10.4 20 L 10.4 13.6 L 4 13.6 L 4 10.4 L 10.4 10.4 Z";
    pub const PLAY: &str = "M 6 3.5 L 20.5 12 L 6 20.5 Z";
    pub const SEARCH: &str = "M 10 2.5 C 14.1 2.5 17.5 5.9 17.5 10 C 17.5 11.6 17 13.1 16.1 14.3 L 21.8 20 L 20 21.8 L 14.3 16.1 C 13.1 17 11.6 17.5 10 17.5 C 5.9 17.5 2.5 14.1 2.5 10 C 2.5 5.9 5.9 2.5 10 2.5 Z M 10 5 C 7.2 5 5 7.2 5 10 C 5 12.8 7.2 15 10 15 C 12.8 15 15 12.8 15 10 C 15 7.2 12.8 5 10 5 Z";
    pub const CONSOLE: &str = "M 9 2 L 12 2 L 12 22 L 9 22 C 7.5 16 7.5 8 9 2 Z M 13 2 L 16 2 C 17.5 8 17.5 16 16 22 L 13 22 Z";
    /// ps5upload's mark (branding/mark.svg), in its own 256 units, and what is cut out of it.
    pub const LOGO: &str = "M 160 52 C 160 45 164 41 170 38 L 184 31 C 188 29 192 31 192 36 L 192 202 C 192 208 188 212 182 213 L 160 216 Z M 136 52 C 136 47 139 44 144 44 L 152 44 C 156 44 158 47 158 51 L 158 216 L 136 216 Z M 72 102 C 66 132 65 178 72 202 C 76 212 84 216 96 216 L 118 216 C 104 213 90 210 85 200 C 79 180 78 138 82 106 C 78 102 75 101 72 102 Z M 136 48 C 138 44 135 42 131 44 L 90 70 C 86 73 86 75 90 74 L 134 58 Z M 79 124 L 136 124 L 136 133 L 79 133 C 75 133 74 124 79 124 Z M 79 140 L 136 140 L 136 149 L 79 149 C 75 149 74 140 79 140 Z M 79 156 L 136 156 L 136 165 L 79 165 C 75 165 74 156 79 156 Z";
    pub const LOGO_CUT: &str = "M 160 124 L 192 118 L 192 123 L 160 129 Z M 160 140 L 192 134 L 192 139 L 160 145 Z M 160 156 L 192 150 L 192 155 L 160 161 Z M 141 58 L 153 58 L 153 61 L 141 61 Z M 141 66 L 153 66 L 153 69 L 141 69 Z M 141 74 L 153 74 L 153 77 L 141 77 Z M 145.5 90 L 148.5 90 L 148.5 114 L 145.5 114 Z M 142 184 L 152 184 L 152 189 L 142 189 Z M 142 194 L 152 194 L 152 199 L 142 199 Z";
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drawing_over_nothing_keeps_how_much_shows_through() {
        let mut p = 0;
        blend(&mut p, 0xff8000, 128);
        assert_eq!(p, 0x8000_4080);
        blend(&mut p, 0x000000, 255);
        assert_eq!(p, 0xff00_0000);
        blend(&mut p, 0xffffff, 100);
        assert_eq!(p >> 24, 255);
    }
    #[test]
    fn a_square_covers_itself() {
        let mut m = Mask::new(6, 6);
        let q = [(1.0, 1.0), (4.5, 1.0), (4.5, 4.0), (1.0, 4.0)];
        for i in 0..4 {
            m.line(q[i], q[(i + 1) % 4]);
        }
        let c = m.finish();
        let sum: f32 = c.iter().map(|v| f32::from(*v) / 255.0).sum();
        assert!((sum - 10.5).abs() < 0.05, "{sum}");
        assert_eq!((c[0], c[7], c[10], c[11]), (0, 255, 128, 0));
    }
    #[test]
    fn an_outline_past_the_edges_stays_inside() {
        let mut m = Mask::new(8, 8);
        for (a, b) in [((-3.0, -3.0), (12.0, -1.0)), ((12.0, -1.0), (9.0, 14.0)), ((9.0, 14.0), (-3.0, -3.0))] {
            m.line(a, b);
        }
        m.finish();
    }
}
