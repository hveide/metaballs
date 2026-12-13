//! Headless checks of the simulations against the lab's JavaScript originals.
//! They mirror `lab/tools/simtest.mjs` and `lab/tools/backtest.mjs`; the
//! expected numbers are the output of those tools.
//!
//!   cargo test -p metaballs-core --test sims -- --nocapture
//!   cargo test -p metaballs-core --test sims --release -- --nocapture fluid_step_time

use metaballs_core::pointer::Burst;
use metaballs_core::sims::{create_sim, Backdrop, Bounds, Sim};
use metaballs_core::{presets, Params, Pointer, PointerMode};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

/// Counts the heap allocations of each thread, so a test can show that
/// stepping a simulation makes none.
struct CountingAlloc;

thread_local! {
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

fn allocations() -> usize {
    ALLOCATIONS.with(Cell::get)
}

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // The counter is gone while a thread shuts down; nothing is measured then.
        let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout)
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
        System.realloc(ptr, layout, new_size)
    }
}

#[global_allocator]
static ALLOCATOR: CountingAlloc = CountingAlloc;

fn params_for(category: &str, id: &str) -> Params {
    let pf = presets();
    let preset = pf.preset(category, id).unwrap_or_else(|| panic!("no preset {category}/{id}"));
    let mut p = pf.defaults.clone();
    assert!(p.patch(&preset.p), "preset {category}/{id} does not apply");
    p
}

// ------------------------------------------------------------- simulations

#[derive(Debug)]
struct Stats {
    bodies: usize,
    /// World units per second; the short screen side is 2 units.
    mean_speed: f64,
    /// Change of velocity between frames; should stay well below `mean_speed`.
    jitter: f64,
    /// 1.0 = full screen height.
    travel: f64,
    /// 0.58 = evenly spread, near 0 = all moving as one clump.
    spread: f64,
    non_finite: usize,
}

/// Same run and same statistics as `simtest.mjs`: 240 simulated seconds at
/// 30 steps per second, measuring after a 40 second warmup.
fn sim_stats(id: &str, ax: f32, ay: f32) -> Stats {
    let p = params_for("sim", id);
    let b = Bounds { ax, ay };
    let pointer = Pointer::default();
    let mut sim = create_sim(p.sim);
    sim.reset(&p, b);
    let dt = 1.0f64 / 30.0;
    let (warmup, total) = (40.0, 240.0);

    let n = sim.out().n;
    let mut lo = vec![1e9f32; n];
    let mut hi = vec![-1e9f32; n];
    let mut px = vec![0.0f32; n];
    let mut py = vec![0.0f32; n];
    let mut pvx = vec![0.0f32; n];
    let mut pvy = vec![0.0f32; n];
    let (mut speed, mut jitter, mut samples) = (0.0f64, 0.0f64, 0usize);
    let (mut spread, mut spread_n) = (0.0f64, 0usize);
    let mut first = true;

    let mut t = 0.0f64;
    while t < total {
        sim.step(dt as f32, &p, b, &pointer);
        let now = t;
        t += dt;
        if now < warmup {
            continue;
        }
        let pos = &sim.out().pos;
        for i in 0..n {
            let [x, y, ..] = pos[i];
            lo[i] = lo[i].min(y);
            hi[i] = hi[i].max(y);
            if !first {
                let vx = f64::from(x - px[i]) / dt;
                let vy = f64::from(y - py[i]) / dt;
                speed += vx.hypot(vy);
                jitter += (vx - f64::from(pvx[i])).hypot(vy - f64::from(pvy[i]));
                samples += 1;
                pvx[i] = vx as f32;
                pvy[i] = vy as f32;
            }
            px[i] = x;
            py[i] = y;
        }
        // How spread out the bodies are vertically at this instant.
        let mean = py.iter().map(|&y| f64::from(y)).sum::<f64>() / n as f64;
        let var = py.iter().map(|&y| (f64::from(y) - mean).powi(2)).sum::<f64>() / n as f64;
        spread += var.sqrt() / f64::from(ay);
        spread_n += 1;
        first = false;
    }

    let travel: f64 = (0..n).map(|i| f64::from(hi[i] - lo[i]) / (2.0 * f64::from(ay))).sum();
    let out = sim.out();
    let non_finite = out.pos[..out.n].iter().flatten().filter(|v| !v.is_finite()).count()
        + out.heat[..out.n].iter().filter(|v| !v.is_finite()).count();
    Stats {
        bodies: n,
        mean_speed: speed / samples as f64,
        jitter: jitter / samples as f64,
        travel: travel / n as f64,
        spread: spread / spread_n as f64,
        non_finite,
    }
}

