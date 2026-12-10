// Particle fluid: a few hundred small particles in a shallow box. Blobs are not
// objects here: they form, neck, split and merge on their own. Rendered by the
// splat engine.
//
// The solver is position based, which stays stable at any frame rate:
//   1. mid-range attraction between neighbours (surface tension), buoyancy from
//      temperature, pointer forces  -> velocities -> predicted positions
//   2. overlapping particles are pushed apart directly (incompressibility)
//   3. velocities are recomputed from how far each particle really moved
//   4. velocity and temperature are blended towards the neighbourhood average
//      (viscosity and heat conduction), as a weighted mean so it cannot overshoot
// The thermal drive is the same hysteresis cycle as the lava lamp.

import { rng, clamp, makeOut, pointerForce, burstKick } from './util.js';

export const MAX_PARTICLES = 700;
const PAIRS_PER_PARTICLE = 48;

export class FluidSim {
  constructor() {
    this.out = makeOut(MAX_PARTICLES);
    this.n = 0;
    this.t = 0;
  }

  reset(p, B) {
    const rnd = rng(p.seed * 9173 + 3);
    const n = clamp(Math.round(p.particles), 40, MAX_PARTICLES);
    this.n = n;
    this.pr = p.size * 0.36; // particle radius
    this.d0 = this.pr * 1.25; // rest spacing
    this.h = this.pr * 2.8; // interaction radius
    // Shallow box, about two particle layers deep: the fluid spreads across the
    // screen instead of balling up, and the renderer supplies the roundness.
    this.zd = this.pr * (0.6 + 1.4 * p.depth);
    const A = () => new Float32Array(n);
    this.x = A(); this.y = A(); this.z = A();
    this.vx = A(); this.vy = A(); this.vz = A();
    this.ox = A(); this.oy = A(); this.oz = A(); // positions before the step
    this.fx = A(); this.fy = A(); this.fz = A();
    this.sw = A(); this.svx = A(); this.svy = A(); this.svz = A(); this.sT = A();
    this.T = A();
    this.dir = new Int8Array(n); // +1 heating, -1 cooling

    // Start as a handful of round clumps rather than a uniform soup.
    const clumps = clamp(Math.round(p.count), 1, 14);
    const cx = [], cy = [];
    for (let c = 0; c < clumps; c++) {
      cx.push((rnd() * 2 - 1) * B.ax * 0.75);
      cy.push((rnd() * 2 - 1) * B.ay * 0.8);
    }
    const per = n / clumps;
    const cr = this.d0 * 0.6 * Math.sqrt(per / 2);
    for (let i = 0; i < n; i++) {
      const c = i % clumps;
      let px, py;
      do {
        px = rnd() * 2 - 1; py = rnd() * 2 - 1;
      } while (px * px + py * py > 1);
      this.x[i] = cx[c] + px * cr;
      this.y[i] = cy[c] + py * cr;
      this.z[i] = (rnd() * 2 - 1) * this.zd;
      this.T[i] = clamp(0.5 - 0.5 * (cy[c] / B.ay) + (rnd() - 0.5) * 0.2, 0, 1);
      this.dir[i] = this.T[i] > 0.5 ? 1 : -1;
    }

    // Uniform grid for neighbour lookup.
    this.gox = -B.ax - 0.3;
    this.goy = -B.ay - 0.3;
    this.goz = -this.zd - 0.1;
    this.gx = Math.ceil((2 * B.ax + 0.6) / this.h) + 1;
    this.gy = Math.ceil((2 * B.ay + 0.6) / this.h) + 1;
    this.gz = Math.ceil((2 * this.zd + 0.2) / this.h) + 1;
    const cells = this.gx * this.gy * this.gz;
    this.cellStart = new Int32Array(cells + 1);
    this.cursor = new Int32Array(cells + 1);
    this.cellOf = new Int32Array(n);
    this.sorted = new Int32Array(n);
    this.pairI = new Int32Array(n * PAIRS_PER_PARTICLE);
    this.pairJ = new Int32Array(n * PAIRS_PER_PARTICLE);
    this.pairs = 0;
    this.t = 0;
    this.write();
  }

