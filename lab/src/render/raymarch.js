// Raymarch engine: true 3D. The surface is a smooth union of spheres (exponential
// smooth-min), found per pixel by sphere tracing from a perspective camera.
//
// What keeps it affordable:
//  - one cheap pass over the balls gives each ray its entry and exit distance;
//    rays that miss every ball never enter the march loop
//  - the smooth-min is a conservative distance, so steps are as long as they can be
//  - the surface normal falls out of the same weights, no extra field samples
//  - the hit tolerance is tied to pixel size, so lower resolution means fewer steps

import { makeProgram } from '../gl.js';
import { MAXB, VS_FULL, COMMON, setCommon } from './glsl.js';

const FS = `#version 300 es
${COMMON}
#define MAXB ${MAXB}
uniform vec4 uBalls[MAXB];   // xyz, radius
uniform float uHeat[MAXB];
uniform int uCount;
uniform float uK;            // smooth-min sharpness; lower = gooier
uniform float uMargin;       // how far the surface can reach past a ball's radius
uniform float uCam;          // camera distance
uniform vec2 uCamOff;        // camera shift for parallax
uniform int uSteps;

in vec2 vUv;
out vec4 outColor;

float sdf(vec3 p) {
  float s = 0.0;
  for (int i = 0; i < uCount; i++) {
    vec4 b = uBalls[i];
    s += exp(-uK * (distance(p, b.xyz) - b.w));
  }
  return -log(max(s, 1e-30)) / uK;
}

void main() {
  vec2 w = (vUv * 2.0 - 1.0) * uExt;
  vec3 ro = vec3(uCamOff, uCam);
  vec3 rd = normalize(vec3(w, 0.0) - ro);

  // Ray interval that can contain surface, and a projected 2D field for the halo.
  float tN = 1e9;
  float tF = -1e9;
  float hf = 0.0;
  for (int i = 0; i < uCount; i++) {
    vec4 b = uBalls[i];
    vec3 oc = ro - b.xyz;
    float bb = dot(oc, rd);
    float perp2 = dot(oc, oc) - bb * bb;
    float hq = b.w * b.w / max(perp2, 1e-5);
    hf += hq * hq;   // 1/d^4: a tight glow that hugs each blob
    float R = b.w + uMargin;
    float disc = R * R - perp2;
    if (disc > 0.0) {
      float sq = sqrt(disc);
      tN = min(tN, -bb - sq);
      tF = max(tF, -bb + sq);
    }
  }

  vec3 col = halo(bg(w), hf);

  if (tF > tN) {
    float px = 2.0 * uExt.y / uRes.y;   // world size of one pixel
    float t = max(tN, 0.0);
    float minD = 1e9;
    float tMin = t;
    bool hit = false;
    for (int i = 0; i < uSteps; i++) {
      float d = sdf(ro + rd * t);
      if (d < minD) { minD = d; tMin = t; }
      if (d < px * 0.5) { hit = true; break; }
      t += d * 1.1;
      if (t > tF) break;
    }
    // Near misses are blended in by distance, which antialiases the silhouette.
    float alpha = hit ? 1.0 : clamp(1.0 - minD / (px * 1.5), 0.0, 1.0);
    if (alpha > 0.0) {
      vec3 p = ro + rd * (hit ? t : tMin);
      vec3 g = vec3(0.0);
      float s = 0.0;
      float hs = 0.0;
      for (int i = 0; i < uCount; i++) {
        vec4 b = uBalls[i];
        vec3 dl = p - b.xyz;
        float l = length(dl);
        float wt = exp(-uK * (l - b.w));
        g += wt * dl / max(l, 1e-5);
        s += wt;
        hs += wt * uHeat[i];
      }
      g /= s;
      float crease = length(g);
      vec3 n = g / max(crease, 1e-5);
      col = mix(col, shade(p, n, -rd, hs / s, crease), alpha);
    }
  }
  outColor = finish(col);
}`;

export class RaymarchEngine {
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
    // Merge 0 is nearly a hard union, 1 is very gooey. Many overlapping balls
    // swell the union by ln(n)/k, so lumpy clusters want a low merge value.
    const k = 40 * Math.pow(0.1, f.p.blend);
    gl.uniform4fv(P.u('uBalls[0]'), f.pos, 0, MAXB * 4);
    gl.uniform1fv(P.u('uHeat[0]'), f.heat, 0, MAXB);
    gl.uniform1i(P.u('uCount'), f.n);
    gl.uniform1f(P.u('uK'), k);
    gl.uniform1f(P.u('uMargin'), Math.log(Math.min(Math.max(f.n, 1), 8)) / k + 0.02);
    gl.uniform1f(P.u('uCam'), f.p.camDist);
    gl.uniform2f(P.u('uCamOff'), f.camOff[0], f.camOff[1]);
    gl.uniform1i(P.u('uSteps'), f.p.steps);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }
}