/// How closely a run has to agree with the lab. The first steps of every
/// simulation follow the lab to rounding error (see the two tests below); what
/// differs is how fast f32 against f64 rounding grows after that, so each kind
/// gets the band the lab itself stays in when a parameter is nudged by 1e-6.
#[derive(Clone, Copy, PartialEq)]
enum Match {
    /// Parametric motion: the same path for the whole run, so the numbers
    /// agree up to the rounding of the lab's printout.
    Path,
    /// Lava and flow: integrated motion of a few blobs. Runs drift apart
    /// slowly; the lab's numbers move by up to 10% and 0.1 when nudged.
    Blobs,
    /// Particle fluid: runs part ways within a few seconds. The lab's numbers
    /// move by up to 2x (jitter) and 0.15 (travel) when nudged.
    Fluid,
    /// The nearly still fluid: the averages are a handful of events. The
    /// lab's numbers move by 2x (speed), 4x (jitter) and 0.17 (travel).
    StillFluid,
}

impl Match {
    /// Ratio limit for the two rates, absolute limit for the two statistics
    /// that are fractions of the screen height.
    fn limits(self) -> (f64, f64) {
        match self {
            Match::Path => (1.05, 0.011),
            Match::Blobs => (1.5, 0.2),
            Match::Fluid => (2.0, 0.25),
            Match::StillFluid => (3.0, 0.25),
        }
    }
}

/// One line of `node lab/tools/simtest.mjs <id> [ax ay]`.
struct LabRun {
    id: &'static str,
    ax: f32,
    ay: f32,
    bodies: usize,
    mean_speed: f64,
    jitter: f64,
    travel: f64,
    spread: f64,
    how: Match,
}

#[rustfmt::skip]
const LAB_RUNS: &[LabRun] = &[
    LabRun { id: "lamp",     ax: 1.6, ay: 1.0, bodies: 13,  mean_speed: 0.054, jitter: 0.0006, travel: 0.76, spread: 0.73, how: Match::Blobs },
    LabRun { id: "lamp",     ax: 1.0, ay: 2.2, bodies: 12,  mean_speed: 0.069, jitter: 0.0007, travel: 0.74, spread: 0.62, how: Match::Blobs },
    LabRun { id: "lampfree", ax: 1.6, ay: 1.0, bodies: 9,   mean_speed: 0.062, jitter: 0.0007, travel: 1.06, spread: 0.54, how: Match::Blobs },
    LabRun { id: "lampfree", ax: 1.0, ay: 2.2, bodies: 9,   mean_speed: 0.068, jitter: 0.0008, travel: 0.89, spread: 0.41, how: Match::Blobs },
    LabRun { id: "drift",    ax: 1.6, ay: 1.0, bodies: 9,   mean_speed: 0.107, jitter: 0.0008, travel: 0.65, spread: 0.34, how: Match::Path },
    LabRun { id: "orbit",    ax: 1.6, ay: 1.0, bodies: 9,   mean_speed: 0.088, jitter: 0.0011, travel: 0.34, spread: 0.18, how: Match::Path },
    LabRun { id: "flow",     ax: 1.6, ay: 1.0, bodies: 9,   mean_speed: 0.124, jitter: 0.0013, travel: 0.89, spread: 0.57, how: Match::Blobs },
    LabRun { id: "eddies",   ax: 1.6, ay: 1.0, bodies: 9,   mean_speed: 0.118, jitter: 0.0017, travel: 0.81, spread: 0.55, how: Match::Blobs },
    LabRun { id: "cluster",  ax: 1.6, ay: 1.0, bodies: 10,  mean_speed: 0.085, jitter: 0.0010, travel: 0.43, spread: 0.21, how: Match::Path },
    LabRun { id: "swarm",    ax: 1.6, ay: 1.0, bodies: 9,   mean_speed: 0.097, jitter: 0.0008, travel: 0.64, spread: 0.31, how: Match::Path },
    LabRun { id: "fluid",    ax: 1.6, ay: 1.0, bodies: 260, mean_speed: 0.026, jitter: 0.0025, travel: 0.68, spread: 0.31, how: Match::Fluid },
    LabRun { id: "fluid0",   ax: 1.6, ay: 1.0, bodies: 300, mean_speed: 0.007, jitter: 0.0013, travel: 0.42, spread: 0.40, how: Match::StillFluid },
];