  step(dt, p, B, P) {
    if (dt > 0) this.substep(dt, p, B, P);
    this.t += dt;
    this.write();
  }

  // All pairs closer than the interaction radius, each listed once.
  findPairs() {
    const { n, x, y, z, h, gx, gy, gz, cellStart, cursor, cellOf, sorted, pairI, pairJ } = this;
    const inv = 1 / h;
    cellStart.fill(0);
    for (let i = 0; i < n; i++) {
      const cxi = clamp(((x[i] - this.gox) * inv) | 0, 0, gx - 1);
      const cyi = clamp(((y[i] - this.goy) * inv) | 0, 0, gy - 1);
      const czi = clamp(((z[i] - this.goz) * inv) | 0, 0, gz - 1);
      const c = (czi * gy + cyi) * gx + cxi;
      cellOf[i] = c;
      cellStart[c + 1]++;
    }
    for (let c = 0; c < cellStart.length - 1; c++) cellStart[c + 1] += cellStart[c];
    cursor.set(cellStart);
    for (let i = 0; i < n; i++) sorted[cursor[cellOf[i]]++] = i;

    const h2 = h * h;
    const cap = pairI.length;
    let m = 0;
    for (let i = 0; i < n && m < cap; i++) {
      const c = cellOf[i];
      const cxi = c % gx;
      const cyi = ((c / gx) | 0) % gy;
      const czi = (c / (gx * gy)) | 0;
      for (let zc = Math.max(czi - 1, 0); zc <= Math.min(czi + 1, gz - 1); zc++) {
        for (let yc = Math.max(cyi - 1, 0); yc <= Math.min(cyi + 1, gy - 1); yc++) {
          for (let xc = Math.max(cxi - 1, 0); xc <= Math.min(cxi + 1, gx - 1); xc++) {
            const cc = (zc * gy + yc) * gx + xc;
            for (let k = cellStart[cc]; k < cellStart[cc + 1]; k++) {
              const j = sorted[k];
              if (j <= i) continue;
              const dx = x[i] - x[j];
              const dy = y[i] - y[j];
              const dz = z[i] - z[j];
              if (dx * dx + dy * dy + dz * dz >= h2 || m >= cap) continue;
              pairI[m] = i;
              pairJ[m] = j;
              m++;
            }
          }
        }
      }
    }
    this.pairs = m;
  }

