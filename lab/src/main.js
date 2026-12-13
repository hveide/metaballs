// Lab bootstrap: state, frame pacing, and the glue between simulation, renderer
// and UI.

import { createContext, GpuTimer } from './gl.js';
import { DEFAULTS, CATEGORIES, LOOKS, RESET_KEYS, KEY_CATEGORY, preset } from './presets.js';
import { createSim } from './sims/index.js';
import { Backdrop } from './sims/backdrop.js';
import { createEngine } from './render/index.js';
import { Pointer, interactionEnabled } from './interact.js';
import { createUI } from './ui.js';

const STORE = 'metaballs-lab/v1';
const COLOR_MODES = ['heat', 'height', 'facing', 'normal'];
const CAP = 1024; // most balls/particles a frame can carry

const canvas = document.getElementById('gl');
const frameEl = document.getElementById('frame');
const stageEl = document.getElementById('stage');
const errorEl = document.getElementById('error');

function fail(err) {
  errorEl.hidden = false;
  errorEl.textContent = String(err && err.message ? err.message : err);
  console.error(err);
}

// ---------------------------------------------------------------- state

function applyPresetTo(s, catId, id) {
  const pr = preset(catId, id);
  if (!pr) return false;
  Object.assign(s.params, pr.p);
  s.sel[catId] = id;
  return true;
}

function applyLookTo(s, id) {
  const look = LOOKS.find((l) => l.id === id);
  if (!look) return false;
  for (const cat in look.pick) applyPresetTo(s, cat, look.pick[cat]);
  s.sel.look = id;
  return true;
}

function freshState() {
  const s = { params: { ...DEFAULTS }, sel: {}, tab: 'look', aspect: 'fill', panel: true, paused: false };
  applyPresetTo(s, 'power', 'balanced');
  applyLookTo(s, 'lamp');
  return s;
}

function loadState() {
  const s = freshState();
  if (new URLSearchParams(location.search).has('fresh')) return s;
  try {
    const j = JSON.parse(localStorage.getItem(STORE) || 'null');
    if (j && j.params) {
      for (const k in DEFAULTS) {
        if (k in j.params && typeof j.params[k] === typeof DEFAULTS[k]) s.params[k] = j.params[k];
      }
      s.sel = { ...s.sel, ...(j.sel || {}) };
      s.tab = j.tab || 'look';
      s.aspect = j.aspect || 'fill';
      s.panel = j.panel !== false;
    }
  } catch {
    /* unreadable saved state: start fresh */
  }
  return s;
}

let saveTimer = 0;
function save() {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(() => {
    try {
      const { params, sel, tab, aspect, panel } = state;
      localStorage.setItem(STORE, JSON.stringify({ params, sel, tab, aspect, panel }));
    } catch {
      /* storage unavailable */
    }
  }, 300);
}

const state = loadState();

// ---------------------------------------------------------------- derived values

function hexLin(hex) {
  const n = parseInt(hex.slice(1), 16);
  const r = ((n >> 16) & 255) / 255;
  const g = ((n >> 8) & 255) / 255;
  const b = (n & 255) / 255;
  return [r * r, g * g, b * b]; // squared: matches the sqrt at the end of the shader
}

const mix3 = (a, b, t, k = 1) => new Float32Array([(a[0] + (b[0] - a[0]) * t) * k, (a[1] + (b[1] - a[1]) * t) * k, (a[2] + (b[2] - a[2]) * t) * k]);

function derive(p) {
  const c = (h) => new Float32Array(hexLin(h));
  const bgTop = c(p.bgTop);
  const bgBot = c(p.bgBot);
  const colA = c(p.colA);
  const lightCol = c(p.lightCol);
  return {
    colA,
    colB: c(p.colB),
    bgTop,
    bgBot,
    rimCol: c(p.rimCol),
    lightCol,
    haloCol: c(p.haloCol),
    envHi: mix3(bgTop, lightCol, 0.6),
    envLo: mix3(bgBot, colA, 0.2, 0.7),
    matA: new Float32Array([p.diffuse, p.wrap, p.spec, p.gloss]),
    matB: new Float32Array([p.rim, p.rimPow, p.env, p.metal]),
    matC: new Float32Array([p.emit, p.ao, p.sss, p.glowCore]),
    matD: new Float32Array([p.irid, p.halo, p.lamp, p.vignette]),
    colorMode: Math.max(0, COLOR_MODES.indexOf(p.colorMode)),
  };
}

// ---------------------------------------------------------------- GL, sim, engines

