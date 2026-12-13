//! One view of the wallpaper: a simulation, the far layer, the light and
//! camera rig, and the per-frame description a renderer draws.
//!
//! Each monitor gets its own `Scene`, because the simulations fill whatever
//! aspect ratio they are given.

use crate::params::{ColorMode, EngineKind, Params, SimKind};
use crate::pointer::Pointer;
use crate::sims::{create_sim, Backdrop, Bounds, Sim};

/// Most blobs the raymarch and slab renderers take (a uniform array).
pub const MAX_BALLS: usize = 24;
/// Most blobs or particles a frame can carry (the splat renderer's limit).
pub const MAX_PARTICLES: usize = 1024;

/// Values computed from the parameters when they change, not per frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Derived {
    pub col_a: [f32; 3],
    pub col_b: [f32; 3],
    pub bg_top: [f32; 3],
    pub bg_bot: [f32; 3],
    pub rim_col: [f32; 3],
    pub light_col: [f32; 3],
    pub halo_col: [f32; 3],
    pub env_hi: [f32; 3],
    pub env_lo: [f32; 3],
    /// diffuse, wrap, specular, gloss
    pub mat_a: [f32; 4],
    /// rim, rim power, reflection, metal
    pub mat_b: [f32; 4],
    /// emission, crease shading, translucency, core glow
    pub mat_c: [f32; 4],
    /// iridescence, halo, lamp glow, vignette
    pub mat_d: [f32; 4],
    pub color_mode: u32,
    /// Multiplier on the finished picture.
    pub brightness: f32,
}

/// "#rrggbb" to squared-linear RGB. Colours stay squared while shading; the
/// shader takes the square root at the end.
fn hex_lin(hex: &str) -> [f32; 3] {
    let n = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0);
    let c = |shift: u32| {
        let v = ((n >> shift) & 255) as f32 / 255.0;
        v * v
    };
    [c(16), c(8), c(0)]
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32, k: f32) -> [f32; 3] {
    [(a[0] + (b[0] - a[0]) * t) * k, (a[1] + (b[1] - a[1]) * t) * k, (a[2] + (b[2] - a[2]) * t) * k]
}

impl Derived {
    pub fn new(p: &Params) -> Derived {
        let bg_top = hex_lin(&p.bg_top);
        let bg_bot = hex_lin(&p.bg_bot);
        let col_a = hex_lin(&p.col_a);
        let light_col = hex_lin(&p.light_col);
        Derived {
            col_a,
            col_b: hex_lin(&p.col_b),
            bg_top,
            bg_bot,
            rim_col: hex_lin(&p.rim_col),
            light_col,
            halo_col: hex_lin(&p.halo_col),
            env_hi: mix3(bg_top, light_col, 0.6, 1.0),
            env_lo: mix3(bg_bot, col_a, 0.2, 0.7),
            mat_a: [p.diffuse, p.wrap, p.spec, p.gloss],
            mat_b: [p.rim, p.rim_pow, p.env, p.metal],
            mat_c: [p.emit, p.ao, p.sss, p.glow_core],
            mat_d: [p.irid, p.halo, p.lamp, p.vignette],
            color_mode: match p.color_mode {
                ColorMode::Heat => 0,
                ColorMode::Height => 1,
                ColorMode::Facing => 2,
                ColorMode::Normal => 3,
            },
            brightness: p.brightness.clamp(0.0, 2.0),
        }
    }
}

/// Everything a renderer needs for one frame, besides the parameters.
#[derive(Clone, Debug)]
pub struct Frame {
    /// World half extents; the short side is 1.
    pub ax: f32,
    pub ay: f32,
    pub n: usize,
    /// x, y, z, radius.
    pub pos: Vec<[f32; 4]>,
    pub heat: Vec<f32>,
    /// Direction to the key light, normalized.
    pub light: [f32; 3],
    /// Camera shift for parallax.
    pub cam_off: [f32; 2],
    /// Far layer blobs: x, y, radius, heat.
    pub back: [[f32; 4]; 3],
    pub back_n: usize,
    pub back_off: [f32; 2],
    /// How much the camera magnifies the foreground and the far layer; lengths
    /// the renderer keeps in world units are scaled by these.
    pub view_scale: f32,
    pub back_scale: f32,
    pub derived: Derived,
}

