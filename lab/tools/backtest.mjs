// Headless check of the far layer: for every Scene preset, in landscape and
// portrait, how fast the giant blobs drift, how often they are on screen, and
// how often the first two overlap (and so merge).
//
//   node lab/tools/backtest.mjs

import { DEFAULTS, CATEGORIES } from '../src/presets.js';
import { Backdrop } from '../src/sims/backdrop.js';
for (const [ax, ay] of [[1.6, 1], [1, 2.2]]) {
  for (const pr of CATEGORIES.find((c) => c.id === 'scene').presets) {
    const p = { ...DEFAULTS, ...pr.p };
    if (!p.backCount) continue;
    const b = new Backdrop(); const B = { ax, ay }; const dt = 1 / 30;
    let sp = 0, n = 0, vis = 0, touch = 0, frames = 0; let prev = null;
    for (let t = 0; t < 600; t += dt) {
      b.advance(dt, p); b.update(p, B);
      const o = Array.from(b.out);
      if (prev) for (let i = 0; i < b.n; i++) { sp += Math.hypot(o[i*4]-prev[i*4], o[i*4+1]-prev[i*4+1]) / dt; n++; }
      for (let i = 0; i < b.n; i++) { if (Math.abs(o[i*4]) < ax + o[i*4+2]*0.5 && Math.abs(o[i*4+1]) < ay + o[i*4+2]*0.5) vis++; }
      if (b.n > 1 && Math.hypot(o[0]-o[4], o[1]-o[5]) < o[2] + o[6]) touch++;
      frames++; prev = o;
    }
    console.log(`${ax}x${ay} ${pr.id.padEnd(6)} speed ${(sp/n).toFixed(3)} u/s  on-screen ${(vis/frames/b.n*100).toFixed(0)}%  first two overlapping ${(touch/frames*100).toFixed(0)}%`);
  }
}
