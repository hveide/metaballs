// Only the foreground needs full scene resolution. The background pass
// includes glow and shadows from *all* balls, even outside their supports.
@group(1) @binding(0) var background_tex: texture_2d<f32>;
@group(1) @binding(1) var background_smp: sampler;

fn background(ndc: vec2f) -> vec3f {
  let uv = ndc * vec2f(0.5, -0.5) + 0.5;
  return textureSampleLevel(background_tex, background_smp, uv, 0.0).rgb;
}

fn candidates(ndc: vec2f) -> u32 {
  let bin = vec2u(clamp((ndc + 1.0) * 32.0, vec2f(0.0), vec2f(63.0)));
  return G.strips[bin.x / 4u][bin.x % 4u] & G.strips[16u + bin.y / 4u][bin.y % 4u];
}
