//! The far layer: one to three massive blobs that drift very slowly behind
//! everything else. Their paths are sums of sines, so there is no state to
//! integrate and nothing to go unstable; the cost is a dozen sin() per frame.

use super::util::{phase, Rng};
use super::Bounds;
use crate::params::Params;
use std::f32::consts::TAU;

pub const MAX_BACK: usize = 3;
/// Sine terms per blob.
const TERMS: usize = 8;

pub struct Backdrop {
    /// x, y, radius, heat. Only the first `n` entries are current.
    pub out: [[f32; 4]; MAX_BACK],
    pub n: usize,
    t: f64,
    /// The seed the tables below were made for; -1 before the first update.
    seed: f32,
    ph: [f32; MAX_BACK * TERMS],
    fr: [f32; MAX_BACK * TERMS],
    sz: [f32; MAX_BACK],
}

impl Default for Backdrop {
    fn default() -> Self {
        Backdrop {
            out: [[0.0; 4]; MAX_BACK],
            n: 0,
            t: 0.0,
            seed: -1.0,
            ph: [0.0; MAX_BACK * TERMS],
            fr: [0.0; MAX_BACK * TERMS],
            sz: [0.0; MAX_BACK],
        }
    }
}

impl Backdrop {
    fn reseed(&mut self, seed: f32) {
        let mut rnd = Rng::new(f64::from(seed) * 977.0 + 13.0);
        for i in 0..MAX_BACK * TERMS {
            self.ph[i] = rnd.next_f32() * TAU;
            // Periods between about 80 and 170 seconds at speed 1.
            self.fr[i] = TAU / (80.0 + rnd.next_f32() * 90.0);
        }
        for s in &mut self.sz {
            *s = 1.0 - 0.28 * rnd.next_f32();
        }
        self.sz[0] = 1.0;
        self.seed = seed;
    }

    pub fn advance(&mut self, dt: f32, p: &Params) {
        self.t += f64::from(dt) * f64::from(p.back_speed);
    }

    /// Positions for the current time. `b` is the view's half extents.
    pub fn update(&mut self, p: &Params, b: Bounds) {
        if self.seed != p.seed {
            self.reseed(p.seed);
        }
        let n = (p.back_count as i32).clamp(0, MAX_BACK as i32) as usize;
        self.n = n;
        let t = self.t;
        let wide = b.ax >= b.ay;
        let (long, short) = if wide { (b.ax, b.ay) } else { (b.ay, b.ax) };
        let Backdrop { ph, fr, out, sz, .. } = self;
        // Neighbors sit a little more than two radii apart along the long side of
        // the screen, and each wanders far enough to merge with the next one now
        // and then, and far enough across the short side to hang partly off screen.
        let spacing = (long * if n > 2 { 0.72 } else { 1.16 }).min(1.8 * p.back_size + 0.2 * long);
        let reach = if n > 1 { (long * 0.6) / n as f32 } else { long * 0.4 };
        for i in 0..n {
            let j = i * TERMS;
            let wave = |k: usize, mul: f32| phase(t, fr[j + k] * mul, ph[j + k]).sin() as f32;
            let home = (i as f32 - (n as f32 - 1.0) / 2.0) * spacing;
            let u = home + reach * (0.7 * wave(0, 1.0) + 0.3 * wave(1, 1.7));
            let v = short * (0.4 * wave(2, 1.0) + 0.16 * wave(3, 1.6));
            let (x, y) = if wide { (u, v) } else { (v, u) };
            let size = p.back_size * sz[i] * (1.0 + 0.06 * wave(4, 2.0));
            // Each blob keeps its own color temperature and swings slowly around it,
            // so two giants are never the same color for long.
            let base = if n > 1 { 0.22 + 0.56 * (i as f32 / (n as f32 - 1.0)) } else { 0.45 };
            out[i] = [x, y, size, base + 0.22 * wave(5, 1.3)];
        }
    }
}
