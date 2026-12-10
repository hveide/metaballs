// Raymarch engine: true 3D. C2-smooth, radius-proportional Wyvill cubic
// metaball field F(p) = sum max(1 - d^2/R^2, 0)^3 = T, matching
// engine/render/src/shaders/raymarch.wgsl.

import { makeProgram } from '../gl.js';
import { MAXB, VS_FULL, COMMON, setCommon } from './glsl.js';

const FS = `#version 300 es
${COMMON}
#define MAXB ${MAXB}
uniform vec4 uBalls[MAXB];   // xyz, radius
uniform vec4 uExtra[MAXB];   // heat, R, 1/R^2, 1/R^3
uniform int uCount;
uniform vec4 uE0;            // thresh, t_cbrt, cam_dist, alpha
uniform float uFLone;        // reference lone-sphere AO value
uniform vec2 uCamOff;        // camera shift for parallax
uniform int uSteps;

in vec2 vUv;
out vec4 outColor;

int gActive[MAXB];
int gActiveN;

float fieldActive(vec3 p) {
  float s = 0.0;
  for (int k = 0; k < MAXB; k++) {
    if (k >= gActiveN) break;
    int i = gActive[k];
    vec3 d = p - uBalls[i].xyz;
    float g = 1.0 - dot(d, d) * uExtra[i].z;
    if (g > 0.0) s += g * g * g;
  }
  return s;
}

float fieldAll(vec3 p) {
  float s = 0.0;
  for (int i = 0; i < MAXB; i++) {
    if (i >= uCount) break;
    vec3 d = p - uBalls[i].xyz;
    float g = 1.0 - dot(d, d) * uExtra[i].z;
    if (g > 0.0) s += g * g * g;
  }
  return s;
}

void evalSurface(vec3 p, float thresh, out vec3 n, out float glen, out float heat, out float crease) {
  vec3 grad = vec3(0.0);
  float fs = 0.0;
  float hs = 0.0;
  float rs = 0.0;
  for (int k = 0; k < MAXB; k++) {
    if (k >= gActiveN) break;
    int i = gActive[k];
    vec4 b = uBalls[i];
    vec4 ex = uExtra[i];
    vec3 dl = p - b.xyz;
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
  glen = length(grad);
  n = grad / max(glen, 1e-6);
  float invFs = 1.0 / max(fs, 1e-6);
  heat = hs * invFs;
  crease = 1.0;
  if (uMatC.y > 0.0) {
    float rAvg = rs * invFs;
    float fAo = fieldAll(p + n * (0.42 * rAvg));
    float occ = clamp((fAo - uFLone) / max(thresh, 1e-4), 0.0, 1.0);
    crease = 1.0 - 0.58 * occ;
  }
}

void main() {
  float thresh = uE0.x;
  float camD = uE0.z;
  float invAlpha = 1.0 / uE0.w;
  vec2 w = (vUv * 2.0 - 1.0) * uExt;
  vec3 ro = vec3(uCamOff, camD);
  vec3 rd = normalize(vec3(w, 0.0) - ro);

  float tN = 1e9;
  float tF = -1e9;
  float minR = 1e9;
  float hf = 0.0;
  gActiveN = 0;
  float haloAmt = uMatD.y;
  bool isShadow = haloAmt < 0.0;
  vec2 shOff = isShadow ? uL.xy * 0.14 : vec2(0.0);

  for (int i = 0; i < MAXB; i++) {
    if (i >= uCount) break;
    vec4 b = uBalls[i];
    vec4 ex = uExtra[i];
    vec3 oc = ro - b.xyz;
    float bb = dot(oc, rd);
    float perp2 = dot(oc, oc) - bb * bb;

    if (isShadow) {
      float sProj = camD / max(camD - b.z, camD * 0.2);
      vec2 bxy = uCamOff + (b.xy - uCamOff) * sProj;
      float br = b.w * sProj;
      vec2 sd = (w + shOff * (1.0 + 0.35 * b.z)) - bxy;
      float hq = (br * br) / (dot(sd, sd) + br * br * 0.28);
      hf += hq * hq * 1.15;
    } else if (haloAmt > 0.0) {
      float hq = b.w * b.w / max(perp2, 1e-5);
      hf += hq * hq;
    }

    float R = ex.y;
    float disc = R * R - perp2;
    if (disc > 0.0) {
      float sq = sqrt(disc);
      float ft = -bb + sq;
      if (ft > 0.0) {
        gActive[gActiveN++] = i;
        minR = min(minR, b.w);
        tN = min(tN, -bb - sq);
        tF = max(tF, ft);
      }
    }
  }

  if (gActiveN == 0) {
    outColor = finish(halo(bg(w), hf));
    return;
  }

  float px0 = 2.0 * uExt.y / uRes.y;
  float maxStep = max(minR * 0.85, px0 * 2.0);
  float t = max(tN, 0.0) + 1e-4;
  float tPrev = max(tN, 0.0);
  float fPrev = 0.0;
  float dfPrev = 0.0;
  bool hit = false;

  bool grazeValid = false;
  float grazeT = 0.0;
  float grazeF = 0.0;

  int maxSteps = max(uSteps * 2, 48);
  for (int step = 0; step < 128; step++) {
    if (step >= maxSteps) break;
    vec3 p = ro + rd * t;
    float pxT = px0 * (t / camD);

    float F = 0.0;
    float dF = 0.0;
    float k3Loc = 0.0;
    for (int k = 0; k < MAXB; k++) {
      if (k >= gActiveN) break;
      int i = gActive[k];
      vec3 d = p - uBalls[i].xyz;
      vec4 ex = uExtra[i];
      float g = 1.0 - dot(d, d) * ex.z;
      if (g > 0.0) {
        float g2 = g * g;
        F += g2 * g;
        dF -= 6.0 * g2 * ex.z * dot(d, rd);
        k3Loc += ex.w;
      }
    }

    if (F >= thresh) {
      if (step > 0 && fPrev < thresh) {
        float lo = tPrev, hi = t, flo = fPrev, fhi = F;
        for (int b = 0; b < 3; b++) {
          float frac = clamp((thresh - flo) / max(fhi - flo, 1e-7), 0.15, 0.85);
          float mid = mix(lo, hi, frac);
          float fm = fieldActive(ro + rd * mid);
          if (fm >= thresh) { hi = mid; fhi = fm; } else { lo = mid; flo = fm; }
        }
        t = 0.5 * (lo + hi);
      }
      hit = true;
      break;
    }

    if (dfPrev > 0.0 && dF <= 0.0 && max(fPrev, F) > thresh * 0.15) {
      float frac = clamp(dfPrev / max(dfPrev - dF, 1e-7), 0.0, 1.0);
      float tp = mix(tPrev, t, frac);
      float fp = fieldActive(ro + rd * tp);
      if (fp >= thresh) {
        float lo = tPrev, hi = tp, flo = fPrev, fhi = fp;
        for (int b = 0; b < 3; b++) {
          float bf = clamp((thresh - flo) / max(fhi - flo, 1e-7), 0.15, 0.85);
          float mid = mix(lo, hi, bf);
          float fm = fieldActive(ro + rd * mid);
          if (fm >= thresh) { hi = mid; fhi = fm; } else { lo = mid; flo = fm; }
        }
        t = 0.5 * (lo + hi);
        hit = true;
        break;
      }
      if (!grazeValid) {
        grazeValid = true;
        grazeT = tp;
        grazeF = fp;
      }
    }

    float dt = maxStep;
    if (F > 0.0) {
      float g = pow(F, 1.0 / 3.0);
      float dLocal = (sqrt(max(1.0 - g, 0.0)) - invAlpha) / pow(max(k3Loc, 1e-12), 1.0 / 3.0);
      if (dF > 0.0) dt = clamp(dLocal * 0.95, pxT * 0.9, maxStep);
      else dt = clamp(max(dLocal * 1.6, minR * 0.45), pxT * 1.5, maxStep);
    }

    tPrev = t;
    fPrev = F;
    dfPrev = dF;
    t += dt;
    if (t > tF) break;
  }

  vec3 col;
  if (hit) {
    vec3 p = ro + rd * t;
    vec3 n; float glen, heat, crease;
    evalSurface(p, thresh, n, glen, heat, crease);
    col = shade(p, n, -rd, heat, crease);
  } else {
    col = halo(bg(w), hf);
  }

  if (grazeValid) {
    float pxG = px0 * (grazeT / camD);
    if (!hit || (t - grazeT) > minR * 0.4) {
      vec3 gp = ro + rd * grazeT;
      vec3 gn; float glen, gheat, gcrease;
      evalSurface(gp, thresh, gn, glen, gheat, gcrease);
      float missDist = (thresh - grazeF) / max(glen, 1e-5);
      float alpha = smoothstep(pxG * 1.35, 0.0, missDist);
      if (alpha > 0.002) {
        col = mix(col, shade(gp, gn, -rd, gheat, gcrease), alpha);
      }
    }
  }

  outColor = finish(col);
}`;

export class RaymarchEngine {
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
    gl.uniform4f(P.u('uE0'), thresh, tCbrt, f.p.camDist, alpha);
    gl.uniform1f(P.u('uFLone'), fLone);
    gl.uniform2f(P.u('uCamOff'), f.camOff[0], f.camOff[1]);
    gl.uniform1i(P.u('uSteps'), f.p.steps);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }
}
