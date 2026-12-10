//! Shared helpers for the simulations. Nothing here knows about rendering.

use crate::params::PointerMode;
use crate::pointer::Pointer;

/// Most blobs a blob simulation hands out; must match the uniform array of the
/// raymarch and slab renderers.
pub const MAX_BALLS: usize = 24;

/// Random phases are drawn from 0 up to this, as in the lab. It is a little
/// short of a full turn; using the exact value would give every seed a
/// different scene than it has in the lab.
#[allow(clippy::approx_constant)]
pub const PHASE_SPAN: f32 = 6.283;

/// Returns `v` limited to `a..=b`. Unlike `f32::clamp` it does not panic when
/// the limits are the wrong way around (it then returns one of them), which a
/// limit computed from parameters can be.
#[inline]
#[allow(clippy::manual_clamp)]
pub fn clamp<T: PartialOrd>(v: T, a: T, b: T) -> T {
    if v < a {
        a
    } else if v > b {
        b
    } else {
        v
    }
}

/// Smoothstep: 0 up to `a`, 1 from `b` on, eased in between.
pub fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = clamp((x - a) / (b - a), 0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Rounds halves up, the way the lab's `Math.round` does, so counts taken from
/// parameters come out the same.
#[inline]
pub fn js_round(v: f32) -> f32 {
    (v + 0.5).floor()
}

/// Zero-filled storage for `n` values, reusing the allocation.
pub fn zeroed<T: Clone + Default>(v: &mut Vec<T>, n: usize) {
    v.clear();
    v.resize(n, T::default());
}

/// Small deterministic PRNG (mulberry32), so a seed always gives the same
/// scene, and the same scene as the lab.
#[derive(Clone, Debug)]
pub struct Rng {
    a: u32,
}

impl Rng {
    /// The seed is truncated to a 32-bit integer the way the lab does it. It
    /// is taken as f64 because the callers scale the seed parameter first, and
    /// that product has to stay exact.
    pub fn new(seed: f64) -> Rng {
        Rng { a: seed as i64 as u32 }
    }

    /// Uniform in 0..1, never 1. Only the top 24 bits are used, so every value
    /// is exact in f32; dividing all 32 bits could round up to 1.0.
    #[inline]
    pub fn next_f32(&mut self) -> f32 {
        self.a = self.a.wrapping_add(0x6d2b_79f5);
        let a = self.a;
        let mut t = (a ^ (a >> 15)).wrapping_mul(1 | a);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        ((t ^ (t >> 14)) >> 8) as f32 / 16_777_216.0
    }
}

/// `t * rate + offset`, the argument of a sine that runs on simulation time.
/// Time is kept and multiplied in f64: a wallpaper runs for days, and in f32
/// the phase would get coarse enough to show as stutter after a few hours and
/// the clock would stop advancing altogether after about twelve days.
#[inline]
pub fn phase(t: f64, rate: f32, offset: f32) -> f64 {
    t * f64::from(rate) + f64::from(offset)
}

/// A pointer that does nothing, with gravity pointing straight down. The
/// parametric simulations use it to fill their output right after a reset.
pub fn idle_pointer() -> Pointer {
    let mut ptr = Pointer::default();
    ptr.active = false;
    ptr.mode = PointerMode::None;
    ptr.gx = 0.0;
    ptr.gy = -1.0;
    ptr.tilt_amt = 0.0;
    ptr.burst = None;
    ptr
}

/// Pointer influence at a world position: acceleration in x/y and a heating rate.
#[derive(Clone, Copy, Debug, Default)]
pub struct Force {
    pub ax: f32,
    pub ay: f32,
    pub heat: f32,
}

#[inline]
pub fn pointer_force(ptr: &Pointer, x: f32, y: f32) -> Force {
    let mut f = Force::default();
    if !ptr.active || ptr.mode == PointerMode::None {
        return f;
    }
    let dx = x - ptr.x;
    let dy = y - ptr.y;
    let r = ptr.radius;
    let d2 = dx * dx + dy * dy;
    if d2 >= r * r {
        return f;
    }
    let d = d2.sqrt() + 1e-5;
    let lin = 1.0 - d / r;
    let fall = lin * lin;
    let s = ptr.strength;
    match ptr.mode {
        PointerMode::Push => {
            f.ax = (dx / d) * fall * s * 2.4;
            f.ay = (dy / d) * fall * s * 2.4;
        }
        PointerMode::Pull => {
            let g = lin * (d / 0.1).min(1.0) * s * 1.8;
            f.ax = (-dx / d) * g;
            f.ay = (-dy / d) * g;
        }
        PointerMode::Stir => {
            f.ax = ptr.vx * fall * s * 3.0;
            f.ay = ptr.vy * fall * s * 3.0;
        }
        PointerMode::Swirl => {
            let g = fall * s * 2.0;
            f.ax = (-dy / d) * g - (dx / d) * g * 0.25;
            f.ay = (dx / d) * g - (dy / d) * g * 0.25;
        }
        PointerMode::Heat => {
            f.heat = fall * s * 2.2;
        }
        PointerMode::None => {}
    }
    f
}

/// One-off velocity kick from a tap.
#[derive(Clone, Copy, Debug, Default)]
pub struct Kick {
    pub vx: f32,
    pub vy: f32,
}

#[inline]
pub fn burst_kick(ptr: &Pointer, x: f32, y: f32) -> Kick {
    let mut k = Kick::default();
    let Some(b) = ptr.burst else { return k };
    let dx = x - b.x;
    let dy = y - b.y;
    let r = 1.0;
    let d2 = dx * dx + dy * dy;
    if d2 >= r * r {
        return k;
    }
    let d = d2.sqrt() + 1e-5;
    let f = (1.0 - d / r) * (1.0 - d / r) * b.power * 1.5;
    k.vx = (dx / d) * f;
    k.vy = (dy / d) * f;
    k
}

/// Displacement layer for the stateless (parametric) simulations: each ball
/// follows its analytic path, plus an offset that the pointer can push around
/// and that springs back on its own.
#[derive(Clone, Debug, Default)]
pub struct Offsets {
    pub ox: Vec<f32>,
    pub oy: Vec<f32>,
    pub vx: Vec<f32>,
    pub vy: Vec<f32>,
    pub heat: Vec<f32>,
}

impl Offsets {
    /// Back to `n` balls at rest.
    pub fn reset(&mut self, n: usize) {
        zeroed(&mut self.ox, n);
        zeroed(&mut self.oy, n);
        zeroed(&mut self.vx, n);
        zeroed(&mut self.vy, n);
        zeroed(&mut self.heat, n);
    }

    pub fn step(&mut self, i: usize, base_x: f32, base_y: f32, ptr: &Pointer, dt: f32) {
        let x = base_x + self.ox[i];
        let y = base_y + self.oy[i];
        let f = pointer_force(ptr, x, y);
        let mut ax = f.ax - self.ox[i] * 2.2;
        let mut ay = f.ay - self.oy[i] * 2.2;
        // Tilt: sag in the direction of gravity.
        ax += ptr.gx * ptr.tilt_amt * 0.6;
        ay += (ptr.gy + 1.0) * ptr.tilt_amt * 0.6;
        self.heat[i] = clamp(self.heat[i] + (f.heat - self.heat[i] * 0.5) * dt, 0.0, 1.0);
        let k = burst_kick(ptr, x, y);
        let damp = (-2.6 * dt).exp();
        self.vx[i] = (self.vx[i] + ax * dt + k.vx) * damp;
        self.vy[i] = (self.vy[i] + ay * dt + k.vy) * damp;
        self.ox[i] += self.vx[i] * dt;
        self.oy[i] += self.vy[i] * dt;
    }
}
