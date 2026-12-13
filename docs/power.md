# Metaballs on a Windows laptop

## Record a profile

Install or update from PowerShell.

```powershell
irm https://raw.githubusercontent.com/hveide/metaballs/main/install.ps1 | iex
```

Open **Metaballs** from Start. On the **Performance** tab, choose **2 min**
and click **Record profile**. The preview pauses automatically. Minimize
Settings, then try this on battery with the same look throughout.

1. Leave the desktop visible and the mouse still for 40 seconds.
2. Move the pointer across the wallpaper for 15 seconds.
3. Maximize a window for 25 seconds to test the coverage pause.
4. Restore the window and leave the desktop visible until recording ends.

You can also repeat on AC or with **Extra savings on battery** disabled.
Use the same brightness, display refresh rate and open applications to make
the results easier to compare. Windows battery saver or **Pause on battery**
can suspend drawing throughout a run. The state in the log will show this.

Return to **Performance** and click **Open log folder**. Share the newest
`metaballs-*.jsonl` from `%APPDATA%\Metaballs\Profiles`. **Copy file path**
copies the path for a file picker. Recordings stay on the computer until you
share or delete them. The wallpaper continues logging if Settings closes.
**Stop and save** finishes early. Quit the wallpaper before changing builds.

### Contents of the log

Each line is one JSON record. The header includes an epoch timestamp, build,
CPU, RAM, Windows version, active GPU and driver, display modes, timer support,
the Metaballs configuration and an ordered list of column names for each
numeric array. Raw input positions, screenshots and other window titles
are excluded.

Since 1.2.2, the header's `configuration` includes the full parameter set,
preset selections, app switches, **Start with Windows**, the renderer in
use and tuning values after applying General multipliers. Settings flushes
pending edits before a recording request. Each applied change adds a new
configuration in `events[].change.configuration`. A completed file also
includes `summary.finalConfiguration` on its last line. The Windows startup
setting is a boolean, so the registered program path stays private.

From 1.2.3, `configuration.interactionEnabled` reports whether any interaction
effect is enabled. Choose **Interaction → None** and move the cursor across
the desktop. The `interacting` and `desktopInputChanged` columns should both
stay zero after the change. The camera should stop tracking the cursor even
when Scene parallax is nonzero. Select Push again to check that it responds.

- `ticks` measures wall-clock intervals, requested cadence, wake lateness,
  simulated time, time spent in the host, display period and interaction state.
  In 1.2.2 and later, `desktopInputChanged` distinguishes a new pointer update
  from the eight-second interaction window. `waited` indicates that the host
  performed an OS wait before this loop. `messagePumpUs` times the final
  Windows message dispatch before a frame. Use the header's column names to
  read each version. The reported refresh period can be cached for 0.5 s.
- `outputs` measures each attempted frame on each screen. It includes the
  resolution, blob counts, acquisition, simulation, submission, presentation,
  blocking waits and surface failures.
- `queries` uses nonblocking GPU timestamps where available. Each row points
  back to its source frame and screen. The first pass is the background or
  splat field including its mip chain. The second shades the surface. The last
  upscales the image and is zero for direct output. The total includes gaps
  between passes. Extra probes run roughly five times a second without
  increasing the frequency of GPU budget adjustments.
- `polls` measures the host's periodic checks. `events` records changes to
  settings, power, displays and pause state.
- `telemetry` includes the current process counters, memory, CPU frequency,
  desktop-wide compositor counters and battery readings when available.
  `settingsOpen` includes minimized windows. From 1.2.2, `settingsMinimized`
  reports the minimized state separately.
  The first sample provides a baseline and can include pre-recording activity.
  Battery power includes the entire laptop. Desktop counters include other
  applications. Missing readings can be null.
- The final record summarizes frame intervals, CPU wall time and sampled GPU
  time, including the median, 95th and 99th percentiles and maximum.
  Completed lines remain readable if the program exits unexpectedly.

## Compare Video and Live

In 1.3.0, `configuration.wallpaperMode` records the selected mode. A saved
clip includes its duration, frame rate, quality, resolution, baked parallax,
file size and elapsed bake time. The file path stays local.

During playback, `telemetry.video` reports the presentation path, frames,
loops and waits for the decoder queue. The waits include startup. Look at
their change over time. `videoError` reports a fallback to Live. The output
timings cover the host's presentation work. The asynchronous decoder runs
outside the live renderer and its GPU timestamp queries. A missing GPU timer
does not mean zero power use.

Compare the same look on battery, at fixed display brightness and refresh
rate, with Settings minimized. Try Live with Interaction set to None, then
a [baked video](video.md) at a similar cadence. Compare whole-laptop
discharge rates over several minutes and include a paused baseline.

## Compare upscaling on AC

Use the same look, settings and desktop activity for both recordings. Under
**Wallpaper → Plugged-in upscaling**, choose **Cubic** for the first run and
**Windows** for the second. **Performance → Upscaling** reports the filter
actually used. With Windows scaling, the swapchain uses the internal render
size and the app's upscale timestamp is zero. Windows still has to composite
the frame. The option applies to Direct3D 12 window swapchains and does not
change battery settings. Vulkan and DirectComposition keep the app's filter.

