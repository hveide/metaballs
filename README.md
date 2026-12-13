# Metaballs

A live wallpaper of slow, gloopy 3D blobs, like a lava lamp. For Windows 10 and 11.

![The Lava lamp look](docs/wallpaper.png)

## Install

Open PowerShell (press Start, type `powershell`, press Enter), paste this line and press Enter:

```
irm https://raw.githubusercontent.com/hveide/metaballs/main/install.ps1 | iex
```

It downloads the latest release, installs it for your user account (no administrator
rights), starts the wallpaper and opens the settings window. The wallpaper then starts
by itself whenever you sign in.

- **Update**: run the same line again. Your settings are kept.
- **Settings**: open *Metaballs* from the Start menu, or right-click its icon next to
  the clock (it may be behind the `^` arrow). The same menu has Pause and Quit.
- **Remove**: Settings > Apps > Installed apps > Metaballs > Uninstall.

### Settings

| Tab | What it does |
| --- | --- |
| Looks | Fourteen ready-made combinations. Start here. |
| General | Blob size, blob amount, speed and brightness. These stay as you set them when you pick another look. |
| Camera | Zoom, position, viewing angle, and a slow automatic orbit. Also kept across looks. |
| Video | Bake a seamless MP4, choose a playback mode and see file size and time estimates. |
| Performance | Live frame rate, resolution, GPU and CPU load, battery draw, cost estimates for the Power presets and a button to record a profile. |
| Wallpaper | Start with Windows, pause rules (covered desktop, battery, battery saver), main screen only, which GPU to use, version, update command. |
| Fine-tune row | Every detail of a look: simulation, far layer, renderer, material, colors, pointer interaction, tuning and power. Each tab has presets and sliders. |

In Live mode, changes apply to the wallpaper as you make them.

**Interaction → None** stops pointer effects, camera parallax and the
interaction frame-rate boost. Your parallax setting stays saved for the next
interactive preset. The wallpaper's own motion continues.

### Bake a video

Set up a look, open **Video** and click **Bake and use video**. The first
bake defaults to high quality at 60 fps. **Auto** extends the loop for slow
motion. **Bake parallax** adds a repeating camera movement. For a smaller
file and less decoding work, try **Small** at 24 or 30 fps. You can minimize
Settings while baking. Closing Settings cancels an unfinished bake.

Once the file is ready, Windows plays it without running the live simulation.
Select **Live** to restore interaction. Edits to the look affect the next bake.
See [Video settings, estimates and test results](docs/video.md).

### Record a performance log

In **Performance**, choose **30 s**, **2 min** or **5 min** and click **Record
profile**. Minimize Settings to leave the wallpaper visible. The preview pauses
during recording. The wallpaper saves the log automatically, even if you close
Settings. **Stop and save** ends the run early.

