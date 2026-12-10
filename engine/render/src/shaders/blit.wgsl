// Copies one texture to a render target with linear filtering. Used to build
// the field texture's mip chain and to scale the finished frame up to the
// screen.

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

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_smp: sampler;

@fragment
fn fs_blit(in: BlitOut) -> @location(0) vec4f {
  return textureSampleLevel(src_tex, src_smp, in.uv, 0.0);
}

// For targets with an sRGB format, which encode on write: undo that first, so
// the screen shows the same values as a plain target would.
@fragment
fn fs_blit_srgb(in: BlitOut) -> @location(0) vec4f {
  let c = textureSampleLevel(src_tex, src_smp, in.uv, 0.0);
  let lo = c.rgb / 12.92;
  let hi = pow((c.rgb + 0.055) / 1.055, vec3f(2.4));
  return vec4f(select(hi, lo, c.rgb <= vec3f(0.04045)), c.a);
}