/// The camera. Blobs are spheres, so instead of moving a camera through the
/// shaders, the scene turns, scales and shifts the blob centres before handing
/// them to a renderer. All three renderers get the same camera that way, and
/// an untouched camera costs nothing.
#[derive(Clone, Copy, Debug)]
struct Camera {
    identity: bool,
    /// Rotation: roll * pitch * yaw.
    m: [[f32; 3]; 3],
    zoom: f32,
    pan: [f32; 2],
    back_scale: f32,
    back_shift: [f32; 2],
}

impl Camera {
    const IDENTITY: Camera =
        Camera { identity: true, m: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], zoom: 1.0, pan: [0.0, 0.0], back_scale: 1.0, back_shift: [0.0, 0.0] };

    /// `phase` advances with time and drives the slow orbit.
    fn new(p: &Params, ax: f32, ay: f32, phase: f32) -> Camera {
        let yaw_deg = p.yaw + p.sway * phase.sin();
        let pitch_deg = p.pitch + 0.5 * p.sway * (phase * 0.77 + 1.3).sin();
        let zoom = p.zoom.clamp(0.2, 5.0);
        if zoom == 1.0 && p.pan_x == 0.0 && p.pan_y == 0.0 && yaw_deg == 0.0 && pitch_deg == 0.0 && p.roll == 0.0 {
            return Camera::IDENTITY;
        }
        let (sy, cy) = yaw_deg.to_radians().sin_cos();
        let (sp, cp) = pitch_deg.to_radians().sin_cos();
        let (sr, cr) = p.roll.to_radians().sin_cos();
        // pitch * yaw, then roll about the view axis.
        let a = [[cy, 0.0, sy], [sp * sy, cp, -sp * cy], [-cp * sy, sp, cp * cy]];
        let mut m = a;
        for c in 0..3 {
            m[0][c] = cr * a[0][c] - sr * a[1][c];
            m[1][c] = sr * a[0][c] + cr * a[1][c];
        }
        let pan = [p.pan_x * ax, p.pan_y * ay];
        // The far layer is far: it grows and slides less than the foreground,
        // and turning the view shifts it the other way.
        let near = 1.0 - 0.5 * p.back_depth;
        let back_scale = 1.0 + (zoom - 1.0) * near;
        let d = 1.5 * p.back_depth;
        let (bx, by) = (-d * sy, d * sp);
        let back_shift = [(cr * bx - sr * by) * back_scale + pan[0] * near, (sr * bx + cr * by) * back_scale + pan[1] * near];
        Camera { identity: false, m, zoom, pan, back_scale, back_shift }
    }

    /// World position and radius as the renderer should see them.
    fn apply(&self, b: &mut [f32; 4]) {
        let (x, y, z) = (b[0], b[1], b[2]);
        let m = &self.m;
        b[0] = (m[0][0] * x + m[0][1] * y + m[0][2] * z) * self.zoom + self.pan[0];
        b[1] = (m[1][0] * x + m[1][1] * y + m[1][2] * z) * self.zoom + self.pan[1];
        b[2] = (m[2][0] * x + m[2][1] * y + m[2][2] * z) * self.zoom;
        b[3] *= self.zoom;
    }

    /// The point on the simulation's z = 0 plane that appears at (x, y) on
    /// screen, ignoring perspective. Used to put the pointer into the world.
    fn unproject(&self, x: f32, y: f32) -> (f32, f32) {
        let m = &self.m;
        let det = m[0][0] * m[1][1] - m[0][1] * m[1][0];
        if det.abs() < 1e-4 {
            return (x, y);
        }
        let (u, v) = ((x - self.pan[0]) / self.zoom, (y - self.pan[1]) / self.zoom);
        ((m[1][1] * u - m[0][1] * v) / det, (m[0][0] * v - m[1][0] * u) / det)
    }

    /// The same for a direction (a velocity).
    fn unproject_dir(&self, x: f32, y: f32) -> (f32, f32) {
        let (ox, oy) = self.unproject(self.pan[0], self.pan[1]);
        let (px, py) = self.unproject(x + self.pan[0], y + self.pan[1]);
        (px - ox, py - oy)
    }
}

const DEFAULT_LIGHT: [f32; 3] = [-0.45, 0.65, 0.62];

