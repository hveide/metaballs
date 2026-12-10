// Drift: each blob follows a slow sum-of-sines path. There is no integration and
// no state apart from the pointer offsets, so it is the cheapest motion model
// and can never blow up or settle into a dead state.

import { rng, clamp, makeOut, Offsets, MAX_BALLS } from './util.js';

export class DriftSim {
  constructor() {
    this.out = makeOut(MAX_BALLS);
    this.n = 0;
    this.t = 0;
  }

  reset(p, B) {
    const rnd = rng(p.seed * 4391 + 5);
    const n = clamp(Math.round(p.count), 1, MAX_BALLS - 1);
    this.n = n;
    this.r = new Float32Array(n);
    this.f = new Float32Array(n * 7); // frequency multipliers
    this.ph = new Float32Array(n * 7); // phases
    for (let i = 0; i < n; i++) {
      this.r[i] = Math.max(0.07, p.size * (1 + (rnd() - 0.5) * 1.3 * p.sizeVar));
      for (let k = 0; k < 7; k++) {
        this.f[i * 7 + k] = 0.45 + rnd() * 1.2;
        this.ph[i * 7 + k] = rnd() * 6.283;
      }
    }
    this.off = new Offsets(n);
    this.t = rnd() * 100;
    this.step(0, p, B, { active: false, mode: 'none', gx: 0, gy: -1, tiltAmt: 0, burst: null });
  }

  step(dt, p, B, P) {
    this.t += dt;
    const t = this.t * p.driftRate;
    const { n, f, ph, out, off } = this;
    const pos = out.pos;
    for (let i = 0; i < n; i++) {
      const o = i * 7;
      const r = this.r[i];
      const spanX = Math.max(B.ax - r * 0.6, 0.1) * p.driftRange;
      const spanY = Math.max(B.ay - r * 0.6, 0.1) * p.driftRange;
      const bx = spanX * (0.62 * Math.sin(t * f[o] + ph[o]) + 0.38 * Math.sin(t * f[o + 1] * 1.7 + ph[o + 1]));
      const by = spanY * (0.62 * Math.sin(t * f[o + 2] + ph[o + 2]) + 0.38 * Math.sin(t * f[o + 3] * 1.7 + ph[o + 3]));
      const bz = p.depth * Math.sin(t * f[o + 4] + ph[o + 4]);
      off.step(i, bx, by, P, dt);
      const y = by + off.oy[i];
      pos[i * 4] = bx + off.ox[i];
      pos[i * 4 + 1] = y;
      pos[i * 4 + 2] = bz;
      pos[i * 4 + 3] = r * (1 + 0.08 * Math.sin(t * f[o + 5] * 2 + ph[o + 5]));
      // Hotter low down, with a slow personal drift so merged blobs show a gradient.
      const base = 0.5 - 0.35 * (y / B.ay) + 0.2 * Math.sin(t * f[o + 6] + ph[o + 6]);
      out.heat[i] = clamp(base + off.heat[i], 0, 1);
    }
    out.n = n;
  }
}
