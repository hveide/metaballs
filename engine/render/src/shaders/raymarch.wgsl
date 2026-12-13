// Raymarch renderer: true 3D. The surface is the isosurface of a C2-smooth,
// radius-proportional Wyvill cubic metaball field F(p) = sum max(1 - d^2/R^2, 0)^3 = T.
//
// Why this looks and performs better than exponential smooth-min:
//  - finite support (R = alpha * r): distant clusters never bloat each other
//  - radius-proportional blending: big and small blobs form organic, volume-
//    conserving liquid necks at every merge setting
//  - per-ray active ball bitmask: the march loop only visits the 1-4 balls
//    whose support spheres the ray intersects
//  - coarse sampling in empty space, finer near the surface. dF/dt
//    identifies narrow tangent peaks between samples for silhouette AA.
//  - bracket refinement runs once after the search, so adjacent pixels
//    can refine together even if they took different numbers of steps.
//
// e0 = threshold T, T^(1/3), camera distance, support multiplier alpha
// e1 = view_scale (zoom), g_lone^3 (reference AO value for a lone sphere), unused, unused

// Nonzero only when the entire scene fits in Chords and no ray can
// require a variable stride. The driver can unroll the three short loops.
override FIXED_COUNT: u32 = 0u;

fn field_mask(p: vec3f, mask: u32) -> f32 {
  var s = 0.0;
  var m = mask;
  for (var slot = 0u; select(m != 0u, (slot < FIXED_COUNT), FIXED_COUNT != 0u); slot++) {
    let i = select(countTrailingZeros(m), slot, FIXED_COUNT > 0u);
    m &= m - 1u;
    let d = p - G.balls[i].xyz;
    let g = max(1.0 - dot(d, d) * G.heat[i].z, 0.0);
    s += g * g * g;
  }
  return s;
}

// Each ball's quadratic kernel restricted to a ray is a parabola.
// The general path caches three hits. In four- and five-ball scenes the
// compiler also retains the oldest pair, so every hit stays in registers.
struct Chords {
  center: vec3f,
  peak: vec3f,
  inv2: vec3f,
  older_center: vec2f,
  older_peak: vec2f,
  older_inv2: vec2f,
}

fn ray_field(t: f32, chords: Chords, cached: bool, ro: vec3f, rd: vec3f, mask: u32) -> f32 {
  if (!cached) {
    return field_mask(ro + rd * t, mask);
  }
  let dt = t - chords.center;
  let g = max(chords.peak - dt * dt * chords.inv2, vec3f(0.0));
  var sum = dot(g * g, g);
  if (FIXED_COUNT > 3u) {
    let d = t - chords.older_center;
    let h = max(chords.older_peak - d * d * chords.older_inv2, vec2f(0.0));
    sum += dot(h * h, h);
  }
  return sum;
}

struct Surf {
  n: vec3f,
  glen: f32,
  heat: f32,
  crease: f32,
  radius: f32,
}

fn eval_surface(p: vec3f, mask: u32, thresh: f32, f_lone: f32) -> Surf {
  var grad = vec3f(0.0);
  var fs = 0.0;
  var hs = 0.0;
  var rs = 0.0;
  var m = mask;
  for (var slot = 0u; select(m != 0u, (slot < FIXED_COUNT), FIXED_COUNT != 0u); slot++) {
    let i = select(countTrailingZeros(m), slot, FIXED_COUNT > 0u);
    m &= m - 1u;
    let b = G.balls[i];
    let extra = G.heat[i]; // heat, R, invR2, 6/R
    let dl = p - b.xyz;
    let g = 1.0 - dot(dl, dl) * extra.z;
    if (g > 0.0) {
      let g2 = g * g;
      let fi = g2 * g;
      let wt = 6.0 * g2 * extra.z;
      grad += wt * dl;
      fs += fi;
      hs += fi * extra.x;
      rs += fi * b.w;
    }
  }
  let glen = length(grad);
  let n = grad / max(glen, 1e-6);
  let inv_fs = 1.0 / max(fs, 1e-6);
  let heat = hs * inv_fs;

  // One-tap geometric ambient occlusion along the outward normal.
  // Lone spheres match f_lone exactly (crease = 1); deep concave pockets stay
  // enclosed so f_ao > f_lone; thin stretched necks stay bright and luminous.
  var crease = 1.0;
  if (G.mat_c.y > 0.0) {
    let r_avg = rs * inv_fs;
    // The AO probe leaves the ray, so fetch candidates at its own projection.
    let probe = p + n * (0.42 * r_avg);
    let scale = G.e0.z / max(G.e0.z - probe.z, 1e-5);
    let ndc = (G.cam_off + (probe.xy - G.cam_off) * scale) / G.ext;
    let f_ao = field_mask(probe, candidates(ndc));
    let occ = clamp((f_ao - f_lone) / max(thresh, 1e-4), 0.0, 1.0);
    crease = 1.0 - 0.58 * occ;
  }
  return Surf(n, glen, heat, crease, rs * inv_fs);
}

