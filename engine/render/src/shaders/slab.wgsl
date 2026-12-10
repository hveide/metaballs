// Slab renderer: C2-smooth Wyvill cubic metaballs with every centre on one
// plane, seen straight on. Because the field is strictly monotonic in height^2
// and F(s)^(1/3) is exact-linear for a lone ball, 2-3 Newton steps find the
// exact 3D surface height with zero C0 cutoff ridges and zero division
// singularities.
//
// Trade-off: blobs cannot pass in front of each other; anything that overlaps
// on screen merges.
//
// e0 = threshold T, T^(1/3), unused, support multiplier alpha
// e1 = view_scale (zoom), g_lone^3 (reference AO value for a lone sphere), unused, unused

fn field_slab_all(w: vec2f, z: f32) -> f32 {
  var s = 0.0;
  let z2 = z * z;
  for (var i = 0u; i < G.count; i++) {
    let d = w - G.balls[i].xy;
    let g = 1.0 - (dot(d, d) + z2) * G.heat[i].z;
    if (g > 0.0) {
      s += g * g * g;
    }
  }
  return s;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4f {
  let thresh = G.e0.x;
  let t_cbrt = G.e0.y;
  let zoom = G.e1.x;
  let f_lone = G.e1.y;
  let w = in.ndc * G.ext;

  // Field and gradient on the z = 0 plane: active ball bitmask, silhouette, AA, halo/shadow.
  var F = 0.0;
  var Hf = 0.0;
  var Gr = vec2f(0.0);
  var s0 = 0.0;
  var mask = 0u;
  let halo_amt = G.mat_d.y;
  let is_shadow = halo_amt < 0.0;
  let sh_off = select(vec2f(0.0), G.light.xy * (0.14 * zoom), is_shadow);

  for (var i = 0u; i < G.count; i++) {
    let b = G.balls[i];
    let extra = G.heat[i]; // heat, R, invR2, invR3
    let dl = w - b.xy;
    let d2 = dot(dl, dl);
    let r2 = b.w * b.w;

    if (is_shadow) {
      let sd = dl + sh_off;
      let hq = r2 / (dot(sd, sd) + r2 * 0.28);
      Hf += hq * hq * 1.15;
    } else if (halo_amt > 0.0) {
      let hq = r2 / max(d2, 1e-5);
      Hf += hq * hq;
    }

    let g = 1.0 - d2 * extra.z;
    if (g > 0.0) {
      mask |= (1u << i);
      let g2 = g * g;
      F += g2 * g;
      Gr += (-6.0 * g2 * extra.z) * dl;
      s0 = max(s0, r2 - d2);
    }
  }

  let px = 2.0 * G.ext.y / G.res.y;
  let dist_px = (F - thresh) / max(length(Gr), 1e-5) / px + 0.5;
  let alpha = smoothstep(0.0, 1.0, dist_px);

  if (alpha <= 0.0 || mask == 0u) {
    return finish(halo(bg(w), Hf));
  }

  // Solve F(s)^(1/3) = t_cbrt for s = height^2. Exact in 1 iteration for a lone
  // ball and converges to machine precision in 2-3 iterations for clusters.
  var s = s0;
  if (F > thresh) {
    for (var it = 0u; it < G.steps; it++) {
      var Fs = 0.0;
      var S2 = 0.0;
      var m = mask;
      while (m != 0u) {
        let i = countTrailingZeros(m);
        m &= m - 1u;
        let d = w - G.balls[i].xy;
        let invR2 = G.heat[i].z;
        let g = 1.0 - (dot(d, d) + s) * invR2;
        if (g > 0.0) {
          let g2 = g * g;
          Fs += g2 * g;
          S2 += g2 * invR2;
        }
      }
      if (Fs <= 1e-12 || S2 <= 1e-12) {
        break;
      }
      let f_cbrt = pow(Fs, 1.0 / 3.0);
      let f_23 = f_cbrt * f_cbrt;
      s = max(s + f_23 * (f_cbrt - t_cbrt) / S2, 0.0);
    }
  }
  let z = sqrt(s);

  // 3D normal, heat, and geometric concave AO over active balls only.
  var grad = vec3f(0.0);
  var fs = 0.0;
  var hs = 0.0;
  var rs = 0.0;
  var m = mask;
  while (m != 0u) {
    let i = countTrailingZeros(m);
    m &= m - 1u;
    let b = G.balls[i];
    let extra = G.heat[i];
    let dl = vec3f(w - b.xy, z);
    let g = 1.0 - dot(dl, dl) * extra.z;
    if (g > 0.0) {
      let g2 = g * g;
      let fi = g2 * g;
      grad += (6.0 * g2 * extra.z) * dl;
      fs += fi;
      hs += fi * extra.x;
      rs += fi * b.w;
    }
  }
  let n = grad / max(length(grad), 1e-6);
  let inv_fs = 1.0 / max(fs, 1e-6);
  let heat = hs * inv_fs;

  var crease = 1.0;
  if (G.mat_c.y > 0.0) {
    let r_avg = rs * inv_fs;
    let p_ao = vec3f(w, z) + n * (0.42 * r_avg);
    let f_ao = field_slab_all(p_ao.xy, p_ao.z);
    let occ = clamp((f_ao - f_lone) / max(thresh, 1e-4), 0.0, 1.0);
    crease = 1.0 - 0.58 * occ;
  }

  let surf = shade(vec3f(w, z), n, vec3f(0.0, 0.0, 1.0), heat, crease);
  if (alpha >= 0.999) {
    return finish(surf);
  }
  return finish(mix(halo(bg(w), Hf), surf, alpha));
}
