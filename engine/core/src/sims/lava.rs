//! Lava lamp: thermal convection. Every blob carries a temperature. It heats up
//! at the bottom, becomes buoyant and rises, cools at the top and sinks again.
//! A blob keeps heating until it has reached the top and keeps cooling until it
//! has reached the bottom (thermal hysteresis). Without that, every blob drifts
//! to the height where it is neutral and the lamp goes still.
//! Blobs are lightly sticky, exchange heat on contact, and an optional pool of
//! fixed mounds sits along the bottom edge for blobs to pinch off from.

use super::util::{burst_kick, clamp, js_round, phase, pointer_force, zeroed, Rng, MAX_BALLS, PHASE_SPAN};
use super::{Bounds, Sim, SimOut};
use crate::params::Params;
use crate::pointer::Pointer;

pub struct LavaSim {
    out: SimOut,
    n: usize,
    pool_n: usize,
    t: f64,
    x: Vec<f32>,
    y: Vec<f32>,
    z: Vec<f32>,
    vx: Vec<f32>,
    vy: Vec<f32>,
    vz: Vec<f32>,
    r: Vec<f32>,
    temp: Vec<f32>,
    ph: Vec<f32>,
    fr: Vec<f32>,
    /// Personal thermal rate.
    tr: Vec<f32>,
    /// +1 heating, -1 cooling.
    dir: Vec<i8>,
    /// How close to an end a blob must get before it turns.
    trig: Vec<f32>,
    /// Seconds left to rest at that end before turning.
    hold: Vec<f32>,
    rnd: Rng,
    // The pool: position along the bottom edge, radius and phase of each mound.
    px: Vec<f32>,
    pr: Vec<f32>,
    pp: Vec<f32>,
}

impl LavaSim {
    pub fn new() -> LavaSim {
        LavaSim {
            out: SimOut::with_capacity(MAX_BALLS),
            n: 0,
            pool_n: 0,
            t: 0.0,
            x: Vec::new(),
            y: Vec::new(),
            z: Vec::new(),
            vx: Vec::new(),
            vy: Vec::new(),
            vz: Vec::new(),
            r: Vec::new(),
            temp: Vec::new(),
            ph: Vec::new(),
            fr: Vec::new(),
            tr: Vec::new(),
            dir: Vec::new(),
            trig: Vec::new(),
            hold: Vec::new(),
            rnd: Rng::new(0.0),
            px: Vec::new(),
            pr: Vec::new(),
            pp: Vec::new(),
        }
    }

    fn write(&mut self, b: Bounds) {
        let n = self.n;
        let out = &mut self.out;
        for i in 0..n {
            let temp = clamp(self.temp[i], 0.0, 1.0);
            // Hot wax expands.
            out.pos[i] = [self.x[i], self.y[i], self.z[i], self.r[i] * (1.0 + 0.12 * (temp - 0.5))];
            out.heat[i] = temp;
        }
        for j in 0..self.pool_n {
            let k = n + j;
            let r = self.pr[j] * (1.0 + 0.05 * phase(self.t, 0.21, self.pp[j]).sin() as f32);
            let x = self.px[j] + 0.06 * phase(self.t, 0.13, self.pp[j] * 2.0).sin() as f32;
            out.pos[k] = [x, -b.ay - r * 0.35, 0.0, r];
            out.heat[k] = 0.95;
        }
        out.n = n + self.pool_n;
    }
}

impl Sim for LavaSim {
    fn reset(&mut self, p: &Params, b: Bounds) {
        let mut rnd = Rng::new(f64::from(p.seed) * 7919.0 + 13.0);
        // One mound per 0.8 units of width. Worked out in f64 like the lab: a
        // portrait screen (ax = 1) lands exactly on 2.5, which has to round up
        // to 3 there and here.
        let pool_n = if p.pool > 0.01 { clamp((f64::from(b.ax) * 2.0 / 0.8 + 0.5).floor(), 2.0, 5.0) as usize } else { 0 };
        let n = clamp(js_round(p.count), 1.0, (MAX_BALLS - 1 - pool_n) as f32) as usize;
        self.n = n;
        self.pool_n = pool_n;
        for v in [
            &mut self.x,
            &mut self.y,
            &mut self.z,
            &mut self.vx,
            &mut self.vy,
            &mut self.vz,
            &mut self.r,
            &mut self.temp,
            &mut self.ph,
            &mut self.fr,
            &mut self.tr,
            &mut self.trig,
            &mut self.hold,
        ] {
            zeroed(v, n);
        }
        zeroed(&mut self.dir, n);
        for i in 0..n {
            self.r[i] = (p.size * (1.0 + (rnd.next_f32() - 0.5) * 1.3 * p.size_var)).max(0.07);
            self.x[i] = (rnd.next_f32() * 2.0 - 1.0) * b.ax * 0.8;
            self.y[i] = (rnd.next_f32() * 2.0 - 1.0) * b.ay * 0.85;
            self.z[i] = (rnd.next_f32() * 2.0 - 1.0) * p.depth;
            self.temp[i] = rnd.next_f32();
            self.ph[i] = rnd.next_f32() * PHASE_SPAN;
            self.fr[i] = 0.12 + rnd.next_f32() * 0.3;
            // Personal thermal rate, keeps cycles out of step.
            self.tr[i] = 0.6 + rnd.next_f32() * 0.9;
            self.dir[i] = if self.temp[i] > 0.5 { 1 } else { -1 };
            self.trig[i] = 0.08 + rnd.next_f32() * 0.12;
            self.hold[i] = rnd.next_f32() * 8.0;
        }
        zeroed(&mut self.px, pool_n);
        zeroed(&mut self.pr, pool_n);
        zeroed(&mut self.pp, pool_n);
        for j in 0..pool_n {
            self.px[j] = -b.ax + ((j as f32 + 0.5 + (rnd.next_f32() - 0.5) * 0.4) / pool_n as f32) * 2.0 * b.ax;
            self.pr[j] = (0.36 + rnd.next_f32() * 0.14) * (0.5 + 0.5 * p.pool) * (p.size / 0.26).sqrt();
            self.pp[j] = rnd.next_f32() * PHASE_SPAN;
        }
        self.rnd = rnd;
        self.t = 0.0;
        self.write(b);
    }