pub struct Scene {
    sim: Box<dyn Sim>,
    sim_kind: SimKind,
    sim_dirty: bool,
    backdrop: Backdrop,
    bounds: Bounds,
    light_raw: [f32; 3],
    blob_r: f32,
    blob_x: f32,
    blob_y: f32,
    /// The parameters last seen, and the same with the General multipliers
    /// applied, which is what the simulations get.
    input: Option<Params>,
    resolved: Params,
    camera: Camera,
    cam_phase: f32,
    pub pointer: Pointer,
    pub frame: Frame,
}

impl Scene {
    pub fn new(p: &Params) -> Scene {
        Scene {
            sim: create_sim(p.sim),
            sim_kind: p.sim,
            sim_dirty: true,
            backdrop: Backdrop::default(),
            bounds: Bounds { ax: 1.0, ay: 1.0 },
            light_raw: DEFAULT_LIGHT,
            blob_r: 0.0,
            blob_x: 0.0,
            blob_y: 0.0,
            input: None,
            resolved: p.resolved(),
            camera: Camera::IDENTITY,
            cam_phase: 0.0,
            pointer: Pointer::default(),
            frame: Frame {
                ax: 1.0,
                ay: 1.0,
                n: 0,
                pos: vec![[0.0; 4]; MAX_PARTICLES],
                heat: vec![0.0; MAX_PARTICLES],
                light: [-0.44, 0.64, 0.61],
                cam_off: [0.0, 0.0],
                back: [[0.0; 4]; 3],
                back_n: 0,
                back_off: [0.0, 0.0],
                view_scale: 1.0,
                back_scale: 1.0,
                derived: Derived::new(p),
            },
        }
    }

    /// Tell the scene the size of its view, in any unit; only the ratio matters.
    pub fn set_size(&mut self, w: f32, h: f32) {
        if w < 1.0 || h < 1.0 {
            return;
        }
        let asp = w / h;
        self.frame.ax = if asp >= 1.0 { asp } else { 1.0 };
        self.frame.ay = if asp >= 1.0 { 1.0 } else { 1.0 / asp };
        self.pointer.ax = self.frame.ax;
        self.pointer.ay = self.frame.ay;
    }

    /// Bring the cached values in line with the parameters and the view size.
    fn sync(&mut self, p: &Params) {
        if self.input.as_ref() != Some(p) {
            let resolved = p.resolved();
            if self.input.is_some() && self.resolved.needs_reset(&resolved) {
                self.sim_dirty = true;
            }
            if !resolved.interaction_enabled() {
                self.pointer.clear();
                self.light_raw = DEFAULT_LIGHT;
                self.frame.cam_off = [0.0; 2];
                self.blob_r = 0.0;
                if !self.sim_dirty && self.resolved.interaction_enabled() {
                    self.sim.clear_interaction(&resolved, self.bounds);
                }
            }
            self.frame.derived = Derived::new(&resolved);
            self.resolved = resolved;
            self.input = Some(p.clone());
        }
        // The simulation fills the screen; zoomed out, it fills what the camera sees.
        let grow = (1.0 / p.zoom.clamp(0.2, 5.0)).max(1.0);
        let (ax, ay) = (self.frame.ax * grow, self.frame.ay * grow);
        if (ax - self.bounds.ax).abs() > 0.01 || (ay - self.bounds.ay).abs() > 0.01 {
            self.bounds = Bounds { ax, ay };
            self.sim_dirty = true;
        }
    }

    pub fn bounds(&self) -> Bounds {
        self.bounds
    }

    /// Call when the parameters changed, with the values before and after.
    /// (The scene also notices by itself on the next frame.)
    pub fn params_changed(&mut self, old: &Params, new: &Params) {
        if old.resolved().needs_reset(&new.resolved()) {
            self.sim_dirty = true;
        }
        // Also cancel a press while covered, before a later re-enable.
        if !new.interaction_enabled() {
            self.sync(new);
        }
    }

    /// Restart the simulation from its initial state.
    pub fn restart(&mut self) {
        self.sim_dirty = true;
    }

    fn ensure_sim(&mut self) {
        let p = &self.resolved;
        if self.sim_kind != p.sim {
            self.sim = create_sim(p.sim);
            self.sim_kind = p.sim;
            self.sim_dirty = true;
        }
        if self.sim_dirty {
            self.sim.reset(p, self.bounds);
            self.sim.settle(p, self.bounds);
            self.sim_dirty = false;
        }
    }

