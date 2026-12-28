//! The way into Remote Play: a portal that turns while the PS5 is getting ready, clears to show
//! the game behind it, and then opens until the game fills the screen. After an idea of Sony's
//! handheld; the drawing is our own.
use crate::gfx::{H, W};

/// How long opening and closing take, in ms. Unhurried: the game clears in the ring for most of
/// a second before the ring starts to grow.
pub const OPEN: f32 = 2200.0;
pub const CLOSE: f32 = 1300.0;
/// How long the portal turns at least before it opens, in ms: a PS5 that answers at once does
/// not make it flash by.
pub const SWIRL: u64 = 2500;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scene {
    Connecting,
    /// 0 to 1.
    Opening(f32),
    Closing(f32),
}

const CX: f32 = W as f32 / 2.0;
const CY: f32 = 290.0;
const REST: f32 = 170.0;
/// Past the corners.
const FULL: f32 = 800.0;
/// Around the ring: how far it shines outwards and inwards.
const OUT: f32 = 60.0;
const IN: f32 = 26.0;
/// Half the size of the table of directions.
const N: i32 = 240;
const TURN: usize = 1024;

pub struct Portal {
    back: Vec<u32>,
    /// For each pixel around the middle: its direction (of TURN) and the logarithm of its distance.
    polar: Vec<(u16, u16)>,
    sin: Vec<f32>,
    /// From dark to bright.
    ramp: Vec<[f32; 3]>,
}

/// Starts gently and arrives gently: the ring neither jumps off nor rushes out of the screen.
fn ease(q: f32) -> f32 {
    q * q * (3.0 - 2.0 * q)
}

/// Where the ring is, how clear the inside is, and how strongly it shines.
fn shape(s: Scene) -> (f32, f32, f32, f32) {
    let to = |q: f32| (REST + (FULL - REST) * q, CY + (H as f32 / 2.0 - CY) * q.min(1.0));
    match s {
        Scene::Connecting => (REST, CY, 0.0, 1.0),
        Scene::Opening(p) if p < 0.4 => (REST, CY, p / 0.4, 1.0),
        Scene::Opening(p) => {
            let q = (p.min(1.0) - 0.4) / 0.6;
            let (r, y) = to(ease(q));
            (r, y, 1.0, 1.0 - q * 0.5)
        }
        Scene::Closing(p) if p < 0.6 => {
            let q = 1.0 - p / 0.6;
            let (r, y) = to(ease(q));
            (r, y, 1.0, 1.0 - q * 0.5)
        }
        Scene::Closing(p) => (REST, CY, (1.0 - p.min(1.0)) / 0.4, 1.0),
    }
}

impl Portal {
    pub fn new() -> Self {
        use std::f32::consts::TAU;
        let mut back = Vec::with_capacity(W * H);
        let mut seed = 1u32;
        for y in 0..H {
            for x in 0..W {
                let d = ((x as f32 - CX).hypot(y as f32 - CY) / 700.0).min(1.0);
                let l = (1.0 - d) * (1.0 - d);
                // A little noise, or the slow change of colour shows steps.
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let n = (seed >> 24) as f32 / 256.0;
                let c = |lo: f32, hi: f32| (lo + (hi - lo) * l + n) as u32;
                back.push(0xff00_0000 | c(16.0, 58.0) << 16 | c(7.0, 24.0) << 8 | c(5.0, 14.0));
            }
        }
        let mut polar = Vec::with_capacity((4 * N * N) as usize);
        for y in -N..N {
            for x in -N..N {
                let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
                let a = (y.atan2(x) / TAU).rem_euclid(1.0) * TURN as f32;
                polar.push((a as u16, (x.hypot(y).ln() * 2048.0) as u16));
            }
        }
        let stops = [(0.0, [5.0, 8.0, 26.0]), (0.35, [14.0, 46.0, 150.0]), (0.65, [36.0, 120.0, 250.0]), (0.88, [140.0, 212.0, 255.0]), (1.0, [240.0, 250.0, 255.0])];
        let ramp = (0..256).map(|i| {
            let v = i as f32 / 255.0;
            let k = (1..stops.len()).find(|k| v <= stops[*k].0).unwrap_or(stops.len() - 1);
            let ((a, ca), (b, cb)) = (stops[k - 1], stops[k]);
            let f = (v - a) / (b - a);
            std::array::from_fn(|i| ca[i] + (cb[i] - ca[i]) * f)
        });
        Portal { back, polar, sin: (0..TURN).map(|i| (i as f32 / TURN as f32 * TAU).sin()).collect(), ramp: ramp.collect() }
    }