#[test]
fn simulation_presets_move_like_the_lab() {
    // Every Simulation preset must have a lab run to compare against.
    for preset in &presets().category("sim").expect("sim category").presets {
        assert!(LAB_RUNS.iter().any(|r| r.id == preset.id), "no lab numbers for simulation preset {}", preset.id);
    }

    println!("{:<9} {:>7}  {:>6}  {:>15}  {:>15}  {:>11}  {:>11}", "preset", "bounds", "bodies", "meanSpeed", "jitter", "travel", "spread");
    println!("{:<9} {:>7}  {:>6}  {:>15}  {:>15}  {:>11}  {:>11}", "", "", "lab/rs", "lab / rust", "lab / rust", "lab / rust", "lab / rust");
    let mut failures = Vec::new();
    for lab in LAB_RUNS {
        let s = sim_stats(lab.id, lab.ax, lab.ay);
        println!(
            "{:<9} {:>7}  {:>3}/{:<3} {:>6.3} / {:<6.3}  {:>6.4} / {:<6.4}  {:>4.2} / {:<4.2}  {:>4.2} / {:<4.2}",
            lab.id,
            format!("{}x{}", lab.ax, lab.ay),
            lab.bodies,
            s.bodies,
            lab.mean_speed,
            s.mean_speed,
            lab.jitter,
            s.jitter,
            lab.travel,
            s.travel,
            lab.spread,
            s.spread
        );
        let mut check = |ok: bool, what: &str| {
            if !ok {
                failures.push(format!("{} {}x{}: {what} ({s:?})", lab.id, lab.ax, lab.ay));
            }
        };
        check(s.non_finite == 0, "non-finite output");
        check(s.bodies == lab.bodies, "body count");
        let (ratio, abs) = lab.how.limits();
        let near = |a: f64, b: f64, round: f64| a <= b * ratio + round && b <= a * ratio + round;
        check(near(s.mean_speed, lab.mean_speed, 0.0005), "meanSpeed");
        check(near(s.jitter, lab.jitter, 0.00005), "jitter");
        check((s.travel - lab.travel).abs() <= abs, "meanVerticalTravel");
        check((s.spread - lab.spread).abs() <= abs, "verticalSpread");
    }
    assert!(failures.is_empty(), "simulations differ from the lab:\n{}", failures.join("\n"));
}

/// First three blobs after `reset` and one `step(1/30)` in bounds (1.6, 1),
/// from the lab: x, y, z, radius.
#[rustfmt::skip]
const LAB_FIRST_STEP: &[(&str, [[f32; 4]; 3])] = &[
    ("drift",   [[-0.900965, -0.383275, -0.261768, 0.299445], [-0.009379, 0.654414, 0.421737, 0.230110], [-0.579342, 0.275989, 0.448407, 0.325728]]),
    ("cluster", [[0.036298, 0.093088, 0.000000, 0.607944], [0.067989, 0.078653, -0.339673, 0.175643], [-0.050835, 0.210868, -0.306680, 0.138137]]),
    ("lamp",    [[-1.278826, 0.219522, 0.115980, 0.172287], [0.652653, 0.576417, 0.352619, 0.338242], [-0.349277, -0.388420, -0.437102, 0.206722]]),
    ("flow",    [[-1.073283, -0.097067, 0.348599, 0.330519], [-0.064915, -0.502058, -0.238201, 0.343406], [-0.293554, 0.611045, 0.257940, 0.273050]]),
    ("fluid",   [[-0.011219, -0.641542, 0.111171, 0.093600], [0.190035, 0.967425, 0.017160, 0.093600], [1.122609, 0.083924, 0.081542, 0.093600]]),
];

fn stepped(id: &str, steps: usize) -> Box<dyn Sim> {
    let p = params_for("sim", id);
    let b = Bounds { ax: 1.6, ay: 1.0 };
    let mut sim = create_sim(p.sim);
    sim.reset(&p, b);
    for _ in 0..steps {
        sim.step(1.0 / 30.0, &p, b, &Pointer::default());
    }
    sim
}

