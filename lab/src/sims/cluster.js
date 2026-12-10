// Cluster: one object in the middle of the screen. Satellites orbit a core on
// their own tilted circles while their orbit radius breathes in and out, so
// they keep sinking into the body and budding back out. Parametric, like Drift.

import { rng, clamp, makeOut, Offsets, MAX_BALLS } from './util.js';

export class ClusterSim {
  constructor() {
    this.out = makeOut(MAX_BALLS);
    this.n = 0;
    this.t = 0;
  }

  reset(p, B) {
    const rnd = rng(p.seed * 6151 + 41);
    this.hasCore = p.clusterCore > 0.05;
    const n = clamp(Math.round(p.count), 1, MAX_BALLS - 2);
    this.n = n;
    this.r = new Float32Array(n);
    this.u = new Float32Array(n * 3);
    this.w = new Float32Array(n * 3);
    this.om = new Float32Array(n);
    this.fr = new Float32Array(n);
    this.ph = new Float32Array(n * 3);
    for (let i = 0; i < n; i++) {
      this.r[i] = Math.max(0.06, p.size * (0.75 + (rnd() - 0.5) * 1.1 * p.sizeVar));
      // Random orbit plane: two perpendicular unit vectors.
      let ax = rnd() * 2 - 1, ay = rnd() * 2 - 1, az = rnd() * 2 - 1;
      let l = Math.hypot(ax, ay, az) || 1;
      ax /= l; ay /= l; az /= l;
      let bx = rnd() * 2 - 1, by = rnd() * 2 - 1, bz = rnd() * 2 - 1;
      const d = ax * bx + ay * by + az * bz;
      bx -= ax * d; by -= ay * d; bz -= az * d;
      l = Math.hypot(bx, by, bz) || 1;
      bx /= l; by /= l; bz /= l;
      this.u.set([ax, ay, az], i * 3);
      this.w.set([bx, by, bz], i * 3);
      this.om[i] = (0.4 + rnd() * 1.2) * (rnd() < 0.5 ? -1 : 1);
      this.fr[i] = 0.25 + rnd() * 0.6;
      this.ph[i * 3] = rnd() * 6.283;
      this.ph[i * 3 + 1] = rnd() * 6.283;
      this.ph[i * 3 + 2] = rnd() * 6.283;
    }
    this.off = new Offsets(n + 1);
    this.t = rnd() * 100;
    this.step(0, p, B, { active: false, mode: 'none', gx: 0, gy: -1, tiltAmt: 0, burst: null });
  }

  step(dt, p, B, P) {
    this.t += dt;
    const t = this.t;
    const { n, u, w, out, off } = this;
    const pos = out.pos;
    const Rc = p.clusterRadius * Math.min(1, Math.min(B.ax, B.ay));
    const cx = 0.1 * B.ax * Math.sin(t * 0.05);
    const cy = 0.1 * B.ay * Math.sin(t * 0.043 + 1);
    let k = 0;
    if (this.hasCore) {
      off.step(n, cx, cy, P, dt);
      pos[0] = cx + off.ox[n];
      pos[1] = cy + off.oy[n];
      pos[2] = 0;
      pos[3] = p.size * 1.5 * p.clusterCore * (1 + 0.04 * Math.sin(t * 0.3));
      out.heat[0] = clamp(0.9 + off.heat[n], 0, 1);
      k = 1;
    }
    for (let i = 0; i < n; i++, k++) {
      const th = this.om[i] * p.clusterSpin * t + this.ph[i * 3];
      const breathe = 0.5 + 0.5 * Math.sin(t * this.fr[i] * p.clusterSpin * 2 + this.ph[i * 3 + 1]);
      const rho = Rc * (0.4 + 0.6 * breathe);
      const c = Math.cos(th) * rho;
      const s = Math.sin(th) * rho;
      const bx = cx + u[i * 3] * c + w[i * 3] * s;
      const by = cy + u[i * 3 + 1] * c + w[i * 3 + 1] * s;
      const bz = u[i * 3 + 2] * c + w[i * 3 + 2] * s;
      off.step(i, bx, by, P, dt);
      pos[k * 4] = bx + off.ox[i];
      pos[k * 4 + 1] = by + off.oy[i];
      pos[k * 4 + 2] = bz;
      pos[k * 4 + 3] = this.r[i] * (1 + 0.06 * Math.sin(t * 0.4 + this.ph[i * 3 + 2]));
      out.heat[k] = clamp(1 - breathe * 0.9 + off.heat[i], 0, 1); // hot inside, cool at the tips
    }
    out.n = k;
  }
}
