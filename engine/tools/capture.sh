#!/usr/bin/env bash
# Capture the actual GPU renderer without a desktop, real-time clock or cursor.
#   tools/capture.sh lamp out.mp4
#   SIZE=800x450 FPS=15 SECONDS_TO_RECORD=36 tools/capture.sh deep out.mp4 --direct
#   tools/capture.sh xray out.mp4 --pointer --preset camera=orbit
set -euo pipefail
if (( $# < 2 )); then echo 'usage: capture.sh LOOK OUT.mp4 [capture options]' >&2; exit 2; fi
look=$1
out=$(realpath -m "$2")
shift 2
cd "$(dirname "$(readlink -f "$0")")/.."
size=${SIZE:-1280x720}
fps=${FPS:-30}
duration=${SECONDS_TO_RECORD:-12}
if [[ ! $size =~ ^[0-9]+x[0-9]+$ || ! $fps =~ ^[1-9][0-9]*$ || ! $duration =~ ^[1-9][0-9]*$ ]]; then
    echo 'expected SIZE=WIDTHxHEIGHT and positive integer FPS and SECONDS_TO_RECORD' >&2
    exit 2
fi
cargo build --locked --release -p metaballs --example capture
"${CARGO_TARGET_DIR:-target}/release/examples/capture" "$look" "${size%x*}" "${size#*x}" "$fps" "$((fps * duration))" "$@" |
    ffmpeg -hide_banner -loglevel error -nostdin -n -f rawvideo -pixel_format rgba -video_size "$size" -framerate "$fps" -i - \
        -an -vf 'scale=out_color_matrix=bt709:out_range=tv,format=yuv420p' -colorspace bt709 -color_trc bt709 -color_primaries bt709 \
        -c:v libx264 -preset fast -crf 13 -movflags +faststart "$out"