#[test]
fn first_step_matches_the_lab() {
    for (id, expected) in LAB_FIRST_STEP {
        let sim = stepped(id, 1);
        let got = &sim.out().pos[..3];
        println!("{id}: {got:?}");
        for (g, e) in got.iter().flatten().zip(expected.iter().flatten()) {
            assert!((g - e).abs() < 1e-3, "{id}: got {got:?}, the lab gives {expected:?}");
        }
    }
}

/// Body count, then the sums of x, y, z, radius and heat over all bodies after
/// `reset` and ten steps of 1/30 in bounds (1.6, 1), from the lab. Ten steps
/// is before even the fluid has drifted away from the lab, so this pins down
/// the random layout and one pass through every force of every preset.
#[rustfmt::skip]
const LAB_TEN_STEPS: &[(&str, usize, [f64; 5])] = &[
    ("lamp",     13,  [2.06500, -3.17532, 0.29060, 3.82946, 8.32012]),
    ("lampfree", 9,   [1.72470, 1.41285, 0.29087, 2.15104, 4.52011]),
    ("drift",    9,   [-0.50567, 0.61991, -0.05252, 2.56126, 4.12190]),
    ("orbit",    9,   [-0.13142, -0.08335, -0.51339, 2.48185, 4.35356]),
    ("flow",     9,   [-1.30220, 1.57663, 0.40274, 2.62836, 4.10353]),
    ("eddies",   9,   [-1.35862, 1.57431, 0.40274, 2.62836, 4.10355]),
    ("cluster",  10,  [0.53546, 1.46642, -0.94783, 2.38344, 6.32033]),
    ("swarm",    9,   [0.25399, 1.64694, -1.56717, 1.77517, 5.07694]),
    ("fluid",    260, [29.55009, 25.46220, -0.50173, 24.33600, 117.05995]),
    ("fluid0",   300, [36.09958, 28.22991, -0.35673, 28.08000, 134.81184]),
];

/// Sums of x, y, z, radius and heat over all bodies.
fn sums(sim: &dyn Sim) -> [f64; 5] {
    let out = sim.out();
    let mut sums = [0.0f64; 5];
    for i in 0..out.n {
        for k in 0..4 {
            sums[k] += f64::from(out.pos[i][k]);
        }
        sums[4] += f64::from(out.heat[i]);
    }
    sums
}

fn worst_difference(got: &[f64; 5], expected: &[f64; 5]) -> f64 {
    got.iter().zip(expected).map(|(g, e)| (g - e).abs()).fold(0.0, f64::max)
}

#[test]
fn ten_steps_match_the_lab() {
    for preset in &presets().category("sim").expect("sim category").presets {
        assert!(LAB_TEN_STEPS.iter().any(|l| l.0 == preset.id), "no lab numbers for simulation preset {}", preset.id);
    }
    for (id, bodies, expected) in LAB_TEN_STEPS {
        let sim = stepped(id, 10);
        assert_eq!(sim.out().n, *bodies, "{id}: body count");
        let got = sums(sim.as_ref());
        let worst = worst_difference(&got, expected);
        println!("{id:<9} off by {worst:.1e}  {got:.5?}");
        assert!(worst < 2e-4, "{id}: sums {got:?}, the lab gives {expected:?}");
    }
}

// ------------------------------------------------------------------ pointer

/// A pointer doing everything at once: inside the view and moving, the
/// device tilted, and a tap burst.
fn busy_pointer(mode: PointerMode) -> Pointer {
    let mut ptr = Pointer::default();
    ptr.active = true;
    ptr.mode = mode;
    (ptr.x, ptr.y) = (0.2, -0.1);
    (ptr.vx, ptr.vy) = (0.5, 0.3);
    ptr.strength = 1.5;
    ptr.radius = 1.2;
    (ptr.gx, ptr.gy) = (0.3, -0.95);
    ptr.tilt_amt = 0.5;
    ptr.burst = Some(Burst { x: -0.3, y: 0.2, power: 1.0 });
    ptr
}

