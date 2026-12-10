// Every tunable value in the lab, and the presets that set groups of them.
//
// A preset is a patch: a handful of keys and values. Presets are grouped into
// categories, and picking one in a category only touches that category's keys,
// so categories can be mixed freely. A "look" picks one preset per category.

export const DEFAULTS = {
  // --- simulation
  sim: 'lava', // lava | drift | flow | cluster | fluid
  seed: 7,
  depth: 0.45, // half depth of the volume blobs move in
  buoyancy: 0.32,
  heatRate: 0.3,
  coolRate: 0.3,
  drag: 2.2,
  cohesion: 0.3,
  pool: 1,
  wander: 0.05,
  driftRange: 0.85,
  driftRate: 0.12,
  flowScale: 1.5,
  flowSpeed: 0.2,
  clusterRadius: 0.55,
  clusterSpin: 0.25,
  clusterCore: 1,
  particles: 260,
  fluidCohesion: 1,
  fluidViscosity: 1,

  // --- scene: the far layer of massive, out-of-focus blobs, and the camera
  backCount: 2,
  backSize: 0.7, // radius; 1.0 is half the short side of the screen
  backBlur: 0.2, // width of the soft edge, same units
  backFog: 0.5, // how far it fades into the background
  backSpeed: 0.6, // relative to the foreground
  backDepth: 0.6, // how much it lags behind the foreground when the view moves
  parallax: 0.35, // how far the camera slides with the pointer or device tilt

  // --- tuning
  speed: 1,
  count: 9,
  size: 0.26, // blob radius; 1.0 is half the short side of the screen
  sizeVar: 0.5,
  blend: 0.55, // how readily blobs merge

  // --- renderer
  engine: 'raymarch', // raymarch | slab | splat
  camDist: 5,
  fieldScale: 0.5,

  // --- material
  diffuse: 0.85,
  wrap: 0.6,
  spec: 0.3,
  gloss: 36,
  rim: 0.25,
  rimPow: 2.5,
  env: 0.15,
  metal: 0,
  emit: 0.3,
  ao: 0.7,
  sss: 0.6,
  glowCore: 0,
  irid: 0,

  // --- colors
  colA: '#e8231a',
  colB: '#ffb019',
  bgTop: '#12040c',
  bgBot: '#2c0a06',
  rimCol: '#ffd08a',
  lightCol: '#fff1d6',
  haloCol: '#ff5a1e',
  colorMode: 'heat', // heat | height | facing | normal
  halo: 0.35, // > 0 glow, < 0 soft shadow
  lamp: 0.8,
  vignette: 0.5,

  // --- interaction
  pointerMode: 'heat', // none | heat | push | pull | stir | swirl
  pointerStrength: 1,
  pointerRadius: 0.6,
  pointerBlob: 0,
  lightFollow: 0,
  tilt: 0,
  tapBurst: 0,

  // --- power
  fps: 30,
  boostFps: 30,
  resScale: 0.5,
  maxDpr: 1.5,
  steps: 28,
  adaptive: true,
  gpuBudget: 10,
  autoSaver: true,

  // --- general (app only): multipliers on top of whatever look is chosen
  sizeMul: 1,
  countMul: 1,
  speedMul: 1,
  brightness: 1,

  // --- camera (app only). Angles are in degrees.
  zoom: 1,
  panX: 0, // -1..1, in half screen widths
  panY: 0,
  yaw: 0,
  pitch: 0,
  roll: 0,
  sway: 0, // how far the camera slowly swings by itself
  swaySpeed: 1,
};

// Changing any of these rebuilds the simulation.
export const RESET_KEYS = ['sim', 'seed', 'count', 'size', 'sizeVar', 'particles', 'pool', 'clusterCore'];

const R = (key, label, min, max, step, when) => ({ type: 'range', key, label, min, max, step, when });
const S = (key, label, options, when) => ({ type: 'select', key, label, options, when });
const T = (key, label) => ({ type: 'toggle', key, label });
const K = (key, label) => ({ type: 'color', key, label });