    /// Advance by `dt` seconds of real time and rebuild `frame`. `now` is in
    /// seconds on the same clock the pointer was fed with.
    pub fn advance(&mut self, dt: f32, now: f64, p: &Params) {
        self.advance_with_camera(dt, now, p, None);
    }

    /// An offline camera track can supply a precise offset without synthesizing
    /// pointer input, changing physics, or smoothing across the loop boundary.
    pub fn advance_with_camera(&mut self, dt: f32, now: f64, p: &Params, camera_offset: Option<[f32; 2]>) {
        self.sync(p);
        self.ensure_sim();
        let p = &self.resolved;
        self.pointer.update(dt, now, p);
        self.cam_phase = (self.cam_phase + dt * 0.11 * p.sway_speed) % (std::f32::consts::TAU * 100.0);
        self.camera = Camera::new(p, self.frame.ax, self.frame.ay, self.cam_phase);

        // The simulations work in their own space; hand them the pointer there.
        let on_screen = (self.pointer.x, self.pointer.y, self.pointer.vx, self.pointer.vy);
        if !self.camera.identity {
            (self.pointer.x, self.pointer.y) = self.camera.unproject(on_screen.0, on_screen.1);
            (self.pointer.vx, self.pointer.vy) = self.camera.unproject_dir(on_screen.2, on_screen.3);
        }

        let sim_dt = dt * p.speed;
        // Keep individual steps short so a low frame rate cannot destabilise the physics.
        let subs = ((sim_dt / 0.034).ceil() as i32).clamp(1, 6);
        for _ in 0..subs {
            self.sim.step(sim_dt / subs as f32, p, self.bounds, &self.pointer);
            self.pointer.burst = None;
        }
        self.backdrop.advance(sim_dt, p);

        self.update_rig(dt);
        if let Some(offset) = camera_offset {
            self.frame.cam_off = offset;
        }
        (self.pointer.x, self.pointer.y, self.pointer.vx, self.pointer.vy) = on_screen;
        self.build();
    }

    /// Rebuild `frame` without advancing time (after a parameter or size change
    /// while paused).
    pub fn rebuild(&mut self, p: &Params) {
        self.sync(p);
        self.ensure_sim();
        let p = &self.resolved;
        if !p.interaction_enabled() {
            self.pointer.clear();
        }
        if self.sim.out().n == 0 {
            self.sim.step(0.0, p, self.bounds, &self.pointer);
        }
        self.camera = Camera::new(p, self.frame.ax, self.frame.ay, self.cam_phase);
        self.update_rig(0.0);
        self.build();
    }

    fn update_rig(&mut self, dt: f32) {
        let p = &self.resolved;
        let ptr = &self.pointer;
        // Key light: fixed, or steered by the pointer.
        let follow = p.light_follow > 0.0 && ptr.inside;
        let target = if follow { [ptr.nx * 0.9, ptr.ny * 0.9 + 0.2, 0.55] } else { DEFAULT_LIGHT };
        let kl = 1.0 - (-3.0 * dt).exp();
        for i in 0..3 {
            self.light_raw[i] += (target[i] - self.light_raw[i]) * kl;
        }
        let l = (self.light_raw[0].powi(2) + self.light_raw[1].powi(2) + self.light_raw[2].powi(2)).sqrt().max(1e-6);
        self.frame.light = [self.light_raw[0] / l, self.light_raw[1] / l, self.light_raw[2] / l];

        // Parallax: the camera slides a little with device tilt, or with the pointer.
        let (sx, sy) = if ptr.has_tilt {
            (ptr.tilt_x, -ptr.tilt_y)
        } else if ptr.inside {
            (ptr.nx, ptr.ny)
        } else {
            (0.0, 0.0)
        };
        let kc = 1.0 - (-4.0 * dt).exp();
        self.frame.cam_off[0] += (sx * p.parallax * 0.7 - self.frame.cam_off[0]) * kc;
        self.frame.cam_off[1] += (sy * p.parallax * 0.7 - self.frame.cam_off[1]) * kc;

        // Finger blob: grows in under the pointer and trails it slightly.
        let target = if p.pointer_blob > 0.0 && ptr.active { p.pointer_blob } else { 0.0 };
        if self.blob_r < 0.004 {
            self.blob_x = ptr.x;
            self.blob_y = ptr.y;
        }
        let kb = 1.0 - (-7.0 * dt).exp();
        self.blob_x += (ptr.x - self.blob_x) * kb;
        self.blob_y += (ptr.y - self.blob_y) * kb;
        self.blob_r += (target - self.blob_r) * (1.0 - (-5.0 * dt).exp());
    }

