//! `metaballs snapshot`: render one frame without a window and save it as a
//! PNG. Used to check the native renderer against the lab, and for tests.
//!
//!   metaballs snapshot --out frame.png [--look lamp] [--preset scene=one]...
//!       [--set blend=0.8]... [--size 1280x800] [--advance 60] [--dpr 1] [--battery] [--compositor]

use metaballs_core::{Scene, State};
use metaballs_render::{internal_size, Gpu, Renderer};
use std::time::Instant;

pub fn run(args: &[String]) -> Result<(), String> {
    let mut state = State::fresh();
    let mut out = String::from("snapshot.png");
    let (mut w, mut h) = (1280u32, 800u32);
    let mut advance = 60.0f32;
    let mut scale_factor = 1.0f32;
    let mut frames = 1u32;
    let mut compositor = false;
    let mut battery = false;

    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--out" => out = value()?,
            "--look" | "--preset" | "--set" => {
                crate::config::apply_option(&mut state, a, &value()?)?;
            }
            "--size" => {
                let v = value()?;
                let (a, b) = v.split_once('x').ok_or("--size takes WIDTHxHEIGHT")?;
                w = a.parse().map_err(|_| "bad width")?;
                h = b.parse().map_err(|_| "bad height")?;
            }
            "--advance" => advance = value()?.parse().map_err(|_| "bad --advance")?,
            "--dpr" => scale_factor = value()?.parse().map_err(|_| "bad --dpr")?,
            "--battery" => battery = true,
            "--compositor" => compositor = true,
            "--bench" => frames = value()?.parse().map_err(|_| "bad --bench")?,
            other => return Err(format!("unknown option {other}")),
        }
    }

    let gpu = pollster::block_on(Gpu::new(Gpu::instance(), None, true))?;
    let mut renderer = Renderer::new(&gpu.device, &gpu.queue);
    let mut view = renderer.create_view();

    let p = &state.params;
    let mut scene = Scene::new(p);
    scene.set_size(w as f32, h as f32);
    // Same fixed step the lab's `lab.advance()` uses, so frames are comparable.
    let step = 1.0 / 30.0;
    let mut t = 0.0f32;
    let sim_start = Instant::now();
    let mut steps = 0u32;
    while t < advance {
        scene.advance(step, t as f64, p);
        t += step;
        steps += 1;
    }
    let sim_ms = sim_start.elapsed().as_secs_f64() * 1000.0 / steps.max(1) as f64;
    scene.rebuild(p);

    let plan = crate::runner::PowerPlan::new(p, battery, true);
    let internal = internal_size(p, w, h, scale_factor, plan.scale(p, (w, h), scale_factor));
    // A DXGI-scaled frame ends here. This measures the app's work and saves
    // the actual swapchain pixels, without simulating the Windows compositor.
    let (w, h) = if compositor || plan.economy { internal } else { (w, h) };
    let pixels = renderer.snapshot(&mut view, &scene.frame, p, internal, (w, h));

    if frames > 1 {
        // Rough GPU cost: draw the same frame many times and wait for the GPU.
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let tv = texture.create_view(&Default::default());
        let format = wgpu::TextureFormat::Rgba8Unorm;
        for _ in 0..frames.min(60) {
            renderer.render(&mut view, &scene.frame, p, internal, &tv, format);
        }
        gpu.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
        let mut probes = Vec::new();
        let start = Instant::now();
        for i in 0..frames {
            if let Some(ms) = renderer.poll_gpu_ms(&mut view) {
                probes.push(ms);
            }
            renderer.render_ex(&mut view, &scene.frame, p, internal, &tv, format, i % 16 == 0);
        }
        gpu.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
        println!("bench: {:.3} ms per frame over {frames} frames", start.elapsed().as_secs_f64() * 1000.0 / frames as f64);
        if let Some(ms) = renderer.poll_gpu_ms(&mut view) {
            probes.push(ms);
        }
        if !probes.is_empty() {
            probes.sort_by(f32::total_cmp);
            println!("GPU median: {:.3} ms over {} timestamp samples", probes[probes.len() / 2], probes.len());
        }
    }

    let file = std::fs::File::create(&out).map_err(|e| format!("{out}: {e}"))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&pixels).map_err(|e| e.to_string())?;
    println!(
        "{out}: {w}x{h}, internal {}x{}, {:?} with {} blobs, {} far, sim {:.3} ms/step, gpu {}",
        internal.0,
        internal.1,
        p.effective_engine(),
        scene.frame.n,
        scene.frame.back_n,
        sim_ms,
        gpu.describe()
    );
    Ok(())
}

