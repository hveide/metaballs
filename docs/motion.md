# Metaballs motion review

The visual review compares the published 1.2.0 build with the local 1.2.1
candidate. Both used the same seeded presets. The captures use the Rust
simulation and wgpu renderer on a Radeon RX 9070 under Linux with Vulkan.
The camera, pointer, timestep and resolution are reproducible.

## What to look for

| Comparison video | Look | Finding and change |
|---|---|---|
| 0–6 s | Deep sea | A very short first update flung particles to the edges. The simulation now settles the initial overlaps and clears their impulses before the first visible frame. |
| 6–12 s | Molten | The same solver produced a burst after a small time step. Contact correction now scales down for steps under 1/120 s, and the velocity calculation preserves the incoming motion. |
| 12–18 s | X-ray | After the pointer left, its shrinking droplet could turn into a crescent or disappear. The search now takes larger steps in the empty distance between blobs while retaining fine steps near the small droplet. |
| 18–24 s | Aurora pearl | The iridescent edge sparkled on the low-resolution direct output. Shading now uses the local blob radius and pixel footprint to estimate the visible normal near the edge. |
| 24–30 s | Mercury | The same change smooths the thin reflective outline. The rim is slightly softer. There is no temporal blending or extra blur pass. |
| 30–36 s | Deep sea | At steep camera angles, near particles saturated a 16-bit floating-point texture. The depth weights now share an exponent offset, with reduced sharpness only when the range is too wide. This pair uses the same settled fluid on both sides to isolate the depth fix. |

The comparison uses actual consecutive frames, slowed by holding frames.
Crops use nearest-neighbor enlargement to expose individual pixels.

## Measurements

The matched runs contain **30,040 source frames** across both builds, excluding
reference and steep-camera tests. Each build contributed the following.

| Run | Looks | Sequence | Frames per build |
|---|---:|---|---:|
| Battery | 14 | 36 s at 15 fps, direct 800×450 | 7,560 |
| Balanced | 14 | 12 s at 30 fps, 640×360 upscaled to 1280×720, after 12 s of simulation | 5,040 |
| Pointer | 7 | 16 s at 20 fps, direct 800×450, two sweeps with exits | 2,240 |
| Short startup step | 2 | 6 s at 15 fps, initial step of 0.1 ms | 180 |

The pixel checks use uncompressed RGBA frames before video encoding. In the
startup stress test, the mean absolute RGB change between the first two frames
fell from **33.52 to 0.74** levels in Deep sea and **24.61 to 0.45** in Molten
on a scale of 0 to 255. The tiny first step is a deliberately difficult case.
At a regular 15 fps the initial changes also fell, from 4.60 to 1.30 and from
2.93 to 0.77 respectively. Settling costs 16 simulation substeps per reset
and changes the fluid's subsequent path.

At 13.50 s in the X-ray pointer run, frame 270 lost most of its ring.
A reference render using smaller steps, six refinement iterations and a
768-step search showed a full circle. In the original render, 24 pixels in
that frame differed by over 64 levels in at least one channel. With the new
search alone, the largest difference was one level. The final shading change
also softens the rim.

To locate shimmer, the scan counted a pixel when one channel was more than
22 levels above or below all four direct neighbors and also above or below
both adjacent frames by more than 22 levels at the same location. Counts
include legitimate highlights, so this is a screening measure. The comparison
reel shows the difference in motion.

| Battery clip | Original isolated transients | Corrected |
|---|---:|---:|
| Aurora pearl | 115,802 | 9,119 |
| Mercury | 37,446 | 184 |
| Gold | 20,756 | 697 |
| Ink | 3,727 | 375 |
| Ruby glass | 24,675 | 28 |
| Lava lamp | 13,458 | 6 |
| Sunset wax | 2,041 | 4 |
| X-ray | 1,585 | 6 |
| Porcelain | 150 | 140 |

Plasma, Slime and Pastel gel use the slab renderer. The tests found no
reproducible defect requiring a shader change there. Fast motion and small
specular highlights can still generate individual high-contrast transitions.

The extreme-angle diagnostic counted pixels above 65,000 in the depth
channel. At 0.5× zoom with −45° yaw, the count peaked at 7,191 in one frame,
and at +45° yaw with 30° pitch it reached 2,827. Repeating the six camera
configurations after the fix found zero over-range pixels. Standard front
and angled views were already inside the limit.

## Cost and limits

A local GPU timestamp check used five alternating runs of 1,536 frames per
version and look, the battery path at 800×450 and 23.1 s of simulated time.
The change in median GPU time ranged from −0.007 to +0.003 ms per frame for
Lava lamp, Aurora pearl, Mercury, Gold, Porcelain and X-ray. This measures
rendering on a desktop GPU. It does not measure Windows frame presentation,
panel scaling or laptop power use. The Windows build was smoke-tested in
Wine using Vulkan. Native Direct3D and live display pacing still need a Windows run.

## Reproduce the clips

From the engine folder, with FFmpeg and libx264 installed, choose a new output
filename for each capture. The script refuses to overwrite a file.

```bash
tools/capture.sh mercury mercury.mp4 --start 360
SIZE=800x450 FPS=15 SECONDS_TO_RECORD=36 tools/capture.sh pearl pearl.mp4 --direct
SIZE=800x450 FPS=20 SECONDS_TO_RECORD=16 tools/capture.sh xray pointer.mp4 --direct --pointer
SIZE=800x450 FPS=15 SECONDS_TO_RECORD=6 tools/capture.sh deep cold.mp4 --direct --first-dt 0.0001
```

The example writes raw RGBA8 to standard output for automated frame checks.
`--start` skips a number of simulation frames. `--direct` uses the requested
size as the presentation buffer. The simulated pointer never reads the desktop.
