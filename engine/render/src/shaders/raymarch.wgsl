// Raymarch renderer: true 3D. The surface is a smooth union of spheres
// (exponential smooth-min), found per pixel by sphere tracing from a
// perspective camera.
//
// What keeps it affordable:
//  - one cheap pass over the balls gives each ray its entry and exit distance;
//    rays that miss every ball never enter the march loop
//  - the smooth-min is a conservative distance, so steps are as long as they can be
//  - the surface normal falls out of the same weights, no extra field samples
//  - the hit tolerance is tied to pixel size, so lower resolution means fewer steps
//
// e0 = smooth-min sharpness k, margin, camera distance, unused

fn sdf(p: vec3f, k: f32) -> f32 {
  var s = 0.0;
  for (var i = 0u; i < G.count; i++) {
    let b = G.balls[i];
    s += exp(-k * (distance(p, b.xyz) - b.w));
  }
  return -log(max(s, 1e-30)) / k;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4f {
  let k = G.e0.x;
  let margin = G.e0.y;
  let w = in.ndc * G.ext;
  let ro = vec3f(G.cam_off, G.e0.z);
  let rd = normalize(vec3f(w, 0.0) - ro);

  // Ray interval that can contain surface, and a projected 2D field for the halo.
  var tN = 1e9;
  var tF = -1e9;
  var hf = 0.0;
  for (var i = 0u; i < G.count; i++) {
    let b = G.balls[i];
    let oc = ro - b.xyz;
    let bb = dot(oc, rd);
    let perp2 = dot(oc, oc) - bb * bb;
    let hq = b.w * b.w / max(perp2, 1e-5);
    hf += hq * hq; // 1/d^4: a tight glow that hugs each blob
    let R = b.w + margin;
    let disc = R * R - perp2;
    if (disc > 0.0) {
      let sq = sqrt(disc);
      tN = min(tN, -bb - sq);
      tF = max(tF, -bb + sq);
    }
  }

  var col = halo(bg(w), hf);

  if (tF > tN) {
    let px = 2.0 * G.ext.y / G.res.y; // world size of one pixel
    var t = max(tN, 0.0);
    var minD = 1e9;
    var tMin = t;
    var hit = false;
    for (var i = 0u; i < G.steps; i++) {
      let d = sdf(ro + rd * t, k);
      if (d < minD) {
        minD = d;
        tMin = t;
      }
      if (d < px * 0.5) {
        hit = true;
        break;
      }
      t += d * 1.1;
      if (t > tF) {
        break;
      }
    }
    // Near misses are blended in by distance, which antialiases the silhouette.
    var alpha = clamp(1.0 - minD / (px * 1.5), 0.0, 1.0);
    if (hit) {
      alpha = 1.0;
    }
    if (alpha > 0.0) {
      let p = ro + rd * select(tMin, t, hit);
      var g = vec3f(0.0);
      var s = 0.0;
      var hs = 0.0;
      for (var i = 0u; i < G.count; i++) {
        let b = G.balls[i];
        let dl = p - b.xyz;
        let l = length(dl);
        let wt = exp(-k * (l - b.w));
        g += wt * dl / max(l, 1e-5);
        s += wt;
        hs += wt * G.heat[i].x;
      }
      g /= s;
      let crease = length(g);
      let n = g / max(crease, 1e-5);
      col = mix(col, shade(p, n, -rd, hs / s, crease), alpha);
    }
  }
  return finish(col, in.pos.xy);
}