/// The same sums as `LAB_TEN_STEPS`, with `busy_pointer` held for all ten
/// steps, for one preset of each simulation and every pointer mode.
#[rustfmt::skip]
const LAB_POINTER: &[(&str, PointerMode, [f64; 5])] = &[
    ("lamp", PointerMode::None, [2.52295, -2.80857, 0.28223, 3.82941, 8.31813]),
    ("lamp", PointerMode::Heat, [2.51874, -2.79607, 0.28219, 3.85467, 9.22212]),
    ("lamp", PointerMode::Push, [2.50626, -2.73534, 0.28157, 3.82941, 8.31806]),
    ("lamp", PointerMode::Pull, [2.52720, -2.91145, 0.28242, 3.82942, 8.31821]),
    ("lamp", PointerMode::Stir, [2.61154, -2.75557, 0.28124, 3.82941, 8.31794]),
    ("lamp", PointerMode::Swirl, [2.48575, -2.81866, 0.28324, 3.82942, 8.31836]),
    ("drift", PointerMode::None, [0.79450, 0.01839, -0.05252, 2.56126, 4.33243]),
    ("drift", PointerMode::Heat, [0.79450, 0.01839, -0.05252, 2.56126, 6.98544]),
    ("drift", PointerMode::Push, [0.94876, 0.16204, -0.05252, 2.56126, 4.28216]),
    ("drift", PointerMode::Pull, [0.65667, -0.12538, -0.05252, 2.56126, 4.38275]),
    ("drift", PointerMode::Stir, [1.12293, 0.26114, -0.05252, 2.56126, 4.24747]),
    ("drift", PointerMode::Swirl, [0.66538, 0.13571, -0.05252, 2.56126, 4.29137]),
    ("flow", PointerMode::None, [-1.82851, 2.44242, 0.40274, 2.62836, 4.09012]),
    ("flow", PointerMode::Heat, [-1.82851, 2.44242, 0.40274, 2.62836, 5.69372]),
    ("flow", PointerMode::Push, [-1.83234, 2.56600, 0.40274, 2.62836, 4.08847]),
    ("flow", PointerMode::Pull, [-1.79849, 2.30026, 0.40274, 2.62836, 4.09202]),
    ("flow", PointerMode::Stir, [-1.67680, 2.54666, 0.40274, 2.62836, 4.08875]),
    ("flow", PointerMode::Swirl, [-1.90391, 2.43479, 0.40274, 2.62836, 4.09048]),
    ("cluster", PointerMode::None, [5.11717, -0.55487, -0.94783, 2.38344, 6.32033]),
    ("cluster", PointerMode::Heat, [5.11717, -0.55487, -0.94783, 2.38344, 8.58723]),
    ("cluster", PointerMode::Push, [5.01844, -0.15872, -0.94783, 2.38344, 6.32033]),
    ("cluster", PointerMode::Pull, [5.15669, -0.93639, -0.94783, 2.38344, 6.32033]),
    ("cluster", PointerMode::Stir, [5.56871, -0.20094, -0.94783, 2.38344, 6.32033]),
    ("cluster", PointerMode::Swirl, [4.84881, -0.78658, -0.94783, 2.38344, 6.32033]),
    ("fluid", PointerMode::None, [19.99325, 29.20995, -0.54379, 24.33600, 117.14998]),
    ("fluid", PointerMode::Heat, [19.82336, 29.76607, -0.54926, 24.33600, 149.58021]),
    ("fluid", PointerMode::Push, [20.89262, 28.05596, -0.64451, 24.33600, 117.17689]),
    ("fluid", PointerMode::Pull, [19.48906, 29.62280, -0.47097, 24.33600, 117.16839]),
    ("fluid", PointerMode::Stir, [24.62847, 32.06258, -0.50254, 24.33600, 117.15136]),
    ("fluid", PointerMode::Swirl, [20.97479, 31.17095, -0.49340, 24.33600, 117.17800]),
];

#[test]
fn pointer_acts_like_the_lab() {
    for (id, mode, expected) in LAB_POINTER {
        let p = params_for("sim", id);
        let b = Bounds { ax: 1.6, ay: 1.0 };
        let pointer = busy_pointer(*mode);
        let mut sim = create_sim(p.sim);
        sim.reset(&p, b);
        for _ in 0..10 {
            sim.step(1.0 / 30.0, &p, b, &pointer);
        }
        let got = sums(sim.as_ref());
        let worst = worst_difference(&got, expected);
        println!("{id:<8} {mode:<6?} off by {worst:.1e}");
        assert!(worst < 2e-4, "{id} {mode:?}: sums {got:?}, the lab gives {expected:?}");
    }
}

