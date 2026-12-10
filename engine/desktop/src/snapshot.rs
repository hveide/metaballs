//! `metaballs snapshot`: render one frame without a window and save it as a
//! PNG. Used to check the native renderer against the lab, and for tests.
//!
//!   metaballs snapshot --out frame.png [--look lamp] [--preset scene=one]...
//!       [--set blend=0.8]... [--size 1280x800] [--advance 60] [--fresh-scale 1]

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
            "--bench" => frames = value()?.parse().map_err(|_| "bad --bench")?,
            other => return Err(format!("unknown option {other}")),
        }
    }

    let gpu = pollster::block_on(Gpu::new(Gpu::instance(), None, false))?;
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

    let internal = internal_size(p, w, h, scale_factor, 1.0);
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
        let start = Instant::now();
        for _ in 0..frames {
            renderer.render(&mut view, &scene.frame, p, internal, &tv, wgpu::TextureFormat::Rgba8Unorm);
        }
        gpu.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
        println!("bench: {:.3} ms per frame over {frames} frames", start.elapsed().as_secs_f64() * 1000.0 / frames as f64);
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