/// A single view must survive switches between renderers, direct output and
/// app upscaling without stale textures, missing bind groups or timer queries.
#[test]
#[ignore = "requires a graphics adapter"]
fn gpu_switches_looks_and_presentation_modes() {
    let gpu = pollster::block_on(Gpu::new(Gpu::instance(), None, true)).unwrap();
    let mut renderer = Renderer::new(&gpu.device, &gpu.queue);
    let mut view = renderer.create_view();
    let mut state = State::fresh();
    let mut scene = Scene::new(&state.params);
    scene.set_size(640.0, 360.0);
    for look in &metaballs_core::presets().looks {
        assert!(state.apply_look(&look.id));
        let p = &state.params;
        scene.advance(1.0 / 30.0, 0.0, p);
        let mut means = Vec::new();
        for size in [(640, 360), (320, 180)] {
            let rgba = renderer.snapshot(&mut view, &scene.frame, p, (320, 180), size);
            assert_eq!(view.internal_size(), (320, 180));
            assert!(rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
            let mean = rgba.as_chunks::<4>().0.iter().map(|px| u64::from(px[0]) + u64::from(px[1]) + u64::from(px[2])).sum::<u64>() as f64
                / (size.0 * size.1 * 3) as f64;
            assert!(mean > 1.0 && mean < 254.0, "blank frame for {}", look.id);
            means.push(mean);
        }
        assert!((means[0] - means[1]).abs() < 3.0, "inconsistent exposure for {}: {means:?}", look.id);

        let format = wgpu::TextureFormat::Bgra8Unorm;
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("direct BGRA test"),
            size: wgpu::Extent3d { width: 320, height: 180, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let tv = texture.create_view(&Default::default());
        // Change query count on the same view. A direct frame has no
        // upscaling pass, and normal budget probes only time the whole frame.
        for (detail, size) in [(true, (160, 90)), (true, (320, 180)), (false, (320, 180))] {
            view.set_detailed_timing(detail);
            let started = renderer.render_ex(&mut view, &scene.frame, p, size, &tv, format, true);
            assert_eq!(started, view.has_gpu_timer());
            gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let result = renderer.poll_gpu_times(&mut view);
            assert_eq!(result.is_some(), started);
            if let Some(t) = result {
                assert_eq!(t.passes_ns.is_some(), detail);
                if let Some(passes) = t.passes_ns {
                    assert!(passes.iter().all(|&ns| ns <= t.total_ns));
                    if size == (320, 180) {
                        assert_eq!(passes[2], 0);
                    }
                }
            }
        }
    }
}

/// A large sphere whose outer field just grazes the ray used to make the
/// search run out of steps before it reached a shrinking pointer droplet.
#[test]
#[ignore = "requires a graphics adapter"]
fn gpu_tiny_droplet_survives_a_distant_support() {
    let gpu = pollster::block_on(Gpu::new(Gpu::instance(), None, true)).unwrap();
    let mut renderer = Renderer::new(&gpu.device, &gpu.queue);
    let mut view = renderer.create_view();
    let mut p = State::fresh().params;
    p.halo = 0.0;
    p.ao = 0.0;
    p.back_count = 0.0;
    let mut scene = Scene::new(&p);
    scene.rebuild(&p);
    let f = &mut scene.frame;
    f.pos[0] = [0.0, 0.0, 0.12, 0.018];
    f.heat[0] = 0.9;
    f.pos[1] = [0.55, 0.0, 1.0, 0.31];
    f.n = 1;
    let size = (512, 512);
    let alone = renderer.snapshot(&mut view, f, &p, size, size);
    f.n = 2;
    let near_another = renderer.snapshot(&mut view, f, &p, size, size);
    for y in 253..259 {
        for x in 253..259 {
            let red = (y * 512 + x) * 4;
            assert!(alone[red] > 120);
            assert!(alone[red].abs_diff(near_another[red]) < 8, "missing droplet at {x},{y}");
        }
    }
}

/// Compare all small-scene pipelines to the masked search on the same
/// scene. Extra offscreen balls force the generic pipeline.
#[test]
#[ignore = "requires a graphics adapter"]
fn gpu_small_scenes_match_masked_mercury() {
    let gpu = pollster::block_on(Gpu::new(Gpu::instance(), None, true)).unwrap();
    let mut renderer = Renderer::new(&gpu.device, &gpu.queue);
    let mut view = renderer.create_view();
    let mut state = State::fresh();
    state.apply_look("mercury");
    state.apply_preset("power", "smooth");
    let p = &mut state.params;
    p.zoom = 1.7;
    p.speed_mul = 0.2;
    p.halo = 0.0; // the offscreen balls must not change the backdrop
    let mut scene = Scene::new(p);
    scene.set_size(640.0, 360.0);
    for step in 0..180 {
        scene.advance(1.0 / 60.0, step as f64 / 60.0, p);
    }
    assert_eq!(scene.frame.n, 5);
    // Force rays through all five supports, including the two oldest hits.
    for (i, ball) in scene.frame.pos[..5].iter_mut().enumerate() {
        *ball = [0.2 * (i as f32 - 2.0), 0.06 * (i % 2) as f32, 0.0, 0.48];
    }
    for count in 1..=5 {
        let mut frame = scene.frame.clone();
        frame.n = count;
        for extra in &mut frame.pos[count..6] {
            *extra = [20.0, 20.0, 0.0, 0.1];
        }
        let size = (640, 360);
        for internal in [size, (384, 216)] {
            frame.n = count;
            let specialized = renderer.snapshot(&mut view, &frame, p, internal, size);
            frame.n = 6;
            let generic = renderer.snapshot(&mut view, &frame, p, internal, size);
            let error: u64 = specialized.iter().zip(&generic).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
            assert!(error < (specialized.len() / 100) as u64, "{count} balls, {internal:?}, error {error}");
        }
    }
}
