// Splat engine: every ball or particle is drawn as one soft sprite into a small
// off-screen field texture with additive blending. A second pass reconstructs a
// C1-smooth field and analytic gradient via a 3x3 quadratic B-spline, matching
// engine/render/src/shaders/splat.wgsl.

import { makeProgram } from '../gl.js';
import { VS_FULL, COMMON, setCommon } from './glsl.js';

const VS_SPLAT = `#version 300 es
layout(location = 0) in vec4 aBall;   // x, y, z, radius (one per instance)
layout(location = 1) in float aHeat;
uniform vec2 uExt;
uniform float uSplat;                  // sprite radius as a multiple of ball radius
out vec2 vQ;
out vec3 vData;                        // heat, z, radius
void main() {
  vec2 c = vec2(float(gl_VertexID & 1), float((gl_VertexID >> 1) & 1)) * 2.0 - 1.0;
  vQ = c;
  vData = vec3(aHeat, aBall.z, aBall.w);
  vec2 p = aBall.xy + c * aBall.w * uSplat;
  gl_Position = vec4(p / uExt, 0.0, 1.0);
}`;

const FS_SPLAT = `#version 300 es
precision highp float;
in vec2 vQ;
in vec3 vData;
uniform float uKz;
uniform float uAmp;
out vec4 o;
void main() {
  float w = max(1.0 - dot(vQ, vQ), 0.0);
  float g = w * w * w * uAmp;   // smooth bump, exactly zero at the sprite edge
  o = vec4(g, g * vData.x, g * exp(uKz * vData.y), g * vData.z);
}`;

const FS_COMPOSE = `#version 300 es
${COMMON}
uniform sampler2D uField;
uniform vec2 uFieldSize;     // field texture dimensions in texels
uniform vec2 uTexel;         // one field texel in uv
uniform float uTexWorld;     // one field texel in world units
uniform float uThresh;       // density at the silhouette
uniform float uKz;
uniform float uZAmt;
uniform float uAmpInv;
uniform float uLod;          // mip level used as a wide blur of the density
uniform float uBulge;        // how much thick regions dome up

in vec2 vUv;
out vec4 outColor;

void sampleFieldBSpline(vec2 uv, out vec4 val, out vec4 dx, out vec4 dy) {
  vec2 tc = uv * uFieldSize - 0.5;
  ivec2 base = ivec2(floor(tc + 0.5));
  vec2 t = tc - vec2(base);

  vec3 wx = vec3(0.5 * (0.5 - t.x) * (0.5 - t.x), 0.75 - t.x * t.x, 0.5 * (0.5 + t.x) * (0.5 + t.x));
  vec3 wy = vec3(0.5 * (0.5 - t.y) * (0.5 - t.y), 0.75 - t.y * t.y, 0.5 * (0.5 + t.y) * (0.5 + t.y));
  vec3 dwx = vec3(-(0.5 - t.x), -2.0 * t.x, 0.5 + t.x);
  // WebGL texture v runs upward along world y.
  vec3 dwy = vec3(-(0.5 - t.y), -2.0 * t.y, 0.5 + t.y);

  ivec2 maxC = ivec2(uFieldSize) - ivec2(1);
  float invTw = 1.0 / uTexWorld;

  val = vec4(0.0);
  dx = vec4(0.0);
  dy = vec4(0.0);
  for (int j = -1; j <= 1; j++) {
    float yw = wy[j + 1];
    float ydw = dwy[j + 1];
    vec4 rowV = vec4(0.0);
    vec4 rowDx = vec4(0.0);
    for (int i = -1; i <= 1; i++) {
      ivec2 c = clamp(base + ivec2(i, j), ivec2(0), maxC);
      vec4 s = texelFetch(uField, c, 0);
      rowV += s * wx[i + 1];
      rowDx += s * dwx[i + 1];
    }
    val += rowV * yw;
    dx += rowDx * yw;
    dy += rowV * ydw;
  }
  dx *= invTw;
  dy *= invTw;
}

float haloField(vec2 w, float R) {
  if (uMatD.y < 0.0) {
    vec2 shUv = ((w + uL.xy * 0.14) / uExt) * 0.5 + 0.5;
    return textureLod(uField, shUv, min(uLod * 0.45, 2.0)).r * uAmpInv / max(uThresh, 1e-5);
  }
  return R / max(uThresh, 1e-5);
}

void main() {
  vec2 w = (vUv * 2.0 - 1.0) * uExt;
  float quick = textureLod(uField, vUv, 0.0).r * uAmpInv;

  if (quick < uThresh * 0.04) {
    outColor = finish(halo(bg(w), haloField(w, quick)));
    return;
  }

  vec4 f, fdx, fdy;
  sampleFieldBSpline(vUv, f, fdx, fdy);

  float R = f.r * uAmpInv;
  vec2 gR = vec2(fdx.r, fdy.r) * uAmpInv;

  float px = 2.0 * uExt.y / uRes.y;
  float distPx = (R - uThresh) / max(length(gR), 1e-4) / px + 0.5;
  float alpha = smoothstep(0.0, 1.0, distPx);

  if (alpha <= 0.0) {
    outColor = finish(halo(bg(w), haloField(w, R)));
    return;
  }

  float Rc = max(R, uThresh * 1.0001);
  float u = log(Rc / uThresh);      // 0 at the edge, grows inward
  float u0 = -log(uThresh);
  float rAvg = f.a / max(f.r, 1e-6);
  float heat = f.g / max(f.r, 1e-6);

  vec2 gu = gR / Rc;
  float su = sqrt(max(u, 0.004) * u0);
  float E = sqrt(u / u0);
  vec2 gE = gu / (2.0 * su);

  float ls = exp2(uLod);
  vec2 lt = uTexel * ls;
  float W = textureLod(uField, vUv, uLod).r * uAmpInv;
  vec2 gW = vec2(
    textureLod(uField, vUv + vec2(lt.x, 0.0), uLod).r - textureLod(uField, vUv - vec2(lt.x, 0.0), uLod).r,
    textureLod(uField, vUv + vec2(0.0, lt.y), uLod).r - textureLod(uField, vUv - vec2(0.0, lt.y), uLod).r
  ) * uAmpInv / (2.0 * uTexWorld * ls);
  float wc = 3.0 * uThresh;
  float Wn = W / (W + wc);
  vec2 gWn = gW * wc / ((W + wc) * (W + wc));

  vec2 gB = vec2(fdx.b, fdy.b);
  vec2 gz = (gB / max(f.b, 1e-6) - gR / max(R, 1e-6)) * (uZAmt / uKz);
  float zs = log(max(f.b, 1e-6) / max(f.r, 1e-6)) * (uZAmt / uKz);

  float lift = 1.0 + uBulge * Wn;
  vec2 gH = gz + rAvg * (gE * lift + E * uBulge * gWn);
  vec3 n = normalize(vec3(-gH, 1.0));
  vec3 p = vec3(w, zs + rAvg * E * lift);
  vec3 surf = shade(p, n, vec3(0.0, 0.0, 1.0), heat, 1.0);

  if (alpha >= 0.999) {
    outColor = finish(surf);
    return;
  }
  outColor = finish(mix(halo(bg(w), haloField(w, R)), surf, alpha));
}`;