    fn step(&mut self, dt: f32, p: &Params, b: Bounds, pointer: &Pointer) {
        self.t += f64::from(dt);
        let t = self.t;
        let LavaSim { n, x, y, z, vx, vy, vz, r, temp, ph, fr, tr, dir, trig, hold, rnd, .. } = self;
        let n = *n;
        // "Up" is opposite to gravity, so tilting the device steers the convection.
        let ux = -pointer.gx;
        let uy = -pointer.gy;
        let damp = (-p.drag * dt).exp();

        for i in 0..n {
            let h = (x[i] * ux) / b.ax + (y[i] * uy) / b.ay;
            let yb = clamp(h * 0.5 + 0.5, 0.0, 1.0);
            // Arrived at an end: rest there for a random while, then turn around.
            // The random rest is what stops the blobs falling into step and
            // traveling as one mass.
            let arrived = (dir[i] < 0 && yb < trig[i]) || (dir[i] > 0 && yb > 1.0 - trig[i]);
            if arrived {
                hold[i] -= dt;
                if hold[i] <= 0.0 {
                    dir[i] = -dir[i];
                    hold[i] = 1.0 + rnd.next_f32() * 9.0;
                }
            }
            // Big blobs change temperature slowly.
            let inertia = (0.26 / r[i]) * tr[i];
            let f = pointer_force(pointer, x[i], y[i]);
            if dir[i] > 0 {
                temp[i] += p.heat_rate * (0.94 - temp[i]) * inertia * dt;
            } else {
                temp[i] += p.cool_rate * (0.06 - temp[i]) * inertia * dt;
            }
            temp[i] = clamp(temp[i] + f.heat * dt, 0.0, 1.15);
            // A warm touch sends it up.
            if f.heat > 0.0 && temp[i] > 0.62 {
                dir[i] = 1;
            }
            let lift = p.buoyancy * (temp[i] - 0.5) * 2.0;
            let mut ax = ux * lift + f.ax + p.wander * phase(t, fr[i], ph[i]).sin() as f32;
            let mut ay = uy * lift + f.ay + p.wander * 0.3 * phase(t, fr[i] * 0.7, ph[i] * 1.7).sin() as f32;
            let mut az = p.wander * 0.6 * phase(t, fr[i] * 0.8, ph[i] * 2.3).cos() as f32 - z[i] * 0.4;

            // Soft walls. Blobs may sit partly past the edges, like wax against glass.
            let lx = b.ax - r[i] * 0.35;
            if x[i] > lx {
                ax -= (x[i] - lx) * 6.0;
            } else if x[i] < -lx {
                ax -= (x[i] + lx) * 6.0;
            }
            let ly = b.ay + r[i] * 0.25;
            if y[i] > ly {
                ay -= (y[i] - ly) * 8.0;
            } else if y[i] < -ly {
                ay -= (y[i] + ly) * 8.0;
            }
            if z[i] > p.depth {
                az -= (z[i] - p.depth) * 6.0;
            } else if z[i] < -p.depth {
                az -= (z[i] + p.depth) * 6.0;
            }

            let k = burst_kick(pointer, x[i], y[i]);
            vx[i] = (vx[i] + ax * dt + k.vx) * damp;
            vy[i] = (vy[i] + ay * dt + k.vy) * damp;
            vz[i] = (vz[i] + az * dt) * damp;
        }

        // Pairs: push apart once they overlap, pull together a little when just
        // apart (that is what makes them neck and string), and share heat. Blobs
        // that only touch already look fused, because the renderer blends them.
        for i in 0..n {
            for j in i + 1..n {
                let dx = x[j] - x[i];
                let dy = y[j] - y[i];
                let dz = z[j] - z[i];
                let rr = r[i] + r[j];
                let reach = rr * 1.5;
                let d2 = dx * dx + dy * dy + dz * dz;
                if d2 >= reach * reach {
                    continue;
                }
                let d = d2.sqrt() + 1e-5;
                let d0 = rr * 0.95;
                let f = if d < d0 {
                    -((d0 - d) / d0) * 3.0
                } else {
                    let s = (d - d0) / (reach - d0);
                    p.cohesion * s * (1.0 - s)
                };
                let mi = r[i] * r[i] * r[i];
                let mj = r[j] * r[j] * r[j];
                let wi = (2.0 * mj) / (mi + mj);
                let wj = (2.0 * mi) / (mi + mj);
                let nx = dx / d;
                let ny = dy / d;
                let nz = dz / d;
                vx[i] += nx * f * wi * dt;
                vy[i] += ny * f * wi * dt;
                vz[i] += nz * f * wi * dt;
                vx[j] -= nx * f * wj * dt;
                vy[j] -= ny * f * wj * dt;
                vz[j] -= nz * f * wj * dt;
                let c = 0.1 * dt * (1.0 - d / reach);
                let d_temp = (temp[j] - temp[i]) * c;
                temp[i] += d_temp * wi;
                temp[j] -= d_temp * wj;
            }
        }

        for i in 0..n {
            x[i] += vx[i] * dt;
            y[i] += vy[i] * dt;
            z[i] += vz[i] * dt;
        }
        self.write(b);
    }

    fn out(&self) -> &SimOut {
        &self.out
    }
}
