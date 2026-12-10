// Slab renderer: inverse-square metaballs (cut off at a finite reach, so
// distant balls do not swell each other) with every centre on one plane, seen
// straight on. Because the field then only falls with height, the surface
// height at a pixel is the single root of a monotonic function, and a few
// Newton steps find it. No ray march, yet the result is a real 3D surface with
// real normals. Roughly an order of magnitude cheaper than the raymarcher.
//
// Trade-off: blobs cannot pass in front of each other; anything that overlaps
// on screen merges.
//
// e0 = sharpness (0 soft falloff, 1 squared falloff), cutoff (field value
//      where a ball's influence ends), unused, unused

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4f {
  let sharp = G.e0.x;
  let cut = G.e0.y;
  let w = in.ndc * G.ext;
  let a0 = 1.0 - sharp;
  let inv = 1.0 / (1.0 - cut);

  // Field and its gradient on the plane: silhouette, antialiasing, halo.
  var F = 0.0;
  var Hf = 0.0;
  var Gr = vec2f(0.0);
  var s0 = 0.0;
  for (var i = 0u; i < G.count; i++) {
    let b = G.balls[i];
    let dl = w - b.xy;
    let d2 = dot(dl, dl) + 1e-6;
    let r2 = b.w * b.w;
    let q = r2 / d2;
    let g = max(q - cut, 0.0) * inv; // 1 at the ball's own radius, 0 beyond its reach
    F += g * (a0 + sharp * g);
    Gr += step(cut, q) * (a0 + 2.0 * sharp * g) * inv * (-2.0 * q / d2) * dl;
    Hf += q * q;             // tighter falloff for the halo
    s0 = max(s0, r2 - d2);   // each ball alone gives a lower bound on height^2
  }

  var col = halo(bg(w), Hf);
  let px = 2.0 * G.ext.y / G.res.y;
  let alpha = clamp((F - 1.0) / max(length(Gr), 1e-5) / px + 0.5, 0.0, 1.0);

  if (alpha > 0.0) {
    // Solve F(s) = 1 for s = height^2. Newton on 1/F - 1, which is close to
    // linear and concave, so it climbs to the root without overshooting.
    var s = s0;
    if (F > 1.0) {
      for (var it = 0u; it < G.steps; it++) {
        var Fs = 0.0;
        var dF = 0.0;
        for (var i = 0u; i < G.count; i++) {
          let b = G.balls[i];
          let dl = w - b.xy;
          let D = dot(dl, dl) + s + 1e-6;
          let q = b.w * b.w / D;
          let g = max(q - cut, 0.0) * inv;
          Fs += g * (a0 + sharp * g);
          dF -= step(cut, q) * (a0 + 2.0 * sharp * g) * inv * q / D;
        }
        s = max(s - Fs * (Fs - 1.0) / min(dF, -1e-6), 0.0);
      }
    }
    let z = sqrt(s);

    // Normal = direction of the 3D field gradient at the surface point.
    var g = vec3f(0.0);
    var gsum = 0.0;
    var fs = 0.0;
    var hs = 0.0;
    for (var i = 0u; i < G.count; i++) {
      let b = G.balls[i];
      let dl = vec3f(w - b.xy, z);
      let D = dot(dl, dl) + 1e-6;
      let q = b.w * b.w / D;
      let gq = max(q - cut, 0.0) * inv;
      let wt = step(cut, q) * (a0 + 2.0 * sharp * gq) * inv * q / D;
      g += wt * dl;
      gsum += wt * sqrt(D);
      let fi = gq * (a0 + sharp * gq);
      fs += fi;
      hs += fi * G.heat[i].x;
    }
    let len = length(g);
    let n = g / max(len, 1e-6);
    let crease = clamp(len / max(gsum, 1e-6), 0.0, 1.0);
    col = mix(col, shade(vec3f(w, z), n, vec3f(0.0, 0.0, 1.0), hs / max(fs, 1e-6), crease), alpha);
  }
  return finish(col, in.pos.xy);
}
