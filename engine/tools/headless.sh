#!/bin/sh
# Run a command inside a headless KWin (virtual output, its own D-Bus session),
# so windows can be tested without appearing on the real desktop.
#   tools/headless.sh [WIDTHxHEIGHT] command...
size=1280x800
case "$1" in *x*) size=$1; shift ;; esac
exec dbus-run-session -- kwin_wayland --virtual --width "${size%x*}" --height "${size#*x}" \
  --xwayland --no-lockscreen --socket "metaballs-test-$$" --exit-with-session "$*"
