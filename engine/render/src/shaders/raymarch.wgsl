// Raymarch renderer: true 3D. The surface is the isosurface of a C2-smooth,
// radius-proportional Wyvill cubic metaball field F(p) = sum max(1 - d^2/R^2, 0)^3 = T.
//
// Why this looks and performs better than exponential smooth-min:
//  - finite support (R = alpha * r): distant clusters never bloat each other
//  - radius-proportional blending: big and small blobs form organic, volume-
//    conserving liquid necks at every merge setting
//  - per-ray active ball bitmask: the march loop only visits the 1-4 balls
//    whose support spheres the ray intersects, with zero exp/log/sqrt per ball
//  - local Lipschitz stepping + 1D directional derivative (dF/dt) lets rays
//    rocket past the receding side of a grazed front sphere to hit deeper blobs
//    with zero step exhaustion and zero support-boundary seams
//  - front grazing silhouettes are tracked at the exact dF/dt = 0 peak and
//    antialiased over both background and deeper blobs
//
// e0 = threshold T, T^(1/3), camera distance, support multiplier alpha
// e1 = view_scale (zoom), g_lone^3 (reference AO value for a lone sphere), unused, unused

fn field_mask(p: vec3f, mask: u32) -> f32 {
  var s = 0.0;
  var m = mask;
  while (m != 0u) {
    let i = countTrailingZeros(m);
    m &= m - 1u;
    let d = p - G.balls[i].xyz;
    let g = 1.0 - dot(d, d) * G.heat[i].z;
    if (g > 0.0) {
      s += g * g * g;
    }
  }
  return s;
}

// Evaluates F(p) over all balls (called once per shaded hit for off-ray AO so
// neighboring balls whose support sphere barely missed the ray never cause a
// seam at perp == R).
fn field_all(p: vec3f) -> f32 {
  var s = 0.0;
  for (var i = 0u; i < G.count; i++) {
    let d = p - G.balls[i].xyz;
    let g = 1.0 - dot(d, d) * G.heat[i].z;
    if (g > 0.0) {
      s += g * g * g;
    }
  }
  return s;
}

struct Surf {
  n: vec3f,
  glen: f32,
  heat: f32,
  crease: f32,
}