  substep(dt, p, B, P) {
    const { n, x, y, z, vx, vy, vz, ox, oy, oz, fx, fy, fz, sw, svx, svy, svz, sT, T, dir, h, d0, pairI, pairJ } = this;
    this.findPairs();
    const m = this.pairs;

    // 1. Surface tension: attraction between neighbours that are not touching.
    fx.fill(0); fy.fill(0); fz.fill(0);
    const kCoh = 4 * p.fluidCohesion;
    const span = h - d0;
    for (let k = 0; k < m; k++) {
      const i = pairI[k], j = pairJ[k];
      const dx = x[i] - x[j], dy = y[i] - y[j], dz = z[i] - z[j];
      const d = Math.sqrt(dx * dx + dy * dy + dz * dz) + 1e-6;
      if (d <= d0) continue;
      const s = (d - d0) / span;
      const f = (kCoh * s * (1 - s)) / d;
      fx[i] -= dx * f; fy[i] -= dy * f; fz[i] -= dz * f;
      fx[j] += dx * f; fy[j] += dy * f; fz[j] += dz * f;
    }

    // Forces -> velocities -> predicted positions.
    const ux = -P.gx;
    const uy = -P.gy;
    const damp = Math.exp(-p.drag * 0.6 * dt);
    for (let i = 0; i < n; i++) {
      const hgt = (x[i] * ux) / B.ax + (y[i] * uy) / B.ay;
      const yb = clamp(hgt * 0.5 + 0.5, 0, 1);
      if (yb < 0.12) dir[i] = 1;
      else if (yb > 0.88) dir[i] = -1;
      const f = pointerForce(P, x[i], y[i]);
      const drive = dir[i] > 0 ? p.heatRate * (0.94 - T[i]) : p.coolRate * (0.06 - T[i]);
      T[i] = clamp(T[i] + (drive + f.heat) * dt, 0, 1.1);
      if (f.heat > 0 && T[i] > 0.62) dir[i] = 1;
      const b = p.buoyancy * (T[i] - 0.5) * 2;
      const kick = burstKick(P, x[i], y[i]);
      vx[i] = (vx[i] + (fx[i] + ux * b + f.ax) * dt + kick.vx) * damp;
      vy[i] = (vy[i] + (fy[i] + uy * b + f.ay) * dt + kick.vy) * damp;
      vz[i] = (vz[i] + (fz[i] - z[i] * 1.5) * dt) * damp;
      ox[i] = x[i]; oy[i] = y[i]; oz[i] = z[i];
      x[i] += vx[i] * dt;
      y[i] += vy[i] * dt;
      z[i] += vz[i] * dt;
    }

    // 2. Push overlapping particles apart, then keep everything in the box.
    const wx = B.ax + 0.05;
    const wy = B.ay + 0.05;
    const zd = this.zd;
    for (let it = 0; it < 2; it++) {
      for (let k = 0; k < m; k++) {
        const i = pairI[k], j = pairJ[k];
        const dx = x[i] - x[j], dy = y[i] - y[j], dz = z[i] - z[j];
        const d2 = dx * dx + dy * dy + dz * dz;
        if (d2 >= d0 * d0) continue;
        const d = Math.sqrt(d2) + 1e-6;
        const c = ((d0 - d) * 0.35) / d;
        x[i] += dx * c; y[i] += dy * c; z[i] += dz * c;
        x[j] -= dx * c; y[j] -= dy * c; z[j] -= dz * c;
      }
      for (let i = 0; i < n; i++) {
        x[i] = clamp(x[i], -wx, wx);
        y[i] = clamp(y[i], -wy, wy);
        z[i] = clamp(z[i], -zd, zd);
      }
    }

    // 3. Velocity from actual displacement.
    const idt = 1 / dt;
    for (let i = 0; i < n; i++) {
      vx[i] = (x[i] - ox[i]) * idt;
      vy[i] = (y[i] - oy[i]) * idt;
      vz[i] = (z[i] - oz[i]) * idt;
    }

    // 4. Viscosity and heat conduction: blend towards the neighbourhood mean.
    sw.fill(0); svx.fill(0); svy.fill(0); svz.fill(0); sT.fill(0);
    const invH = 1 / h;
    for (let k = 0; k < m; k++) {
      const i = pairI[k], j = pairJ[k];
      const dx = x[i] - x[j], dy = y[i] - y[j], dz = z[i] - z[j];
      const q = 1 - Math.sqrt(dx * dx + dy * dy + dz * dz) * invH;
      if (q <= 0) continue;
      sw[i] += q; svx[i] += q * vx[j]; svy[i] += q * vy[j]; svz[i] += q * vz[j]; sT[i] += q * T[j];
      sw[j] += q; svx[j] += q * vx[i]; svy[j] += q * vy[i]; svz[j] += q * vz[i]; sT[j] += q * T[i];
    }
    const cv = 1 - Math.exp(-10 * p.fluidViscosity * dt);
    const cT = 1 - Math.exp(-2.5 * dt);
    for (let i = 0; i < n; i++) {
      if (sw[i] < 1e-4) continue;
      const w = 1 / sw[i];
      // Lone pairs get less smoothing than particles deep inside a blob.
      const a = Math.min(sw[i] * 0.5, 1);
      vx[i] += (svx[i] * w - vx[i]) * cv * a;
      vy[i] += (svy[i] * w - vy[i]) * cv * a;
      vz[i] += (svz[i] * w - vz[i]) * cv * a;
      T[i] += (sT[i] * w - T[i]) * cT * a;
    }
  }

  write() {
    const { n, out, pr } = this;
    for (let i = 0; i < n; i++) {
      out.pos[i * 4] = this.x[i];
      out.pos[i * 4 + 1] = this.y[i];
      out.pos[i * 4 + 2] = this.z[i];
      out.pos[i * 4 + 3] = pr;
      out.heat[i] = clamp(this.T[i], 0, 1);
    }
    out.n = n;
  }
}
