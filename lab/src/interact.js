// Pointer, touch and tilt input, converted to world units.
//
// On the real wallpapers the same data comes from elsewhere (Android touch
// events and sensors, the Windows cursor position), so nothing here is tied to
// the lab beyond the event listeners.

export function interactionEnabled(p) {
  return (p.pointerMode !== 'none' && p.pointerStrength > 0) ||
    p.pointerBlob > 0 || p.lightFollow > 0 || p.tilt > 0 || p.tapBurst > 0;
}

export class Pointer {
  constructor(el) {
    this.el = el;
    this.ax = 1; // world half extents, set by main.js on layout
    this.ay = 1;
    this.onActivity = null;
    this.enabled = true;
    this.clear();

    let downX = 0, downY = 0, downT = 0;
    el.addEventListener('pointermove', (e) => this.move(e));
    el.addEventListener('pointerdown', (e) => {
      if (!this.enabled) return;
      this.down = true;
      this.vx = 0;
      this.vy = 0;
      this.inside = false; // do not derive velocity from a stale position
      this.move(e);
      downX = e.clientX;
      downY = e.clientY;
      downT = performance.now();
      try { el.setPointerCapture(e.pointerId); } catch { /* not capturable */ }
    });
    const up = (e) => {
      if (!this.down) return;
      this.down = false;
      const quick = performance.now() - downT < 300;
      const still = Math.hypot(e.clientX - downX, e.clientY - downY) < 12;
      if (quick && still) this.tap = { x: this.x, y: this.y };
      if (e.pointerType !== 'mouse') this.inside = false;
    };
    el.addEventListener('pointerup', up);
    el.addEventListener('pointercancel', up);
    el.addEventListener('pointerleave', () => {
      if (!this.down) this.inside = false;
    });

    window.addEventListener('deviceorientation', (e) => {
      if (!this.enabled || e.beta == null || e.gamma == null) return;
      this.hasTilt = true;
      // Neutral pose: phone held upright and leaned back about 45 degrees.
      this.tiltX = Math.max(-1, Math.min(1, e.gamma / 45));
      this.tiltY = Math.max(-1, Math.min(1, (e.beta - 45) / 45));
    });
  }

  clear() {
    this.x = 0; this.y = 0; // world position
    this.nx = 0; this.ny = 0; // -1..1 across the view
    this.vx = 0; this.vy = 0; // world units per second, smoothed
    this.inside = false;
    this.down = false;
    this.lastMove = -1e9;
    this.tap = null; // {x, y} set on a tap, consumed by main.js
    this.tiltX = 0; // device tilt, -1..1; stays 0 without a sensor
    this.tiltY = 0;
    this.hasTilt = false;

    // What the simulations read:
    this.active = false;
    this.mode = 'none';
    this.strength = 1;
    this.radius = 0.6;
    this.gx = 0; // gravity direction
    this.gy = -1;
    this.tiltAmt = 0;
    this.burst = null;
  }

  move(e) {
    if (!this.enabled) return;
    const r = this.el.getBoundingClientRect();
    if (!r.width || !r.height) return;
    const nx = ((e.clientX - r.left) / r.width) * 2 - 1;
    const ny = 1 - ((e.clientY - r.top) / r.height) * 2;
    const x = nx * this.ax;
    const y = ny * this.ay;
    const now = performance.now();
    const dt = (now - this.lastMove) / 1000;
    if (this.inside && dt > 0.001 && dt < 0.25) {
      this.vx += ((x - this.x) / dt - this.vx) * 0.5;
      this.vy += ((y - this.y) / dt - this.vy) * 0.5;
      const sp = Math.hypot(this.vx, this.vy);
      if (sp > 3) {
        this.vx *= 3 / sp;
        this.vy *= 3 / sp;
      }
    }
    this.x = x; this.y = y;
    this.nx = nx; this.ny = ny;
    this.lastMove = now;
    this.inside = true;
    if (this.onActivity) this.onActivity();
  }

  // Called once per frame, before the simulation step.
  update(dt, now, p) {
    if (!this.enabled) return;
    const decay = Math.exp(-5 * dt);
    this.vx *= decay;
    this.vy *= decay;
    // A cursor that just sits there stops counting after a few seconds.
    this.active = this.inside && (this.down || now - this.lastMove < 3500);
    this.mode = p.pointerMode;
    this.strength = p.pointerStrength;
    this.radius = p.pointerRadius;
    this.tiltAmt = p.tilt;

    // Gravity direction. With a sensor, use the device. Without one, the
    // pointer's horizontal position stands in for leaning the screen.
    let gx = 0, gy = -1;
    if (p.tilt > 0) {
      const lean = this.hasTilt ? this.tiltX : this.inside ? this.nx : 0;
      const a = lean * p.tilt * 1.1;
      gx = Math.sin(a);
      gy = -Math.cos(a);
    }
    const k = 1 - Math.exp(-4 * dt);
    this.gx += (gx - this.gx) * k;
    this.gy += (gy - this.gy) * k;

    this.burst = null;
    if (this.tap) {
      if (p.tapBurst > 0) this.burst = { x: this.tap.x, y: this.tap.y, power: p.tapBurst };
      this.tap = null;
    }
  }
}
