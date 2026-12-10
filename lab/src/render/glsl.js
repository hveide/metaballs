// GLSL shared by every engine: background, material shading, output.
// Written as GLSL ES 3.00 so the same source runs on WebGL2 and on Android's
// OpenGL ES 3.

export const MAXB = 24;

export const VS_FULL = `#version 300 es
out vec2 vUv;
void main() {
  // One big triangle covering the screen; no vertex buffer needed.
  vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
  vUv = p;
  gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}`;

export const COMMON = `
precision highp float;

uniform vec2 uRes;        // render target size in pixels
uniform vec2 uExt;        // half extents of the view in world units (short side = 1)
uniform vec3 uColA;       // blob colour, cool
uniform vec3 uColB;       // blob colour, hot
uniform vec3 uBgTop;
uniform vec3 uBgBot;
uniform vec3 uRimCol;
uniform vec3 uLightCol;
uniform vec3 uHaloCol;
uniform vec3 uEnvLo;
uniform vec3 uEnvHi;
uniform vec3 uL;          // direction to the key light
uniform vec4 uMatA;       // diffuse, wrap, specular, gloss
uniform vec4 uMatB;       // rim, rim power, reflection, metal
uniform vec4 uMatC;       // emission, crease shading, translucency, core glow
uniform vec4 uMatD;       // iridescence, halo, lamp glow, vignette
uniform int uColorMode;   // 0 heat, 1 height on screen, 2 facing, 3 normal
uniform vec4 uBack[3];    // far layer blobs: x, y, radius, heat
uniform int uBackN;
uniform vec4 uBackA;      // edge blur (world units), fog, merge sharpness, shading softness
uniform vec2 uBackOff;    // parallax shift of the far layer

float hash12(vec2 p) {
  vec3 p3 = fract(vec3(p.xyx) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

// Glow (positive amount) or soft shadow (negative amount) around the blobs.
// f is a field that reaches 1 at the silhouette and falls off quickly outside it.
vec3 halo(vec3 c, float f) {
  float g = clamp(f, 0.0, 1.0);
  c += uHaloCol * max(uMatD.y, 0.0) * g;
  c *= 1.0 - min(max(-uMatD.y, 0.0) * g, 0.9);
  return c;
}

// Procedural studio for reflections: bright horizon, dimmer overhead, dark
// floor, one soft box and one strip light. No texture fetches.
float envBox(vec2 p, vec2 c, vec2 h, float s) {
  vec2 d = abs(p - c) - h;
  // Distance to a box with rounded falloff, so a wide soft edge stays round
  // instead of showing the box's corners.
  float sd = length(max(d, 0.0)) + min(max(d.x, d.y), 0.0);
  return 1.0 - smoothstep(0.0, s, sd);
}

// soft > 0 spreads everything out, as in an out-of-focus reflection: the
// horizon becomes a slow gradient and the lights wide, dim patches.
vec3 envMap(vec3 r, float soft) {
  vec3 c = mix(uEnvLo, uEnvHi, smoothstep(-0.25 - 0.7 * soft, 0.12 + 0.7 * soft, r.y));
  c *= mix(1.0, 0.4, smoothstep(0.15, 0.95, r.y));
  float front = smoothstep(-0.3, 0.3, r.z);
  float dim = 1.0 - 0.6 * soft;
  c += uLightCol * 1.5 * dim * envBox(r.xy, vec2(-0.45, 0.52), vec2(0.2, 0.14), 0.14 + 0.7 * soft) * front;
  c += uLightCol * 0.55 * dim * envBox(r.xy, vec2(0.66, 0.05), vec2(0.04, 0.42), 0.1 + 0.7 * soft) * front;
  return c;
}

// soft is 0 for the blobs in focus and up to 1 for the blurred far layer, where
// highlights and reflections are spread wide instead of drawn crisp.
vec3 shadeEx(vec3 p, vec3 n, vec3 v, float heat, float crease, float soft) {
  float ndv = max(dot(n, v), 0.0);
  float ndl = dot(n, uL);

  float m = heat;
  if (uColorMode == 1) m = 1.0 - clamp(p.y / uExt.y * 0.5 + 0.5, 0.0, 1.0);
  else if (uColorMode == 2) m = ndv;
  else if (uColorMode == 3) m = n.y * 0.5 + 0.5;
  vec3 base = mix(uColA, uColB, clamp(m, 0.0, 1.0));

  // Where blobs join, their gradients disagree and "crease" drops below 1.
  // Using it as occlusion darkens the seams for free.
  float ao = mix(1.0, crease * crease, uMatC.y);

  float dif = mix(max(ndl, 0.0), ndl * 0.5 + 0.5, uMatA.y);
  vec3 c = base * (0.16 + uMatA.x * dif) * ao;

  c += base * uMatC.z * (0.45 * pow(1.0 - ndv, 1.5) + 0.3 * max(-ndl, 0.0)); // light leaking through
  c += base * uMatC.w * ndv * ndv;                                             // bright core
  c += base * uMatC.x * (0.2 + 0.8 * heat);                                    // self-glow

  float fr = pow(1.0 - ndv, 5.0);
  vec3 env = envMap(reflect(-v, n), soft) * mix(vec3(1.0), base, uMatB.w);
  c = mix(c, env * ao, clamp(uMatB.z * mix(0.04 + 0.96 * fr, 1.0, uMatB.w), 0.0, 1.0));

  vec3 hv = normalize(uL + v);
  float gloss = mix(uMatA.w, min(uMatA.w, 7.0), soft);
  c += uLightCol * uMatA.z * mix(1.0, 0.4, soft) * pow(max(dot(n, hv), 0.0), gloss) * ao;
  c += uRimCol * uMatB.x * pow(1.0 - ndv, uMatB.y);
  c += uMatD.x * (0.5 + 0.5 * cos(6.2831853 * (ndv * 1.3 + vec3(0.0, 0.33, 0.67)))) * (0.25 + 0.75 * (1.0 - ndv));
  return c;
}

vec3 shade(vec3 p, vec3 n, vec3 v, float heat, float crease) {
  return shadeEx(p, n, v, heat, crease, 0.0);
}

// The far layer: up to three massive blobs behind everything else, drawn out
// of focus. Nothing is actually blurred. The silhouette is a smooth union of
// discs with a wide soft edge, and the shading uses a flattened sphere normal
// and softened lights, which is what a defocused sphere looks like. That
// keeps it to a few operations per pixel and no extra render pass.
vec3 farLayer(vec3 base, vec2 w) {
  vec2 q = w - uBackOff;
  float k = uBackA.z;
  float e = 0.0;
  float hs = 0.0;
  vec3 ns = vec3(0.0);
  float flat_ = 1.0 - 0.16 * uBackA.w;
  for (int i = 0; i < 3; i++) {
    if (i >= uBackN) break;
    vec4 b = uBack[i];
    vec2 d = q - b.xy;
    float l = length(d);
    float wt = exp(-k * (l - b.z));
    float m = min(l / b.z, 1.0);
    ns += wt * vec3(d / max(l, 1e-4) * m, sqrt(max(1.0 - flat_ * m * m, 0.0)));
    hs += wt * b.w;
    e += wt;
  }
  e = max(e, 1e-30);
  float sd = -log(e) / k;
  float a = 1.0 - smoothstep(-uBackA.x, uBackA.x, sd);
  if (a < 0.004) return base;
  vec3 n = normalize(ns);
  vec3 c = shadeEx(vec3(q, -1.0), n, vec3(0.0, 0.0, 1.0), hs / e, 1.0, uBackA.w);
  // Extra falloff from the lit side to the far side. Soft materials would
  // otherwise leave something this large looking like a flat disc.
  c *= 0.64 + 0.36 * smoothstep(-0.35, 0.85, dot(n, uL));
  return mix(base, mix(c, base, uBackA.y), a); // fog: fade toward the background with distance
}

vec3 bg(vec2 w) {
  float t = clamp(w.y / uExt.y * 0.5 + 0.5, 0.0, 1.0);
  vec3 c = mix(uBgBot, uBgTop, t * t * (3.0 - 2.0 * t));
  c += uHaloCol * uMatD.z * 0.6 * exp(-(w.y + uExt.y) * 1.6);
  if (uBackN > 0) c = farLayer(c, w);
  vec2 q = w / uExt;
  c *= 1.0 - uMatD.w * 0.45 * dot(q, q);
  return c;
}

// Colours are kept squared ("linear enough") while shading; sqrt brings them
// back. A little dither hides banding in the dark gradients.
vec4 finish(vec3 c) {
  c = sqrt(clamp(c, 0.0, 1.0));
  c += (hash12(gl_FragCoord.xy) - 0.5) / 255.0;
  return vec4(c, 1.0);
}
`;