#[test]
fn steady_scene_frames_do_not_allocate() {
    for look in &presets().looks {
        let mut state = metaballs_core::State::fresh();
        state.apply_look(&look.id);
        let mut scene = metaballs_core::Scene::new(&state.params);
        scene.set_size(1920.0, 1080.0);
        scene.advance(1.0 / 30.0, 0.0, &state.params);
        let before = allocations();
        for i in 1..=30 {
            scene.advance(1.0 / 30.0, i as f64 / 30.0, &state.params);
        }
        scene.rebuild(&state.params);
        assert_eq!(allocations() - before, 0, "{} allocates while animating", look.id);
    }
}

#[test]
fn steps_do_not_allocate() {
    let before = allocations();
    drop(std::hint::black_box(vec![0u8; 64]));
    assert_eq!(allocations() - before, 1, "the allocation counter is not counting");

    for preset in &presets().category("sim").expect("sim category").presets {
        let p = params_for("sim", &preset.id);
        let b = Bounds { ax: 1.6, ay: 1.0 };
        let mut sim = create_sim(p.sim);
        sim.reset(&p, b);
        for mode in [PointerMode::None, PointerMode::Heat, PointerMode::Push, PointerMode::Pull, PointerMode::Stir, PointerMode::Swirl] {
            let pointer = busy_pointer(mode);
            let before = allocations();
            for _ in 0..120 {
                sim.step(1.0 / 30.0, &p, b, &pointer);
            }
            assert_eq!(allocations() - before, 0, "{} allocates while stepping ({mode:?})", preset.id);
        }
    }
    let p = params_for("scene", "three");
    let mut back = Backdrop::default();
    let before = allocations();
    for _ in 0..120 {
        back.advance(1.0 / 30.0, &p);
        back.update(&p, Bounds { ax: 1.6, ay: 1.0 });
    }
    assert_eq!(allocations() - before, 0, "the far layer allocates while updating");
}

// ---------------------------------------------------------------- far layer

/// One line of `node lab/tools/backtest.mjs`.
struct LabBackdrop {
    ax: f32,
    ay: f32,
    id: &'static str,
    /// Mean drift speed, world units per second.
    speed: f64,
    /// Share of blob-frames on screen, percent.
    on_screen: f64,
    /// Share of frames in which the first two blobs overlap, percent.
    overlap: f64,
}

#[rustfmt::skip]
const LAB_BACKDROPS: &[LabBackdrop] = &[
    LabBackdrop { ax: 1.6, ay: 1.0, id: "two",   speed: 0.013, on_screen: 100.0, overlap: 25.0 },
    LabBackdrop { ax: 1.6, ay: 1.0, id: "one",   speed: 0.016, on_screen: 100.0, overlap: 0.0 },
    LabBackdrop { ax: 1.6, ay: 1.0, id: "three", speed: 0.014, on_screen: 100.0, overlap: 28.0 },
    LabBackdrop { ax: 1.6, ay: 1.0, id: "haze",  speed: 0.008, on_screen: 100.0, overlap: 33.0 },
    LabBackdrop { ax: 1.6, ay: 1.0, id: "near",  speed: 0.017, on_screen: 100.0, overlap: 26.0 },
    LabBackdrop { ax: 1.0, ay: 2.2, id: "two",   speed: 0.015, on_screen: 100.0, overlap: 26.0 },
    LabBackdrop { ax: 1.0, ay: 2.2, id: "one",   speed: 0.020, on_screen: 100.0, overlap: 0.0 },
    LabBackdrop { ax: 1.0, ay: 2.2, id: "three", speed: 0.016, on_screen: 100.0, overlap: 17.0 },
    LabBackdrop { ax: 1.0, ay: 2.2, id: "haze",  speed: 0.010, on_screen: 100.0, overlap: 21.0 },
    LabBackdrop { ax: 1.0, ay: 2.2, id: "near",  speed: 0.021, on_screen: 100.0, overlap: 27.0 },
];

