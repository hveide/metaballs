//! Particle fluid: a few hundred small particles in a shallow box. Blobs are not
//! objects here: they form, neck, split and merge on their own. Rendered by the
//! splat engine.
//!
//! The solver is position based, which stays stable at any frame rate:
//!   1. mid-range attraction between neighbors (surface tension), buoyancy from
//!      temperature, pointer forces  -> velocities -> predicted positions
//!   2. overlapping particles are pushed apart directly (incompressibility)
//!   3. velocities are recomputed from how far each particle really moved
//!   4. velocity and temperature are blended toward the neighborhood average
//!      (viscosity and heat conduction), as a weighted mean so it cannot overshoot
//!
//! The thermal drive is the same hysteresis cycle as the lava lamp.

use super::util::{burst_kick, clamp, js_round, pointer_force, zeroed, Rng};
use super::{Bounds, Sim, SimOut};
use crate::params::Params;
use crate::pointer::Pointer;

pub const MAX_PARTICLES: usize = 700;
const PAIRS_PER_PARTICLE: usize = 48;
const MAX_CLUMPS: usize = 14;

pub struct FluidSim {
    out: SimOut,
    n: usize,
    t: f64,
    /// Particle radius.
    pr: f32,
    /// Rest spacing.
    d0: f32,
    /// Interaction radius.
    h: f32,
    /// Half depth of the box.
    zd: f32,
    x: Vec<f32>,
    y: Vec<f32>,
    z: Vec<f32>,
    vx: Vec<f32>,
    vy: Vec<f32>,
    vz: Vec<f32>,
    // Positions before the step.
    ox: Vec<f32>,
    oy: Vec<f32>,
    oz: Vec<f32>,
    fx: Vec<f32>,
    fy: Vec<f32>,
    fz: Vec<f32>,
    // Neighborhood sums: weight, velocity, temperature.
    sw: Vec<f32>,
    svx: Vec<f32>,
    svy: Vec<f32>,
    svz: Vec<f32>,
    st: Vec<f32>,
    temp: Vec<f32>,
    /// +1 heating, -1 cooling.
    dir: Vec<i8>,
    // Uniform grid for neighbor lookup: origin, size in cells, and the
    // particles sorted by cell.
    gox: f32,
    goy: f32,
    goz: f32,
    gx: i32,
    gy: i32,
    gz: i32,
    cell_start: Vec<u32>,
    cursor: Vec<u32>,
    cell_of: Vec<u32>,
    sorted: Vec<u32>,
    /// Fixed capacity; the first `pairs` entries are valid.
    pair: Vec<[u32; 2]>,
    pairs: usize,
}

impl FluidSim {
    pub fn new() -> FluidSim {
        FluidSim {
            out: SimOut::with_capacity(MAX_PARTICLES),
            n: 0,
            t: 0.0,
            pr: 0.0,
            d0: 0.0,
            h: 0.0,
            zd: 0.0,
            x: Vec::new(),
            y: Vec::new(),
            z: Vec::new(),
            vx: Vec::new(),
            vy: Vec::new(),
            vz: Vec::new(),
            ox: Vec::new(),
            oy: Vec::new(),
            oz: Vec::new(),
            fx: Vec::new(),
            fy: Vec::new(),
            fz: Vec::new(),
            sw: Vec::new(),
            svx: Vec::new(),
            svy: Vec::new(),
            svz: Vec::new(),
            st: Vec::new(),
            temp: Vec::new(),
            dir: Vec::new(),
            gox: 0.0,
            goy: 0.0,
            goz: 0.0,
            gx: 1,
            gy: 1,
            gz: 1,
            cell_start: Vec::new(),
            cursor: Vec::new(),
            cell_of: Vec::new(),
            sorted: Vec::new(),
            pair: Vec::new(),
            pairs: 0,
        }
    }

