// Lava lamp: thermal convection. Every blob carries a temperature. It heats up
// at the bottom, becomes buoyant and rises, cools at the top and sinks again.
// A blob keeps heating until it has reached the top and keeps cooling until it
// has reached the bottom (thermal hysteresis). Without that, every blob drifts
// to the height where it is neutral and the lamp goes still.
// Blobs are lightly sticky, exchange heat on contact, and an optional pool of
// fixed mounds sits along the bottom edge for blobs to pinch off from.

import { rng, clamp, makeOut, pointerForce, burstKick, MAX_BALLS } from './util.js';

export class LavaSim {
  constructor() {
    this.out = makeOut(MAX_BALLS);
    this.n = 0;
    this.poolN = 0;
    this.t = 0;
  }

  reset(p, B) {
    const rnd = rng(p.seed * 7919 + 13);
    const poolN = p.pool > 0.01 ? clamp(Math.round((B.ax * 2) / 0.8), 2, 5) : 0;
    const n = clamp(Math.round(p.count), 1, MAX_BALLS - 1 - poolN);
    this.n = n;
    this.poolN = poolN;
    const A = () => new Float32Array(n);
    this.x = A(); this.y = A(); this.z = A();
    this.vx = A(); this.vy = A(); this.vz = A();
    this.r = A(); this.T = A(); this.ph = A(); this.fr = A(); this.tr = A();
    this.dir = new Int8Array(n); // +1 heating, -1 cooling
    this.trig = A(); // how close to an end a blob must get before it turns
    this.hold = A(); // seconds left to rest at that end before turning
    this.rnd = rnd;
    for (let i = 0; i < n; i++) {
      this.r[i] = Math.max(0.07, p.size * (1 + (rnd() - 0.5) * 1.3 * p.sizeVar));
      this.x[i] = (rnd() * 2 - 1) * B.ax * 0.8;
      this.y[i] = (rnd() * 2 - 1) * B.ay * 0.85;
      this.z[i] = (rnd() * 2 - 1) * p.depth;
      this.T[i] = rnd();
      this.ph[i] = rnd() * 6.283;
      this.fr[i] = 0.12 + rnd() * 0.3;
      this.tr[i] = 0.6 + rnd() * 0.9; // personal thermal rate, keeps cycles out of step
      this.dir[i] = this.T[i] > 0.5 ? 1 : -1;
      this.trig[i] = 0.08 + rnd() * 0.12;
      this.hold[i] = rnd() * 8;
    }
    this.px = new Float32Array(poolN);
    this.pr = new Float32Array(poolN);
    this.pp = new Float32Array(poolN);
    for (let j = 0; j < poolN; j++) {
      this.px[j] = -B.ax + ((j + 0.5 + (rnd() - 0.5) * 0.4) / poolN) * 2 * B.ax;
      this.pr[j] = (0.36 + rnd() * 0.14) * (0.5 + 0.5 * p.pool) * Math.sqrt(p.size / 0.26);
      this.pp[j] = rnd() * 6.283;
    }
    this.t = 0;
    this.write(B);
  }