Use **Open log folder** to find the newest `.jsonl` file in
`%APPDATA%\Metaballs\Profiles`. The file contains hardware, settings, timing
and power data. Nothing is uploaded. You decide whether to share it.
See the [laptop test guide](docs/power.md#record-a-profile) for a suggested run.

### Battery

By default, the wallpaper stops drawing when you lock the screen, turn off the
display or enable battery saver. It also skips each monitor covered by a maximized
window or a group of snapped windows.

On battery, the wallpaper runs at up to 20 fps during interaction and up to 15 fps
after eight seconds without interaction. It also limits the resolution of adaptive
presets and lets Windows enlarge the picture on Direct3D 12. Plugging in restores
the usual settings.

- For smoother motion and the usual upscaling filter on battery, clear **Wallpaper
  → Extra savings on battery**. The 20 fps cap still applies.
- To use your regular settings on battery, turn off **Power → Cap at 20 fps on battery**.
- For the lowest cost while still animating, pick **Saver** in Performance.
  **Wallpaper → Pause on battery** stops drawing completely.

**Wallpaper → Plugged-in upscaling** offers three choices.

- **Auto** starts with the cubic filter. On integrated Direct3D 12 GPUs it
  hands off to Windows if adaptive resolution reaches its minimum and GPU
  time stays over budget. **Performance → Upscaling** shows **Windows (auto)**
  when this happens.
- **Cubic** keeps the app's smooth filter even when over budget.
- **Windows** always asks the compositor to stretch the image on compatible
  displays. This saves a full-screen pass. Edges may look slightly different.

Upgrading keeps an existing Windows upscaling opt-in. Other installations
start in Auto. The saved frame rate and render scale stay the same.

See the [measurements and laptop test instructions](docs/power.md).

### If something goes wrong

- The wallpaper restarts itself after a graphics error. If it fails three times in a row
  it stops and shows a message.
- **Copy diagnostics** in the Wallpaper tab puts the version, status and logs on the
  clipboard, ready to paste into a message or an issue.
- Settings, logs and `status.json` are in `%APPDATA%\Metaballs`. The program is in
  `%LOCALAPPDATA%\Programs\Metaballs`.

## Development

`lab/` is a browser preview used to design the looks. `engine/` is the wallpaper itself,
a native port of the lab. `install.ps1` and `tools/release.sh` are the installer and the
release script.

### Releasing

```bash
tools/release.sh --build   # test, build, fill dist/; publishes nothing
tools/release.sh           # the same, then tag v<version> and publish a GitHub release
```

The version is `version` in `engine/Cargo.toml`. `install.ps1` always downloads
`metaballs.exe` and `metaballs.exe.sha256` from the latest release, so publishing a
release is all an update needs. To try an installer change before publishing, serve
`install.ps1` and `dist/` from any web server and set `METABALLS_INSTALL_BASE` to the
`dist` URL before running the script.

### Engine

`engine/` is the wallpaper: Rust and wgpu (Direct3D 12 on Windows,
Vulkan on Linux and, later, Android). It is a port of the lab, not a rewrite of
the ideas: same simulations, same three renderers, same far layer, same
presets. The native renderer uses a faster surface search, different silhouette
antialiasing and a lower resolution for soft backgrounds. Compare the lab and
native versions for appearance and movement. Pixel values can differ, especially
at overlaps. The General and Camera settings exist only in the native version.

| Crate | What it holds |
|---|---|
| `core` | Parameters, presets, simulations, pointer, scene. No GPU or OS code; every platform uses it as is. |
| `render` | The wgpu renderer and the WGSL shaders (`render/src/shaders`). |
| `desktop` | The `metaballs` program: Windows wallpaper host, settings window, snapshot tool. |

Presets live in one place, `lab/src/presets.js`. After changing them, run
`node lab/tools/export-presets.mjs`; it writes `engine/core/assets/presets.json`,
which is compiled into the program.

#### Build

```bash
cd engine
cargo build --release -p metaballs                                  # Linux
cargo build --release -p metaballs --target x86_64-pc-windows-gnu   # Windows .exe (needs mingw-w64)
cargo test -p metaballs-core -p metaballs-render -p metaballs
cargo test -p metaballs gpu_switches -- --ignored  # needs a GPU
```

The Windows program is the single file
`engine/target/x86_64-pc-windows-gnu/release/metaballs.exe`.

#### Run

| Command | What it does |
|---|---|
| `metaballs` | Run as the desktop wallpaper (Windows). Tray icon: Settings, Pause, Quit. |
| `metaballs settings` | Settings window with a live preview. Works on Linux too. |
| `metaballs open` | Start the wallpaper if it is not running, then open settings (the Start menu shortcut). |
| `metaballs install`, `metaballs uninstall [--quiet]` | Register or remove the copy being run. `install.ps1` and Settings > Apps call these. |
| `metaballs window [--battery]` | Test in an ordinary window on Windows. The flag simulates unplugging. |
| `metaballs quit` | Stop the running wallpaper (Windows). |
| `metaballs set [--look id] [--preset cat=id] [--set key=value] [--pause] [--resume] [--reset]` | Change the saved settings; a running wallpaper follows. |
| `metaballs bake [--quality high] [--seconds auto] [--fps 60] [--parallax] [--play]` | Save an MP4 using the current settings. Add `--play` to select it. |
| `metaballs live`, `metaballs set --video` | Switch to Live or resume the selected video. |
| `metaballs snapshot --out f.png [--look id] [--preset cat=id] [--set key=value] [--size WxH] [--advance s] [--bench n] [--battery] [--compositor]` | Render one frame without a window. See [benchmark flags](docs/power.md). |

The settings window writes `config.json` (`%APPDATA%\Metaballs` on Windows,
`~/.config/metaballs` on Linux); the wallpaper notices the change within half a
second. The wallpaper also writes `metaballs.log` (the previous run is kept as
`metaballs.log.1`) and `status.json` (state, frame rate, resolution, GPU time,
CPU, memory, battery) to the same folder: once a second while the settings
window is visible and every five seconds otherwise. A recording keeps
sampling about once a second with Settings minimized or closed. Outside a
recording, the app can sleep for 30 seconds while locked or with the display
off. System messages still wake it.

The camera is not in the shaders. Blobs are spheres, so the scene turns, scales
and shifts their centres before handing them to a renderer (`Camera` in
`core/src/scene.rs`); all three renderers get the same camera for free.

If the wallpaper panics or loses the graphics device it starts a fresh copy of
itself, at most three times in a row. `METABALLS_TEST_CRASH=panic:5` (or
`lost:5`) makes it fail five seconds after starting, to test that.

#### How the Windows host saves power

- Nothing is drawn while the session is locked or disconnected, the display is
  off, battery saver is on (or, as a setting, on battery at all), or it is
  paused from the tray.
- One window scan covers all monitors. The host subtracts visible window rectangles
  from each monitor's work area, so tiling multiple windows also pauses rendering.
- Frames are timed with a high-resolution waitable timer; between frames the
  process sleeps and does not raise the system timer rate.
- Both the wallpaper and settings preview request the low-power GPU by default.
- Raymarch and Slab use a low-resolution HDR pass for the background, glow and
  shadows. Raymarch caches up to three intersections per ray in the general
  search. Compact scenes with up to five blobs can use a fixed-size loop
  and cache all hits. Long rays retain the variable step search.
- Frame timing follows the compositor when the frame period is close to an
  integer multiple of the refresh period. On fast displays with at least
  three refreshes per frame, the app keeps a steady interval and checks
  the display rate twice a second. Other ratios keep the requested cadence.
- The GPU budget in the Power tab can lower the internal resolution further.
  A timestamp query measures one frame roughly once a second on supported GPUs.
- Extra battery savings limit idle frame rate and adaptive pixel count. With a
  normal DXGI window, the compositor stretches the smaller swapchain. The renderer
  can write the finished image straight to it without a separate full-screen pass.
  Vulkan and the optional DirectComposition visual retain the app's upscaler.
- Without a GPU (a VM, some remote sessions) it falls back to 10 fps at a
  much lower resolution and lets Windows stretch the image.

#### Testing

`engine/tools/capture.sh` records deterministic preset videos directly from
the renderer. See the [motion review](docs/motion.md) for before-and-after
measurements, test cases and commands for capturing your own clips.

`engine/tools/headless.sh` runs a command inside a headless KWin, so windows
can be tested without appearing on the desktop. `engine/tools/wine-window.sh`
uses it to run the Windows build's window mode under Wine and print its log and
status (with `METABALLS_BACKEND=vulkan`, because Wine's Direct3D 12 shader
compiler is incomplete).

`engine/tools/settings-shots.sh OUT_DIR tab...` saves a screenshot of the
settings window on each named tab.

To compare a frame with the lab, call `lab.restart(); lab.advance(1.99)` in the
browser console and render the same look with
`metaballs snapshot --advance 1.99 --set resScale=1 --size <canvas size>`.

`vm/` is a command channel into the WinBoat VM. The shared folder cannot be
used for this, because Windows caches its listing. Instead:

```bash
docker exec -d -u 1000:1000 WinBoat python3 /shared/Metaballs/vm/server.py 20.20.20.1 5390
```

then, once, in a PowerShell window inside Windows:

```
iex (irm http://20.20.20.1:5390/runner)
```

After that `vm/run.sh '<PowerShell>'` runs commands in the VM and prints their
output. `vm/lib.ps1` has helpers to fetch the current build into
`C:\MetaballsTest`, take a screenshot and read the wallpaper's status.

#### Not built yet

- Linux wallpaper host. The settings window and preview work on Linux.
- The program is not code-signed.

### Lab

```bash
node lab/serve.mjs
```

Then open http://localhost:5377. To try it on a phone on the same network:

```bash
HOST=0.0.0.0 node lab/serve.mjs
```

No build step and no dependencies: plain ES modules and WebGL2.

#### Using it

The panel has one tab per category. Every tab is a grid of presets with the fine-tuning
sliders for that category underneath. Categories are independent, so any simulation can be
combined with any material, palette and so on.

| Tab | What it sets |
| --- | --- |
| Looks | One preset from every other tab except Power |
| Simulation | How the blobs move |
| Scene | The far layer of massive out-of-focus blobs, and camera parallax |
| Renderer | How the surface is found and drawn |
| Material | Surface shading: wax, metal, porcelain, x-ray rim, glow, jelly... |
| Colors | Blob, background, rim and glow colors |
| Interaction | What the pointer, touch and tilt do |
| Tuning | Speed, blob count, size, how readily blobs merge |
| Power | Frame rate, render scale, quality steps |

Keys: `←` `→` previous/next preset, `↑` `↓` or `1`–`9` switch tab, `R` shuffle, `Space` pause,
`H` hide the panel. **Fill / Phone / Laptop** changes the preview's aspect ratio.
**Copy config** puts the current settings on the clipboard as JSON.

The readout in the top left shows frame rate, GPU time per frame, the share of each second
the GPU is busy, internal resolution and megapixels shaded per second.

#### Simulations

- **Lava lamp** (`sims/lava.js`): each blob has a temperature; hot rises, cool sinks, with
  hysteresis so blobs travel the whole height. Optional pool along the bottom.
- **Drift** (`sims/drift.js`): sum-of-sines paths. Stateless and the cheapest.
- **Curl flow** (`sims/flow.js`): blobs carried by a divergence-free flow field.
- **Cluster** (`sims/cluster.js`): satellites orbiting a core, one object mid-screen.
- **Particle fluid** (`sims/fluid.js`): a few hundred particles with surface tension and
  viscosity; blobs form and split on their own. Needs the splat renderer.

#### Scene

Two layers make the depth. The small blobs from the simulation are in focus in front.
Behind them, one to three massive blobs (`sims/backdrop.js`) drift at about a quarter of
the speed, drawn out of focus and faded toward the background colour. When the view moves
(pointer on a desktop, tilt on a phone) the far layer lags behind the near one.

Nothing is actually blurred. The far blobs are drawn in the background shader
(`farLayer` in `render/glsl.js`) as a smooth union of discs with a wide soft edge, shaded
with a flattened normal and softened lights. That is what a defocused sphere looks like,
and it costs a few operations per pixel with no extra render pass, so every renderer gets
it for free.

#### Renderers

- **Raymarch** (`render/raymarch.js`): true 3D. Sphere-traced smooth union with perspective,
  so blobs pass in front of each other. Most expensive.
- **Slab** (`render/slab.js`): all centers on one plane; the surface height per pixel is
  solved directly with a few Newton steps. Real normals at about half the raymarch cost.
- **Splat** (`render/splat.js`): one soft sprite per blob into a small field texture, then a
  shading pass. Cost follows blob area, so it copes with hundreds of particles.

Shaders are GLSL ES 3.00, so they run unchanged on WebGL2 and OpenGL ES 3 (Android).
The simulations have no DOM or WebGL dependencies.

#### Power

Built in from the start:

- Frame rate is capped (15–60 fps) and averages the requested rate on any display refresh.
- Rendering happens at a fraction of screen resolution and is scaled up by the compositor.
- Nothing runs while the page is hidden or paused.
- With a frame-rate cap below 45 fps the loop sleeps on a timer between frames.
- Optional: lower the render scale automatically when the GPU exceeds a busy-time budget,
  and cap at 20 fps while on battery.
- The GL context asks for the low-power GPU, with no MSAA, depth, stencil or alpha.
- Themes marked "(black)" use a pure black background, which costs least on OLED.

#### Checking motion without a browser

```bash
node lab/tools/simtest.mjs lamp
```

Runs a Simulation preset for four simulated minutes and reports mean speed, jitter,
vertical travel, how spread out the blobs stay, and step cost. Arguments: preset id,
half-extents x and y (`1 2.2` is a phone in portrait), and a JSON object of parameter
overrides.

```bash
node lab/tools/backtest.mjs
```

Does the same for the far layer: drift speed, time on screen and how often the giants
merge, for every Scene preset in landscape and portrait.
