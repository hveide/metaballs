//! Drift: each blob follows a slow sum-of-sines path. There is no integration and
//! no state apart from the pointer offsets, so it is the cheapest motion model
//! and can never blow up or settle into a dead state.

use super::util::{clamp, idle_pointer, js_round, phase, zeroed, Offsets, Rng, MAX_BALLS, PHASE_SPAN};
use super::{Bounds, Sim, SimOut};
use crate::params::Params;
use crate::pointer::Pointer;

/// Sine terms per blob.
const TERMS: usize = 7;

pub struct DriftSim {
    out: SimOut,
    n: usize,
    t: f64,
    r: Vec<f32>,
    /// Frequency multipliers, `TERMS` per blob.
    f: Vec<f32>,
    /// Phases, `TERMS` per blob.
    ph: Vec<f32>,
    off: Offsets,
}

impl DriftSim {
    pub fn new() -> DriftSim {
        DriftSim {
            out: SimOut::with_capacity(MAX_BALLS),
            n: 0,
            t: 0.0,
            r: Vec::new(),
            f: Vec::new(),
            ph: Vec::new(),
            off: Offsets::default(),
        }
    }
}

impl Sim for DriftSim {
    fn reset(&mut self, p: &Params, b: Bounds) {
        let mut rnd = Rng::new(f64::from(p.seed) * 4391.0 + 5.0);
        let n = clamp(js_round(p.count), 1.0, (MAX_BALLS - 1) as f32) as usize;
        self.n = n;
        zeroed(&mut self.r, n);
        zeroed(&mut self.f, n * TERMS);
        zeroed(&mut self.ph, n * TERMS);
        for i in 0..n {
            self.r[i] = (p.size * (1.0 + (rnd.next_f32() - 0.5) * 1.3 * p.size_var)).max(0.07);
            for k in 0..TERMS {
                self.f[i * TERMS + k] = 0.45 + rnd.next_f32() * 1.2;
                self.ph[i * TERMS + k] = rnd.next_f32() * PHASE_SPAN;
            }
        }
        self.off.reset(n);
        self.t = f64::from(rnd.next_f32() * 100.0);
        self.step(0.0, p, b, &idle_pointer());
    }

    fn clear_interaction(&mut self, p: &Params, b: Bounds) {
        self.off.reset(self.n);
        self.step(0.0, p, b, &idle_pointer());
    }

    fn step(&mut self, dt: f32, p: &Params, b: Bounds, pointer: &Pointer) {
        self.t += f64::from(dt);
        let t = self.t * f64::from(p.drift_rate);
        let DriftSim { n, f, ph, out, off, r, .. } = self;
        let n = *n;
        for i in 0..n {
            let o = i * TERMS;
            let r = r[i];
            let span_x = (b.ax - r * 0.6).max(0.1) * p.drift_range;
            let span_y = (b.ay - r * 0.6).max(0.1) * p.drift_range;
            let wave = |k: usize, mul: f32| phase(t, f[o + k] * mul, ph[o + k]).sin() as f32;
            let bx = span_x * (0.62 * wave(0, 1.0) + 0.38 * wave(1, 1.7));
            let by = span_y * (0.62 * wave(2, 1.0) + 0.38 * wave(3, 1.7));
            let bz = p.depth * wave(4, 1.0);
            off.step(i, bx, by, pointer, dt);
            let y = by + off.oy[i];
            out.pos[i] = [bx + off.ox[i], y, bz, r * (1.0 + 0.08 * wave(5, 2.0))];
            // Hotter low down, with a slow personal drift so merged blobs show a gradient.
            let base = 0.5 - 0.35 * (y / b.ay) + 0.2 * wave(6, 1.0);
            out.heat[i] = clamp(base + off.heat[i], 0.0, 1.0);
        }
        out.n = n;
    }

    fn out(&self) -> &SimOut {
        &self.out
    }
}
