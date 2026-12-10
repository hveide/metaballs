// Slab engine: inverse-square metaballs (cut off at a finite reach, so distant
// balls do not swell each other) with every centre on one plane, seen straight
// on. Because the field then only falls with height, the surface height at a
// pixel is the single root of a monotonic function, and a few Newton steps find
// it. No ray march, yet the result is a real 3D surface with real normals.
// Roughly an order of magnitude cheaper than the raymarcher.
//
// Trade-off: blobs cannot pass in front of each other; anything that overlaps
// on screen merges.

import { makeProgram } from '../gl.js';
import { MAXB, VS_FULL, COMMON, setCommon } from './glsl.js';

const FS = `#version 300 es
${COMMON}
#define MAXB ${MAXB}
uniform vec4 uBalls[MAXB];   // xy, (z unused), radius
uniform float uHeat[MAXB];
uniform int uCount;
uniform float uSharp;        // 0 = soft falloff (gooey), 1 = squared falloff (tight)
uniform float uCut;          // field value where a ball's influence ends
uniform int uIters;

in vec2 vUv;
out vec4 outColor;

void main() {
  vec2 w = (vUv * 2.0 - 1.0) * uExt;
  float a0 = 1.0 - uSharp;
  float inv = 1.0 / (1.0 - uCut);

  // Field and its gradient on the plane: silhouette, antialiasing, halo.
  float F = 0.0;
  float Hf = 0.0;
  vec2 G = vec2(0.0);
  float s0 = 0.0;
  for (int i = 0; i < uCount; i++) {
    vec4 b = uBalls[i];
    vec2 dl = w - b.xy;
    float d2 = dot(dl, dl) + 1e-6;
    float r2 = b.w * b.w;
    float q = r2 / d2;
    float g = max(q - uCut, 0.0) * inv;   // 1 at the ball's own radius, 0 beyond its reach
    F += g * (a0 + uSharp * g);
    G += step(uCut, q) * (a0 + 2.0 * uSharp * g) * inv * (-2.0 * q / d2) * dl;
    Hf += q * q;             // tighter falloff for the halo
    s0 = max(s0, r2 - d2);   // each ball alone gives a lower bound on height^2
  }

  vec3 col = halo(bg(w), Hf);
  float px = 2.0 * uExt.y / uRes.y;
  float alpha = clamp((F - 1.0) / max(length(G), 1e-5) / px + 0.5, 0.0, 1.0);

  if (alpha > 0.0) {
    // Solve F(s) = 1 for s = height^2. Newton on 1/F - 1, which is close to
    // linear and concave, so it climbs to the root without overshooting.
    float s = s0;
    if (F > 1.0) {
      for (int k = 0; k < uIters; k++) {
        float Fs = 0.0;
        float dF = 0.0;
        for (int i = 0; i < uCount; i++) {
          vec4 b = uBalls[i];
          vec2 dl = w - b.xy;
          float D = dot(dl, dl) + s + 1e-6;
          float q = b.w * b.w / D;
          float g = max(q - uCut, 0.0) * inv;
          Fs += g * (a0 + uSharp * g);
          dF -= step(uCut, q) * (a0 + 2.0 * uSharp * g) * inv * q / D;
        }
        s = max(s - Fs * (Fs - 1.0) / min(dF, -1e-6), 0.0);
      }
    }
    float z = sqrt(s);

    // Normal = direction of the 3D field gradient at the surface point.
    vec3 g = vec3(0.0);
    float gsum = 0.0;
    float fs = 0.0;
    float hs = 0.0;
    for (int i = 0; i < uCount; i++) {
      vec4 b = uBalls[i];
      vec3 dl = vec3(w - b.xy, z);
      float D = dot(dl, dl) + 1e-6;
      float q = b.w * b.w / D;
      float gq = max(q - uCut, 0.0) * inv;
      float wt = step(uCut, q) * (a0 + 2.0 * uSharp * gq) * inv * q / D;
      g += wt * dl;
      gsum += wt * sqrt(D);
      float fi = gq * (a0 + uSharp * gq);
      fs += fi;
      hs += fi * uHeat[i];
    }
    float len = length(g);
    vec3 n = g / max(len, 1e-6);
    float crease = clamp(len / max(gsum, 1e-6), 0.0, 1.0);
    col = mix(col, shade(vec3(w, z), n, vec3(0.0, 0.0, 1.0), hs / max(fs, 1e-6), crease), alpha);
  }
  outColor = finish(col);
}`;

export class SlabEngine {
  constructor(gl) {
    this.gl = gl;
    this.P = makeProgram(gl, VS_FULL, FS);
    this.maxBalls = MAXB;
  }

  draw(f) {
    const gl = this.gl;
    const P = this.P;
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, f.w, f.h);
    gl.disable(gl.BLEND);
    gl.bindVertexArray(f.vao);
    gl.useProgram(P.prog);
    setCommon(gl, P, f);
    gl.uniform4fv(P.u('uBalls[0]'), f.pos, 0, MAXB * 4);
    gl.uniform1fv(P.u('uHeat[0]'), f.heat, 0, MAXB);
    gl.uniform1i(P.u('uCount'), f.n);
    // Merge widens each ball's reach (1.7 to 3.2 radii) and softens its falloff.
    gl.uniform1f(P.u('uSharp'), 1 - f.p.blend);
    gl.uniform1f(P.u('uCut'), 0.35 - 0.25 * f.p.blend);
    gl.uniform1i(P.u('uIters'), f.p.steps >= 28 ? 3 : 2);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }
}