    fn build(&mut self) {
        let p = &self.resolved;
        let engine = p.effective_engine();
        let cap = if engine == EngineKind::Splat { MAX_PARTICLES } else { MAX_BALLS };
        let o = self.sim.out();
        let f = &mut self.frame;
        let mut n = o.n.min(cap - 1);
        f.pos[..n].copy_from_slice(&o.pos[..n]);
        f.heat[..n].copy_from_slice(&o.heat[..n]);
        if self.blob_r > 0.004 {
            f.pos[n] = [self.blob_x, self.blob_y, 0.12, self.blob_r];
            f.heat[n] = 0.85;
            n += 1;
        }
        let cam = self.camera;
        if !cam.identity {
            for b in &mut f.pos[..n] {
                cam.apply(b);
            }
        }
        f.view_scale = cam.zoom;
        f.back_scale = cam.back_scale;
        if engine != EngineKind::Raymarch {
            // The flat renderers get the same perspective the raymarcher would
            // apply: nearer blobs are drawn larger and shift more with parallax.
            let dist = p.cam_dist;
            let [cx, cy] = f.cam_off;
            for b in &mut f.pos[..n] {
                // Never closer than a fifth of the way, where the scale runs away.
                let s = dist / (dist - b[2]).max(dist * 0.2);
                b[0] = cx + (b[0] - cx) * s;
                b[1] = cy + (b[1] - cy) * s;
                b[3] *= s;
            }
        }
        f.n = n;

        // Far layer. Being far away, it shifts with the camera rather than
        // against it, which is what separates the two layers when the view moves.
        self.backdrop.update(p, self.bounds);
        f.back = self.backdrop.out;
        f.back_n = self.backdrop.n;
        if !cam.identity {
            let (sr, cr) = p.roll.to_radians().sin_cos();
            for b in &mut f.back[..f.back_n] {
                let (x, y) = (b[0], b[1]);
                b[0] = (cr * x - sr * y) * cam.back_scale;
                b[1] = (sr * x + cr * y) * cam.back_scale;
                b[2] *= cam.back_scale;
            }
        }
        f.back_off = [f.cam_off[0] * p.back_depth * 0.5 + cam.back_shift[0], f.cam_off[1] * p.back_depth * 0.5 + cam.back_shift[1]];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::State;

    #[test]
    fn none_cancels_input_without_resetting_motion_or_camera_settings() {
        for sim in [SimKind::Drift, SimKind::Cluster] {
            let mut state = State::fresh();
            assert!(state.apply_look("mercury"));
            state.params.sim = sim;
            state.params.zoom = 1.7;
            state.params.speed_mul = 0.2;
            assert!(state.apply_preset("interact", "all"));
            let on = state.params.clone();
            assert!(state.apply_preset("interact", "none"));
            let off = &state.params;
            assert_eq!(on.parallax, off.parallax);
            assert!(off.parallax > 0.0 && !off.interaction_enabled());
            let mut scene = Scene::new(&on);
            let mut control = Scene::new(off);
            scene.set_size(2560.0, 1600.0);
            control.set_size(2560.0, 1600.0);
            for i in 0..60 {
                let now = i as f64 / 60.0;
                scene.pointer.moved(i as f32 / 60.0 - 0.4, 0.25, now);
                scene.advance(1.0 / 60.0, now, &on);
                control.advance(1.0 / 60.0, now, off);
            }
            assert_ne!(scene.frame.cam_off, control.frame.cam_off);
            assert_ne!(scene.frame.light, control.frame.light);
            assert!(scene.frame.n > control.frame.n);
            scene.pointer.press(0.25, 0.1, 1.0);
            scene.params_changed(&on, off);
            assert!(!scene.pointer.down);
            scene.rebuild(off);
            for i in 0..60 {
                assert_eq!(scene.frame.n, control.frame.n);
                let n = scene.frame.n;
                assert_eq!(scene.frame.pos[..n], control.frame.pos[..n]);
                assert_eq!(scene.frame.heat[..n], control.frame.heat[..n]);
                assert_eq!(scene.frame.cam_off, control.frame.cam_off);
                assert_eq!(scene.frame.back_off, control.frame.back_off);
                assert_eq!(scene.frame.light, control.frame.light);
                let now = 1.0 + i as f64 / 60.0;
                scene.pointer.set_tilt(0.7, 0.1);
                scene.pointer.press(0.5, 0.35, now);
                scene.pointer.release(now, false);
                scene.advance(1.0 / 60.0, now, off);
                control.advance(1.0 / 60.0, now, off);
                assert!(!scene.pointer.inside && !scene.pointer.active && !scene.pointer.has_tilt);
                assert!(scene.pointer.idle(now) > 8.0);
            }
            assert_eq!(scene.pointer.ax, 1.6);
            scene.pointer.update(0.01, 2.0, &on);
            assert!(scene.pointer.burst.is_none());
            scene.pointer.moved(0.7, -0.5, 2.0);
            scene.advance(0.03, 2.0, &on);
            assert_ne!(scene.frame.cam_off, [0.0; 2]);
        }
    }

    #[test]
    fn interaction_presets_without_a_force_still_work() {
        let mut state = State::fresh();
        for preset in ["light", "tilt", "burst"] {
            assert!(state.apply_preset("interact", preset));
            let p = &state.params;
            let mut ptr = Pointer::default();
            ptr.press(0.7, 0.5, 0.0);
            ptr.release(0.1, false);
            ptr.update(0.1, 0.1, p);
            assert!(ptr.active);
            assert_eq!(ptr.burst.is_some(), preset == "burst");
            assert_eq!(ptr.gx != 0.0, preset == "tilt");
        }
    }

    #[test]
    fn fluid_stays_coherent_after_a_short_first_frame_or_resume() {
        for look in ["deep", "molten"] {
            let mut state = State::fresh();
            assert!(state.apply_look(look));
            let p = &state.params;
            let mut scene = Scene::new(p);
            scene.set_size(800.0, 450.0);
            let mut clock = 0.0;
            for step in 0..48 {
                let dt = if step == 0 || step == 26 { 0.0001 } else { 1.0 / 15.0 };
                let last = scene.frame.pos[..scene.frame.n].to_vec();
                scene.advance(dt, clock, p);
                clock += f64::from(dt);
                for (prev, curr) in last.iter().zip(&scene.frame.pos) {
                    let distance = (prev[0] - curr[0]).hypot(prev[1] - curr[1]);
                    assert!(distance < curr[3], "{look} particle jumped {distance} at step {step}");
                }
            }
        }
    }

    #[test]
    fn camera_unproject_inverts_apply_on_the_plane() {
        let mut p = State::fresh().params;
        assert!(Camera::new(&p, 1.6, 1.0, 0.3).identity, "an untouched camera is the identity");
        (p.zoom, p.pan_x, p.pan_y, p.yaw, p.pitch, p.roll, p.sway) = (1.7, 0.3, -0.2, 25.0, -15.0, 12.0, 8.0);
        let cam = Camera::new(&p, 1.6, 1.0, 0.9);
        for (x, y) in [(0.0f32, 0.0f32), (0.8, -0.4), (-1.2, 0.9)] {
            let mut b = [x, y, 0.0, 0.2];
            cam.apply(&mut b);
            let (ux, uy) = cam.unproject(b[0], b[1]);
            assert!((ux - x).abs() < 1e-4 && (uy - y).abs() < 1e-4, "({x}, {y}) came back as ({ux}, {uy})");
            assert!((b[3] - 0.34).abs() < 1e-5);
        }
    }

    #[test]
    fn zooming_out_grows_the_simulation_and_changes_reset_it() {
        let mut p = State::fresh().params;
        let mut scene = Scene::new(&p);
        scene.set_size(1600.0, 900.0);
        scene.advance(0.03, 0.0, &p);
        let n = scene.frame.n;
        assert!((scene.bounds().ay - 1.0).abs() < 1e-6);
        p.zoom = 0.5;
        p.count_mul = 2.0;
        scene.advance(0.03, 0.03, &p);
        assert!((scene.bounds().ay - 2.0).abs() < 1e-6);
        assert!(scene.frame.n > n, "more blobs after doubling the amount");
        assert!((scene.frame.ay - 1.0).abs() < 1e-6, "the view itself is unchanged");
    }
}
