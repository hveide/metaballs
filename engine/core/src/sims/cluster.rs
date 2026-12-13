//! Cluster: one object in the middle of the screen. Satellites orbit a core on
//! their own tilted circles while their orbit radius breathes in and out, so
//! they keep sinking into the body and budding back out. Parametric, like Drift.

use super::util::{clamp, idle_pointer, js_round, phase, zeroed, Offsets, Rng, MAX_BALLS, PHASE_SPAN};
use super::{Bounds, Sim, SimOut};
use crate::params::Params;
use crate::pointer::Pointer;

pub struct ClusterSim {
    out: SimOut,
    n: usize,
    t: f64,
    has_core: bool,
    r: Vec<f32>,
    // Orbit plane of each satellite: two perpendicular unit vectors.
    u: Vec<[f32; 3]>,
    w: Vec<[f32; 3]>,
    /// Orbit speed and direction.
    om: Vec<f32>,
    /// Breathing rate.
    fr: Vec<f32>,
    /// Phases of the orbit, the breathing and the size pulse.
    ph: Vec<[f32; 3]>,
    /// One entry per satellite, then one for the core.
    off: Offsets,
}

impl ClusterSim {
    pub fn new() -> ClusterSim {
        ClusterSim {
            out: SimOut::with_capacity(MAX_BALLS),
            n: 0,
            t: 0.0,
            has_core: false,
            r: Vec::new(),
            u: Vec::new(),
            w: Vec::new(),
            om: Vec::new(),
            fr: Vec::new(),
            ph: Vec::new(),
            off: Offsets::default(),
        }
    }
}

/// Length of a vector, or 1 for a zero vector so it can be divided by.
fn length_or_one(v: [f32; 3]) -> f32 {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 0.0 {
        l
    } else {
        1.0
    }
}

impl Sim for ClusterSim {
    fn reset(&mut self, p: &Params, b: Bounds) {
        let mut rnd = Rng::new(f64::from(p.seed) * 6151.0 + 41.0);
        self.has_core = p.cluster_core > 0.05;
        let n = clamp(js_round(p.count), 1.0, (MAX_BALLS - 2) as f32) as usize;
        self.n = n;
        zeroed(&mut self.r, n);
        zeroed(&mut self.u, n);
        zeroed(&mut self.w, n);
        zeroed(&mut self.om, n);
        zeroed(&mut self.fr, n);
        zeroed(&mut self.ph, n);
        for i in 0..n {
            self.r[i] = (p.size * (0.75 + (rnd.next_f32() - 0.5) * 1.1 * p.size_var)).max(0.06);
            // Random orbit plane: two perpendicular unit vectors.
            let mut a = [0.0f32; 3];
            for c in &mut a {
                *c = rnd.next_f32() * 2.0 - 1.0;
            }
            let l = length_or_one(a);
            a = [a[0] / l, a[1] / l, a[2] / l];
            let mut v = [0.0f32; 3];
            for c in &mut v {
                *c = rnd.next_f32() * 2.0 - 1.0;
            }
            let d = a[0] * v[0] + a[1] * v[1] + a[2] * v[2];
            v = [v[0] - a[0] * d, v[1] - a[1] * d, v[2] - a[2] * d];
            let l = length_or_one(v);
            v = [v[0] / l, v[1] / l, v[2] / l];
            self.u[i] = a;
            self.w[i] = v;
            let speed = 0.4 + rnd.next_f32() * 1.2;
            self.om[i] = speed * if rnd.next_f32() < 0.5 { -1.0 } else { 1.0 };
            self.fr[i] = 0.25 + rnd.next_f32() * 0.6;
            for c in &mut self.ph[i] {
                *c = rnd.next_f32() * PHASE_SPAN;
            }
        }
        self.off.reset(n + 1);
        self.t = f64::from(rnd.next_f32() * 100.0);
        self.step(0.0, p, b, &idle_pointer());
    }

    fn clear_interaction(&mut self, p: &Params, b: Bounds) {
        self.off.reset(self.n + 1);
        self.step(0.0, p, b, &idle_pointer());
    }

    fn step(&mut self, dt: f32, p: &Params, b: Bounds, pointer: &Pointer) {
        self.t += f64::from(dt);
        let t = self.t;
        let ClusterSim { n, u, w, out, off, r, om, fr, ph, has_core, .. } = self;
        let n = *n;
        let rc = p.cluster_radius * b.ax.min(b.ay).min(1.0);
        let cx = 0.1 * b.ax * (t * 0.05).sin() as f32;
        let cy = 0.1 * b.ay * (t * 0.043 + 1.0).sin() as f32;
        let mut k = 0;
        if *has_core {
            off.step(n, cx, cy, pointer, dt);
            let size = p.size * 1.5 * p.cluster_core * (1.0 + 0.04 * (t * 0.3).sin() as f32);
            out.pos[0] = [cx + off.ox[n], cy + off.oy[n], 0.0, size];
            out.heat[0] = clamp(0.9 + off.heat[n], 0.0, 1.0);
            k = 1;
        }
        for i in 0..n {
            let (sin, cos) = phase(t, om[i] * p.cluster_spin, ph[i][0]).sin_cos();
            let breathe = 0.5 + 0.5 * phase(t, fr[i] * p.cluster_spin * 2.0, ph[i][1]).sin() as f32;
            let rho = rc * (0.4 + 0.6 * breathe);
            let c = cos as f32 * rho;
            let s = sin as f32 * rho;
            let bx = cx + u[i][0] * c + w[i][0] * s;
            let by = cy + u[i][1] * c + w[i][1] * s;
            let bz = u[i][2] * c + w[i][2] * s;
            off.step(i, bx, by, pointer, dt);
            let size = r[i] * (1.0 + 0.06 * phase(t, 0.4, ph[i][2]).sin() as f32);
            out.pos[k] = [bx + off.ox[i], by + off.oy[i], bz, size];
            // Hot inside, cool at the tips.
            out.heat[k] = clamp(1.0 - breathe * 0.9 + off.heat[i], 0.0, 1.0);
            k += 1;
        }
        out.n = k;
    }

    fn out(&self) -> &SimOut {
        &self.out
    }
}
