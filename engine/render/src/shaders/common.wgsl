// Shared by every renderer: the per-view uniforms, background, far layer,
// material shading and output. Ported from lab/src/render/glsl.js; keep the
// two in step.

struct Globals {
  post: vec4f,         // brightness, upscale flag, inverse width and height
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
  balls: array<vec4f, 24>, // x, y, z, radius
  heat: array<vec4f, 24>,  // x = heat, y = support radius R, z = 1/R^2, w = 6/R
  strips: array<vec4u, 32>,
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

// Glow (positive amount) or soft drop shadow (negative amount) around the blobs.
// Uses a C-infinity saturating curve instead of a hard clamp so overlapping
// fields never form a flat plateau or ring outside the silhouette.
fn halo(c: vec3f, f: f32) -> vec3f {
  let amt = G.mat_d.y;
  if (amt == 0.0 || f <= 1e-5) {
    return c;
  }
  if (amt > 0.0) {
    let g = 1.0 - exp(-1.35 * f);
    return c + G.halo_col.rgb * amt * g;
  } else {
    let g = 1.0 - exp(-0.85 * f);
    return c * (1.0 - min((-amt) * g, 0.85));
  }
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

  // Geometric ambient occlusion in concave crevices; stays near 1 on open
  // surfaces and smooth stretched necks so merges never show a dark seam.
  let ao = mix(1.0, crease, G.mat_c.y);

  let dif = mix(max(ndl, 0.0), ndl * 0.5 + 0.5, G.mat_a.y);
  var c = base * (0.16 + G.mat_a.x * dif) * ao;

  let inv = max(1.0 - ndv, 0.0);
  if (G.mat_c.z > 0.0) {
    // Subsurface / light leaking through thin edges and backlit sides
    c += base * G.mat_c.z * (0.45 * pow(inv, 1.5) + 0.3 * max(-ndl, 0.0));
  }
  if (G.mat_c.w > 0.0) {
    c += base * G.mat_c.w * ndv * ndv;                                      // bright core
  }
  if (G.mat_c.x > 0.0) {
    c += base * G.mat_c.x * (0.2 + 0.8 * heat);                             // self-glow
  }

  if (G.mat_b.z > 0.0) {
    let inv2 = inv * inv;
    let fr = inv2 * inv2 * inv;
    let env = env_map(reflect(-v, n), soft) * mix(vec3f(1.0), base, G.mat_b.w);
    c = mix(c, env * ao, clamp(G.mat_b.z * mix(0.04 + 0.96 * fr, 1.0, G.mat_b.w), 0.0, 1.0));
  }

  if (G.mat_a.z > 0.0) {
    let hv = normalize(L + v);
    let gloss = mix(G.mat_a.w, min(G.mat_a.w, 7.0), soft);
    c += G.light_col.rgb * G.mat_a.z * mix(1.0, 0.4, soft) * pow(max(dot(n, hv), 0.0), gloss) * ao;
  }
  if (G.mat_b.x > 0.0) {
    c += G.rim_col.rgb * G.mat_b.x * pow(inv, G.mat_b.y);
  }
  if (G.mat_d.x > 0.0) {
    c += G.mat_d.x * (0.5 + 0.5 * cos(6.2831853 * (ndv * 1.3 + vec3f(0.0, 0.33, 0.67)))) * (0.25 + 0.75 * inv);
  }
  return c;
}

fn shade(p: vec3f, n: vec3f, v: vec3f, heat: f32, crease: f32) -> vec3f {
  return shade_ex(p, n, v, heat, crease, 0.0);
}

// The far layer: up to three massive blobs behind everything else, drawn out
// of focus. Nothing is actually blurred. The silhouette is a smooth union of
// discs with a C2-smooth quintic soft edge, and the normal follows a smooth
// hyperboloid profile across the entire blur band (no hard clamp at l = r,
// which previously caused a visible concentric ring).
fn far_layer(base: vec3f, w: vec2f) -> vec3f {
  let q = w - G.back_off;
  let k = G.back_a.z;
  var e = 0.0;
  var hs = 0.0;
  var ns = vec3f(0.0);
  let flatten = 1.0 - 0.16 * G.back_a.w;
  let soft_k = 0.24 + 0.62 * G.back_a.w;
  for (var i = 0u; i < G.back_n; i++) {
    let b = G.back[i];
    let d = q - b.xy;
    let r2 = dot(d, d);
    let l = sqrt(r2);
    let wt = exp(-k * (l - b.z));
    // C-infinity smooth normal with no clamp kink at l == b.z
    let inv_h = inverseSqrt(r2 + b.z * b.z * soft_k);
    let m2 = r2 * inv_h * inv_h;
    ns += wt * vec3f(d * inv_h, sqrt(max(1.0 - flatten * m2, 0.04)));
    hs += wt * b.w;
    e += wt;
  }
  e = max(e, 1e-30);
  let sd = -log(e) / k;
  let blur = G.back_a.x;
  let u = clamp((sd + blur) / (2.0 * blur), 0.0, 1.0);
  // Quintic smootherstep eliminates Mach bands at the blur boundaries.
  let a = 1.0 - u * u * u * (u * (u * 6.0 - 15.0) + 10.0);
  if (a < 0.002) {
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
  if (G.mat_d.z > 0.0) {
    c += G.halo_col.rgb * G.mat_d.z * 0.6 * exp(-(w.y + G.ext.y) * 1.6);
  }
  if (G.back_n > 0u) {
    c = far_layer(c, w);
  }
  if (G.mat_d.w > 0.0) {
    let q = w / G.ext;
    c *= 1.0 - G.mat_d.w * 0.45 * dot(q, q);
  }
  return c;
}

// The renderer supplies scene_color. Keep HDR through the upscale, or
// encode directly into an unorm target when no resampling is needed.
@fragment
fn fs_scene(in: VsOut) -> @location(0) vec4f {
  return vec4f(max(scene_color(in), vec3f(0.0)), 1.0);
}

@fragment
fn fs_direct(in: VsOut) -> @location(0) vec4f {
  return vec4f(display_rgb(scene_color(in), G.post.x, in.pos.xy), 1.0);
}