    /// All pairs closer than the interaction radius, each listed once.
    fn find_pairs(&mut self) {
        let FluidSim { n, x, y, z, h, gox, goy, goz, gx, gy, gz, cell_start, cursor, cell_of, sorted, pair, pairs, .. } = self;
        let (n, h, gx, gy, gz) = (*n, *h, *gx, *gy, *gz);
        let inv = 1.0 / h;
        cell_start.fill(0);
        for i in 0..n {
            let cxi = clamp(((x[i] - *gox) * inv) as i32, 0, gx - 1);
            let cyi = clamp(((y[i] - *goy) * inv) as i32, 0, gy - 1);
            let czi = clamp(((z[i] - *goz) * inv) as i32, 0, gz - 1);
            let c = ((czi * gy + cyi) * gx + cxi) as usize;
            cell_of[i] = c as u32;
            cell_start[c + 1] += 1;
        }
        for c in 0..cell_start.len() - 1 {
            cell_start[c + 1] += cell_start[c];
        }
        cursor.copy_from_slice(cell_start);
        for (i, &c) in cell_of.iter().enumerate() {
            let c = c as usize;
            sorted[cursor[c] as usize] = i as u32;
            cursor[c] += 1;
        }

        let h2 = h * h;
        let cap = pair.len();
        let mut m = 0;
        for i in 0..n {
            if m >= cap {
                break;
            }
            let c = cell_of[i] as i32;
            let cxi = c % gx;
            let cyi = (c / gx) % gy;
            let czi = c / (gx * gy);
            for zc in (czi - 1).max(0)..=(czi + 1).min(gz - 1) {
                for yc in (cyi - 1).max(0)..=(cyi + 1).min(gy - 1) {
                    // Cells are sorted with x changing fastest. All three
                    // neighboring x cells are one contiguous particle span.
                    let row = (zc * gy + yc) * gx;
                    let first = cell_start[(row + (cxi - 1).max(0)) as usize] as usize;
                    let end = cell_start[(row + (cxi + 2).min(gx)) as usize] as usize;
                    for &j in &sorted[first..end] {
                        let j = j as usize;
                        if j <= i {
                            continue;
                        }
                        let dx = x[i] - x[j];
                        let dy = y[i] - y[j];
                        let dz = z[i] - z[j];
                        if dx * dx + dy * dy + dz * dz >= h2 || m >= cap {
                            continue;
                        }
                        pair[m] = [i as u32, j as u32];
                        m += 1;
                    }
                }
            }
        }
        *pairs = m;
    }