const gl = createContext(canvas);
if (!gl) fail('WebGL2 is not available in this browser.');
const timer = gl ? new GpuTimer(gl) : null;
const emptyVao = gl ? gl.createVertexArray() : null;

canvas.addEventListener('webglcontextlost', (e) => e.preventDefault());
canvas.addEventListener('webglcontextrestored', () => location.reload());

const engines = {};
function engine(name) {
  if (!engines[name]) engines[name] = createEngine(gl, name);
  return engines[name];
}

const pointer = new Pointer(canvas);
pointer.enabled = interactionEnabled(state.params);
const B = { ax: 1, ay: 1 }; // world half extents; the short side is always 1

const backdrop = new Backdrop(); // the massive far blobs
let sim = null;
let simType = '';
let simDirty = true;
function ensureSim() {
  const p = state.params;
  if (!sim || simType !== p.sim) {
    sim = createSim(p.sim);
    simType = p.sim;
    simDirty = true;
  }
  if (simDirty) {
    sim.reset(p, B);
    simDirty = false;
  }
}

// Per-frame description handed to the engine.
const F = {
  w: 1, h: 1, ax: 1, ay: 1, n: 0,
  pos: new Float32Array(CAP * 4),
  heat: new Float32Array(CAP),
  p: state.params,
  d: derive(state.params),
  L: new Float32Array([-0.44, 0.64, 0.61]),
  camOff: [0, 0],
  back: backdrop.out,
  backN: 0,
  backOff: [0, 0],
  vao: emptyVao,
};

// ---------------------------------------------------------------- layout

let layoutDirty = true;
let adapt = 1; // extra downscale chosen by the GPU budget, 0.5..1
let battery = null;
const onBattery = () => !!battery && !battery.charging;

function layout() {
  const p = state.params;
  const sw = stageEl.clientWidth;
  const sh = stageEl.clientHeight;
  const a = state.aspect === 'phone' ? 9 / 20 : state.aspect === 'laptop' ? 16 / 10 : 0;
  let cw = sw;
  let ch = sh;
  if (a) {
    const mw = Math.max(sw - 40, 50);
    const mh = Math.max(sh - 40, 50);
    cw = Math.min(mw, mh * a);
    ch = cw / a;
    frameEl.style.width = cw + 'px';
    frameEl.style.height = ch + 'px';
  } else {
    frameEl.style.width = '100%';
    frameEl.style.height = '100%';
  }
  document.body.classList.toggle('framed', !!a);
  if (cw < 2 || ch < 2) return;

  // Internal resolution. The browser scales the canvas up to its CSS size for
  // free, so shading fewer pixels is a direct saving.
  const dpr = Math.min(window.devicePixelRatio || 1, p.maxDpr);
  const scale = p.resScale * adapt;
  const w = Math.max(32, Math.round(cw * dpr * scale));
  const h = Math.max(32, Math.round(ch * dpr * scale));
  if (canvas.width !== w || canvas.height !== h) {
    canvas.width = w;
    canvas.height = h;
  }
  F.w = w;
  F.h = h;

  const asp = cw / ch;
  const ax = asp >= 1 ? asp : 1;
  const ay = asp >= 1 ? 1 : 1 / asp;
  if (Math.abs(ax - B.ax) > 0.01 || Math.abs(ay - B.ay) > 0.01) {
    B.ax = ax;
    B.ay = ay;
    simDirty = true;
  }
  F.ax = pointer.ax = B.ax;
  F.ay = pointer.ay = B.ay;
}

new ResizeObserver(() => {
  layoutDirty = true;
  kick();
  if (state.paused) redraw();
}).observe(stageEl);

// ---------------------------------------------------------------- per-frame work

const lightRaw = [-0.45, 0.65, 0.62];
let blobR = 0;
let blobX = 0;
let blobY = 0;