/// Same run as `backtest.mjs`: 600 seconds at 30 frames per second. Returns
/// speed, on-screen percent and overlap percent.
fn backdrop_stats(p: &Params, ax: f32, ay: f32) -> (f64, f64, f64) {
    let mut back = Backdrop::default();
    let b = Bounds { ax, ay };
    let dt = 1.0f64 / 30.0;
    let (mut speed, mut speed_n, mut visible, mut touching, mut frames) = (0.0f64, 0usize, 0usize, 0usize, 0usize);
    let mut prev: Option<[[f32; 4]; 3]> = None;
    let mut t = 0.0f64;
    while t < 600.0 {
        back.advance(dt as f32, p);
        back.update(p, b);
        let o = back.out;
        if let Some(prev) = prev {
            for i in 0..back.n {
                speed += f64::from((o[i][0] - prev[i][0]).hypot(o[i][1] - prev[i][1])) / dt;
                speed_n += 1;
            }
        }
        for blob in &o[..back.n] {
            if blob[0].abs() < ax + blob[2] * 0.5 && blob[1].abs() < ay + blob[2] * 0.5 {
                visible += 1;
            }
        }
        if back.n > 1 && (o[0][0] - o[1][0]).hypot(o[0][1] - o[1][1]) < o[0][2] + o[1][2] {
            touching += 1;
        }
        frames += 1;
        prev = Some(o);
        t += dt;
    }
    (speed / speed_n as f64, visible as f64 / frames as f64 / back.n as f64 * 100.0, touching as f64 / frames as f64 * 100.0)
}

#[test]
fn backdrop_drifts_like_the_lab() {
    let scenes = &presets().category("scene").expect("scene category").presets;
    let mut failures = Vec::new();
    for (ax, ay) in [(1.6f32, 1.0f32), (1.0, 2.2)] {
        for preset in scenes {
            let p = params_for("scene", &preset.id);
            if p.back_count == 0.0 {
                // No far layer: it must stay empty.
                let mut back = Backdrop::default();
                back.advance(1.0, &p);
                back.update(&p, Bounds { ax, ay });
                assert_eq!(back.n, 0, "scene preset {} should have no far blobs", preset.id);
                continue;
            }
            let lab = LAB_BACKDROPS
                .iter()
                .find(|l| l.id == preset.id && l.ax == ax && l.ay == ay)
                .unwrap_or_else(|| panic!("no lab numbers for scene preset {} at {ax}x{ay}", preset.id));
            let (speed, on_screen, overlap) = backdrop_stats(&p, ax, ay);
            println!(
                "{ax}x{ay} {:<6} speed {:.3} / {speed:.3} u/s  on-screen {:.0}% / {on_screen:.0}%  first two overlapping {:.0}% / {overlap:.0}%   (lab / rust)",
                preset.id, lab.speed, lab.on_screen, lab.overlap
            );
            // The far layer is parametric, so it follows the lab's path; the
            // limits only allow for the rounding of the lab's printout.
            if (speed - lab.speed).abs() > 0.001 || (on_screen - lab.on_screen).abs() > 1.0 || (overlap - lab.overlap).abs() > 1.0 {
                failures.push(format!("{ax}x{ay} {}: speed {speed:.4}, on-screen {on_screen:.1}%, overlap {overlap:.1}%", preset.id));
            }
        }
    }
    assert!(failures.is_empty(), "far layer differs from the lab:\n{}", failures.join("\n"));
}

// ------------------------------------------------------------------- timing

/// Prints what one step of the default fluid costs. Run it with `--release
/// -- --nocapture`; the limit only catches a step that has become absurdly slow.
#[test]
fn fluid_step_time() {
    let p = params_for("sim", "fluid");
    let b = Bounds { ax: 1.6, ay: 1.0 };
    let pointer = Pointer::default();
    let mut sim = create_sim(p.sim);
    sim.reset(&p, b);
    let dt = 1.0 / 30.0;
    for _ in 0..600 {
        sim.step(dt, &p, b, &pointer);
    }
    let steps = 6000;
    let start = std::time::Instant::now();
    for _ in 0..steps {
        sim.step(dt, &p, b, &pointer);
    }
    let ms = start.elapsed().as_secs_f64() * 1000.0 / f64::from(steps);
    let build = if cfg!(debug_assertions) { "debug" } else { "release" };
    println!("fluid: {} particles, {ms:.4} ms per step ({build} build)", sim.out().n);
    assert!(ms < 5.0, "a fluid step takes {ms:.3} ms");
}
