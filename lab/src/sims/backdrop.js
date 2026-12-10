// The far layer: one to three massive blobs that drift very slowly behind
// everything else. Their paths are sums of sines, so there is no state to
// integrate and nothing to go unstable; the cost is a dozen sin() per frame.

import { rng } from './util.js';

export const MAX_BACK = 3;
const TAU = Math.PI * 2;

export class Backdrop {
  constructor() {
    this.out = new Float32Array(MAX_BACK * 4); // x, y, radius, heat
    this.n = 0;
    this.t = 0;
    this.seed = -1;
    this.ph = new Float32Array(MAX_BACK * 8);
    this.fr = new Float32Array(MAX_BACK * 8);
    this.sz = new Float32Array(MAX_BACK);
  }

  reseed(seed) {
    const rnd = rng(seed * 977 + 13);
    for (let i = 0; i < MAX_BACK * 8; i++) {
      this.ph[i] = rnd() * TAU;
      // Periods between about 80 and 170 seconds at speed 1.
      this.fr[i] = TAU / (80 + rnd() * 90);
    }
    for (let i = 0; i < MAX_BACK; i++) this.sz[i] = 1 - 0.28 * rnd();
    this.sz[0] = 1;
    this.seed = seed;
  }

  advance(dt, p) {
    this.t += dt * p.backSpeed;
  }

  // Positions for the current time. B is the view's half extents.
  update(p, B) {
    if (this.seed !== p.seed) this.reseed(p.seed);
    const n = Math.max(0, Math.min(MAX_BACK, p.backCount | 0));
    this.n = n;
    const t = this.t;
    const wide = B.ax >= B.ay;
    const long = wide ? B.ax : B.ay;
    const short = wide ? B.ay : B.ax;
    const { ph, fr, out } = this;
    // Neighbours sit a little more than two radii apart along the long side of
    // the screen, and each wanders far enough to merge with the next one now
    // and then, and far enough across the short side to hang partly off screen.
    const spacing = Math.min(long * (n > 2 ? 0.72 : 1.16), 1.8 * p.backSize + 0.2 * long);
    const reach = n > 1 ? (long * 0.6) / n : long * 0.4;
    for (let i = 0; i < n; i++) {
      const j = i * 8;
      const home = (i - (n - 1) / 2) * spacing;
      const u = home + reach * (0.7 * Math.sin(t * fr[j] + ph[j]) + 0.3 * Math.sin(t * fr[j + 1] * 1.7 + ph[j + 1]));
      const v = short * (0.4 * Math.sin(t * fr[j + 2] + ph[j + 2]) + 0.16 * Math.sin(t * fr[j + 3] * 1.6 + ph[j + 3]));
      out[i * 4] = wide ? u : v;
      out[i * 4 + 1] = wide ? v : u;
      out[i * 4 + 2] = p.backSize * this.sz[i] * (1 + 0.06 * Math.sin(t * fr[j + 4] * 2 + ph[j + 4]));
      // Each blob keeps its own colour temperature and swings slowly around it,
      // so two giants are never the same colour for long.
      const base = n > 1 ? 0.22 + 0.56 * (i / (n - 1)) : 0.45;
      out[i * 4 + 3] = base + 0.22 * Math.sin(t * fr[j + 5] * 1.3 + ph[j + 5]);
    }
  }
}