function updateRig(dt) {
  const p = state.params;
  // Key light: fixed, or steered by the pointer.
  const follow = p.lightFollow > 0 && pointer.inside;
  const tx = follow ? pointer.nx * 0.9 : -0.45;
  const ty = follow ? pointer.ny * 0.9 + 0.2 : 0.65;
  const tz = follow ? 0.55 : 0.62;
  const kl = 1 - Math.exp(-3 * dt);
  lightRaw[0] += (tx - lightRaw[0]) * kl;
  lightRaw[1] += (ty - lightRaw[1]) * kl;
  lightRaw[2] += (tz - lightRaw[2]) * kl;
  const l = Math.hypot(lightRaw[0], lightRaw[1], lightRaw[2]) || 1;
  F.L[0] = lightRaw[0] / l;
  F.L[1] = lightRaw[1] / l;
  F.L[2] = lightRaw[2] / l;

  // Parallax: the camera slides a little with device tilt, or with the pointer.
  const sx = pointer.hasTilt ? pointer.tiltX : pointer.inside ? pointer.nx : 0;
  const sy = pointer.hasTilt ? -pointer.tiltY : pointer.inside ? pointer.ny : 0;
  const kc = 1 - Math.exp(-4 * dt);
  F.camOff[0] += (sx * p.parallax * 0.7 - F.camOff[0]) * kc;
  F.camOff[1] += (sy * p.parallax * 0.7 - F.camOff[1]) * kc;

  // Finger blob: grows in under the pointer and trails it slightly.
  const target = p.pointerBlob > 0 && pointer.active ? p.pointerBlob : 0;
  if (blobR < 0.004) {
    blobX = pointer.x;
    blobY = pointer.y;
  }
  const kb = 1 - Math.exp(-7 * dt);
  blobX += (pointer.x - blobX) * kb;
  blobY += (pointer.y - blobY) * kb;
  blobR += (target - blobR) * (1 - Math.exp(-5 * dt));
}

function buildFrame() {
  const p = state.params;
  const o = sim.out;
  const eng = engine(p.engine);
  let n = Math.min(o.n, eng.maxBalls - 1, CAP - 1);
  F.pos.set(o.pos.subarray(0, n * 4));
  F.heat.set(o.heat.subarray(0, n));
  if (blobR > 0.004) {
    F.pos[n * 4] = blobX;
    F.pos[n * 4 + 1] = blobY;
    F.pos[n * 4 + 2] = 0.12;
    F.pos[n * 4 + 3] = blobR;
    F.heat[n] = 0.85;
    n++;
  }
  if (p.engine !== 'raymarch') {
    // The flat engines get the same perspective the raymarcher would apply:
    // nearer blobs are drawn larger and shift more with parallax.
    const cam = p.camDist;
    const cx = F.camOff[0];
    const cy = F.camOff[1];
    for (let i = 0; i < n; i++) {
      const s = cam / (cam - F.pos[i * 4 + 2]);
      F.pos[i * 4] = cx + (F.pos[i * 4] - cx) * s;
      F.pos[i * 4 + 1] = cy + (F.pos[i * 4 + 1] - cy) * s;
      F.pos[i * 4 + 3] *= s;
    }
  }
  F.n = n;
  F.p = p;

  // Far layer. Being far away, it shifts with the camera rather than against
  // it, which is what separates the two layers when the view moves.
  backdrop.update(p, B);
  F.backN = backdrop.n;
  F.backOff[0] = F.camOff[0] * p.backDepth * 0.5;
  F.backOff[1] = F.camOff[1] * p.backDepth * 0.5;
}

function stepSim(dt) {
  const p = state.params;
  const simDt = dt * p.speed;
  // Keep individual steps short so a low frame rate cannot destabilise the physics.
  const subs = Math.min(6, Math.max(1, Math.ceil(simDt / 0.034)));
  for (let s = 0; s < subs; s++) {
    sim.step(simDt / subs, p, B, pointer);
    pointer.burst = null;
  }
  backdrop.advance(simDt, p);
}

function frame(dt, now) {
  if (layoutDirty) {
    layout();
    layoutDirty = false;
  }
  ensureSim();
  const t0 = performance.now();
  pointer.update(dt, now, state.params);
  stepSim(dt);
  updateRig(dt);
  buildFrame();
  const t1 = performance.now();
  timer.poll();
  timer.begin();
  engine(state.params.engine).draw(F);
  timer.end();
  stats(now, t1 - t0, performance.now() - t1);
}

// Draw the current state again without advancing time (used while paused).
function redraw() {
  if (!gl || broken) return;
  try {
    if (layoutDirty) {
      layout();
      layoutDirty = false;
    }
    ensureSim();
    updateRig(0);
    buildFrame();
    engine(state.params.engine).draw(F);
  } catch (err) {
    broken = true;
    fail(err);
  }
}

// ---------------------------------------------------------------- pacing

// The loop renders at a capped rate rather than on every display refresh. Slow
// gloopy motion reads fine at 20-30 fps, and frames not drawn are the cheapest
// frames there are. For long gaps it sleeps on a timer and only then asks for
// an animation frame, so the page is not woken 60 times a second for nothing.
// It stops entirely while the page is hidden or paused.

