// Shared by every renderer: the per-view uniforms, background, far layer,
// material shading and output. Ported from lab/src/render/glsl.js; keep the
// two in step.

struct Globals {
  res: vec2f,          // internal render size in pixels
  ext: vec2f,          // half extents of the view in world units (short side = 1)
  col_a: vec4f,        // blob colour, cool
  col_b: vec4f,        // blob colour, hot
  bg_top: vec4f,
  bg_bot: vec4f,
  rim_col: vec4f,
  light_col: vec4f,
  halo_col: vec4f,
  env_lo: vec4f,
  env_hi: vec4f,
  light: vec4f,        // direction to the key light
  mat_a: vec4f,        // diffuse, wrap, specular, gloss
  mat_b: vec4f,        // rim, rim power, reflection, metal
  mat_c: vec4f,        // emission, crease shading, translucency, core glow
  mat_d: vec4f,        // iridescence, halo, lamp glow, vignette
  back: array<vec4f, 3>, // far layer blobs: x, y, radius, heat
  back_a: vec4f,       // edge blur (world units), fog, merge sharpness, shading softness
  back_off: vec2f,     // parallax shift of the far layer
  cam_off: vec2f,      // camera shift for parallax
  color_mode: u32,     // 0 heat, 1 height on screen, 2 facing, 3 normal
  back_n: u32,
  count: u32,          // blobs in `balls`
  steps: u32,          // march steps, or Newton iterations
  e0: vec4f,           // renderer-specific, see each shader
  e1: vec4f,
  e2: vec4f,
  post: vec4f,         // brightness, unused, unused, unused
  balls: array<vec4f, 24>, // x, y, z, radius
  heat: array<vec4f, 24>,  // x = heat
}

@group(0) @binding(0) var<uniform> G: Globals;

struct VsOut {
  @builtin(position) pos: vec4f,
  @location(0) ndc: vec2f,
}

// One big triangle covering the screen; no vertex buffer needed.
@vertex
fn vs_full(@builtin(vertex_index) vi: u32) -> VsOut {
  let p = vec2f(f32((vi << 1u) & 2u), f32(vi & 2u));
  var o: VsOut;
  o.ndc = p * 2.0 - 1.0;
  o.pos = vec4f(o.ndc, 0.0, 1.0);
  return o;
}

