// A small HDR layer for the soft backdrop, glow and projected shadows.
// These extend far beyond the foreground's compact field supports.
fn scene_color(in: VsOut) -> vec3f {
  let w = in.ndc * G.ext;
  let base = bg(w);
  if (G.mat_d.y == 0.0) {
    return base;
  }
  let cam_d = G.e0.z; // zero for slab (already projected)
  let zoom = G.e1.x;
  let sh_off = G.light.xy * (0.14 * zoom);
  let ro = vec3f(G.cam_off, cam_d);
  let rd = normalize(vec3f(w - G.cam_off, -max(cam_d, 0.001)));
  var hf = 0.0;
  for (var i = 0u; i < G.count; i++) {
    let b = G.balls[i];
    if (G.mat_d.y < 0.0) {
      var sd = (w - b.xy) + sh_off;
      var br = b.w;
      if (cam_d > 0.0) {
        let scale = cam_d / max(cam_d - b.z, cam_d * 0.2);
        let bxy = G.cam_off + (b.xy - G.cam_off) * scale;
        br *= scale;
        sd = w + sh_off * (1.0 + 0.35 * b.z / zoom) - bxy;
      }
      let hq = (br * br) / (dot(sd, sd) + br * br * 0.28);
      hf += hq * hq * 1.15;
    } else {
      var d = vec3f(w - b.xy, 0.0);
      if (cam_d > 0.0) {
        let oc = ro - b.xyz;
        d = oc - rd * dot(oc, rd);
      }
      let hq = b.w * b.w / max(dot(d, d), 1e-5);
      hf += hq * hq;
    }
  }
  return halo(base, hf);
}
