// Identity up to 0.82 (preserves exact preset colours), then C1-smooth rolloff
// toward 1.0 so bright highlights never flat-clip or shift hue.
fn soft_clip(c: vec3f) -> vec3f {
  let t = 0.82;
  let s = 1.0 - t;
  let ex = max(c - vec3f(t), vec3f(0.0));
  let mapped = vec3f(t) + (s * ex) / (vec3f(s) + ex);
  return min(c, mapped);
}

fn display_rgb(linear: vec3f, brightness: f32, pos: vec2f) -> vec3f {
  let c = soft_clip(max(linear, vec3f(0.0)));
  let o = min(sqrt(c) * brightness, vec3f(1.0));
  // Interleaved Gradient Noise dither at the presentation resolution: invisible
  // blue-noise-like pattern that eliminates 8-bit gradient banding.
  let ign = fract(52.9829189 * fract(dot(pos, vec2f(0.06711056, 0.00583715))));
  return clamp(o + (ign - 0.5) / 255.0, vec3f(0.0), vec3f(1.0));
}