let due = performance.now(); // when the next frame should be drawn
let prevFrame = performance.now(); // when the last one was
let running = false;
let broken = false;
let lastActivity = -1e9;

function targetFps() {
  const p = state.params;
  let fps = performance.now() - lastActivity < 1500 ? Math.max(p.fps, p.boostFps) : p.fps;
  if (p.autoSaver && onBattery()) fps = Math.min(fps, 20);
  return fps;
}

const shouldRun = () => !!gl && !broken && !state.paused && !document.hidden;

function schedule() {
  if (!shouldRun()) {
    running = false;
    return;
  }
  running = true;
  const wait = due - performance.now();
  if (wait > 22) setTimeout(() => requestAnimationFrame(tick), wait - 12);
  else requestAnimationFrame(tick);
}

function tick(now) {
  if (!shouldRun()) {
    running = false;
    return;
  }
  if (now < due - 1.5) {
    schedule();
    return;
  }
  // Advance the deadline by exactly one interval instead of restarting it from
  // "now". On displays whose refresh is not a multiple of the target (60 fps
  // on 144 Hz, say) the frames then land unevenly but average the right rate,
  // instead of snapping up to the next faster rate the display offers.
  const interval = 1000 / targetFps();
  due = now - due > interval ? now + interval : due + interval;
  let dt = (now - prevFrame) / 1000;
  prevFrame = now;
  if (!(dt > 0) || dt > 0.25) dt = interval / 1000;
  try {
    frame(dt, now);
  } catch (err) {
    broken = true;
    fail(err);
    return;
  }
  schedule();
}

function kick() {
  if (running || !shouldRun()) return;
  due = prevFrame = performance.now();
  schedule();
}

document.addEventListener('visibilitychange', () => {
  if (!document.hidden) kick();
});
pointer.onActivity = () => {
  lastActivity = performance.now();
};
if (navigator.getBattery) {
  navigator.getBattery().then(
    (b) => {
      battery = b;
    },
    () => {},
  );
}

// ---------------------------------------------------------------- stats and adaptive scale

let statT = performance.now();
let statFrames = 0;
let simAcc = 0;
let drawAcc = 0;

function stats(now, simMs, drawMs) {
  statFrames++;
  simAcc += simMs;
  drawAcc += drawMs;
  const span = now - statT;
  if (span < 500) return;
  const fps = (statFrames * 1000) / span;
  const p = state.params;
  const gpu = timer.ms;

  // Adaptive scale: if the GPU is busy for more than the budgeted share of
  // each second, shade fewer pixels. Only ever lowers the chosen scale.
  if (p.adaptive && gpu != null) {
    const busy = (gpu * fps) / 10;
    if (busy > p.gpuBudget * 1.1 && adapt > 0.5) {
      adapt = Math.max(0.5, adapt * 0.9);
      layoutDirty = true;
    } else if (busy < p.gpuBudget * 0.6 && adapt < 1) {
      adapt = Math.min(1, adapt * 1.06);
      layoutDirty = true;
    }
  } else if (adapt !== 1) {
    adapt = 1;
    layoutDirty = true;
  }

  const lines = [];
  lines.push(
    `${fps.toFixed(0)} fps` + (gpu != null ? `  gpu ${gpu.toFixed(2)} ms  ${((gpu * fps) / 10).toFixed(1)}% busy` : '  gpu time n/a'),
  );
  lines.push(`${F.w}×${F.h}  ${(p.resScale * adapt).toFixed(2)}× scale  ${((F.w * F.h * fps) / 1e6).toFixed(1)} Mpx/s`);
  lines.push(`${p.sim} → ${p.engine}  ${F.n} ${p.sim === 'fluid' ? 'particles' : 'blobs'}  cpu ${((simAcc + drawAcc) / statFrames).toFixed(2)} ms`);
  if (battery) lines.push(`battery ${Math.round(battery.level * 100)}%${battery.charging ? '' : ', discharging'}`);
  ui.setHud(lines.join('\n'));

  statT = now;
  statFrames = 0;
  simAcc = 0;
  drawAcc = 0;
}

// ---------------------------------------------------------------- actions (used by the UI)

let engineForced = null; // engine settings to restore when leaving the particle fluid

