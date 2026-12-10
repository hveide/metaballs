#!/bin/sh
# Run PowerShell in the WinBoat VM through the command channel (see runner.ps1).
#   vm/run.sh 'Get-Process | select -first 3'      or      vm/run.sh < script.ps1
# Prints the output; waits up to VM_TIMEOUT seconds (default 60).
dir=$(dirname "$(readlink -f "$0")")
name="c$(date +%s%N)"
if [ $# -gt 0 ]; then printf '%s\n' "$*" > "$dir/in/$name.tmp"; else cat > "$dir/in/$name.tmp"; fi
mv "$dir/in/$name.tmp" "$dir/in/$name.ps1"
i=0; limit=$(( ${VM_TIMEOUT:-60} * 5 ))
while [ ! -e "$dir/out/$name.done" ]; do
  i=$((i + 1)); [ $i -gt $limit ] && { echo "vm/run.sh: timed out (is the runner started in the VM?)" >&2; exit 124; }
  sleep 0.2
done
cat "$dir/out/$name.txt" 2>/dev/null | tr -d '\r' | sed '1s/^\xEF\xBB\xBF//'
rm -f "$dir/out/$name.done" "$dir/out/$name.txt"