    /// Draws the whole screen; where the game is to be seen, nothing. `t` in seconds.
    pub fn draw(&self, px: &mut [u32], s: Scene, t: f32) {
        let (r, cy, clear, shine) = shape(s);
        // The screen has whole pixels: so has the middle.
        let (cx, cy) = (CX as i32, cy.round() as i32);
        let turn = |per_s: f32| (t * per_s * TURN as f32 / std::f32::consts::TAU) as i64 as usize;
        let (t1, t2, t3, t4) = (turn(2.2), turn(3.4), turn(1.2), turn(2.8));
        let sin = |i: usize| self.sin[i % TURN];
        let (inner, outer) = ((r - IN).max(0.0), r + OUT);
        for (y, row) in px.chunks_exact_mut(W).enumerate().take(H) {
            let back = &self.back[y * W..][..W];
            let dy = y as i32 - cy;
            let fy = dy as f32 + 0.5;
            let half = |r: f32| if fy.abs() < r { (r * r - fy * fy).sqrt() as i32 } else { 0 };
            let (o, i) = (half(outer), if clear >= 1.0 { half(inner) } else { 0 });
            let (x0, x1) = ((cx - o).clamp(0, W as i32) as usize, (cx + o).clamp(0, W as i32) as usize);
            let (h0, h1) = ((cx - i).clamp(0, W as i32) as usize, (cx + i).clamp(0, W as i32) as usize);
            row[..x0].copy_from_slice(&back[..x0]);
            row[x1..].copy_from_slice(&back[x1..]);
            if x0 >= x1 {
                continue;
            }
            row[h0..h1].fill(0);
            for x in (x0..h0.max(x0)).chain(h1.max(x0)..x1) {
                let dx = x as i32 - cx;
                let fx = dx as f32 + 0.5;
                let d = (fx * fx + fy * fy).sqrt();
                let near = dx >= -N && dx < N && dy >= -N && dy < N;
                let (a, l) = if near { self.polar[((dy + N) * 2 * N + dx + N) as usize] } else { (0, 0) };
                let (a, l) = (usize::from(a), usize::from(l));
                // The ring breathes a little, but only while it is small.
                let edge = if near && r <= REST { d - r + 2.5 * sin(a * 3 + t3) + 1.5 * sin(a * 5 + TURN * 64 - t1 % TURN) } else { d - r };
                let (mut c, mut alpha);
                if edge < 0.0 {
                    if clear >= 1.0 {
                        (c, alpha) = ([0.0; 3], 0.0);
                    } else {
                        // Arms that wind inwards: a direction plus a multiple of the logarithm of the distance.
                        let s1 = sin(a * 3 + l * 1100 / 2048 + t1);
                        let s2 = sin(a * 5 + l * 1700 / 2048 + t2);
                        let s3 = sin(a * 2 + l * 600 / 2048 + t3);
                        let v = 0.5 + 0.27 * s1 + 0.15 * s2 + 0.08 * s3;
                        let far = (d / r).min(1.0);
                        let light = (v * v * (0.35 + 0.75 * far * far) + (1.0 - far * 3.5).max(0.0) * 0.5).clamp(0.0, 1.0);
                        c = self.ramp[(light * 255.0) as usize];
                        alpha = (1.0 + v - 2.0 * clear).clamp(0.0, 1.0);
                        // The ring's edge is smooth: the inside begins as what is outside.
                        let rim = (1.0 + edge / 1.5).max(0.0) * (1.0 - clear);
                        if rim > 0.0 {
                            alpha = alpha.max(rim);
                            for (i, c) in c.iter_mut().enumerate() {
                                *c += ((back[x] >> (8 * i) & 255) as f32 - *c) * rim;
                            }
                        }
                    }
                } else {
                    let p = back[x];
                    c = [(p & 255) as f32, (p >> 8 & 255) as f32, (p >> 16 & 255) as f32];
                    alpha = if clear > 0.0 { edge.min(1.0) } else { 1.0 };
                }
                c = c.map(|v| v * alpha);
                let reach = if edge < 0.0 { 1.0 + edge / IN } else { 1.0 - edge / OUT };
                if reach > 0.0 {
                    let along = if near { 0.78 + 0.22 * sin(a * 2 + TURN * 64 - t4 % TURN) } else { 0.8 };
                    let core = (1.0 - edge.abs() / 3.5).max(0.0);
                    let g = (reach * reach * reach * 0.6 * along + core * along) * shine;
                    for (c, add) in c.iter_mut().zip([110.0, 190.0, 255.0]) {
                        *c = (*c + add * g).min(255.0);
                    }
                    alpha = alpha.max(g.min(1.0));
                }
                // Colours never brighter than how much they cover: the screen expects that.
                let a = (alpha * 255.0 + 0.5) as u32;
                let [cr, cg, cb] = c.map(|v| (v as u32).min(a));
                row[x] = a << 24 | cb << 16 | cg << 8 | cr;
            }
        }
    }

