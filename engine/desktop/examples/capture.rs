//! Deterministic offscreen video source for visual tests. Writes RGBA8 to stdout.
//! See tools/capture.sh for encoding. Uses the wallpaper's scene and GPU pipelines.
use metaballs_core::{Scene, State};
use metaballs_render::{internal_size, Gpu, Renderer};
use std::io::{self, Write};

fn main() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() < 5 {
        return Err(
            "capture LOOK WIDTH HEIGHT FPS FRAMES [--start FRAME] [--first-dt SECONDS] [--pointer] [--direct] [--preset CATEGORY=ID] [--set KEY=VALUE]".into(),
        );
    }
    let mut state = State::fresh();
    if !state.apply_look(&args[0]) {
        return Err(format!("unknown look {}", args[0]));
    }
    let number = |arg: &str| arg.parse::<u32>().map_err(|_| format!("bad integer {arg}"));
    let (w, h) = (number(&args[1])?, number(&args[2])?);
    let (fps, frames) = (number(&args[3])?, number(&args[4])?);
    if w < 32 || h < 32 || !(10..=240).contains(&fps) || frames == 0 {
        return Err("expected at least 32x32, 10–240 fps and one or more frames".into());
    }
    let mut first_dt = 1.0 / fps as f32;
    let (mut direct, mut pointer, mut start) = (false, false, 0);
    let mut rest = args[5..].iter();
    while let Some(a) = rest.next() {
        let mut next = || rest.next().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--first-dt" => first_dt = next()?.parse().map_err(|_| "bad initial dt")?,
            "--direct" => direct = true,
            "--pointer" => pointer = true,
            "--start" => start = number(next()?)?,
            "--preset" | "--set" => {
                let v = next()?;
                let (k, val) = v.split_once('=').ok_or("expected key=value")?;
                let ok = if a == "--preset" {
                    state.apply_preset(k, val)
                } else {
                    state.set(k, serde_json::from_str(val).unwrap_or_else(|_| val.into()))
                };
                if !ok {
                    return Err(format!("bad option {v}"));
                }
            }
            _ => return Err(format!("unexpected {a}")),
        }
    }

    if !(0.0..=0.1).contains(&first_dt) {
        return Err("initial dt must be in 0..0.1 seconds".into());
    }
    let gpu = pollster::block_on(Gpu::new(Gpu::instance(), None, true))?;
    let mut renderer = Renderer::new(&gpu.device, &gpu.queue);
    let mut view = renderer.create_view();
    let p = &state.params;
    let mut scene = Scene::new(p);
    scene.set_size(w as f32, h as f32);
    let internal = if direct { (w, h) } else { internal_size(p, w, h, 1.0, 1.0) };
    let mut out = io::stdout().lock();
    eprintln!(
        "{} {:?}, {:?} -> {w}x{h}, {fps} fps, {frames} frames",
        args[0],
        p.effective_engine(),
        internal
    );
    for i in 0..start.checked_add(frames).ok_or("too many frames")? {
        let t = f64::from(i) / f64::from(fps);
        if pointer {
            let time = (t % 8.0) as f32;
            if time < 5.0 {
                scene.pointer.moved(0.82 * (time * 1.9).sin(), 0.74 * (time * 2.6).cos(), t);
            } else {
                scene.pointer.leave();
            }
        }
        scene.advance(if i == 0 { first_dt } else { 1.0 / fps as f32 }, t, p);
        if i >= start {
            let pixels = renderer.snapshot(&mut view, &scene.frame, p, internal, (w, h));
            out.write_all(&pixels).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