// Conditions for showing a control. The plain-data `spec` is what gets exported
// to the native engine, which cannot run these functions.
const when = (key, names) => Object.assign((p) => names.includes(p[key]), { spec: { key, in: names } });
const isSim = (...names) => when('sim', names);
const isEngine = (...names) => when('engine', names);

const theme = (id, name, colA, colB, bgTop, bgBot, rimCol, lightCol, haloCol, rest) => ({
  id,
  name,
  p: { colA, colB, bgTop, bgBot, rimCol, lightCol, haloCol, colorMode: 'heat', halo: 0.3, lamp: 0.5, vignette: 0.45, ...rest },
});

export const CATEGORIES = [
  {
    id: 'sim',
    label: 'Simulation',
    presets: [
      { id: 'lamp', name: 'Lava lamp', note: 'heat rises, pool below', p: { sim: 'lava', pool: 1, buoyancy: 0.32, heatRate: 0.3, coolRate: 0.3, drag: 2.2, cohesion: 0.3, wander: 0.06, depth: 0.45 } },
      { id: 'lampfree', name: 'Free blobs', note: 'convection, no pool', p: { sim: 'lava', pool: 0, buoyancy: 0.26, heatRate: 0.3, coolRate: 0.3, drag: 2.2, cohesion: 0.35, wander: 0.09, depth: 0.45 } },
      { id: 'drift', name: 'Slow drift', note: 'parametric paths', p: { sim: 'drift', driftRange: 0.85, driftRate: 0.12, depth: 0.45 } },
      { id: 'orbit', name: 'Tight orbit', note: 'always merging', p: { sim: 'drift', driftRange: 0.42, driftRate: 0.2, depth: 0.3 } },
      { id: 'flow', name: 'Curl flow', note: 'large lazy swirls', p: { sim: 'flow', flowScale: 1.5, flowSpeed: 0.2, depth: 0.35 } },
      { id: 'eddies', name: 'Eddies', note: 'smaller, busier swirls', p: { sim: 'flow', flowScale: 3, flowSpeed: 0.28, depth: 0.35 } },
      { id: 'cluster', name: 'Cluster', note: 'core with satellites', p: { sim: 'cluster', clusterRadius: 0.62, clusterSpin: 0.25, clusterCore: 1.5 } },
      { id: 'swarm', name: 'Loose swarm', note: 'orbits, no core', p: { sim: 'cluster', clusterRadius: 0.9, clusterSpin: 0.18, clusterCore: 0 } },
      { id: 'fluid', name: 'Particle fluid', note: 'real splitting, splat only', p: { sim: 'fluid', particles: 260, fluidCohesion: 1, fluidViscosity: 1, buoyancy: 0.32, heatRate: 0.3, coolRate: 0.3, drag: 2.2, depth: 0.45 } },
      { id: 'fluid0', name: 'Zero-g fluid', note: 'cohesion only', p: { sim: 'fluid', particles: 300, fluidCohesion: 0.9, fluidViscosity: 2, buoyancy: 0.05, heatRate: 0.3, coolRate: 0.3, drag: 1.4, depth: 0.45 } },
    ],
    controls: [
      R('seed', 'Seed', 1, 50, 1),
      R('depth', 'Depth', 0, 0.9, 0.01),
      R('buoyancy', 'Buoyancy', 0, 0.8, 0.01, isSim('lava', 'fluid')),
      R('heatRate', 'Heating', 0.05, 1.5, 0.01, isSim('lava', 'fluid')),
      R('coolRate', 'Cooling', 0.05, 1.5, 0.01, isSim('lava', 'fluid')),
      R('drag', 'Drag', 0.8, 5, 0.05, isSim('lava', 'fluid')),
      R('cohesion', 'Stickiness', 0, 2, 0.01, isSim('lava')),
      R('pool', 'Pool', 0, 1.5, 0.01, isSim('lava')),
      R('wander', 'Wander', 0, 0.3, 0.005, isSim('lava')),
      R('driftRange', 'Range', 0.2, 1, 0.01, isSim('drift')),
      R('driftRate', 'Rate', 0.03, 0.5, 0.005, isSim('drift')),
      R('flowScale', 'Swirl detail', 0.6, 4, 0.05, isSim('flow')),
      R('flowSpeed', 'Flow speed', 0.05, 0.6, 0.005, isSim('flow')),
      R('clusterRadius', 'Radius', 0.25, 1.2, 0.01, isSim('cluster')),
      R('clusterSpin', 'Spin', 0.05, 0.8, 0.005, isSim('cluster')),
      R('clusterCore', 'Core size', 0, 1.6, 0.01, isSim('cluster')),
      R('particles', 'Particles', 80, 600, 10, isSim('fluid')),
      R('fluidCohesion', 'Surface tension', 0, 1.6, 0.01, isSim('fluid')),
      R('fluidViscosity', 'Viscosity', 0, 2.5, 0.01, isSim('fluid')),
    ],
  },
  {
    id: 'scene',
    label: 'Scene',
    presets: [
      { id: 'two', name: 'Two giants', note: 'blurred, far behind', p: { backCount: 2, backSize: 0.7, backBlur: 0.2, backFog: 0.5, backSpeed: 0.6, backDepth: 0.6, parallax: 0.35 } },
      { id: 'one', name: 'One giant', note: 'a single huge mass', p: { backCount: 1, backSize: 0.8, backBlur: 0.22, backFog: 0.5, backSpeed: 0.6, backDepth: 0.6, parallax: 0.35 } },
      { id: 'three', name: 'Three, drifting', note: 'merging and parting', p: { backCount: 3, backSize: 0.55, backBlur: 0.18, backFog: 0.5, backSpeed: 0.8, backDepth: 0.6, parallax: 0.35 } },
      { id: 'haze', name: 'Distant haze', note: 'very soft, very far', p: { backCount: 2, backSize: 0.95, backBlur: 0.45, backFog: 0.72, backSpeed: 0.4, backDepth: 1, parallax: 0.35 } },
      { id: 'near', name: 'Close behind', note: 'less blur, less fog', p: { backCount: 2, backSize: 0.6, backBlur: 0.08, backFog: 0.3, backSpeed: 0.8, backDepth: 0.3, parallax: 0.35 } },
      { id: 'none', name: 'Foreground only', note: 'no far layer', p: { backCount: 0, backSize: 0.85, backBlur: 0.2, backFog: 0.5, backSpeed: 0.6, backDepth: 0.6, parallax: 0.2 } },
    ],
    controls: [
      R('backCount', 'Giant blobs', 0, 3, 1),
      R('backSize', 'Size', 0.3, 1.6, 0.01),
      R('backBlur', 'Blur', 0, 0.6, 0.005),
      R('backFog', 'Fog', 0, 0.95, 0.01),
      R('backSpeed', 'Drift speed', 0, 2, 0.01),
      R('backDepth', 'Distance', 0, 1, 0.01),
      R('parallax', 'Parallax (pointer / tilt)', 0, 1, 0.01),
    ],
  },
  {
    id: 'engine',
    label: 'Renderer',
    presets: [
      { id: 'ray', name: 'Raymarch 3D', note: 'true depth, costliest', p: { engine: 'raymarch', camDist: 5 } },
      { id: 'raydeep', name: 'Raymarch close', note: 'stronger perspective', p: { engine: 'raymarch', camDist: 3.2 } },
      { id: 'slab', name: 'Slab 2.5D', note: 'real normals, very cheap', p: { engine: 'slab', camDist: 5 } },
      { id: 'splat', name: 'Splat field', note: 'handles particles', p: { engine: 'splat', camDist: 5, fieldScale: 0.5 } },
    ],
    controls: [
      R('camDist', 'Camera distance', 2.5, 12, 0.1),
      R('fieldScale', 'Field resolution', 0.2, 1, 0.05, isEngine('splat')),
    ],
  },
  {
    id: 'material',
    label: 'Material',
    presets: [
      { id: 'wax', name: 'Wax', p: { diffuse: 0.85, wrap: 0.6, spec: 0.3, gloss: 36, rim: 0.25, rimPow: 2.5, env: 0.15, metal: 0, emit: 0.3, ao: 0.7, sss: 0.6, glowCore: 0, irid: 0 } },
      { id: 'gloss', name: 'Glossy', p: { diffuse: 0.9, wrap: 0.3, spec: 0.9, gloss: 90, rim: 0.15, rimPow: 3, env: 0.5, metal: 0, emit: 0, ao: 0.7, sss: 0.1, glowCore: 0, irid: 0 } },
      { id: 'chrome', name: 'Liquid metal', p: { diffuse: 0.1, wrap: 0.2, spec: 1, gloss: 160, rim: 0.1, rimPow: 4, env: 1, metal: 1, emit: 0, ao: 0.8, sss: 0, glowCore: 0, irid: 0 } },
      { id: 'clay', name: 'Porcelain', p: { diffuse: 0.95, wrap: 0.55, spec: 0.35, gloss: 28, rim: 0.05, rimPow: 3, env: 0.25, metal: 0, emit: 0, ao: 1, sss: 0.15, glowCore: 0, irid: 0 } },
      { id: 'xray', name: 'X-ray rim', p: { diffuse: 0.05, wrap: 0, spec: 0.15, gloss: 60, rim: 1.5, rimPow: 2.2, env: 0, metal: 0, emit: 0, ao: 0.3, sss: 0, glowCore: 0, irid: 0 } },
      { id: 'glow', name: 'Soft glow', p: { diffuse: 0, wrap: 0, spec: 0, gloss: 20, rim: 0, rimPow: 2, env: 0, metal: 0, emit: 0.55, ao: 0, sss: 0, glowCore: 0.9, irid: 0 } },
      { id: 'jelly', name: 'Jelly', p: { diffuse: 0.6, wrap: 0.8, spec: 0.8, gloss: 120, rim: 0.5, rimPow: 2, env: 0.35, metal: 0, emit: 0.1, ao: 0.4, sss: 1, glowCore: 0, irid: 0 } },
      { id: 'matte', name: 'Matte', p: { diffuse: 1, wrap: 0.4, spec: 0.05, gloss: 10, rim: 0, rimPow: 2, env: 0, metal: 0, emit: 0, ao: 0.9, sss: 0, glowCore: 0, irid: 0 } },
      { id: 'pearl', name: 'Pearl', p: { diffuse: 0.7, wrap: 0.5, spec: 0.6, gloss: 70, rim: 0.2, rimPow: 3, env: 0.3, metal: 0, emit: 0, ao: 0.7, sss: 0.2, glowCore: 0, irid: 0.35 } },
    ],
    controls: [
      R('diffuse', 'Diffuse', 0, 1.5, 0.01),
      R('wrap', 'Light wrap', 0, 1, 0.01),
      R('spec', 'Highlight', 0, 2, 0.01),
      R('gloss', 'Gloss', 4, 300, 1),
      R('env', 'Reflection', 0, 1, 0.01),
      R('metal', 'Metal', 0, 1, 0.01),
      R('rim', 'Rim', 0, 3, 0.01),
      R('rimPow', 'Rim width', 0.5, 6, 0.05),
      R('emit', 'Self-glow', 0, 1.5, 0.01),
      R('glowCore', 'Core glow', 0, 1.5, 0.01),
      R('sss', 'Translucency', 0, 1.5, 0.01),
      R('ao', 'Seam shading', 0, 1, 0.01),
      R('irid', 'Iridescence', 0, 1, 0.01),
    ],
  },
  {
    id: 'colors',
    label: 'Colors',
    presets: [
      theme('lava', 'Lava', '#e8231a', '#ffb019', '#12040c', '#2c0a06', '#ffd08a', '#fff1d6', '#ff5a1e', { halo: 0.35, lamp: 0.8, vignette: 0.5 }),
      theme('ember', 'Ember (black)', '#b3160c', '#ff8a1c', '#000000', '#000000', '#ffb070', '#ffe9cf', '#ff3d00', { halo: 0.22, lamp: 0.25, vignette: 0 }),
      theme('mercury', 'Mercury', '#aab4c2', '#e9eef5', '#0a0d14', '#04050a', '#ffffff', '#ffffff', '#7f93b8', { colorMode: 'height', halo: 0.1, lamp: 0, vignette: 0.4 }),
      theme('xray', 'X-ray (black)', '#03070c', '#0a1826', '#000000', '#000000', '#cfeaff', '#bcdcff', '#2c5f8a', { colorMode: 'facing', halo: 0.16, lamp: 0, vignette: 0 }),
      theme('porcelain', 'Porcelain', '#dcd9d2', '#f4f2ec', '#e9e8e4', '#d2d0ca', '#ffffff', '#ffffff', '#000000', { colorMode: 'normal', halo: -0.3, lamp: 0, vignette: 0.3 }),
      theme('slime', 'Slime', '#0fae3c', '#b9ff3b', '#03110a', '#07200f', '#eaffb0', '#f4ffe0', '#3cff6a', { halo: 0.3, lamp: 0.5 }),
      theme('plasma', 'Plasma', '#6a18ff', '#ff3df2', '#07020f', '#150624', '#ffc4ff', '#fff0ff', '#b03cff', { halo: 0.4, lamp: 0.4 }),
      theme('ocean', 'Ocean', '#0a4bd8', '#22e0cf', '#020916', '#04162c', '#bff6ff', '#eaffff', '#1a8cff', { halo: 0.3, lamp: 0.5 }),
      theme('sunset', 'Sunset', '#ff2a6d', '#ffa530', '#160a26', '#33103a', '#ffe0b0', '#fff0e0', '#ff4d6d', { halo: 0.3, lamp: 0.6 }),
      theme('gold', 'Midnight gold', '#a8741c', '#ffe08a', '#070810', '#0e1122', '#fff3c4', '#fff6dc', '#ffb84a', { colorMode: 'height', halo: 0.18, lamp: 0.2 }),
      theme('aurora', 'Aurora', '#7a5cff', '#22e6a8', '#030814', '#0a1430', '#d8fff2', '#f0fff8', '#3ce6c0', { halo: 0.3, lamp: 0.4 }),
      theme('candy', 'Candy', '#59c9ff', '#ff6fb5', '#1a0b2a', '#2b1140', '#ffffff', '#ffffff', '#ff8fd0', { halo: 0.25, lamp: 0.4 }),
      theme('ruby', 'Ruby', '#4a000c', '#ff2343', '#050005', '#120208', '#ff9aa8', '#ffe0e4', '#ff1a3c', { halo: 0.3, lamp: 0.5 }),
      theme('pastel', 'Pastel (light)', '#8fd9c4', '#ffb9c9', '#f5f1ea', '#e9dfd3', '#ffffff', '#ffffff', '#5a3a2a', { halo: -0.22, lamp: 0, vignette: 0.25 }),
      theme('ink', 'Ink (light)', '#15161a', '#3a3d46', '#f1efe9', '#dedbd3', '#9aa0ad', '#ffffff', '#000000', { colorMode: 'height', halo: -0.28, lamp: 0, vignette: 0.25 }),
    ],
    controls: [
      K('colA', 'Blob, cool'),
      K('colB', 'Blob, hot'),
      K('bgTop', 'Background top'),
      K('bgBot', 'Background bottom'),
      K('rimCol', 'Rim'),
      K('lightCol', 'Light'),
      K('haloCol', 'Glow'),
      S('colorMode', 'Color follows', ['heat', 'height', 'facing', 'normal']),
      R('halo', 'Halo (− shadow)', -1, 1.5, 0.01),
      R('lamp', 'Lamp glow', 0, 1.5, 0.01),
      R('vignette', 'Vignette', 0, 1, 0.01),
    ],
  },
  {
    id: 'interact',
    label: 'Interaction',
    presets: [
      { id: 'none', name: 'None', p: { pointerMode: 'none', pointerStrength: 1, pointerRadius: 0.6, pointerBlob: 0, lightFollow: 0, tilt: 0, tapBurst: 0 } },
      { id: 'heat', name: 'Warm touch', note: 'heats what it nears', p: { pointerMode: 'heat', pointerStrength: 1, pointerRadius: 0.6, pointerBlob: 0, lightFollow: 0, tilt: 0, tapBurst: 0 } },
      { id: 'push', name: 'Push', p: { pointerMode: 'push', pointerStrength: 1, pointerRadius: 0.6, pointerBlob: 0, lightFollow: 0, tilt: 0, tapBurst: 0 } },
      { id: 'pull', name: 'Pull', p: { pointerMode: 'pull', pointerStrength: 1, pointerRadius: 0.9, pointerBlob: 0, lightFollow: 0, tilt: 0, tapBurst: 0 } },
      { id: 'stir', name: 'Stir', note: 'drags along with you', p: { pointerMode: 'stir', pointerStrength: 1, pointerRadius: 0.7, pointerBlob: 0, lightFollow: 0, tilt: 0, tapBurst: 0 } },
      { id: 'swirl', name: 'Vortex', p: { pointerMode: 'swirl', pointerStrength: 1, pointerRadius: 0.9, pointerBlob: 0, lightFollow: 0, tilt: 0, tapBurst: 0 } },
      { id: 'blob', name: 'Finger blob', note: 'you are a blob too', p: { pointerMode: 'pull', pointerStrength: 0.4, pointerRadius: 0.8, pointerBlob: 0.22, lightFollow: 0, tilt: 0, tapBurst: 0 } },
      { id: 'light', name: 'Light follow', note: 'key light tracks the pointer', p: { pointerMode: 'none', pointerStrength: 1, pointerRadius: 0.6, pointerBlob: 0, lightFollow: 1, tilt: 0, tapBurst: 0 } },
      { id: 'tilt', name: 'Tilt gravity', note: 'device tilt or pointer', p: { pointerMode: 'none', pointerStrength: 1, pointerRadius: 0.6, pointerBlob: 0, lightFollow: 0, tilt: 1, tapBurst: 0 } },
      { id: 'burst', name: 'Tap burst', p: { pointerMode: 'none', pointerStrength: 1, pointerRadius: 0.6, pointerBlob: 0, lightFollow: 0, tilt: 0, tapBurst: 1 } },
      { id: 'all', name: 'Everything', p: { pointerMode: 'stir', pointerStrength: 1, pointerRadius: 0.7, pointerBlob: 0.18, lightFollow: 1, tilt: 0, tapBurst: 1 } },
    ],
    controls: [
      S('pointerMode', 'Pointer', ['none', 'heat', 'push', 'pull', 'stir', 'swirl']),
      R('pointerStrength', 'Strength', 0, 3, 0.01),
      R('pointerRadius', 'Reach', 0.15, 1.5, 0.01),
      R('pointerBlob', 'Finger blob size', 0, 0.5, 0.01),
      R('lightFollow', 'Light follows pointer', 0, 1, 1),
      R('tilt', 'Tilt gravity', 0, 1, 0.01),
      R('tapBurst', 'Tap burst', 0, 2, 0.01),
    ],
  },
  {
    id: 'tuning',
    label: 'Tuning',
    presets: [
      { id: 'gloopy', name: 'Gloopy', p: { speed: 1, count: 9, size: 0.26, sizeVar: 0.5, blend: 0.55 } },
      { id: 'glacial', name: 'Glacial', p: { speed: 0.45, count: 7, size: 0.3, sizeVar: 0.5, blend: 0.65 } },
      { id: 'lively', name: 'Lively', p: { speed: 2, count: 10, size: 0.24, sizeVar: 0.5, blend: 0.5 } },
      { id: 'big', name: 'Few and large', p: { speed: 0.8, count: 5, size: 0.38, sizeVar: 0.3, blend: 0.6 } },
      { id: 'small', name: 'Many and small', p: { speed: 1, count: 16, size: 0.17, sizeVar: 0.7, blend: 0.28 } },
      { id: 'stringy', name: 'Stringy', p: { speed: 1, count: 10, size: 0.22, sizeVar: 0.5, blend: 0.95 } },
      { id: 'crisp', name: 'Crisp', p: { speed: 1, count: 10, size: 0.25, sizeVar: 0.5, blend: 0.15 } },
    ],
    controls: [
      R('speed', 'Speed', 0.1, 3, 0.01),
      R('count', 'Blob count', 1, 18, 1),
      R('size', 'Blob size', 0.1, 0.5, 0.005),
      R('sizeVar', 'Size variety', 0, 1, 0.01),
      R('blend', 'Merge', 0, 1, 0.01),
    ],
  },
  {
    id: 'power',
    label: 'Power',
    presets: [
      { id: 'saver', name: 'Saver', note: '15 fps, 0.4× res', p: { fps: 15, boostFps: 30, resScale: 0.4, maxDpr: 1, steps: 20, adaptive: true, gpuBudget: 5 } },
      { id: 'balanced', name: 'Balanced', note: '30 fps, 0.5× res', p: { fps: 30, boostFps: 30, resScale: 0.5, maxDpr: 1.5, steps: 28, adaptive: true, gpuBudget: 10 } },
      { id: 'smooth', name: 'Smooth', note: '60 fps, 0.6× res', p: { fps: 60, boostFps: 60, resScale: 0.6, maxDpr: 1.5, steps: 32, adaptive: true, gpuBudget: 20 } },
      { id: 'showcase', name: 'Showcase', note: '60 fps, full res', p: { fps: 60, boostFps: 60, resScale: 1, maxDpr: 2, steps: 48, adaptive: false, gpuBudget: 40 } },
    ],
    controls: [
      S('fps', 'Frame rate', [15, 20, 24, 30, 60]),
      S('boostFps', 'While touched', [15, 20, 24, 30, 60]),
      R('resScale', 'Render scale', 0.2, 1, 0.05),
      R('maxDpr', 'Pixel ratio cap', 1, 3, 0.25),
      R('steps', 'March steps', 12, 64, 1),
      T('adaptive', 'Lower scale when over budget'),
      R('gpuBudget', 'GPU budget (% busy)', 2, 40, 1),
      T('autoSaver', 'Cap at 20 fps on battery'),
    ],
  },
  // The two categories below exist only in the native app (`appOnly`): the lab
  // does not implement them and hides their tabs. Looks never change them.
  {
    id: 'general',
    label: 'General',
    appOnly: true,
    presets: [],
    controls: [
      R('sizeMul', 'Blob size ×', 0.5, 2, 0.05),
      R('countMul', 'Blob amount ×', 0.25, 3, 0.05),
      R('speedMul', 'Speed ×', 0.2, 3, 0.05),
      R('brightness', 'Brightness', 0.2, 1.5, 0.01),
    ],
  },
  {
    id: 'camera',
    label: 'Camera',
    appOnly: true,
    presets: [
      { id: 'front', name: 'Straight on', p: { zoom: 1, panX: 0, panY: 0, yaw: 0, pitch: 0, roll: 0, sway: 0, swaySpeed: 1 } },
      { id: 'orbit', name: 'Slow orbit', note: 'the view swings gently', p: { zoom: 1, panX: 0, panY: 0, yaw: 0, pitch: 0, roll: 0, sway: 10, swaySpeed: 1 } },
      { id: 'close', name: 'Close-up', p: { zoom: 1.6, panX: 0, panY: 0, yaw: 0, pitch: 0, roll: 0, sway: 4, swaySpeed: 1 } },
      { id: 'wide', name: 'Wide', note: 'more scene, smaller blobs', p: { zoom: 0.7, panX: 0, panY: 0, yaw: 0, pitch: 0, roll: 0, sway: 0, swaySpeed: 1 } },
      { id: 'angle', name: 'From the side', p: { zoom: 1.1, panX: 0, panY: 0, yaw: 24, pitch: 8, roll: 0, sway: 5, swaySpeed: 1 } },
      { id: 'below', name: 'From below', p: { zoom: 1.15, panX: 0, panY: 0, yaw: 0, pitch: -22, roll: 0, sway: 4, swaySpeed: 1 } },
      { id: 'right', name: 'Off to the right', note: 'keeps the left side clear for icons', p: { zoom: 1, panX: 0.35, panY: 0, yaw: -10, pitch: 0, roll: 0, sway: 0, swaySpeed: 1 } },
      { id: 'dutch', name: 'Tilted', p: { zoom: 1.15, panX: 0, panY: 0, yaw: 0, pitch: 0, roll: 14, sway: 0, swaySpeed: 1 } },
    ],
    controls: [
      R('zoom', 'Zoom', 0.5, 2.5, 0.01),
      R('panX', 'Position, left / right', -1, 1, 0.01),
      R('panY', 'Position, down / up', -1, 1, 0.01),
      R('yaw', 'Turn (degrees)', -45, 45, 1),
      R('pitch', 'Tilt up / down (degrees)', -45, 45, 1),
      R('roll', 'Roll (degrees)', -45, 45, 1),
      R('sway', 'Orbit amount (degrees)', 0, 20, 0.5),
      R('swaySpeed', 'Orbit speed', 0.2, 3, 0.05),
    ],
  },
];

