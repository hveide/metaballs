//! Close the loop in 3D before shading. Match individual blobs across an
//! overlap, including depth, radius and heat. A single surface is rendered
//! per frame, so even chrome highlights and occlusions stay coherent.
use super::Clip;
use metaballs_core::{Frame, Params, Scene, SimKind};

fn cost(a: &Frame, b: &Frame, i: usize, j: usize) -> f32 {
    let p = a.pos[i];
    let q = b.pos[j];
    (p[0] - q[0]).powi(2)
        + (p[1] - q[1]).powi(2)
        + 0.6 * (p[2] - q[2]).powi(2)
        + 5.0 * (p[3] - q[3]).powi(2)
        + 0.18 * (a.heat[i] - b.heat[j]).powi(2)
}

// Pair nearby blobs using three snapshots of the overlap,
// followed by pair exchanges to bound the work at quadratic cost.
fn pairing(head: &[Frame], tail: &[Frame]) -> Vec<usize> {
    let n = head[0].n;
    let score = |i, j| {
        let m = head.len() / 2;
        let k = head.len() / 4;
        cost(&tail[m], &head[m], i, j) + 0.4 * (cost(&tail[k], &head[k], i, j) + cost(&tail[m + k], &head[m + k], i, j))
    };
    let mut order: Vec<_> = (0..n).collect();
    for i in 0..n {
        let mut best = i;
        for j in i + 1..n {
            if score(i, order[j]) < score(i, order[best]) {
                best = j;
            }
        }
        order.swap(i, best);
    }
    for _ in 0..4 {
        let mut improved = false;
        for i in 0..n {
            for j in i + 1..n {
                let (a, b) = (order[i], order[j]);
                if score(i, b) + score(j, a) < score(i, a) + score(j, b) {
                    order.swap(i, j);
                    improved = true;
                }
            }
        }
        if !improved {
            break;
        }
    }
    order
}

fn blend(a: &mut Frame, b: &Frame, order: &[usize], t: f32) {
    // Quintic. Both velocity and acceleration agree at the ends.
    let k = t * t * t * (10.0 + t * (-15.0 + t * 6.0));
    let mix = |x: &mut f32, y| *x += (y - *x) * k;
    for (i, &j) in order.iter().enumerate() {
        for c in 0..4 {
            mix(&mut a.pos[i][c], b.pos[j][c]);
        }
        mix(&mut a.heat[i], b.heat[j]);
    }
    for i in 0..a.back_n {
        for c in 0..4 {
            mix(&mut a.back[i][c], b.back[i][c]);
        }
    }
    for i in 0..2 {
        mix(&mut a.back_off[i], b.back_off[i]);
    }
}

// Both sides of the overlap get exactly the same camera phase, even on the
// flat renderers (which project positions on the CPU).
fn offset(i: u32, clip: &Clip) -> [f32; 2] {
    let t = (i % clip.frames()) as f32 * std::f32::consts::TAU / clip.frames() as f32;
    let r = clip.options.parallax * 0.7;
    [r * t.sin(), 0.55 * r * t.cos()]
}