    /// Specks drawn into the ring: place, size and strength.
    pub fn specks(t: f32) -> impl Iterator<Item = (f32, f32, f32, f32)> {
        (0..30).map(move |i| {
            let i = i as f32;
            let p = (t * (0.16 + (i * 0.37).fract() * 0.12) + i * 0.618).fract();
            let d = REST + 8.0 + (1.0 - p) * (1.0 - p) * 300.0;
            let a = (i * 0.754).fract() * std::f32::consts::TAU + p * 2.6;
            (CX + a.cos() * d, CY + a.sin() * d * 0.86, 1.6 + (i * 0.73).fract() * 2.4, (p * std::f32::consts::PI).sin() * 0.75)
        })
    }
}

impl Default for Portal {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn alpha(px: &[u32], x: usize, y: usize) -> u32 {
        px[y * W + x] >> 24
    }
    #[test]
    fn it_hides_the_game_until_it_opens() {
        let p = Portal::new();
        let mut px = vec![0; W * H];
        for t in [0.0, 1.7, 3600.0 * 24.0] {
            for s in [Scene::Connecting, Scene::Opening(0.0), Scene::Closing(1.0)] {
                p.draw(&mut px, s, t);
                assert!(px.iter().all(|p| p >> 24 == 255), "{s:?}");
            }
        }
        p.draw(&mut px, Scene::Opening(0.42), 1.0);
        assert_eq!((alpha(&px, 640, 290), alpha(&px, 5, 5)), (0, 255), "the game shows in the portal only");
        for s in [Scene::Opening(1.0), Scene::Closing(0.0)] {
            p.draw(&mut px, s, 1.0);
            assert!(px.iter().all(|p| *p == 0), "{s:?}");
        }
    }
    #[test]
    fn colours_never_exceed_what_they_cover() {
        let p = Portal::new();
        let mut px = vec![0; W * H];
        for i in 0..=20 {
            for s in [Scene::Opening(i as f32 / 20.0), Scene::Closing(i as f32 / 20.0)] {
                p.draw(&mut px, s, 0.3 * i as f32);
                assert!(px.iter().all(|p| p.to_le_bytes()[..3].iter().all(|c| u32::from(*c) <= p >> 24)), "{s:?}");
            }
        }
    }
}
