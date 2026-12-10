// Curl flow: blobs are carried by a divergence-free velocity field built from a
// few slowly shifting sine modes of a stream function. The stream function is
// windowed to zero at the edges, so the flow runs along the walls and never
// through them. Gives lazy swirls and eddies.

import { rng, clamp, makeOut, pointerForce, burstKick, MAX_BALLS } from './util.js';

const MODES = 5;

export class FlowSim {
  constructor() {
    this.out = makeOut(MAX_BALLS);
    this.n = 0;
    this.t = 0;
  }

  reset(p, B) {
    const rnd = rng(p.seed * 2713 + 29);
    const n = clamp(Math.round(p.count), 1, MAX_BALLS - 1);
    this.n = n;
    const A = () => new Float32Array(n);
    this.x = A(); this.y = A(); this.z = A();
    this.vx = A(); this.vy = A();
    this.r = A(); this.T = A(); this.ph = A();
    for (let i = 0; i < n; i++) {
      this.r[i] = Math.max(0.07, p.size * (1 + (rnd() - 0.5) * 1.3 * p.sizeVar));
      this.x[i] = (rnd() * 2 - 1) * B.ax * 0.8;
      this.y[i] = (rnd() * 2 - 1) * B.ay * 0.8;
      this.T[i] = rnd();
      this.ph[i] = rnd() * 6.283;
    }
    // Unit-scale modes; scale and speed are applied live so the sliders respond.
    this.kx = new Float32Array(MODES);
    this.ky = new Float32Array(MODES);
    this.w = new Float32Array(MODES);
    this.mp = new Float32Array(MODES);
    for (let m = 0; m < MODES; m++) {
      const a = rnd() * 6.283;
      const k = 0.8 + rnd() * 1.1;
      this.kx[m] = Math.cos(a) * k;
      this.ky[m] = Math.sin(a) * k;
      this.w[m] = (rnd() - 0.5) * 0.5;
      this.mp[m] = rnd() * 6.283;
    }
    this.t = rnd() * 50;
    this.write(p);
  }

  step(dt, p, B, P) {
    this.t += dt;
    const t = this.t;
    const { n, x, y, z, vx, vy, r, T } = this;
    const ex = B.ax * 1.05;
    const ey = B.ay * 1.05;
    const follow = 1 - Math.exp(-3 * dt);

    for (let i = 0; i < n; i++) {
      // psi and its gradient
      let psi = 0, px = 0, py = 0;
      for (let m = 0; m < MODES; m++) {
        const kx = this.kx[m] * p.flowScale;
        const ky = this.ky[m] * p.flowScale;
        const arg = kx * x[i] + ky * y[i] + this.w[m] * t + this.mp[m];
        const amp = p.flowSpeed / (Math.hypot(kx, ky) * 1.6);
        psi += amp * Math.sin(arg);
        const c = amp * Math.cos(arg);
        px += c * kx;
        py += c * ky;
      }
      const X = x[i] / ex;
      const Y = y[i] / ey;
      const wx = 1 - X * X;
      const wy = 1 - Y * Y;
      const W = wx * wy;
      const Wx = ((-2 * X) / ex) * wy;
      const Wy = wx * ((-2 * Y) / ey);
      // velocity = curl(psi * W)
      const fu = py * W + psi * Wy;
      const fv = -(px * W + psi * Wx);

      const f = pointerForce(P, x[i], y[i]);
      const k = burstKick(P, x[i], y[i]);
      vx[i] += (fu - vx[i]) * follow + (f.ax + P.gx * P.tiltAmt * 0.4) * dt + k.vx;
      vy[i] += (fv - vy[i]) * follow + (f.ay + (P.gy + 1) * P.tiltAmt * 0.4) * dt + k.vy;

      // Keep blobs on screen even if a force shoves them at a wall.
      const lx = B.ax - r[i] * 0.3;
      const ly = B.ay - r[i] * 0.3;
      if (x[i] > lx) vx[i] -= (x[i] - lx) * 6 * dt;
      else if (x[i] < -lx) vx[i] -= (x[i] + lx) * 6 * dt;
      if (y[i] > ly) vy[i] -= (y[i] - ly) * 6 * dt;
      else if (y[i] < -ly) vy[i] -= (y[i] + ly) * 6 * dt;

      const target = 0.5 - 0.45 * (y[i] / B.ay);
      T[i] = clamp(T[i] + (target - T[i]) * 0.25 * dt + f.heat * dt, 0, 1);
      z[i] = p.depth * Math.sin(t * 0.11 + this.ph[i]);
    }

    // Mild separation so blobs overlap and merge without stacking into one.
    for (let i = 0; i < n; i++) {
      for (let j = i + 1; j < n; j++) {
        const dx = x[j] - x[i];
        const dy = y[j] - y[i];
        const d0 = (r[i] + r[j]) * 0.7;
        const d2 = dx * dx + dy * dy;
        if (d2 >= d0 * d0) continue;
        const d = Math.sqrt(d2) + 1e-5;
        const f = ((d0 - d) / d0) * 1.5 * dt;
        vx[i] -= (dx / d) * f; vy[i] -= (dy / d) * f;
        vx[j] += (dx / d) * f; vy[j] += (dy / d) * f;
      }
    }

    for (let i = 0; i < n; i++) {
      x[i] += vx[i] * dt;
      y[i] += vy[i] * dt;
    }
    this.write(p);
  }

  write() {
    const { n, out } = this;
    for (let i = 0; i < n; i++) {
      out.pos[i * 4] = this.x[i];
      out.pos[i * 4 + 1] = this.y[i];
      out.pos[i * 4 + 2] = this.z[i];
      out.pos[i * 4 + 3] = this.r[i];
      out.heat[i] = this.T[i];
    }
    out.n = n;
  }
}