Switch back to **Auto** to let an integrated GPU use Windows scaling as a
fallback. Each monitor switches independently after two consecutive hardware
samples more than 10% over budget at the minimum adaptive scale. These
samples run roughly one second apart even during profiling. The test uses
the sustained frame rate to avoid switching for a short interaction boost.
The choice holds until a change to the workload, display or scaling policy.
Check `telemetry.screens[].adaptiveUpscalingActive` for the automatic switch.

## Quick check

To preview the executable without installing it, open PowerShell in its
folder and run

```powershell
.\metaballs.exe window --battery
```

This simulates battery power in a normal window. Maximize it, move the pointer
over the blobs, then leave it still for ten seconds. With the default settings
you should see 20 fps during interaction and 15 fps once idle. It uses the saved
pause rules, so turn off **Pause on battery** for this test. Close the test
window before running the wallpaper. A running copy of the wallpaper shares
the same status file.

For a real desktop test, quit the previous copy from the tray, then run
`.\metaballs.exe open`. This starts the local wallpaper and opens settings.
The existing installation and startup shortcut stay in place.

1. In **Performance**, check the GPU name. On a hybrid laptop with **Use the
   low-power GPU** enabled, expect the integrated GPU when available.
2. On battery with **Balanced**, check the resolution. A 1920×1080 display at
   100% should report 800×450 or less. With Direct3D 12, look for **Windows
   compositor** under Upscaling. Check the edges of overlapping blobs, the
   size of the picture and whether it fills the whole desktop.
3. Alternate between plugged in and unplugged. The usual resolution and
   frame rate should return on AC. Turn **Wallpaper → Extra savings on
   battery** off to compare at the original 20 fps battery cap and upscaling.
4. Cover the desktop with one maximized window, then with two snapped
   windows. With coverage pausing enabled, the frame counter should stop
   in both cases. Uncover the desktop to resume.

For a battery comparison, close settings to remove its live preview, keep panel
brightness, refresh rate and other applications steady, and compare several
minutes per mode. Include a paused run. Use a small PowerShell window to read
the status without covering the desktop.

```powershell
Get-Content "$env:APPDATA\Metaballs\status.json" -Raw | ConvertFrom-Json | Format-List
```

`drawWatts` covers the **whole computer** and may be absent. `gpuMs` is the
wallpaper's last measured frame time. While paused, verify `state` and that
`screens[].frames` stays constant. A previous frame time can remain visible.

## Linux measurements

The baseline was the working tree before this pass with the same timing
instrumentation as the optimized build. Each column gives the median of five
runs of 1,536 frames on a Radeon RX 9070 with RADV Vulkan. Each run used
60 warm-up frames, GPU timestamps and the same scene at 23.1 seconds.
Run order alternated. Timings are in milliseconds per frame, lower is better.

| Look | Before | Optimized, same resolution | Optimized, battery | Battery reduction per frame |
|---|---:|---:|---:|---:|
| Lava lamp | 0.237 | 0.133 | 0.076 | 68% |
| Mercury | 0.223 | 0.116 | 0.061 | 73% |
| Porcelain | 0.267 | 0.156 | 0.106 | 60% |
| Plasma | 0.088 | 0.081 | 0.032 | 64% |
| Deep sea | 0.115 | 0.115 | 0.060 | 48% |
| Ink | 0.223 | 0.121 | 0.064 | 71% |

The first two columns use Balanced at 1920×1080, rendering at 960×540 with
the app's cubic upscaler. The battery column renders at 800×450, including
tone mapping and dithering, and ends where Windows takes over. The test
excludes Windows composition, presentation and frame pacing. It measures
a repeated frame on a desktop GPU. Laptop clock speeds and power draw can
differ substantially. The idle rate change from 20 to 15 fps also removes
one in four frame submissions.

### Repeating the benchmark

```bash
cd engine
cargo build --release -p metaballs
target/release/metaballs snapshot --look lamp --size 1920x1080 --advance 23.1 --bench 1536 --out target/normal.png
target/release/metaballs snapshot --look lamp --size 1920x1080 --advance 23.1 --bench 1536 --battery --out target/battery.png
```

`--battery` uses the default battery policy, including compositor-sized
output. `--compositor` alone tests direct presentation without changing the
render scale. The PNG is the buffer handed to the compositor. `bench` reports
elapsed time per frame for the batch. `GPU median` reports sampled GPU time
when supported. Neither number includes PNG encoding.

`cargo test -p metaballs gpu_switches -- --ignored` exercises all looks on one
GPU view and switches between the direct and upscaled paths.
`tools/wine-window.sh 19 --battery` exercises the Windows host on Linux using
Vulkan. In this test, startup while paused submitted zero frames, resuming
reached 20 fps, the idle rate settled at 15 fps, and pausing stopped frame
submissions. The native DXGI scaling path still needs checking on Windows.