// Particle fluid can only be drawn by the splat engine.
function reconcile(prevSim, engineChosen) {
  const p = state.params;
  if (engineChosen) engineForced = null;
  if (p.sim === 'fluid' && p.engine !== 'splat') {
    engineForced = { engine: p.engine, camDist: p.camDist, sel: state.sel.engine };
    p.engine = 'splat';
    state.sel.engine = 'splat';
  } else if (p.sim !== 'fluid' && prevSim === 'fluid' && engineForced) {
    p.engine = engineForced.engine;
    p.camDist = engineForced.camDist;
    state.sel.engine = engineForced.sel;
    engineForced = null;
  }
}

function changed(keys, full) {
  F.d = derive(state.params);
  if (!keys || keys.some((k) => RESET_KEYS.includes(k))) simDirty = true;
  const enabled = interactionEnabled(state.params);
  if (!enabled && pointer.enabled) {
    pointer.clear();
    lastActivity = -1e9;
    F.camOff.fill(0);
    lightRaw.splice(0, 3, -0.45, 0.65, 0.62);
    blobR = 0;
    if (!simDirty && sim?.off) {
      sim.off.clear();
      sim.step(0, state.params, B, pointer);
    }
  }
  pointer.enabled = enabled;
  layoutDirty = true;
  save();
  if (full) ui.render();
  kick();
  if (state.paused) redraw();
}

const app = {
  state,

  selectTab(id) {
    state.tab = id;
    save();
    ui.render();
  },

  applyPreset(catId, id) {
    const prevSim = state.params.sim;
    const before = { ...state.params };
    if (!applyPresetTo(state, catId, id)) return;
    state.sel.look = null;
    reconcile(prevSim, catId === 'engine');
    changed(Object.keys(before).filter((k) => before[k] !== state.params[k]), true);
  },

  applyLook(id) {
    const prevSim = state.params.sim;
    const before = { ...state.params };
    if (!applyLookTo(state, id)) return;
    reconcile(prevSim, true);
    changed(Object.keys(before).filter((k) => before[k] !== state.params[k]), true);
  },

  setParam(key, value) {
    if (state.params[key] === value) return;
    state.params[key] = value;
    const cat = KEY_CATEGORY[key];
    const wasPreset = cat && state.sel[cat] != null;
    if (cat) state.sel[cat] = null;
    state.sel.look = null;
    changed([key], false);
    if (wasPreset) ui.clearActivePreset();
    else ui.marks();
  },

  cyclePreset(dir) {
    if (state.tab === 'look') {
      const i = LOOKS.findIndex((l) => l.id === state.sel.look);
      app.applyLook(LOOKS[(i + dir + LOOKS.length) % LOOKS.length].id);
      return;
    }
    const cat = CATEGORIES.find((c) => c.id === state.tab);
    let list = cat.presets;
    if (cat.id === 'engine' && state.params.sim === 'fluid') list = list.filter((x) => x.p.engine === 'splat');
    const i = list.findIndex((x) => x.id === state.sel[cat.id]);
    app.applyPreset(cat.id, list[(i + dir + list.length) % list.length].id);
  },

  shuffle() {
    const prevSim = state.params.sim;
    const pick = (list) => list[Math.floor(Math.random() * list.length)];
    for (const cat of CATEGORIES) {
      if (cat.id === 'power' || cat.appOnly) continue;
      applyPresetTo(state, cat.id, pick(cat.presets).id);
    }
    state.sel.look = null;
    reconcile(prevSim, true);
    changed(null, true);
  },

  reseed() {
    state.params.seed = (state.params.seed % 50) + 1;
    changed(['seed'], true);
  },

  togglePause() {
    state.paused = !state.paused;
    ui.marks();
    kick();
  },

  togglePanel() {
    state.panel = !state.panel;
    save();
    ui.marks();
    layoutDirty = true;
  },

  setAspect(mode) {
    state.aspect = mode;
    layoutDirty = true;
    save();
    ui.marks();
    kick();
    if (state.paused) redraw();
  },

  async copyConfig() {
    const text = JSON.stringify({ presets: state.sel, params: state.params }, null, 2);
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      console.log(text);
      return false;
    }
  },
};

const ui = createUI(app);

// Console/testing hooks: lab.advance(30) fast-forwards the simulation 30 s.
window.lab = {
  app,
  state,
  frame: F,
  get sim() {
    return sim;
  },
  // For tests: start the simulation and the far layer over from time zero.
  restart() {
    simDirty = true;
    backdrop.t = 0;
    ensureSim();
  },
  advance(seconds, step = 1 / 30) {
    ensureSim();
    for (let t = 0; t < seconds; t += step) {
      pointer.update(step, performance.now(), state.params);
      stepSim(step);
    }
    redraw();
  },
};

kick();
