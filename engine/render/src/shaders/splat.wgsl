// Splat renderer: every ball or particle is drawn as one soft sprite into a
// small off-screen field texture with additive blending. A second pass turns
// that field into a lit surface. Cost follows the area the blobs cover instead
// of screen size times ball count, which is what makes hundreds of particles
// affordable.
//
// Field texture channels (summed over all sprites):
//   r  density              -> silhouette, edge height
//   g  density * heat       -> colour
//   b  density * exp(k z)   -> soft maximum of depth, gives 3D relief to clumps
//   a  density * radius     -> local blob size, scales the dome height
//
// e0 = unused, unused, field texel in world units, density at the silhouette
// e1 = depth sharpness kz, depth amount, unused, mip level used as a wide blur
// e2 = bulge (how much thick regions dome up), sprite radius / ball radius, unused, unused

struct SplatOut {
  @builtin(position) pos: vec4f,
  @location(0) q: vec2f,
  @location(1) data: vec3f, // heat, z, radius
}

@vertex
fn vs_splat(@builtin(vertex_index) vi: u32, @location(0) ball: vec4f, @location(1) heat: f32) -> SplatOut {
  let c = vec2f(f32(vi & 1u), f32((vi >> 1u) & 1u)) * 2.0 - 1.0;
  var o: SplatOut;
  o.q = c;
  o.data = vec3f(heat, ball.z, ball.w);
  let p = ball.xy + c * ball.w * G.e2.y;
  o.pos = vec4f(p / G.ext, 0.0, 1.0);
  return o;
}

@fragment
fn fs_splat(in: SplatOut) -> @location(0) vec4f {
  let w = max(1.0 - dot(in.q, in.q), 0.0);
  let g = w * w * w; // smooth bump, exactly zero at the sprite edge
  return vec4f(g, g * in.data.x, g * exp(G.e1.x * in.data.y), g * in.data.z);
}

@group(1) @binding(0) var field_tex: texture_2d<f32>;
@group(1) @binding(1) var field_smp: sampler;

// The field texture is addressed in world coordinates; this hides the fact
// that texture rows run downward while world y runs upward.
fn field(w: vec2f, lod: f32) -> vec4f {
  let uv = vec2f(w.x / G.ext.x * 0.5 + 0.5, 0.5 - w.y / G.ext.y * 0.5);
  return textureSampleLevel(field_tex, field_smp, uv, lod);
}

@fragment
fn fs_compose(in: VsOut) -> @location(0) vec4f {
  let tw = G.e0.z;
  let thresh = G.e0.w;
  let kz = G.e1.x;
  let z_amt = G.e1.y;
  let lod = G.e1.w;
  let bulge = G.e2.x;

  let w = in.ndc * G.ext;
  let f = field(w, 0.0);
  let fx1 = field(w + vec2f(tw, 0.0), 0.0);
  let fx0 = field(w - vec2f(tw, 0.0), 0.0);
  let fy1 = field(w + vec2f(0.0, tw), 0.0);
  let fy0 = field(w - vec2f(0.0, tw), 0.0);

  let R = f.r;
  let gR = vec2f(fx1.r - fx0.r, fy1.r - fy0.r) / (2.0 * tw);

  var col = halo(bg(w), R / thresh);
  let px = 2.0 * G.ext.y / G.res.y;
  let alpha = clamp((R - thresh) / max(length(gR), 1e-4) / px + 0.5, 0.0, 1.0);

  if (alpha > 0.0) {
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
    let W = field(w, lod).r;
    let gW = vec2f(
      field(w + vec2f(lt, 0.0), lod).r - field(w - vec2f(lt, 0.0), lod).r,
      field(w + vec2f(0.0, lt), lod).r - field(w - vec2f(0.0, lt), lod).r
    ) / (2.0 * lt);
    let wc = 3.0 * thresh;
    let Wn = W / (W + wc);
    let gWn = gW * wc / ((W + wc) * (W + wc));

    let gB = vec2f(fx1.b - fx0.b, fy1.b - fy0.b) / (2.0 * tw);
    let gz = (gB / max(f.b, 1e-6) - gR / max(R, 1e-6)) * (z_amt / kz);
    let zs = log(max(f.b, 1e-6) / max(f.r, 1e-6)) * (z_amt / kz);

    let lift = 1.0 + bulge * Wn;
    let gH = gz + rAvg * (gE * lift + E * bulge * gWn);
    let n = normalize(vec3f(-gH, 1.0));
    let p = vec3f(w, zs + rAvg * E * lift);
    col = mix(col, shade(p, n, vec3f(0.0, 0.0, 1.0), heat, 1.0), alpha);
  }
  return finish(col, in.pos.xy);
}
