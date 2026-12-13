#!/bin/sh
# Screenshots of the settings window's tabs, taken in a headless KWin.
#   tools/settings-shots.sh OUT_DIR tab...
# A made-up status.json stands in for a running wallpaper, so the Performance
# tab has something to show.
here=$(dirname "$(readlink -f "$0")")
out=$(readlink -f "$1"); shift
home=${XDG_CACHE_HOME:-$HOME/.cache}/metaballs-shots
mkdir -p "$out" "$home"
cat > "$home/run.sh" <<INNER
#!/bin/sh
export METABALLS_HOME=$home
for tab in $*; do
  i=0
  ( while [ \$i -lt 6 ]; do
      i=\$((i+1))
      printf '{"version":"1.2.3","sampleSeconds":1,"state":"running","fps":30,"actualFps":%s,"cpuPercent":%s,"memMb":112.4,"uptime":%s,"gpu":"Example GPU (Dx12, IntegratedGpu)","software":false,"onBattery":true,"batteryPercent":78,"drawWatts":11.3,"screens":[{"size":[2560,1600],"internal":[1024,640],"scale":1.0,"dpiScale":1.5,"gpuMs":%s,"covered":false,"frames":10}]}' "29.\$i" "1.\$i" "\$i" "0.6\$i" > $home/status.json
      sleep 1
    done ) &
  METABALLS_TAB=\$tab $here/../target/debug/metaballs settings > $home/out.txt 2>&1 &
  pid=\$!
  sleep 5
  spectacle -b -n -f -o $out/\$tab.png > /dev/null 2>&1
  kill \$pid; wait
done
INNER
chmod +x "$home/run.sh"
rm -f "$home/config.json"
"$here/headless.sh" 1280x800 "$home/run.sh" > /dev/null 2>&1
ls "$out"
