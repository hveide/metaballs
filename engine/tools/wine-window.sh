#!/bin/sh
# Smoke test of the Windows build without Windows: runs `metaballs.exe window`
# under Wine inside a headless KWin for a few seconds and prints its log and
# status. Wine's Direct3D 12 cannot compile the shaders, so Vulkan is forced.
#   tools/wine-window.sh [seconds] [--battery]
mode=
if [ "$2" = "--battery" ]; then mode=--battery; fi
here=$(dirname "$(readlink -f "$0")")
work=${XDG_CACHE_HOME:-$HOME/.cache}/metaballs-wine
mkdir -p "$work/home"
cat > "$work/run.sh" <<INNER
#!/bin/sh
export WINEPREFIX=$work/prefix WINEDEBUG=-all WINEDLLOVERRIDES="mscoree=;mshtml=" METABALLS_HOME=$work/home METABALLS_BACKEND=vulkan
unset WAYLAND_DISPLAY
timeout ${1:-12} wine $here/../target/x86_64-pc-windows-gnu/release/metaballs.exe window $mode > $work/out.txt 2>&1
INNER
chmod +x "$work/run.sh"
rm -f "$work/home/status.json"
"$here/headless.sh" "$work/run.sh" > /dev/null 2>&1
cat "$work/home/metaballs.log"; echo; cat "$work/home/status.json"; echo