fn hash12(p: vec2f) -> f32 {
  var p3 = fract(vec3f(p.x, p.y, p.x) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

// Glow (positive amount) or soft shadow (negative amount) around the blobs.
// f is a field that reaches 1 at the silhouette and falls off quickly outside it.
fn halo(c: vec3f, f: f32) -> vec3f {
  let g = clamp(f, 0.0, 1.0);
  var o = c + G.halo_col.rgb * max(G.mat_d.y, 0.0) * g;
  o *= 1.0 - min(max(-G.mat_d.y, 0.0) * g, 0.9);
  return o;
}

// Procedural studio for reflections: bright horizon, dimmer overhead, dark
// floor, one soft box and one strip light. No texture fetches.
fn env_box(p: vec2f, c: vec2f, h: vec2f, s: f32) -> f32 {
  let d = abs(p - c) - h;
  // Distance to a box with rounded falloff, so a wide soft edge stays round
  // instead of showing the box's corners.
  let sd = length(max(d, vec2f(0.0))) + min(max(d.x, d.y), 0.0);
  return 1.0 - smoothstep(0.0, s, sd);
}

// soft > 0 spreads everything out, as in an out-of-focus reflection: the
// horizon becomes a slow gradient and the lights wide, dim patches.
fn env_map(r: vec3f, soft: f32) -> vec3f {
  var c = mix(G.env_lo.rgb, G.env_hi.rgb, smoothstep(-0.25 - 0.7 * soft, 0.12 + 0.7 * soft, r.y));
  c *= mix(1.0, 0.4, smoothstep(0.15, 0.95, r.y));
  let front = smoothstep(-0.3, 0.3, r.z);
  let dim = 1.0 - 0.6 * soft;
  c += G.light_col.rgb * 1.5 * dim * env_box(r.xy, vec2f(-0.45, 0.52), vec2f(0.2, 0.14), 0.14 + 0.7 * soft) * front;
  c += G.light_col.rgb * 0.55 * dim * env_box(r.xy, vec2f(0.66, 0.05), vec2f(0.04, 0.42), 0.1 + 0.7 * soft) * front;
  return c;
}

// soft is 0 for the blobs in focus and up to 1 for the blurred far layer, where
// highlights and reflections are spread wide instead of drawn crisp.
fn shade_ex(p: vec3f, n: vec3f, v: vec3f, heat: f32, crease: f32, soft: f32) -> vec3f {
  let L = G.light.xyz;
  let ndv = max(dot(n, v), 0.0);
  let ndl = dot(n, L);

  var m = heat;
  if (G.color_mode == 1u) {
    m = 1.0 - clamp(p.y / G.ext.y * 0.5 + 0.5, 0.0, 1.0);
  } else if (G.color_mode == 2u) {
    m = ndv;
  } else if (G.color_mode == 3u) {
    m = n.y * 0.5 + 0.5;
  }
  let base = mix(G.col_a.rgb, G.col_b.rgb, clamp(m, 0.0, 1.0));

  // Where blobs join, their gradients disagree and "crease" drops below 1.
  // Using it as occlusion darkens the seams for free.
  let ao = mix(1.0, crease * crease, G.mat_c.y);

  let dif = mix(max(ndl, 0.0), ndl * 0.5 + 0.5, G.mat_a.y);
  var c = base * (0.16 + G.mat_a.x * dif) * ao;

  let inv = max(1.0 - ndv, 0.0);
  c += base * G.mat_c.z * (0.45 * pow(inv, 1.5) + 0.3 * max(-ndl, 0.0)); // light leaking through
  c += base * G.mat_c.w * ndv * ndv;                                      // bright core
  c += base * G.mat_c.x * (0.2 + 0.8 * heat);                             // self-glow

  let fr = pow(inv, 5.0);
  let env = env_map(reflect(-v, n), soft) * mix(vec3f(1.0), base, G.mat_b.w);
  c = mix(c, env * ao, clamp(G.mat_b.z * mix(0.04 + 0.96 * fr, 1.0, G.mat_b.w), 0.0, 1.0));

  let hv = normalize(L + v);
  let gloss = mix(G.mat_a.w, min(G.mat_a.w, 7.0), soft);
  c += G.light_col.rgb * G.mat_a.z * mix(1.0, 0.4, soft) * pow(max(dot(n, hv), 0.0), gloss) * ao;
  c += G.rim_col.rgb * G.mat_b.x * pow(inv, G.mat_b.y);
  c += G.mat_d.x * (0.5 + 0.5 * cos(6.2831853 * (ndv * 1.3 + vec3f(0.0, 0.33, 0.67)))) * (0.25 + 0.75 * inv);
  return c;
}

fn shade(p: vec3f, n: vec3f, v: vec3f, heat: f32, crease: f32) -> vec3f {
  return shade_ex(p, n, v, heat, crease, 0.0);
}

// The far layer: up to three massive blobs behind everything else, drawn out
// of focus. Nothing is actually blurred. The silhouette is a smooth union of
// discs with a wide soft edge, and the shading uses a flattened sphere normal
// and softened lights, which is what a defocused sphere looks like. That
// keeps it to a few operations per pixel and no extra render pass.
fn far_layer(base: vec3f, w: vec2f) -> vec3f {
  let q = w - G.back_off;
  let k = G.back_a.z;
  var e = 0.0;
  var hs = 0.0;
  var ns = vec3f(0.0);
  let flatten = 1.0 - 0.16 * G.back_a.w;
  for (var i = 0u; i < G.back_n; i++) {
    let b = G.back[i];
    let d = q - b.xy;
    let l = length(d);
    let wt = exp(-k * (l - b.z));
    let m = min(l / b.z, 1.0);
    ns += wt * vec3f(d / max(l, 1e-4) * m, sqrt(max(1.0 - flatten * m * m, 0.0)));
    hs += wt * b.w;
    e += wt;
  }
  e = max(e, 1e-30);
  let sd = -log(e) / k;
  let a = 1.0 - smoothstep(-G.back_a.x, G.back_a.x, sd);
  if (a < 0.004) {
    return base;
  }
  let n = normalize(ns);
  var c = shade_ex(vec3f(q, -1.0), n, vec3f(0.0, 0.0, 1.0), hs / e, 1.0, G.back_a.w);
  // Extra falloff from the lit side to the far side. Soft materials would
  // otherwise leave something this large looking like a flat disc.
  c *= 0.64 + 0.36 * smoothstep(-0.35, 0.85, dot(n, G.light.xyz));
  return mix(base, mix(c, base, G.back_a.y), a); // fog: fade toward the background with distance
}

fn bg(w: vec2f) -> vec3f {
  let t = clamp(w.y / G.ext.y * 0.5 + 0.5, 0.0, 1.0);
  var c = mix(G.bg_bot.rgb, G.bg_top.rgb, t * t * (3.0 - 2.0 * t));
  c += G.halo_col.rgb * G.mat_d.z * 0.6 * exp(-(w.y + G.ext.y) * 1.6);
  if (G.back_n > 0u) {
    c = far_layer(c, w);
  }
  let q = w / G.ext;
  c *= 1.0 - G.mat_d.w * 0.45 * dot(q, q);
  return c;
}

// Colours are kept squared ("linear enough") while shading; sqrt brings them
// back. A little dither hides banding in the dark gradients.
fn finish(c: vec3f, frag: vec2f) -> vec4f {
  var o = min(sqrt(clamp(c, vec3f(0.0), vec3f(1.0))) * G.post.x, vec3f(1.0));
  o += (hash12(frag) - 0.5) / 255.0;
  return vec4f(o, 1.0);
}
