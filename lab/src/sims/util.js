// Shared helpers for the simulations. No DOM or WebGL in here, so the sims can be
// lifted into the wallpaper builds unchanged.

export const MAX_BALLS = 24; // must match MAXB in the shaders

export const clamp = (v, a, b) => (v < a ? a : v > b ? b : v);

export function smooth(a, b, x) {
  const t = clamp((x - a) / (b - a), 0, 1);
  return t * t * (3 - 2 * t);
}

// Small deterministic PRNG (mulberry32), so a seed always gives the same scene.
export function rng(seed) {
  let a = seed | 0;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

// Output every sim fills: n balls as [x, y, z, r] plus one "heat" value per ball
// (0 = cool colour, 1 = hot colour).
export function makeOut(cap) {
  return { n: 0, pos: new Float32Array(cap * 4), heat: new Float32Array(cap) };
}

// Pointer influence at a world position. Returns a shared object (no allocation
// per call): acceleration in x/y and a heating rate.
const F = { ax: 0, ay: 0, heat: 0 };
export function pointerForce(P, x, y) {
  F.ax = 0;
  F.ay = 0;
  F.heat = 0;
  if (!P.active || P.mode === 'none') return F;
  const dx = x - P.x;
  const dy = y - P.y;
  const R = P.radius;
  const d2 = dx * dx + dy * dy;
  if (d2 >= R * R) return F;
  const d = Math.sqrt(d2) + 1e-5;
  const lin = 1 - d / R;
  const f = lin * lin;
  const S = P.strength;
  switch (P.mode) {
    case 'push':
      F.ax = (dx / d) * f * S * 2.4;
      F.ay = (dy / d) * f * S * 2.4;
      break;
    case 'pull': {
      const g = lin * Math.min(d / 0.1, 1) * S * 1.8;
      F.ax = (-dx / d) * g;
      F.ay = (-dy / d) * g;
      break;
    }
    case 'stir':
      F.ax = P.vx * f * S * 3;
      F.ay = P.vy * f * S * 3;
      break;
    case 'swirl': {
      const g = f * S * 2;
      F.ax = (-dy / d) * g - (dx / d) * g * 0.25;
      F.ay = (dx / d) * g - (dy / d) * g * 0.25;
      break;
    }
    case 'heat':
      F.heat = f * S * 2.2;
      break;
  }
  return F;
}

// One-off velocity kick from a tap. Returns the shared object as well.
const K = { vx: 0, vy: 0 };
export function burstKick(P, x, y) {
  K.vx = 0;
  K.vy = 0;
  const b = P.burst;
  if (!b) return K;
  const dx = x - b.x;
  const dy = y - b.y;
  const R = 1.0;
  const d2 = dx * dx + dy * dy;
  if (d2 >= R * R) return K;
  const d = Math.sqrt(d2) + 1e-5;
  const f = (1 - d / R) * (1 - d / R) * b.power * 1.5;
  K.vx = (dx / d) * f;
  K.vy = (dy / d) * f;
  return K;
}

// Displacement layer for the stateless (parametric) sims: each ball follows its
// analytic path, plus an offset that the pointer can push around and that
// springs back on its own.
export class Offsets {
  constructor(n) {
    this.ox = new Float32Array(n);
    this.oy = new Float32Array(n);
    this.vx = new Float32Array(n);
    this.vy = new Float32Array(n);
    this.heat = new Float32Array(n);
  }

  clear() {
    for (const a of [this.ox, this.oy, this.vx, this.vy, this.heat]) a.fill(0);
  }

  step(i, baseX, baseY, P, dt) {
    const x = baseX + this.ox[i];
    const y = baseY + this.oy[i];
    const f = pointerForce(P, x, y);
    let ax = f.ax - this.ox[i] * 2.2;
    let ay = f.ay - this.oy[i] * 2.2;
    // Tilt: sag in the direction of gravity.
    ax += P.gx * P.tiltAmt * 0.6;
    ay += (P.gy + 1) * P.tiltAmt * 0.6;
    this.heat[i] = clamp(this.heat[i] + (f.heat - this.heat[i] * 0.5) * dt, 0, 1);
    const k = burstKick(P, x, y);
    this.vx[i] = (this.vx[i] + ax * dt + k.vx) * Math.exp(-2.6 * dt);
    this.vy[i] = (this.vy[i] + ay * dt + k.vy) * Math.exp(-2.6 * dt);
    this.ox[i] += this.vx[i] * dt;
    this.oy[i] += this.vy[i] * dt;
  }
}