  step(dt, p, B, P) {
    this.t += dt;
    const { n, x, y, z, vx, vy, vz, r, T, ph, fr, tr, dir, trig, hold } = this;
    const t = this.t;
    // "Up" is opposite to gravity, so tilting the device steers the convection.
    const ux = -P.gx;
    const uy = -P.gy;
    const damp = Math.exp(-p.drag * dt);

    for (let i = 0; i < n; i++) {
      const h = (x[i] * ux) / B.ax + (y[i] * uy) / B.ay;
      const yb = clamp(h * 0.5 + 0.5, 0, 1);
      // Arrived at an end: rest there for a random while, then turn around.
      // The random rest is what stops the blobs falling into step and
      // travelling as one mass.
      const arrived = (dir[i] < 0 && yb < trig[i]) || (dir[i] > 0 && yb > 1 - trig[i]);
      if (arrived) {
        hold[i] -= dt;
        if (hold[i] <= 0) {
          dir[i] = -dir[i];
          hold[i] = 1 + this.rnd() * 9;
        }
      }
      const inertia = (0.26 / r[i]) * tr[i]; // big blobs change temperature slowly
      const f = pointerForce(P, x[i], y[i]);
      if (dir[i] > 0) T[i] += p.heatRate * (0.94 - T[i]) * inertia * dt;
      else T[i] += p.coolRate * (0.06 - T[i]) * inertia * dt;
      T[i] = clamp(T[i] + f.heat * dt, 0, 1.15);
      if (f.heat > 0 && T[i] > 0.62) dir[i] = 1; // a warm touch sends it up
      const b = p.buoyancy * (T[i] - 0.5) * 2;
      let ax = ux * b + f.ax + p.wander * Math.sin(t * fr[i] + ph[i]);
      let ay = uy * b + f.ay + p.wander * 0.3 * Math.sin(t * fr[i] * 0.7 + ph[i] * 1.7);
      let az = p.wander * 0.6 * Math.cos(t * fr[i] * 0.8 + ph[i] * 2.3) - z[i] * 0.4;

      // Soft walls. Blobs may sit partly past the edges, like wax against glass.
      const lx = B.ax - r[i] * 0.35;
      if (x[i] > lx) ax -= (x[i] - lx) * 6;
      else if (x[i] < -lx) ax -= (x[i] + lx) * 6;
      const ly = B.ay + r[i] * 0.25;
      if (y[i] > ly) ay -= (y[i] - ly) * 8;
      else if (y[i] < -ly) ay -= (y[i] + ly) * 8;
      if (z[i] > p.depth) az -= (z[i] - p.depth) * 6;
      else if (z[i] < -p.depth) az -= (z[i] + p.depth) * 6;

      const k = burstKick(P, x[i], y[i]);
      vx[i] = (vx[i] + ax * dt + k.vx) * damp;
      vy[i] = (vy[i] + ay * dt + k.vy) * damp;
      vz[i] = (vz[i] + az * dt) * damp;
    }

    // Pairs: push apart once they overlap, pull together a little when just
    // apart (that is what makes them neck and string), and share heat. Blobs
    // that only touch already look fused, because the renderer blends them.
    for (let i = 0; i < n; i++) {
      for (let j = i + 1; j < n; j++) {
        const dx = x[j] - x[i];
        const dy = y[j] - y[i];
        const dz = z[j] - z[i];
        const R = r[i] + r[j];
        const reach = R * 1.5;
        const d2 = dx * dx + dy * dy + dz * dz;
        if (d2 >= reach * reach) continue;
        const d = Math.sqrt(d2) + 1e-5;
        const d0 = R * 0.95;
        let f;
        if (d < d0) {
          f = -((d0 - d) / d0) * 3.0;
        } else {
          const s = (d - d0) / (reach - d0);
          f = p.cohesion * s * (1 - s);
        }
        const mi = r[i] * r[i] * r[i];
        const mj = r[j] * r[j] * r[j];
        const wi = (2 * mj) / (mi + mj);
        const wj = (2 * mi) / (mi + mj);
        const nx = dx / d;
        const ny = dy / d;
        const nz = dz / d;
        vx[i] += nx * f * wi * dt; vy[i] += ny * f * wi * dt; vz[i] += nz * f * wi * dt;
        vx[j] -= nx * f * wj * dt; vy[j] -= ny * f * wj * dt; vz[j] -= nz * f * wj * dt;
        const c = 0.1 * dt * (1 - d / reach);
        const dT = (T[j] - T[i]) * c;
        T[i] += dT * wi;
        T[j] -= dT * wj;
      }
    }

    for (let i = 0; i < n; i++) {
      x[i] += vx[i] * dt;
      y[i] += vy[i] * dt;
      z[i] += vz[i] * dt;
    }
    this.write(B);
  }

  write(B) {
    const { n, out } = this;
    const pos = out.pos;
    for (let i = 0; i < n; i++) {
      const T = clamp(this.T[i], 0, 1);
      pos[i * 4] = this.x[i];
      pos[i * 4 + 1] = this.y[i];
      pos[i * 4 + 2] = this.z[i];
      pos[i * 4 + 3] = this.r[i] * (1 + 0.12 * (T - 0.5)); // hot wax expands
      out.heat[i] = T;
    }
    for (let j = 0; j < this.poolN; j++) {
      const k = n + j;
      const r = this.pr[j] * (1 + 0.05 * Math.sin(this.t * 0.21 + this.pp[j]));
      pos[k * 4] = this.px[j] + 0.06 * Math.sin(this.t * 0.13 + this.pp[j] * 2);
      pos[k * 4 + 1] = -B.ay - r * 0.35;
      pos[k * 4 + 2] = 0;
      pos[k * 4 + 3] = r;
      out.heat[k] = 0.95;
    }
    out.n = n + this.poolN;
  }
}
