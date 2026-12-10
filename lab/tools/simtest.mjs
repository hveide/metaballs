// Headless check of a simulation preset: runs it for a few minutes of simulated
// time and reports whether blobs keep moving, how far they travel, how jittery
// they are, and what a step costs. No browser needed.
//
//   node lab/tools/simtest.mjs                 lava lamp, landscape
//   node lab/tools/simtest.mjs fluid           any Simulation preset id
//   node lab/tools/simtest.mjs lamp 1 2.2      portrait (half extents x, y)
//   node lab/tools/simtest.mjs fluid 1.6 1 '{"fluidCohesion":1.5}'   override params

import { DEFAULTS, CATEGORIES } from '../src/presets.js';
import { createSim } from '../src/sims/index.js';

const id = process.argv[2] || 'lamp';
const ax = Number(process.argv[3] || 1.6);
const ay = Number(process.argv[4] || 1);
const override = JSON.parse(process.argv[5] || '{}');

const found = CATEGORIES.find((c) => c.id === 'sim').presets.find((x) => x.id === id);
if (!found) {
  console.error(`Unknown simulation preset "${id}".`);
  process.exit(1);
}
const p = { ...DEFAULTS, ...found.p, ...override };
const B = { ax, ay };
const P = { active: false, mode: 'none', x: 0, y: 0, vx: 0, vy: 0, strength: 1, radius: 0.6, gx: 0, gy: -1, tiltAmt: 0, burst: null };

const sim = createSim(p.sim);
sim.reset(p, B);
const dt = 1 / 30;
const warmup = 40;
const total = 240;

const n = sim.out.n;
const lo = new Float32Array(n).fill(1e9);
const hi = new Float32Array(n).fill(-1e9);
const px = new Float32Array(n);
const py = new Float32Array(n);
const pvx = new Float32Array(n);
const pvy = new Float32Array(n);
let speed = 0;
let spread = 0;
let spreadN = 0;
let jitter = 0;
let samples = 0;
let steps = 0;
let first = true;

const t0 = performance.now();
for (let t = 0; t < total; t += dt) {
  sim.step(dt, p, B, P);
  steps++;
  if (t < warmup) continue;
  const pos = sim.out.pos;
  for (let i = 0; i < n; i++) {
    const x = pos[i * 4];
    const y = pos[i * 4 + 1];
    lo[i] = Math.min(lo[i], y);
    hi[i] = Math.max(hi[i], y);
    if (!first) {
      const vx = (x - px[i]) / dt;
      const vy = (y - py[i]) / dt;
      speed += Math.hypot(vx, vy);
      jitter += Math.hypot(vx - pvx[i], vy - pvy[i]); // change of velocity between frames
      samples++;
      pvx[i] = vx;
      pvy[i] = vy;
    }
    px[i] = x;
    py[i] = y;
  }
  // How spread out the bodies are vertically at this instant.
  let m = 0;
  for (let i = 0; i < n; i++) m += py[i];
  m /= n;
  let v = 0;
  for (let i = 0; i < n; i++) v += (py[i] - m) * (py[i] - m);
  spread += Math.sqrt(v / n) / ay;
  spreadN++;
  first = false;
}
const ms = (performance.now() - t0) / steps;

let travel = 0;
let bad = 0;
for (let i = 0; i < n; i++) travel += (hi[i] - lo[i]) / (2 * ay);
for (let i = 0; i < n * 4; i++) if (!Number.isFinite(sim.out.pos[i])) bad++;

console.log(
  JSON.stringify(
    {
      preset: id,
      sim: p.sim,
      bodies: n,
      meanSpeed: +(speed / samples).toFixed(3), // world units per second; the short screen side is 2 units
      jitter: +(jitter / samples).toFixed(4), // should stay well below meanSpeed
      meanVerticalTravel: +(travel / n).toFixed(2), // 1.0 = full screen height
      verticalSpread: +(spread / spreadN).toFixed(2), // 0.58 = evenly spread, near 0 = all moving as one clump
      msPerStep: +ms.toFixed(3),
      nonFinite: bad,
    },
    null,
    2,
  ),
);