// Curated combinations. `pick` names one preset per category; Power is left alone.
export const LOOKS = [
  { id: 'lamp', name: 'Lava lamp', pick: { sim: 'lamp', scene: 'two', engine: 'ray', material: 'wax', colors: 'lava', interact: 'heat', tuning: 'gloopy' } },
  { id: 'mercury', name: 'Mercury', pick: { sim: 'drift', scene: 'one', engine: 'ray', material: 'chrome', colors: 'mercury', interact: 'push', tuning: 'big' } },
  { id: 'xray', name: 'X-ray', pick: { sim: 'orbit', scene: 'one', engine: 'ray', material: 'xray', colors: 'xray', interact: 'blob', tuning: 'big' } },
  { id: 'porcelain', name: 'Porcelain', pick: { sim: 'cluster', scene: 'one', engine: 'ray', material: 'clay', colors: 'porcelain', interact: 'light', tuning: 'small' } },
  { id: 'plasma', name: 'Plasma', pick: { sim: 'flow', scene: 'two', engine: 'slab', material: 'glow', colors: 'plasma', interact: 'stir', tuning: 'gloopy' } },
  { id: 'slime', name: 'Slime', pick: { sim: 'lamp', scene: 'two', engine: 'slab', material: 'jelly', colors: 'slime', interact: 'pull', tuning: 'stringy' } },
  { id: 'deep', name: 'Deep sea', pick: { sim: 'fluid', scene: 'one', engine: 'splat', material: 'jelly', colors: 'ocean', interact: 'stir', tuning: 'gloopy' } },
  { id: 'molten', name: 'Molten', pick: { sim: 'fluid', scene: 'two', engine: 'splat', material: 'wax', colors: 'ember', interact: 'heat', tuning: 'gloopy' } },
  { id: 'gold', name: 'Gold', pick: { sim: 'swarm', scene: 'haze', engine: 'ray', material: 'chrome', colors: 'gold', interact: 'light', tuning: 'gloopy' } },
  { id: 'pastel', name: 'Pastel gel', pick: { sim: 'lampfree', scene: 'two', engine: 'slab', material: 'jelly', colors: 'pastel', interact: 'push', tuning: 'big' } },
  { id: 'ink', name: 'Ink', pick: { sim: 'flow', scene: 'two', engine: 'ray', material: 'gloss', colors: 'ink', interact: 'stir', tuning: 'gloopy' } },
  { id: 'pearl', name: 'Aurora pearl', pick: { sim: 'drift', scene: 'one', engine: 'ray', material: 'pearl', colors: 'aurora', interact: 'light', tuning: 'gloopy' } },
  { id: 'sunset', name: 'Sunset wax', pick: { sim: 'lampfree', scene: 'two', engine: 'ray', material: 'wax', colors: 'sunset', interact: 'heat', tuning: 'glacial' } },
  { id: 'ruby', name: 'Ruby glass', pick: { sim: 'orbit', scene: 'one', engine: 'ray', material: 'jelly', colors: 'ruby', interact: 'blob', tuning: 'stringy' } },
];

export function category(id) {
  return CATEGORIES.find((c) => c.id === id);
}

export function preset(catId, presetId) {
  const c = category(catId);
  return c && c.presets.find((p) => p.id === presetId);
}

// Which category owns a key (used to mark a category as hand-edited).
export const KEY_CATEGORY = {};
for (const c of CATEGORIES) for (const ctl of c.controls) KEY_CATEGORY[ctl.key] = c.id;