// Uniforms every engine needs. f is the per-frame description built in main.js.
export function setCommon(gl, P, f) {
  const d = f.d;
  gl.uniform2f(P.u('uRes'), f.w, f.h);
  gl.uniform2f(P.u('uExt'), f.ax, f.ay);
  gl.uniform3fv(P.u('uColA'), d.colA);
  gl.uniform3fv(P.u('uColB'), d.colB);
  gl.uniform3fv(P.u('uBgTop'), d.bgTop);
  gl.uniform3fv(P.u('uBgBot'), d.bgBot);
  gl.uniform3fv(P.u('uRimCol'), d.rimCol);
  gl.uniform3fv(P.u('uLightCol'), d.lightCol);
  gl.uniform3fv(P.u('uHaloCol'), d.haloCol);
  gl.uniform3fv(P.u('uEnvLo'), d.envLo);
  gl.uniform3fv(P.u('uEnvHi'), d.envHi);
  gl.uniform3fv(P.u('uL'), f.L);
  gl.uniform4fv(P.u('uMatA'), d.matA);
  gl.uniform4fv(P.u('uMatB'), d.matB);
  gl.uniform4fv(P.u('uMatC'), d.matC);
  gl.uniform4fv(P.u('uMatD'), d.matD);
  gl.uniform1i(P.u('uColorMode'), d.colorMode);

  // Far layer.
  const p = f.p;
  gl.uniform1i(P.u('uBackN'), f.backN);
  if (f.backN > 0) {
    const px = (2 * f.ay) / f.h;
    gl.uniform4fv(P.u('uBack'), f.back);
    gl.uniform4f(P.u('uBackA'), Math.max(p.backBlur, 1.5 * px), p.backFog, 6 / p.backSize, Math.min(p.backBlur / 0.12, 1));
    gl.uniform2f(P.u('uBackOff'), f.backOff[0], f.backOff[1]);
  }
}
