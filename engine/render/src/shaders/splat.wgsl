// Splat renderer: every ball or particle is drawn as one soft sprite into a
// small off-screen field texture with additive blending. A second pass turns
// that field into a lit surface using a C1-smooth 3x3 quadratic B-spline
// reconstruction (eliminating bilinear grid faceting in specular highlights)
// with a 1-tap early-out over empty background pixels.
//
// Field texture channels (summed over all sprites):
//   r  density              -> silhouette, edge height
//   g  density * heat       -> colour
//   b  density * exp(k z)   -> soft maximum of depth, gives 3D relief to clumps
//   a  density * radius     -> local blob size, scales the dome height
//
// e0 = field tex width, field tex height, field texel in world units, density at silhouette
// e1 = depth sharpness kz, depth amount, view_scale (zoom), mip level used as wide blur
// e2 = bulge (how much thick regions dome up), sprite radius / ball radius, depth exponent offset, unused

struct SplatOut {
  @builtin(position) pos: vec4f,
  @location(0) q: vec2f,
  @location(1) @interpolate(flat) data: vec3f, // heat, exp(k z), radius
}

@vertex
fn vs_splat(@builtin(vertex_index) vi: u32, @location(0) ball: vec4f, @location(1) heat: f32) -> SplatOut {
  let c = vec2f(f32(vi & 1u), f32((vi >> 1u) & 1u)) * 2.0 - 1.0;
  var o: SplatOut;
  o.q = c;
  o.data = vec3f(heat, exp(G.e1.x * ball.z - G.e2.z), ball.w);
  let p = ball.xy + c * ball.w * G.e2.y;
  o.pos = vec4f(p / G.ext, 0.0, 1.0);
  return o;
}

@fragment
fn fs_splat(in: SplatOut) -> @location(0) vec4f {
  let w = max(1.0 - dot(in.q, in.q), 0.0);
  let g = w * w * w; // smooth bump, exactly zero at the sprite edge
  return vec4f(g, g * in.data.x, g * in.data.y, g * in.data.z);
}

@group(1) @binding(0) var field_tex: texture_2d<f32>;
@group(1) @binding(1) var field_smp: sampler;

fn world_to_uv(w: vec2f) -> vec2f {
  return vec2f(w.x / G.ext.x * 0.5 + 0.5, 0.5 - w.y / G.ext.y * 0.5);
}

fn field_lod(w: vec2f, lod: f32) -> vec4f {
  return textureSampleLevel(field_tex, field_smp, world_to_uv(w), lod);
}

struct FieldSample {
  val: vec4f,
  dx: vec4f,
  dy: vec4f,
}

// 2D quadratic B-spline over the 3x3 integer texel neighborhood:
// C1-continuous value and exact C0-continuous analytic derivatives across every
// texel boundary (no piecewise-constant bilinear normal steps).
fn sample_field_bspline(w: vec2f, fsize: vec2f, tw: f32) -> FieldSample {
  let uv = world_to_uv(w);
  let tc = uv * fsize - 0.5;
  let base = vec2i(floor(tc + 0.5));
  let t = tc - vec2f(base); // in [-0.5, 0.5]

  let wx = vec3f(0.5 * (0.5 - t.x) * (0.5 - t.x), 0.75 - t.x * t.x, 0.5 * (0.5 + t.x) * (0.5 + t.x));
  let wy = vec3f(0.5 * (0.5 - t.y) * (0.5 - t.y), 0.75 - t.y * t.y, 0.5 * (0.5 + t.y) * (0.5 + t.y));
  let dwx = vec3f(-(0.5 - t.x), -2.0 * t.x, 0.5 + t.x);
  // Texture y runs downward while world y runs upward, so flip sign on dwy.
  let dwy = vec3f(0.5 - t.y, 2.0 * t.y, -(0.5 + t.y));

  let max_c = vec2i(fsize) - vec2i(1);
  let inv_tw = 1.0 / tw;

  var val = vec4f(0.0);
  var dx = vec4f(0.0);
  var dy = vec4f(0.0);

  for (var j = -1; j <= 1; j++) {
    let yw = wy[j + 1];
    let ydw = dwy[j + 1];
    var row_v = vec4f(0.0);
    var row_dx = vec4f(0.0);
    for (var i = -1; i <= 1; i++) {
      let c = clamp(base + vec2i(i, j), vec2i(0), max_c);
      let s = textureLoad(field_tex, c, 0);
      row_v += s * wx[i + 1];
      row_dx += s * dwx[i + 1];
    }
    val += row_v * yw;
    dx += row_dx * yw;
    dy += row_v * ydw;
  }
  return FieldSample(val, dx * inv_tw, dy * inv_tw);
}