fn eval_surface(p: vec3f, mask: u32, thresh: f32, f_lone: f32) -> Surf {
  var grad = vec3f(0.0);
  var fs = 0.0;
  var hs = 0.0;
  var rs = 0.0;
  var m = mask;
  while (m != 0u) {
    let i = countTrailingZeros(m);
    m &= m - 1u;
    let b = G.balls[i];
    let extra = G.heat[i]; // heat, R, invR2, invR3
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
    let f_ao = field_all(p + n * (0.42 * r_avg));
    let occ = clamp((f_ao - f_lone) / max(thresh, 1e-4), 0.0, 1.0);
    crease = 1.0 - 0.58 * occ;
  }
  return Surf(n, glen, heat, crease);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4f {
  let thresh = G.e0.x;
  let cam_d = G.e0.z;
  let inv_alpha = 1.0 / G.e0.w;
  let zoom = G.e1.x;
  let f_lone = G.e1.y;
  let w = in.ndc * G.ext;
  let ro = vec3f(G.cam_off, cam_d);
  let rd = normalize(vec3f(w, 0.0) - ro);

  // One cheap pass builds the ray's active ball bitmask, entry/exit interval,
  // minimum active sphere radius (safe max step), and the halo/shadow field.
  var tN = 1e9;
  var tF = -1e9;
  var mask = 0u;
  var min_r = 1e9;
  var hf = 0.0;
  let halo_amt = G.mat_d.y;
  let is_shadow = halo_amt < 0.0;
  let sh_off = select(vec2f(0.0), G.light.xy * (0.14 * zoom), is_shadow);

  for (var i = 0u; i < G.count; i++) {
    let b = G.balls[i];
    let extra = G.heat[i]; // heat, R, invR2, invR3
    let oc = ro - b.xyz;
    let bb = dot(oc, rd);
    let perp2 = dot(oc, oc) - bb * bb;

    if (is_shadow) {
      let s_proj = cam_d / max(cam_d - b.z, cam_d * 0.2);
      let bxy = G.cam_off + (b.xy - G.cam_off) * s_proj;
      let br = b.w * s_proj;
      let sd = (w + sh_off * (1.0 + 0.35 * b.z / zoom)) - bxy;
      let hq = (br * br) / (dot(sd, sd) + br * br * 0.28);
      hf += hq * hq * 1.15;
    } else if (halo_amt > 0.0) {
      let hq = b.w * b.w / max(perp2, 1e-5);
      hf += hq * hq;
    }

    let R = extra.y;
    let disc = R * R - perp2;
    if (disc > 0.0) {
      let sq = sqrt(disc);
      let f_t = -bb + sq;
      if (f_t > 0.0) {
        mask |= (1u << i);
        min_r = min(min_r, b.w);
        tN = min(tN, -bb - sq);
        tF = max(tF, f_t);
      }
    }
  }

  if (mask == 0u) {
    return finish(halo(bg(w), hf));
  }

  let px0 = 2.0 * G.ext.y / G.res.y;
  let max_step = max(min_r * 0.85, px0 * 2.0);
  var t = max(tN, 0.0) + 1e-4;
  var t_prev = max(tN, 0.0);
  var f_prev = 0.0;
  var df_prev = 0.0;
  var hit = false;

  // Track the first grazing near-miss (exact dF/dt = 0 peak before any hit)
  // for smooth sub-pixel silhouette AA over both background and deeper blobs.
  var graze_valid = false;
  var graze_t = 0.0;
  var graze_f = 0.0;

  let max_steps = max(G.steps * 2u, 48u);
  for (var step = 0u; step < max_steps; step++) {
    let p = ro + rd * t;
    let px_t = px0 * (t / cam_d);

    // Evaluate F(p), directional derivative dF/dt along rd, and local k3 over
    // balls currently overlapping p. Pure multiply-adds: zero sqrt/exp/log!
    var F = 0.0;
    var dF = 0.0;
    var k3_loc = 0.0;
    var m = mask;
    while (m != 0u) {
      let i = countTrailingZeros(m);
      m &= m - 1u;
      let d = p - G.balls[i].xyz;
      let extra = G.heat[i];
      let g = 1.0 - dot(d, d) * extra.z;
      if (g > 0.0) {
        let g2 = g * g;
        F += g2 * g;
        dF -= 6.0 * g2 * extra.z * dot(d, rd);
        k3_loc += extra.w;
      }
    }

    if (F >= thresh) {
      if (step > 0u && f_prev < thresh) {
        var lo = t_prev;
        var hi = t;
        var flo = f_prev;
        var fhi = F;
        for (var b = 0u; b < 3u; b++) {
          let frac = clamp((thresh - flo) / max(fhi - flo, 1e-7), 0.15, 0.85);
          let mid = mix(lo, hi, frac);
          let fm = field_mask(ro + rd * mid, mask);
          if (fm >= thresh) {
            hi = mid;
            fhi = fm;
          } else {
            lo = mid;
            flo = fm;
          }
        }
        t = 0.5 * (lo + hi);
      }
      hit = true;
      break;
    }

    // Exact tangent peak detection: dF/dt crossed from positive to <= 0.
    // Always check whether the true peak between t_prev and t crossed thresh
    // (even if an earlier front sphere already set graze_valid).
    if (df_prev > 0.0 && dF <= 0.0 && max(f_prev, F) > thresh * 0.15) {
      let frac = clamp(df_prev / max(df_prev - dF, 1e-7), 0.0, 1.0);
      let tp = mix(t_prev, t, frac);
      let fp = field_mask(ro + rd * tp, mask);
      if (fp >= thresh) {
        var lo = t_prev;
        var hi = tp;
        var flo = f_prev;
        var fhi = fp;
        for (var b = 0u; b < 3u; b++) {
          let bf = clamp((thresh - flo) / max(fhi - flo, 1e-7), 0.15, 0.85);
          let mid = mix(lo, hi, bf);
          let fm = field_mask(ro + rd * mid, mask);
          if (fm >= thresh) {
            hi = mid;
            fhi = fm;
          } else {
            lo = mid;
            flo = fm;
          }
        }
        t = 0.5 * (lo + hi);
        hit = true;
        break;
      }
      if (!graze_valid) {
        graze_valid = true;
        graze_t = tp;
        graze_f = fp;
      }
    }

    var dt = max_step;
    if (F > 0.0) {
      let g = pow(F, 1.0 / 3.0);
      let d_local = (sqrt(max(1.0 - g, 0.0)) - inv_alpha) / pow(max(k3_loc, 1e-12), 1.0 / 3.0);
      if (dF > 0.0) {
        // Approaching: conservative 3D sphere-trace step, floored so tight
        // grazing chords converge in a few steps (peaks caught above!).
        dt = clamp(d_local * 0.95, px_t * 0.9, max_step);
      } else {
        // Receding from a grazed sphere: exit rapidly so deeper spheres behind
        // it always have plenty of step budget.
        dt = clamp(max(d_local * 1.6, min_r * 0.45), px_t * 1.5, max_step);
      }
    }

    t_prev = t;
    f_prev = F;
    df_prev = dF;
    t += dt;
    if (t > tF) {
      break;
    }
  }

  // Only compute background + far layer when the ray did not solidly hit a blob.
  var col = vec3f(0.0);
  if (hit) {
    let p = ro + rd * t;
    let s = eval_surface(p, mask, thresh, f_lone);
    col = shade(p, s.n, -rd, s.heat, s.crease);
  } else {
    col = halo(bg(w), hf);
  }

  // Blend any front grazing silhouette smoothly over either the background or a
  // clearly deeper hit blob (eliminates jagged overlap edges and alpha jumps).
  if (graze_valid) {
    let px_g = px0 * (graze_t / cam_d);
    if (!hit || (t - graze_t) > min_r * 0.4) {
      let gp = ro + rd * graze_t;
      let gs = eval_surface(gp, mask, thresh, f_lone);
      let miss_dist = (thresh - graze_f) / max(gs.glen, 1e-5);
      let alpha = smoothstep(px_g * 1.35, 0.0, miss_dist);
      if (alpha > 0.002) {
        col = mix(col, shade(gp, gs.n, -rd, gs.heat, gs.crease), alpha);
      }
    }
  }

  return finish(col);
}