export class SplatEngine {
  constructor(gl) {
    this.gl = gl;
    this.splat = makeProgram(gl, VS_SPLAT, FS_SPLAT);
    this.compose = makeProgram(gl, VS_FULL, FS_COMPOSE);
    this.maxBalls = 1024;

    this.float = !!(gl.getExtension('EXT_color_buffer_float') || gl.getExtension('EXT_color_buffer_half_float'));

    this.cap = this.maxBalls;
    this.data = new Float32Array(this.cap * 5);
    this.buf = gl.createBuffer();
    this.vao = gl.createVertexArray();
    gl.bindVertexArray(this.vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.buf);
    gl.bufferData(gl.ARRAY_BUFFER, this.data.byteLength, gl.DYNAMIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 4, gl.FLOAT, false, 20, 0);
    gl.vertexAttribDivisor(0, 1);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 1, gl.FLOAT, false, 20, 16);
    gl.vertexAttribDivisor(1, 1);
    gl.bindVertexArray(null);

    this.tex = gl.createTexture();
    this.fbo = gl.createFramebuffer();
    this.tw = 0;
    this.th = 0;
  }

  ensureTarget(w, h) {
    if (w === this.tw && h === this.th) return;
    const gl = this.gl;
    this.tw = w;
    this.th = h;
    gl.bindTexture(gl.TEXTURE_2D, this.tex);
    if (this.float) gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA16F, w, h, 0, gl.RGBA, gl.HALF_FLOAT, null);
    else gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.fbo);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, this.tex, 0);
  }

  draw(f) {
    const gl = this.gl;
    const n = Math.min(f.n, this.cap);
    const tw = Math.max(16, Math.round(f.w * f.p.fieldScale));
    const th = Math.max(16, Math.round(f.h * f.p.fieldScale));
    this.ensureTarget(tw, th);

    const S = 1.3 + f.p.blend;
    const thresh = Math.pow(1 - 1 / (S * S), 3);
    const amp = this.float ? 1 : 0.125;
    const kz = this.float ? 8 : 1;
    const zAmt = this.float ? 0.4 : 0;

    // Pass 1: accumulate sprites into the field texture.
    const data = this.data;
    for (let i = 0; i < n; i++) {
      data[i * 5] = f.pos[i * 4];
      data[i * 5 + 1] = f.pos[i * 4 + 1];
      data[i * 5 + 2] = f.pos[i * 4 + 2];
      data[i * 5 + 3] = f.pos[i * 4 + 3];
      data[i * 5 + 4] = f.heat[i];
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.fbo);
    gl.viewport(0, 0, tw, th);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE);
    gl.useProgram(this.splat.prog);
    gl.uniform2f(this.splat.u('uExt'), f.ax, f.ay);
    gl.uniform1f(this.splat.u('uSplat'), S);
    gl.uniform1f(this.splat.u('uKz'), zAmt > 0 ? kz : 0);
    gl.uniform1f(this.splat.u('uAmp'), amp);
    gl.bindVertexArray(this.vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.buf);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, data, 0, n * 5);
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, n);
    gl.disable(gl.BLEND);

    // Pass 2: shade.
    const P = this.compose;
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, f.w, f.h);
    gl.bindVertexArray(f.vao);
    gl.useProgram(P.prog);
    setCommon(gl, P, f);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.tex);
    gl.generateMipmap(gl.TEXTURE_2D);
    gl.uniform1i(P.u('uField'), 0);
    const texWorld = (2 * f.ay) / th;
    gl.uniform1f(P.u('uLod'), Math.max(0, Math.log2(0.22 / texWorld)));
    gl.uniform1f(P.u('uBulge'), 2.2);
    gl.uniform2f(P.u('uFieldSize'), tw, th);
    gl.uniform2f(P.u('uTexel'), 1 / tw, 1 / th);
    gl.uniform1f(P.u('uTexWorld'), texWorld);
    gl.uniform1f(P.u('uThresh'), thresh);
    gl.uniform1f(P.u('uKz'), kz);
    gl.uniform1f(P.u('uZAmt'), zAmt);
    gl.uniform1f(P.u('uAmpInv'), 1 / amp);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }
}