fn scene_color(in: VsOut) -> vec3f {
  let fsize = G.e0.xy;
  let tw = G.e0.z;
  let thresh = G.e0.w;
  let kz = G.e1.x;
  let z_amt = G.e1.y;
  let zoom = G.e1.z;
  let lod = G.e1.w;
  let bulge = G.e2.x;

  let w = in.ndc * G.ext;
  let quick = field_lod(w, 0.0).r;

  // Fast 1-tap exit for empty background pixels.
  if (quick < thresh * 0.04) {
    var hf = quick / max(thresh, 1e-5);
    if (G.mat_d.y < 0.0) {
      let sh_w = w + G.light.xy * (0.14 * zoom);
      hf = field_lod(sh_w, min(lod * 0.45, 2.0)).r / max(thresh, 1e-5);
    }
    return halo(bg(w), hf);
  }

  let fs = sample_field_bspline(w, fsize, tw);
  let f = fs.val;
  let R = f.r;
  let gR = vec2f(fs.dx.r, fs.dy.r);

  let px = 2.0 * G.ext.y / G.res.y;
  let dist_px = (R - thresh) / max(length(gR), 1e-4) / px + 0.5;
  let alpha = smoothstep(0.0, 1.0, dist_px);

  if (alpha <= 0.0) {
    var hf = R / max(thresh, 1e-5);
    if (G.mat_d.y < 0.0) {
      let sh_w = w + G.light.xy * (0.14 * zoom);
      hf = field_lod(sh_w, min(lod * 0.45, 2.0)).r / max(thresh, 1e-5);
    }
    return halo(bg(w), hf);
  }

  let Rc = max(R, thresh * 1.0001);
  let u = log(Rc / thresh); // 0 at the edge, grows inward
  let u0 = -log(thresh);
  let rAvg = f.a / max(f.r, 1e-6);
  let heat = f.g / max(f.r, 1e-6);

  // Height has three parts:
  //  - an edge profile that meets the silhouette with a vertical tangent,
  //    the way a sphere does
  //  - a bulge from the density blurred over a wide area (a high mip level
  //    of the same texture), so thick blobs dome up instead of going flat
  //  - a little relief from the particles' own depth
  let gu = gR / Rc;
  let su = sqrt(max(u, 0.004) * u0);
  let E = sqrt(u / u0);
  let gE = gu / (2.0 * su);

  let lt = tw * exp2(lod);
  let W = field_lod(w, lod).r;
  let gW = vec2f(
    field_lod(w + vec2f(lt, 0.0), lod).r - field_lod(w - vec2f(lt, 0.0), lod).r,
    field_lod(w + vec2f(0.0, lt), lod).r - field_lod(w - vec2f(0.0, lt), lod).r
  ) / (2.0 * lt);
  let wc = 3.0 * thresh;
  let Wn = W / (W + wc);
  let gWn = gW * wc / ((W + wc) * (W + wc));

  let gB = vec2f(fs.dx.b, fs.dy.b);
  let gz = (gB / max(f.b, 1e-6) - gR / max(R, 1e-6)) * (z_amt / kz);
  let zs = (log(max(f.b, 1e-6) / max(f.r, 1e-6)) + G.e2.z) * (z_amt / kz);

  let lift = 1.0 + bulge * Wn;
  let gH = gz + rAvg * (gE * lift + E * bulge * gWn);
  let n = normalize(vec3f(-gH, 1.0));
  let p = vec3f(w, zs + rAvg * E * lift);
  let surf = shade(p, n, vec3f(0.0, 0.0, 1.0), heat, 1.0);

  if (alpha >= 0.999) {
    return surf;
  }
  var hf = R / max(thresh, 1e-5);
  if (G.mat_d.y < 0.0) {
    let sh_w = w + G.light.xy * (0.14 * zoom);
    hf = field_lod(sh_w, min(lod * 0.45, 2.0)).r / max(thresh, 1e-5);
  }
  return mix(halo(bg(w), hf), surf, alpha);
}
