// Slab engine: C2-smooth Wyvill cubic metaballs with every centre on one plane,
// matching engine/render/src/shaders/slab.wgsl. Exact in 1 Newton iteration for
// a lone ball and machine-precise in 2-3 iterations for clusters, with zero C0
// cutoff ridges.

import { makeProgram } from '../gl.js';
import { MAXB, VS_FULL, COMMON, setCommon } from './glsl.js';

const FS = `#version 300 es
${COMMON}
#define MAXB ${MAXB}
uniform vec4 uBalls[MAXB];   // xy, (z unused), radius
uniform vec4 uExtra[MAXB];   // heat, R, 1/R^2, 1/R^3
uniform int uCount;
uniform vec4 uE0;            // thresh, t_cbrt, unused, alpha
uniform float uFLone;
uniform int uIters;

in vec2 vUv;
out vec4 outColor;

float fieldSlabAll(vec2 w, float z) {
  float s = 0.0;
  float z2 = z * z;
  for (int i = 0; i < MAXB; i++) {
    if (i >= uCount) break;
    vec2 d = w - uBalls[i].xy;
    float g = 1.0 - (dot(d, d) + z2) * uExtra[i].z;
    if (g > 0.0) s += g * g * g;
  }
  return s;
}

void main() {
  float thresh = uE0.x;
  float tCbrt = uE0.y;
  vec2 w = (vUv * 2.0 - 1.0) * uExt;

  float F = 0.0;
  float Hf = 0.0;
  vec2 Gr = vec2(0.0);
  float s0 = 0.0;
  int activeIdx[MAXB];
  int activeN = 0;
  float haloAmt = uMatD.y;
  bool isShadow = haloAmt < 0.0;
  vec2 shOff = isShadow ? uL.xy * 0.14 : vec2(0.0);

  for (int i = 0; i < MAXB; i++) {
    if (i >= uCount) break;
    vec4 b = uBalls[i];
    vec4 ex = uExtra[i];
    vec2 dl = w - b.xy;
    float d2 = dot(dl, dl);
    float r2 = b.w * b.w;

    if (isShadow) {
      vec2 sd = dl + shOff;
      float hq = r2 / (dot(sd, sd) + r2 * 0.28);
      Hf += hq * hq * 1.15;
    } else if (haloAmt > 0.0) {
      float hq = r2 / max(d2, 1e-5);
      Hf += hq * hq;
    }

    float g = 1.0 - d2 * ex.z;
    if (g > 0.0) {
      activeIdx[activeN++] = i;
      float g2 = g * g;
      F += g2 * g;
      Gr += (-6.0 * g2 * ex.z) * dl;
      s0 = max(s0, r2 - d2);
    }
  }

  float px = 2.0 * uExt.y / uRes.y;
  float distPx = (F - thresh) / max(length(Gr), 1e-5) / px + 0.5;
  float alpha = smoothstep(0.0, 1.0, distPx);

  if (alpha <= 0.0 || activeN == 0) {
    outColor = finish(halo(bg(w), Hf));
    return;
  }

  float s = s0;
  if (F > thresh) {
    for (int it = 0; it < 4; it++) {
      if (it >= uIters) break;
      float Fs = 0.0;
      float S2 = 0.0;
      for (int k = 0; k < MAXB; k++) {
        if (k >= activeN) break;
        int i = activeIdx[k];
        vec2 d = w - uBalls[i].xy;
        float invR2 = uExtra[i].z;
        float g = 1.0 - (dot(d, d) + s) * invR2;
        if (g > 0.0) {
          float g2 = g * g;
          Fs += g2 * g;
          S2 += g2 * invR2;
        }
      }
      if (Fs <= 1e-12 || S2 <= 1e-12) break;
      float fCbrt = pow(Fs, 1.0 / 3.0);
      s = max(s + fCbrt * fCbrt * (fCbrt - tCbrt) / S2, 0.0);
    }
  }
  float z = sqrt(s);

  vec3 grad = vec3(0.0);
  float fs = 0.0;
  float hs = 0.0;
  float rs = 0.0;
  for (int k = 0; k < MAXB; k++) {
    if (k >= activeN) break;
    int i = activeIdx[k];
    vec4 b = uBalls[i];
    vec4 ex = uExtra[i];
    vec3 dl = vec3(w - b.xy, z);
    float g = 1.0 - dot(dl, dl) * ex.z;
    if (g > 0.0) {
      float g2 = g * g;
      float fi = g2 * g;
      grad += (6.0 * g2 * ex.z) * dl;
      fs += fi;
      hs += fi * ex.x;
      rs += fi * b.w;
    }
  }
  vec3 n = grad / max(length(grad), 1e-6);
  float invFs = 1.0 / max(fs, 1e-6);
  float heat = hs * invFs;

  float crease = 1.0;
  if (uMatC.y > 0.0) {
    float rAvg = rs * invFs;
    vec3 pAo = vec3(w, z) + n * (0.42 * rAvg);
    float fAo = fieldSlabAll(pAo.xy, pAo.z);
    float occ = clamp((fAo - uFLone) / max(thresh, 1e-4), 0.0, 1.0);
    crease = 1.0 - 0.58 * occ;
  }

  vec3 surf = shade(vec3(w, z), n, vec3(0.0, 0.0, 1.0), heat, crease);
  if (alpha >= 0.999) {
    outColor = finish(surf);
    return;
  }
  outColor = finish(mix(halo(bg(w), Hf), surf, alpha));
}`;

export class SlabEngine {
  constructor(gl) {
    this.gl = gl;
    this.P = makeProgram(gl, VS_FULL, FS);
    this.maxBalls = MAXB;
    this.extra = new Float32Array(MAXB * 4);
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

    const blend = Math.max(0, Math.min(1, f.p.blend));
    const alpha = 1.32 + 1.13 * blend;
    const tCbrt = 1 - 1 / (alpha * alpha);
    const thresh = tCbrt * tCbrt * tCbrt;
    const gLone = Math.max(0, 1 - (1.42 * 1.42) / (alpha * alpha));
    const fLone = gLone * gLone * gLone;

    const n = Math.min(f.n, MAXB);
    const ex = this.extra;
    for (let i = 0; i < n; i++) {
      const r = Math.max(f.pos[i * 4 + 3], 1e-4);
      const R = r * alpha;
      const invR2 = 1 / (R * R);
      ex[i * 4] = f.heat[i];
      ex[i * 4 + 1] = R;
      ex[i * 4 + 2] = invR2;
      ex[i * 4 + 3] = invR2 / R;
    }

    gl.uniform4fv(P.u('uBalls[0]'), f.pos, 0, MAXB * 4);
    gl.uniform4fv(P.u('uExtra[0]'), ex, 0, MAXB * 4);
    gl.uniform1i(P.u('uCount'), n);
    gl.uniform4f(P.u('uE0'), thresh, tCbrt, 0, alpha);
    gl.uniform1f(P.u('uFLone'), fLone);
    gl.uniform1i(P.u('uIters'), f.p.steps >= 28 ? 3 : 2);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }
}