pub(super) fn generate(
    p: &Params,
    clip: &Clip,
    mut emit: impl FnMut(&Frame) -> Result<(), String>,
    cancelled: impl Fn() -> bool,
) -> Result<(), String> {
    let n = clip.frames();
    let fps = clip.options.fps;
    // Slow scenes need a longer bridge too. Keep dense particle storage
    // bounded independently of total clip length.
    let cap = if p.sim == SimKind::Fluid { 18 } else { 180 };
    let bridge = (super::suggested_seconds(p) * 3 / 10).min(cap);
    let overlap = (n / 2).min(fps * bridge);
    let mut scene = Scene::new(p);
    scene.set_size(clip.width as f32, clip.height as f32);
    // Let the fluid reach its moving equilibrium. Otherwise the transition
    // has to reconstruct the initial suspended clumps from a settled pool.
    if p.sim == SimKind::Fluid {
        let warmup = (12.0 / p.resolved().speed.max(0.10)).min(90.0);
        for i in 0..(warmup * 30.0) as u32 {
            if cancelled() {
                return Err("Bake cancelled.".into());
            }
            scene.advance(1.0 / 30.0, i as f64 / 30.0, p);
        }
    }
    let mut head = Vec::new();
    let mut tail = Vec::new();
    for i in 0..n + overlap {
        if cancelled() {
            return Err("Bake cancelled.".into());
        }
        let dt = 1.0 / fps as f32;
        scene.advance_with_camera(dt, i as f64 / fps as f64, p, Some(offset(i, clip)));
        if (overlap..n).contains(&i) {
            emit(&scene.frame)?;
        } else {
            // Cache only the geometry in the overlap, never full video frames.
            let mut f = scene.frame.clone();
            f.pos.truncate(f.n);
            f.pos.shrink_to_fit();
            f.heat.truncate(f.n);
            f.heat.shrink_to_fit();
            if i < overlap {
                head.push(f);
            } else {
                tail.push(f);
            }
        }
    }
    if head.iter().chain(&tail).any(|f| f.n != head[0].n) {
        return Err("The number of blobs changed during the bake.".into());
    }
    let order = pairing(&head, &tail);
    for (i, frame) in tail.iter_mut().enumerate() {
        if cancelled() {
            return Err("Bake cancelled.".into());
        }
        // Keep the last two samples on the original forward trajectory,
        // immediately preceding frame zero. No duplicated endpoint.
        if i + 2 >= overlap as usize {
            emit(&head[i])?;
        } else {
            blend(frame, &head[i], &order, i as f32 / (overlap - 2) as f32);
            emit(frame)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::Options;
    use metaballs_core::State;

    #[test]
    fn seam_is_an_exact_forward_step_even_with_camera_motion() {
        for name in ["lamp", "mercury", "gold", "xray", "slime"] {
            let mut s = State::fresh();
            assert!(s.apply_look(name));
            s.params.zoom = 1.7;
            s.params.sway = 11.0;
            let clip = Clip::new(Options { seconds: 4, fps: 24, parallax: 0.35, ..Default::default() }, [1280, 800], &s.params);
            let p = clip.parameters(&s.params);
            assert_eq!(offset(0, &clip), offset(clip.frames(), &clip));
            let mut got = Vec::new();
            let capture = |f: &Frame| (f.pos[..f.n].to_vec(), f.heat[..f.n].to_vec(), f.cam_off, f.back_off, f.back);
            generate(
                &p,
                &clip,
                |f| {
                    got.push(capture(f));
                    Ok(())
                },
                || false,
            )
            .unwrap();
            assert_eq!(got.len(), 96);
            assert_ne!(got[0], got[95]);
            let mut live = Scene::new(&p);
            live.set_size(1280.0, 800.0);
            for i in 0..50 {
                live.advance_with_camera(1.0 / 24.0, i as f64 / 24.0, &p, Some(offset(i, &clip)));
                if i >= 46 {
                    assert_eq!(got[((i + 48) % 96) as usize], capture(&live.frame), "{name}, frame {i}");
                }
            }
        }
    }

    #[test]
    fn silent_bake_has_no_cursor_and_cancels_during_preroll() {
        let s = State::fresh();
        let c = Clip::new(Options { seconds: 3, fps: 15, ..Default::default() }, [720, 1280], &s.params);
        let p = c.parameters(&s.params);
        assert!(generate(&p, &c, |_| panic!("cancelled"), || true).is_err());
        let mut count = 0;
        generate(
            &p,
            &c,
            |f| {
                assert_eq!(f.cam_off, [0.0; 2]);
                count += 1;
                Ok(())
            },
            || false,
        )
        .unwrap();
        assert_eq!(count, 45);
    }
}
