# Video mode

Choose your look, camera and motion settings. Open **Video**, check the
duration and estimated size, then click **Bake and use video**. If the
wallpaper is stopped, click **Start** to see it. Live remains the default
on upgrade. No bake runs until you ask for one.

**High** is the default for new bakes. It renders at the main display's
physical resolution up to 3840 pixels on the long side and 8.29 megapixels.
This ignores any reduction made by Live's adaptive resolution, DPI limit or
battery policy. All presets preserve the chosen simulation, seed, speed,
zoom, camera, materials, lighting, background and composition.

| Quality | Long side | Raymarch steps | Splat field |
|---|---:|---:|---:|
| High | Native, up to 3840 px | 64 | 100% |
| Balanced | Up to 1920 px | 48 | 75% |
| Small | Up to 1280 px | 32 | 50% |

Frame rate is independent of quality. Choose 60 fps for smooth motion or
24–30 fps for lower decode cost. Small at 15 fps is the lightest preset.
The optional **Bake parallax** slider controls a smooth elliptical camera
path. Playback ignores the pointer, even if the live look has Push enabled.

## Loop length and motion

Auto aims for about 60 seconds of simulation at the selected speed. Drift
also considers the rate of its waves. Auto rounds up to 15-second increments
and stays between 1 and 10 minutes. For example, Mercury at 0.8 speed and a
0.2× speed multiplier runs at 0.16×. Auto gives it 375 seconds, or 6 min 15 s.
The **Custom** slider covers 5 seconds to 10 minutes.

The renderer advances at a fixed time step. Fluid scenes get a short warm-up.
The baker matches moving blobs using position, depth, radius and heat across
an overlap. It blends their 3D paths with a quintic curve before shading, so
the result has one set of surfaces and reflections. Those paths can differ
from a live run near the join. The last two samples and the first sample
come from consecutive steps of the same trajectory. The camera makes one
periodic orbit if enabled. There is no repeated endpoint frame, reverse
playback or image dissolve.

## Estimates and measurements

The panel estimates decimal MB as Mbps × seconds ÷ 8. A first Windows bake
uses the H.264 encoder target, which depends on frame size, frame rate and
quality. Actual bitrate can be lower or higher. Linux uses the measured
average bitrate of the closest reference preset, scaled by pixel count and
frame rate. For a previous bake with matching dimensions, frame rate and
quality, the panel uses its actual bytes and elapsed time per frame.
Changing the scene can still change compressibility and render time.

The first time estimate scales measured render and encode time by pixel
count and frame count. During the bake, the remaining time updates from
actual frame progress. These estimates require no separate sample bake.

### Linux reference runs

Mercury at zoom 1.7, speed multiplier 0.2, seed 1 and baked parallax on a
2560×1600 target. Measurements include simulation, Vulkan rendering on a
Radeon RX 9070 and FFmpeg H.264 encoding on a Ryzen 7 5700X. File sizes
exclude the still preview. The Linux backend uses constant quality. Windows
uses its own encoder, so Windows file sizes and bake times will differ.

| Quality | Dimensions | FPS | Length | Frames | Bake time | MP4 |
|---|---:|---:|---:|---:|---:|---:|
| High | 2560×1600 | 60 | 30 s | 1,800 | 30.3 s | 16.3 MB |
| High | 2560×1600 | 30 | 30 s | 900 | 13.9 s | 14.3 MB |
| Balanced | 1920×1200 | 30 | 30 s | 900 | 7.8 s | 4.5 MB |
| Small | 1280×800 | 30 | 30 s | 900 | 4.0 s | 1.4 MB |
| Balanced | 1920×1200 | 30 | 6 min 15 s | 11,250 | 119.6 s | 49.7 MB |
| Small | 1280×800 | 30 | 6 min 15 s | 11,250 | 60.8 s | 15.1 MB |

## Playback and storage

Windows uses Media Foundation for H.264 encoding and decoding. The normal
Windows build needs no separate FFmpeg installation. On Windows N, install
the Media Feature Pack if the encoder is unavailable. Try Balanced or a lower
frame rate if the installed encoder cannot handle the requested dimensions.

One reader feeds all visible displays. A four-frame queue lets the reader
seek back to the start while the last frames are still being shown. The
Direct3D 11 path requests accelerated decoding and copies compatible GPU
textures directly to the display surfaces. **Performance → Playback** shows
DXGI when the decoder supplies GPU textures, or CPU copy for a system-memory
fallback. The label describes how frames reach the display. Decoder and
compositor power still depend on the laptop.

The video fills each screen with a centered crop. The usual pause and
coverage rules apply. When all screens are hidden the queue fills and
further decoding stops. On battery, the normal 20 fps cap and the 15 fps
extra-savings cap slow playback to reduce decoding work. Disable the battery
cap to use the file's original playback speed. A longer file takes more time
and disk space to bake but does not increase the number of frames held in
the playback queue.

The **Video** tab shows a still from the selected MP4 to avoid running a
second decoder. Other looks can be edited without changing the saved video.
Switch between **Live** and **Video** without rebaking. A new successful bake
selects a new file. Cancellation leaves the previous selection intact.
If playback fails, the host returns to live drawing and reports the error.

Use **Open videos folder** or **Copy MP4 path**. Videos and still previews
are stored under `%LOCALAPPDATA%\Metaballs\Videos`. To free space, remove
older MP4s and their matching PNG previews. Each bake gets a unique name.
Nothing is uploaded.

## Command line

These examples use the current settings unless overridden. The first saves
a file and prints its path. The second also selects it for playback. The
override flags only affect the bake. The last two commands switch modes.

```powershell
.\metaballs.exe bake --look mercury --quality high --seconds auto --fps 60 --parallax
.\metaballs.exe bake --quality balanced --seconds 120 --fps 30 --no-parallax --play
.\metaballs.exe live
.\metaballs.exe set --video
```

Use `--size 2560x1600` to specify the target before the quality cap.
The Linux development build uses FFmpeg with libx264 and supports baking
without a window. The desktop wallpaper player is Windows-only.
