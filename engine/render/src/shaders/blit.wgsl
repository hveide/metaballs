// Blit shaders:
//  - `fs_mip`: linear downsample for the splat field texture's mip chain
//  - `fs_present` / `fs_present_srgb`: scales the linear HDR scene target up to
//    the display (4-tap cubic B-spline when upscaling, 1-tap when 1:1), applies a
//    gentle highlight shoulder, gamma encoding, and native-resolution
//    Interleaved Gradient Noise dithering so dark gradients never band.

struct PresentParams {
  // Same prefix as Globals in common.wgsl.
  brightness: f32,
  upscale: f32,      // > 0.5 when output is larger than scene texture
  inv_size: vec2f,
  res: vec2f,
}

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_smp: sampler;
@group(1) @binding(0) var<uniform> P: PresentParams;

struct BlitOut {
  @builtin(position) pos: vec4f,
  @location(0) uv: vec2f,
}

@vertex
fn vs_blit(@builtin(vertex_index) vi: u32) -> BlitOut {
  let p = vec2f(f32((vi << 1u) & 2u), f32(vi & 2u));
  var o: BlitOut;
  o.uv = vec2f(p.x, 1.0 - p.y);
  o.pos = vec4f(p * 2.0 - 1.0, 0.0, 1.0);
  return o;
}

@fragment
fn fs_mip(in: BlitOut) -> @location(0) vec4f {
  return textureSampleLevel(src_tex, src_smp, in.uv, 0.0);
}

// 4-tap cubic B-spline upscaler using hardware bilinear fetches.
// Strictly positive weights (zero ringing halos, zero staircase sharpening on
// upscaled silhouettes) while staying far smoother than plain bilinear on
// 0.5x internal renders.
fn sample_bicubic(uv: vec2f, tex_size: vec2f) -> vec3f {
  let tc = uv * tex_size - 0.5;
  let f = fract(tc);
  let i = tc - f;

  // Group the four B-spline weights in pairs. About the midpoint the
  // second pair's sum is an odd cubic plus 1/2. Only the two outside
  // weights are needed to place the hardware bilinear samples.
  let t = f - 0.5;
  let g1 = 0.5 + t * (0.75 - (1.0 / 3.0) * t * t);
  let r = 1.0 - f;
  let h0 = (i + 0.5 - (r * r * r) / (6.0 * (1.0 - g1))) * P.inv_size;
  let h1 = (i + 1.5 + (f * f * f) / (6.0 * g1)) * P.inv_size;

  let c00 = textureSampleLevel(src_tex, src_smp, vec2f(h0.x, h0.y), 0.0).rgb;
  let c10 = textureSampleLevel(src_tex, src_smp, vec2f(h1.x, h0.y), 0.0).rgb;
  let c01 = textureSampleLevel(src_tex, src_smp, vec2f(h0.x, h1.y), 0.0).rgb;
  let c11 = textureSampleLevel(src_tex, src_smp, vec2f(h1.x, h1.y), 0.0).rgb;

  return mix(mix(c00, c10, g1.x), mix(c01, c11, g1.x), g1.y);
}

fn present_rgb(in: BlitOut) -> vec3f {
  var c = vec3f(0.0);
  if (P.upscale > 0.5) {
    c = sample_bicubic(in.uv, P.res);
  } else {
    c = textureSampleLevel(src_tex, src_smp, in.uv, 0.0).rgb;
  }
  return display_rgb(c, P.brightness, in.pos.xy);
}

@fragment
fn fs_present(in: BlitOut) -> @location(0) vec4f {
  return vec4f(present_rgb(in), 1.0);
}

// For targets with an sRGB format, which encode on write: undo that first, so
// the screen shows the same values as a plain target would.
@fragment
fn fs_present_srgb(in: BlitOut) -> @location(0) vec4f {
  let c = present_rgb(in);
  let lo = c / 12.92;
  let hi = pow((c + 0.055) / 1.055, vec3f(2.4));
  return vec4f(select(hi, lo, c <= vec3f(0.04045)), 1.0);
}
