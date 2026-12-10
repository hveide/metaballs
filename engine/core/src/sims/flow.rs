//! Curl flow: blobs are carried by a divergence-free velocity field built from a
//! few slowly shifting sine modes of a stream function. The stream function is
//! windowed to zero at the edges, so the flow runs along the walls and never
//! through them. Gives lazy swirls and eddies.

use super::util::{burst_kick, clamp, js_round, phase, pointer_force, zeroed, Rng, MAX_BALLS, PHASE_SPAN};
use super::{Bounds, Sim, SimOut};
use crate::params::Params;
use crate::pointer::Pointer;

const MODES: usize = 5;

pub struct FlowSim {
    out: SimOut,
    n: usize,
    t: f64,
    x: Vec<f32>,
    y: Vec<f32>,
    z: Vec<f32>,
    vx: Vec<f32>,
    vy: Vec<f32>,
    r: Vec<f32>,
    temp: Vec<f32>,
    ph: Vec<f32>,
    // Stream function modes: wave vector, angular speed and phase.
    kx: [f32; MODES],
    ky: [f32; MODES],
    w: [f32; MODES],
    mp: [f32; MODES],
}

impl FlowSim {
    pub fn new() -> FlowSim {
        FlowSim {
            out: SimOut::with_capacity(MAX_BALLS),
            n: 0,
            t: 0.0,
            x: Vec::new(),
            y: Vec::new(),
            z: Vec::new(),
            vx: Vec::new(),
            vy: Vec::new(),
            r: Vec::new(),
            temp: Vec::new(),
            ph: Vec::new(),
            kx: [0.0; MODES],
            ky: [0.0; MODES],
            w: [0.0; MODES],
            mp: [0.0; MODES],
        }
    }

    fn write(&mut self) {
        let out = &mut self.out;
        for i in 0..self.n {
            out.pos[i] = [self.x[i], self.y[i], self.z[i], self.r[i]];
            out.heat[i] = self.temp[i];
        }
        out.n = self.n;
    }
}

impl Sim for FlowSim {
    fn reset(&mut self, p: &Params, b: Bounds) {
        let mut rnd = Rng::new(f64::from(p.seed) * 2713.0 + 29.0);
        let n = clamp(js_round(p.count), 1.0, (MAX_BALLS - 1) as f32) as usize;
        self.n = n;
        for v in [&mut self.x, &mut self.y, &mut self.z, &mut self.vx, &mut self.vy, &mut self.r, &mut self.temp, &mut self.ph] {
            zeroed(v, n);
        }
        for i in 0..n {
            self.r[i] = (p.size * (1.0 + (rnd.next_f32() - 0.5) * 1.3 * p.size_var)).max(0.07);
            self.x[i] = (rnd.next_f32() * 2.0 - 1.0) * b.ax * 0.8;
            self.y[i] = (rnd.next_f32() * 2.0 - 1.0) * b.ay * 0.8;
            self.temp[i] = rnd.next_f32();
            self.ph[i] = rnd.next_f32() * PHASE_SPAN;
        }
        // Unit-scale modes; scale and speed are applied live so the sliders respond.
        for m in 0..MODES {
            let a = rnd.next_f32() * PHASE_SPAN;
            let k = 0.8 + rnd.next_f32() * 1.1;
            self.kx[m] = a.cos() * k;
            self.ky[m] = a.sin() * k;
            self.w[m] = (rnd.next_f32() - 0.5) * 0.5;
            self.mp[m] = rnd.next_f32() * PHASE_SPAN;
        }
        self.t = f64::from(rnd.next_f32() * 50.0);
        self.write();
    }

    fn step(&mut self, dt: f32, p: &Params, b: Bounds, pointer: &Pointer) {
        self.t += f64::from(dt);
        let t = self.t;
        let FlowSim { n, x, y, z, vx, vy, r, temp, ph, kx, ky, w, mp, .. } = self;
        let n = *n;
        let ex = b.ax * 1.05;
        let ey = b.ay * 1.05;
        let follow = 1.0 - (-3.0 * dt).exp();

        for i in 0..n {
            // psi and its gradient
            let (mut psi, mut px, mut py) = (0.0f32, 0.0f32, 0.0f32);
            for m in 0..MODES {
                let mx = kx[m] * p.flow_scale;
                let my = ky[m] * p.flow_scale;
                let (sin, cos) = phase(t, w[m], mx * x[i] + my * y[i] + mp[m]).sin_cos();
                let amp = p.flow_speed / (mx.hypot(my) * 1.6);
                psi += amp * sin as f32;
                let c = amp * cos as f32;
                px += c * mx;
                py += c * my;
            }
            let xn = x[i] / ex;
            let yn = y[i] / ey;
            let wx = 1.0 - xn * xn;
            let wy = 1.0 - yn * yn;
            let win = wx * wy;
            let win_x = ((-2.0 * xn) / ex) * wy;
            let win_y = wx * ((-2.0 * yn) / ey);
            // velocity = curl(psi * window)
            let fu = py * win + psi * win_y;
            let fv = -(px * win + psi * win_x);

            let f = pointer_force(pointer, x[i], y[i]);
            let k = burst_kick(pointer, x[i], y[i]);
            vx[i] += (fu - vx[i]) * follow + (f.ax + pointer.gx * pointer.tilt_amt * 0.4) * dt + k.vx;
            vy[i] += (fv - vy[i]) * follow + (f.ay + (pointer.gy + 1.0) * pointer.tilt_amt * 0.4) * dt + k.vy;

            // Keep blobs on screen even if a force shoves them at a wall.
            let lx = b.ax - r[i] * 0.3;
            let ly = b.ay - r[i] * 0.3;
            if x[i] > lx {
                vx[i] -= (x[i] - lx) * 6.0 * dt;
            } else if x[i] < -lx {
                vx[i] -= (x[i] + lx) * 6.0 * dt;
            }
            if y[i] > ly {
                vy[i] -= (y[i] - ly) * 6.0 * dt;
            } else if y[i] < -ly {
                vy[i] -= (y[i] + ly) * 6.0 * dt;
            }

            let target = 0.5 - 0.45 * (y[i] / b.ay);
            temp[i] = clamp(temp[i] + (target - temp[i]) * 0.25 * dt + f.heat * dt, 0.0, 1.0);
            z[i] = p.depth * phase(t, 0.11, ph[i]).sin() as f32;
        }

        // Mild separation so blobs overlap and merge without stacking into one.
        for i in 0..n {
            for j in i + 1..n {
                let dx = x[j] - x[i];
                let dy = y[j] - y[i];
                let d0 = (r[i] + r[j]) * 0.7;
                let d2 = dx * dx + dy * dy;
                if d2 >= d0 * d0 {
                    continue;
                }
                let d = d2.sqrt() + 1e-5;
                let f = ((d0 - d) / d0) * 1.5 * dt;
                vx[i] -= (dx / d) * f;
                vy[i] -= (dy / d) * f;
                vx[j] += (dx / d) * f;
                vy[j] += (dy / d) * f;
            }
        }

        for i in 0..n {
            x[i] += vx[i] * dt;
            y[i] += vy[i] * dt;
        }
        self.write();
    }

    fn out(&self) -> &SimOut {
        &self.out
    }
}