    fn substep(&mut self, dt: f32, p: &Params, b: Bounds, pointer: &Pointer) {
        self.find_pairs();
        let FluidSim { n, x, y, z, vx, vy, vz, ox, oy, oz, fx, fy, fz, sw, svx, svy, svz, st, temp, dir, h, d0, zd, pair, pairs, .. } = self;
        let (n, h, d0, zd) = (*n, *h, *d0, *zd);
        let pair = &pair[..*pairs];

        // 1. Surface tension: attraction between neighbors that are not touching.
        fx.fill(0.0);
        fy.fill(0.0);
        fz.fill(0.0);
        let k_coh = 4.0 * p.fluid_cohesion;
        let span = h - d0;
        for &[i, j] in pair {
            let (i, j) = (i as usize, j as usize);
            let (dx, dy, dz) = (x[i] - x[j], y[i] - y[j], z[i] - z[j]);
            let d = (dx * dx + dy * dy + dz * dz).sqrt() + 1e-6;
            if d <= d0 {
                continue;
            }
            let s = (d - d0) / span;
            let f = (k_coh * s * (1.0 - s)) / d;
            fx[i] -= dx * f;
            fy[i] -= dy * f;
            fz[i] -= dz * f;
            fx[j] += dx * f;
            fy[j] += dy * f;
            fz[j] += dz * f;
        }

        // Forces -> velocities -> predicted positions.
        let ux = -pointer.gx;
        let uy = -pointer.gy;
        let damp = (-p.drag * 0.6 * dt).exp();
        for i in 0..n {
            let hgt = (x[i] * ux) / b.ax + (y[i] * uy) / b.ay;
            let yb = clamp(hgt * 0.5 + 0.5, 0.0, 1.0);
            if yb < 0.12 {
                dir[i] = 1;
            } else if yb > 0.88 {
                dir[i] = -1;
            }
            let f = pointer_force(pointer, x[i], y[i]);
            let drive = if dir[i] > 0 { p.heat_rate * (0.94 - temp[i]) } else { p.cool_rate * (0.06 - temp[i]) };
            temp[i] = clamp(temp[i] + (drive + f.heat) * dt, 0.0, 1.1);
            if f.heat > 0.0 && temp[i] > 0.62 {
                dir[i] = 1;
            }
            let lift = p.buoyancy * (temp[i] - 0.5) * 2.0;
            let kick = burst_kick(pointer, x[i], y[i]);
            vx[i] = (vx[i] + (fx[i] + ux * lift + f.ax) * dt + kick.vx) * damp;
            vy[i] = (vy[i] + (fy[i] + uy * lift + f.ay) * dt + kick.vy) * damp;
            vz[i] = (vz[i] + (fz[i] - z[i] * 1.5) * dt) * damp;
            ox[i] = x[i];
            oy[i] = y[i];
            oz[i] = z[i];
            x[i] += vx[i] * dt;
            y[i] += vy[i] * dt;
            z[i] += vz[i] * dt;
        }

        // 2. Push overlapping particles apart, then keep everything in the box.
        let wx = b.ax + 0.05;
        let wy = b.ay + 0.05;
        let stiffness = 0.35 * (dt * 120.0).min(1.0);
        for _ in 0..2 {
            for &[i, j] in pair {
                let (i, j) = (i as usize, j as usize);
                let (dx, dy, dz) = (x[i] - x[j], y[i] - y[j], z[i] - z[j]);
                let d2 = dx * dx + dy * dy + dz * dz;
                if d2 >= d0 * d0 {
                    continue;
                }
                let d = d2.sqrt() + 1e-6;
                let c = ((d0 - d) * stiffness) / d;
                x[i] += dx * c;
                y[i] += dy * c;
                z[i] += dz * c;
                x[j] -= dx * c;
                y[j] -= dy * c;
                z[j] -= dz * c;
            }
            for i in 0..n {
                x[i] = clamp(x[i], -wx, wx);
                y[i] = clamp(y[i], -wy, wy);
                z[i] = clamp(z[i], -zd, zd);
            }
        }

        // 3. Only the pressure/wall correction needs a speed limit. A
        // sub-millisecond first tick after resume must not turn a small
        // overlap into a velocity large enough to cross the entire screen.
        let from_motion = if dt < 1.0 / 120.0 { 1.0 - dt * 120.0 } else { 0.0 };
        let idt = 1.0 / dt.max(1.0 / 120.0);
        for i in 0..n {
            vx[i] = (x[i] - ox[i]) * idt + vx[i] * from_motion;
            vy[i] = (y[i] - oy[i]) * idt + vy[i] * from_motion;
            vz[i] = (z[i] - oz[i]) * idt + vz[i] * from_motion;
        }

        // 4. Viscosity and heat conduction: blend toward the neighborhood mean.
        sw.fill(0.0);
        svx.fill(0.0);
        svy.fill(0.0);
        svz.fill(0.0);
        st.fill(0.0);
        let inv_h = 1.0 / h;
        for &[i, j] in pair {
            let (i, j) = (i as usize, j as usize);
            let (dx, dy, dz) = (x[i] - x[j], y[i] - y[j], z[i] - z[j]);
            let q = 1.0 - (dx * dx + dy * dy + dz * dz).sqrt() * inv_h;
            if q <= 0.0 {
                continue;
            }
            sw[i] += q;
            svx[i] += q * vx[j];
            svy[i] += q * vy[j];
            svz[i] += q * vz[j];
            st[i] += q * temp[j];
            sw[j] += q;
            svx[j] += q * vx[i];
            svy[j] += q * vy[i];
            svz[j] += q * vz[i];
            st[j] += q * temp[i];
        }
        let cv = 1.0 - (-10.0 * p.fluid_viscosity * dt).exp();
        let ct = 1.0 - (-2.5 * dt).exp();
        for i in 0..n {
            if sw[i] < 1e-4 {
                continue;
            }
            let w = 1.0 / sw[i];
            // Lone pairs get less smoothing than particles deep inside a blob.
            let a = (sw[i] * 0.5).min(1.0);
            vx[i] += (svx[i] * w - vx[i]) * cv * a;
            vy[i] += (svy[i] * w - vy[i]) * cv * a;
            vz[i] += (svz[i] * w - vz[i]) * cv * a;
            temp[i] += (st[i] * w - temp[i]) * ct * a;
        }
    }

    fn write(&mut self) {
        let out = &mut self.out;
        for i in 0..self.n {
            out.pos[i] = [self.x[i], self.y[i], self.z[i], self.pr];
            out.heat[i] = clamp(self.temp[i], 0.0, 1.0);
        }
        out.n = self.n;
    }
}

