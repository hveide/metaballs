// Blit shaders:
//  - `fs_mip`: linear downsample for the splat field texture's mip chain
//  - `fs_present` / `fs_present_srgb`: scales the linear HDR scene target up to
//    the display (5-tap Catmull-Rom when upscaling, 1-tap when 1:1), applies a
//    gentle highlight shoulder, gamma encoding, and native-resolution
//    Interleaved Gradient Noise dithering so dark gradients never band.

struct PresentParams {
  res: vec2f,        // source scene texture dimensions
  brightness: f32,
  upscale: f32,      // > 0.5 when output is larger than scene texture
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
  let inv_size = 1.0 / tex_size;
  let tc = uv * tex_size - 0.5;
  let f = fract(tc);
  let i = tc - f;

  let f2 = f * f;
  let f3 = f2 * f;
  let w0 = (1.0 - 3.0 * f + 3.0 * f2 - f3) * (1.0 / 6.0);
  let w1 = (4.0 - 6.0 * f2 + 3.0 * f3) * (1.0 / 6.0);
  let w2 = (1.0 + 3.0 * f + 3.0 * f2 - 3.0 * f3) * (1.0 / 6.0);
  let w3 = f3 * (1.0 / 6.0);

  let g0 = w0 + w1;
  let g1 = w2 + w3;
  let h0 = (i - 0.5 + w1 / g0) * inv_size;
  let h1 = (i + 1.5 + w3 / g1) * inv_size;

  let c00 = textureSampleLevel(src_tex, src_smp, vec2f(h0.x, h0.y), 0.0).rgb;
  let c10 = textureSampleLevel(src_tex, src_smp, vec2f(h1.x, h0.y), 0.0).rgb;
  let c01 = textureSampleLevel(src_tex, src_smp, vec2f(h0.x, h1.y), 0.0).rgb;
  let c11 = textureSampleLevel(src_tex, src_smp, vec2f(h1.x, h1.y), 0.0).rgb;

  return mix(mix(c00, c10, g1.x), mix(c01, c11, g1.x), g1.y);
}

// Identity up to 0.82 (preserves exact preset colours), then C1-smooth rolloff
// toward 1.0 so bright highlights never flat-clip or shift hue.
fn soft_clip(c: vec3f) -> vec3f {
  let t = 0.82;
  let s = 1.0 - t;
  let ex = max(c - vec3f(t), vec3f(0.0));
  let mapped = vec3f(t) + (s * ex) / (vec3f(s) + ex);
  return min(c, mapped);
}

fn present_rgb(in: BlitOut) -> vec3f {
  var c = vec3f(0.0);
  if (P.upscale > 0.5) {
    c = sample_bicubic(in.uv, P.res);
  } else {
    c = textureSampleLevel(src_tex, src_smp, in.uv, 0.0).rgb;
  }
  c = soft_clip(max(c, vec3f(0.0)));
  var o = min(sqrt(c) * P.brightness, vec3f(1.0));
  // Interleaved Gradient Noise dither at native screen resolution: invisible
  // blue-noise-like pattern that eliminates 8-bit gradient banding.
  let ign = fract(52.9829189 * fract(dot(in.pos.xy, vec2f(0.06711056, 0.00583715))));
  return clamp(o + (ign - 0.5) / 255.0, vec3f(0.0), vec3f(1.0));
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