// At a tangent the normal turns as the square root of the distance
// inside the silhouette. Point-sampling it makes the brightest part of
// the rim narrower than a pixel. Shade the covered part of the pixel
// slightly inside the surface, matching the limit from either side.
fn shade_pixel(p: vec3f, s: Surf, v: vec3f, pixel: f32) -> vec3f {
  let nv = dot(s.n, v);
  let footprint = min(pixel / max(s.radius, 1e-5), 0.06);
  let correction = max(0.7 * footprint - 0.2 * nv * nv, 0.0);
  var n = s.n;
  if (correction > 0.0) {
    n = normalize(n + v * (sqrt(nv * nv + correction) - nv));
  }
  return shade(p, n, v, s.heat, s.crease);
}

fn scene_color(in: VsOut) -> vec3f {
  let thresh = G.e0.x;
  let cam_d = G.e0.z;
  let f_lone = G.e1.y;
  let w = in.ndc * G.ext;
  let ro = vec3f(G.cam_off, cam_d);
  let rd = normalize(vec3f(w, 0.0) - ro);

  // One cheap pass builds the ray's active ball bitmask, entry/exit interval,
  // minimum active sphere radius (safe max step), and a conservative field bound.
  var tN = 1e9;
  var tF = -1e9;
  var mask = 0u;
  var min_r = 1e9;
  var peak_bound = 0.0;
  var slope_bound = 0.0;
  var chords: Chords;
  var possible = candidates(in.ndc);
  for (var slot = 0u; select(possible != 0u, (slot < FIXED_COUNT), FIXED_COUNT != 0u); slot++) {
    let i = select(countTrailingZeros(possible), slot, FIXED_COUNT > 0u);
    possible &= possible - 1u;
    let b = G.balls[i];
    let extra = G.heat[i]; // heat, R, invR2, 6/R
    let oc = ro - b.xyz;
    let bb = dot(oc, rd);
    let closest = oc - rd * bb;
    let perp2 = dot(closest, closest);

    let R = extra.y;
    let disc = R * R - perp2;
    if (disc > 0.0) {
      let sq = sqrt(disc);
      let f_t = -bb + sq;
      if (f_t > 0.0) {
        // At closest approach each cubic reaches its individual maximum.
        // Their sum bounds the field even when the peaks are at different
        // depths. Bound |grad F| too, to retain the entire grazing AA band.
        let peak = 1.0 - perp2 * extra.z;
        // Append in mask order. Empty slots contribute zero. Rays with
        // more intersections use the original mask traversal below.
        if (FIXED_COUNT > 3u) {
          chords.older_center = vec2f(chords.older_center.y, chords.center.x);
          chords.older_peak = vec2f(chords.older_peak.y, chords.peak.x);
          chords.older_inv2 = vec2f(chords.older_inv2.y, chords.inv2.x);
        }
        chords.center = vec3f(chords.center.yz, -bb);
        chords.inv2 = vec3f(chords.inv2.yz, extra.z);
        chords.peak = vec3f(chords.peak.yz, peak);
        let g = clamp(peak + 1e-4, 0.0, 1.0);
        peak_bound += g * g * g;
        slope_bound += g * g * extra.w;
        mask |= (1u << i);
        min_r = min(min_r, b.w);
        tN = min(tN, -bb - sq);
        tF = max(tF, f_t);
      }
    }
  }

  let px0 = 2.0 * G.ext.y / G.res.y;
  let aa = 1.35 * px0 * (tF / cam_d);
  if (mask == 0u || peak_bound + aa * max(slope_bound, 1e-5) < thresh) {
    return background(in.ndc);
  }

  let max_step = min_r * 0.65;
  var t = max(tN, 0.0);
  var t_prev = t;
  var f_prev = 0.0;
  var df_prev = 0.0;
  var hit = false;

  // Keep the strongest near miss. A weak peak from a front support
  // sphere must not suppress antialiasing on a rear silhouette.
  var graze_t = 0.0;
  var graze_f = 0.0;

  // With one support sphere, the isosurface is exactly the original
  // sphere. Solve the chord directly, keeping the same subpixel blending
  // and off-ray AO as the multi-ball path. March from inside as before.
  if ((mask & (mask - 1u)) == 0u && tN > 0.0) {
    let center = chords.center.z;
    let chord2 = (chords.peak.z - G.e0.y) / chords.inv2.z;
    if (chord2 >= 0.0) {
      hit = true;
      t = center - sqrt(chord2);
    } else {
      let g = max(chords.peak.z, 0.0);
      graze_t = center;
      graze_f = g * g * g;
    }
  } else {
    var hit_f = 0.0;
    let max_steps = max(G.steps * 2u, 48u);
    // When the pointer blob shrinks, its radius can be hundreds of
    // times smaller than another support along this ray. Use the small
    // stride only in its neighborhood, or we can exhaust the search
    // before ever reaching the blob.
    let long_ray = tF - t > max_step * f32(max_steps) * 0.5;
    let cached = FIXED_COUNT > 0u || (!long_ray && countOneBits(mask) <= 3u);
    for (var step = 0u; step < max_steps; step++) {
      let p = ro + rd * t;
      // Evaluate the field and its derivative along the ray together.
      var F = 0.0;
      var dF = 0.0;
      var stride = select(max_step, 1e9, long_ray);
      if (cached) {
        let along = t - chords.center;
        let g = max(chords.peak - along * along * chords.inv2, vec3f(0.0));
        let g2 = g * g;
        F = dot(g2, g);
        dF = -6.0 * dot(g2 * chords.inv2, along);
        if (FIXED_COUNT > 3u) {
          let d = t - chords.older_center;
          let h = max(chords.older_peak - d * d * chords.older_inv2, vec2f(0.0));
          let h2 = h * h;
          F += dot(h2, h);
          dF -= 6.0 * dot(h2 * chords.older_inv2, d);
        }
      } else {
        var m = mask;
        while (m != 0u) {
          let i = countTrailingZeros(m);
          m &= m - 1u;
          let d = p - G.balls[i].xyz;
          let extra = G.heat[i];
          let d2 = dot(d, d);
          if (long_ray) {
            // A support cannot contribute before we reach its boundary.
            stride = min(stride, max(0.65 * G.balls[i].w, sqrt(d2) - extra.y));
          }
          let g = max(1.0 - d2 * extra.z, 0.0);
          let g2 = g * g;
          F += g2 * g;
          dF -= 6.0 * g2 * extra.z * dot(d, rd);
        }
      }

      // A tangent peak can cross the surface even if both endpoints miss.
      if (F < thresh && df_prev > 0.0 && dF <= 0.0 && max(f_prev, F) > thresh * 0.15) {
        let frac = clamp(df_prev / max(df_prev - dF, 1e-7), 0.0, 1.0);
        let tp = mix(t_prev, t, frac);
        let fp = ray_field(tp, chords, cached, ro, rd, mask);
        if (fp >= thresh) {
          t = tp;
          F = fp;
        } else if (fp > graze_f) {
          graze_t = tp;
          graze_f = fp;
        }
      }

      if (F >= thresh) {
        hit = true;
        hit_f = F;
        break;
      }

      // Bound the stride by the smallest active blob. Tighten it smoothly
      // on approach and leave a receding surface at full stride. The peak
      // test above handles glancing intersections shorter than one stride.
      let dt = stride * select(1.0, 1.0 - 0.82 * F / thresh, dF > 0.0);
      t_prev = t;
      f_prev = F;
      df_prev = dF;
      t += dt;
      if (t > tF) {
        break;
      }
    }

    if (hit && t > t_prev) {
      // Safeguarded secant iterations. Use the interpolated root of the
      // final bracket, which avoids steps in specular reflections.
      var lo = t_prev;
      var hi = t;
      var flo = f_prev;
      var fhi = hit_f;
      for (var b = 0u; b < 3u; b++) {
        let frac = clamp((thresh - flo) / max(fhi - flo, 1e-7), 0.1, 0.9);
        let mid = mix(lo, hi, frac);
        let fm = ray_field(mid, chords, cached, ro, rd, mask);
        if (fm >= thresh) {
          hi = mid;
          fhi = fm;
        } else {
          lo = mid;
          flo = fm;
        }
      }
      t = mix(lo, hi, clamp((thresh - flo) / max(fhi - flo, 1e-7), 0.0, 1.0));
    }
  }

  // Only sample the background when the ray did not solidly hit a blob.
  var col = vec3f(0.0);
  if (hit) {
    let p = ro + rd * t;
    let s = eval_surface(p, mask, thresh, f_lone);
    col = shade_pixel(p, s, -rd, px0 * (t / cam_d));
  } else {
    col = background(in.ndc);
  }

  // Blend any front grazing silhouette smoothly over either the background or a
  // clearly deeper hit blob (eliminates jagged overlap edges and alpha jumps).
  if (graze_f > 0.0) {
    let px_g = px0 * (graze_t / cam_d);
    if (!hit || (t - graze_t) > min_r * 0.4) {
      let gp = ro + rd * graze_t;
      let gs = eval_surface(gp, mask, thresh, f_lone);
      let miss_dist = (thresh - graze_f) / max(gs.glen, 1e-5);
      let alpha = smoothstep(px_g * 1.35, 0.0, miss_dist);
      if (alpha > 0.002) {
        col = mix(col, shade_pixel(gp, gs, -rd, px_g), alpha);
      }
    }
  }

  return col;
}