impl Sim for FluidSim {
    fn reset(&mut self, p: &Params, b: Bounds) {
        let mut rnd = Rng::new(f64::from(p.seed) * 9173.0 + 3.0);
        let n = clamp(js_round(p.particles), 40.0, MAX_PARTICLES as f32) as usize;
        self.n = n;
        self.pr = p.size * 0.36;
        self.d0 = self.pr * 1.25;
        self.h = self.pr * 2.8;
        // Shallow box, about two particle layers deep: the fluid spreads across the
        // screen instead of balling up, and the renderer supplies the roundness.
        self.zd = self.pr * (0.6 + 1.4 * p.depth);
        for v in [
            &mut self.x,
            &mut self.y,
            &mut self.z,
            &mut self.vx,
            &mut self.vy,
            &mut self.vz,
            &mut self.ox,
            &mut self.oy,
            &mut self.oz,
            &mut self.fx,
            &mut self.fy,
            &mut self.fz,
            &mut self.sw,
            &mut self.svx,
            &mut self.svy,
            &mut self.svz,
            &mut self.st,
            &mut self.temp,
        ] {
            zeroed(v, n);
        }
        zeroed(&mut self.dir, n);

        // Start as a handful of round clumps rather than a uniform soup.
        let clumps = clamp(js_round(p.count), 1.0, MAX_CLUMPS as f32) as usize;
        let mut cx = [0.0f32; MAX_CLUMPS];
        let mut cy = [0.0f32; MAX_CLUMPS];
        for c in 0..clumps {
            cx[c] = (rnd.next_f32() * 2.0 - 1.0) * b.ax * 0.75;
            cy[c] = (rnd.next_f32() * 2.0 - 1.0) * b.ay * 0.8;
        }
        let per = n as f32 / clumps as f32;
        let cr = self.d0 * 0.6 * (per / 2.0).sqrt();
        for i in 0..n {
            let c = i % clumps;
            let (px, py) = loop {
                let px = rnd.next_f32() * 2.0 - 1.0;
                let py = rnd.next_f32() * 2.0 - 1.0;
                if px * px + py * py <= 1.0 {
                    break (px, py);
                }
            };
            self.x[i] = cx[c] + px * cr;
            self.y[i] = cy[c] + py * cr;
            self.z[i] = (rnd.next_f32() * 2.0 - 1.0) * self.zd;
            self.temp[i] = clamp(0.5 - 0.5 * (cy[c] / b.ay) + (rnd.next_f32() - 0.5) * 0.2, 0.0, 1.0);
            self.dir[i] = if self.temp[i] > 0.5 { 1 } else { -1 };
        }

        // Uniform grid for neighbor lookup.
        self.gox = -b.ax - 0.3;
        self.goy = -b.ay - 0.3;
        self.goz = -self.zd - 0.1;
        self.gx = ((2.0 * b.ax + 0.6) / self.h).ceil() as i32 + 1;
        self.gy = ((2.0 * b.ay + 0.6) / self.h).ceil() as i32 + 1;
        self.gz = ((2.0 * self.zd + 0.2) / self.h).ceil() as i32 + 1;
        let cells = (self.gx * self.gy * self.gz) as usize;
        zeroed(&mut self.cell_start, cells + 1);
        zeroed(&mut self.cursor, cells + 1);
        zeroed(&mut self.cell_of, n);
        zeroed(&mut self.sorted, n);
        zeroed(&mut self.pair, n * PAIRS_PER_PARTICLE);
        self.pairs = 0;
        self.t = 0.0;
        self.write();
    }

    fn settle(&mut self, p: &Params, b: Bounds) {
        // Relax the initial random packing offline. Its impulses should
        // never launch the particles when the wallpaper first appears.
        let idle = Pointer::default();
        for _ in 0..16 {
            self.substep(1.0 / 30.0, p, b, &idle);
        }
        self.vx.fill(0.0);
        self.vy.fill(0.0);
        self.vz.fill(0.0);
        self.write();
    }

    fn step(&mut self, dt: f32, p: &Params, b: Bounds, pointer: &Pointer) {
        if dt > 0.0 {
            self.substep(dt, p, b, pointer);
        }
        self.t += f64::from(dt);
        self.write();
    }

    fn out(&self) -> &SimOut {
        &self.out
    }
}
