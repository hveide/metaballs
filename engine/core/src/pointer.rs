//! Pointer, touch and tilt input in world units. The host feeds it positions
//! (cursor polling on Windows, touch events on Android); the simulations read
//! the fields in the second half of the struct.

use crate::params::{Params, PointerMode};

#[derive(Clone, Copy, Debug)]
pub struct Burst {
    pub x: f32,
    pub y: f32,
    pub power: f32,
}

#[derive(Clone, Debug)]
pub struct Pointer {
    /// World half extents of the view; set by the scene.
    pub ax: f32,
    pub ay: f32,
    /// World position.
    pub x: f32,
    pub y: f32,
    /// Position across the view, -1..1, y up.
    pub nx: f32,
    pub ny: f32,
    /// World units per second, smoothed.
    pub vx: f32,
    pub vy: f32,
    pub inside: bool,
    pub down: bool,
    last_move: f64,
    down_at: (f32, f32, f64),
    tap: Option<(f32, f32)>,
    /// Device tilt, -1..1. Stays 0 without a sensor.
    pub tilt_x: f32,
    pub tilt_y: f32,
    pub has_tilt: bool,

    // ---- what the simulations read
    pub active: bool,
    pub mode: PointerMode,
    pub strength: f32,
    pub radius: f32,
    /// Gravity direction.
    pub gx: f32,
    pub gy: f32,
    pub tilt_amt: f32,
    pub burst: Option<Burst>,
}

impl Default for Pointer {
    fn default() -> Self {
        Pointer {
            ax: 1.0,
            ay: 1.0,
            x: 0.0,
            y: 0.0,
            nx: 0.0,
            ny: 0.0,
            vx: 0.0,
            vy: 0.0,
            inside: false,
            down: false,
            last_move: -1e9,
            down_at: (0.0, 0.0, -1e9),
            tap: None,
            tilt_x: 0.0,
            tilt_y: 0.0,
            has_tilt: false,
            active: false,
            mode: PointerMode::None,
            strength: 1.0,
            radius: 0.6,
            gx: 0.0,
            gy: -1.0,
            tilt_amt: 0.0,
            burst: None,
        }
    }
}

impl Pointer {
    /// Cancel held input, queued taps, tilt and the frame-rate boost together.
    pub fn clear(&mut self) {
        *self = Self { ax: self.ax, ay: self.ay, ..Self::default() };
    }

    /// The pointer is at (nx, ny), each -1..1 across the view with y up.
    /// `now` is in seconds on any monotonic clock. Returns true if it moved.
    pub fn moved(&mut self, nx: f32, ny: f32, now: f64) -> bool {
        if self.inside && nx == self.nx && ny == self.ny {
            return false;
        }
        let x = nx * self.ax;
        let y = ny * self.ay;
        let dt = (now - self.last_move) as f32;
        if self.inside && dt > 0.001 && dt < 0.25 {
            self.vx += ((x - self.x) / dt - self.vx) * 0.5;
            self.vy += ((y - self.y) / dt - self.vy) * 0.5;
            let sp = self.vx.hypot(self.vy);
            if sp > 3.0 {
                self.vx *= 3.0 / sp;
                self.vy *= 3.0 / sp;
            }
        }
        self.x = x;
        self.y = y;
        self.nx = nx;
        self.ny = ny;
        self.last_move = now;
        self.inside = true;
        true
    }

    pub fn press(&mut self, nx: f32, ny: f32, now: f64) {
        self.down = true;
        self.vx = 0.0;
        self.vy = 0.0;
        self.inside = false; // do not derive velocity from a stale position
        self.moved(nx, ny, now);
        self.down_at = (nx, ny, now);
    }

    /// `touch` is true for a finger, which is gone once lifted; a mouse stays.
    pub fn release(&mut self, now: f64, touch: bool) {
        if !self.down {
            return;
        }
        self.down = false;
        let quick = now - self.down_at.2 < 0.3;
        let still = (self.nx - self.down_at.0).hypot(self.ny - self.down_at.1) < 0.04;
        if quick && still {
            self.tap = Some((self.x, self.y));
        }
        if touch {
            self.inside = false;
        }
    }

    pub fn leave(&mut self) {
        if !self.down {
            self.inside = false;
        }
    }

    pub fn set_tilt(&mut self, x: f32, y: f32) {
        self.has_tilt = true;
        self.tilt_x = x.clamp(-1.0, 1.0);
        self.tilt_y = y.clamp(-1.0, 1.0);
    }

    /// Seconds since the pointer last moved.
    pub fn idle(&self, now: f64) -> f64 {
        now - self.last_move
    }

    /// Once per frame, before the simulation step.
    pub fn update(&mut self, dt: f32, now: f64, p: &Params) {
        if !p.interaction_enabled() {
            self.clear();
            return;
        }
        let decay = (-5.0 * dt).exp();
        self.vx *= decay;
        self.vy *= decay;
        // A cursor that just sits there stops counting after a few seconds.
        self.active = self.inside && (self.down || now - self.last_move < 3.5);
        self.mode = p.pointer_mode;
        self.strength = p.pointer_strength;
        self.radius = p.pointer_radius;
        self.tilt_amt = p.tilt;

        // Gravity direction. With a sensor, use the device. Without one, the
        // pointer's horizontal position stands in for leaning the screen.
        let (mut gx, mut gy) = (0.0f32, -1.0f32);
        if p.tilt > 0.0 {
            let lean = if self.has_tilt {
                self.tilt_x
            } else if self.inside {
                self.nx
            } else {
                0.0
            };
            let a = lean * p.tilt * 1.1;
            gx = a.sin();
            gy = -a.cos();
        }
        let k = 1.0 - (-4.0 * dt).exp();
        self.gx += (gx - self.gx) * k;
        self.gy += (gy - self.gy) * k;

        self.burst = None;
        if let Some((x, y)) = self.tap.take() {
            if p.tap_burst > 0.0 {
                self.burst = Some(Burst { x, y, power: p.tap_burst });
            }
        }
    }
}
