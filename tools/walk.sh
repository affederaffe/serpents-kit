#!/bin/sh
# Tries the UI with made-up chats (serpents-demo --walk), once with all optional
# features, once without, once from the linking on, once closing it during a call, and
# once only scrolling in a long chat with a made-up touchpad, on a screen of its own
# that nobody sees; its camera, microphone and shared screen are made up. Needs
# mutter and dbus. With a folder as argument, pictures of it are saved there.
set -eu
cd "$(dirname "$0")/.."
cargo build -p serpents-demo ${CARGOFLAGS:-}
demo=${CARGO_TARGET_DIR:-target}/debug/serpents-demo
dir=$(mktemp -d)
trap 'rm -r "${dir:?}"' EXIT
mkdir -m 700 "$dir/run"
mkdir -p "$dir/config/gtk-4.0"
printf '[Settings]\ngtk-enable-animations=0\n' > "$dir/config/gtk-4.0/settings.ini"
# A session bus that starts nothing: no dialogs or notifications outside.
cat > "$dir/bus.conf" <<X
<busconfig>
  <type>session</type>
  <listen>unix:dir=$dir/run</listen>
  <policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy>
</busconfig>
X
cat > "$dir/inside.sh" <<'X'
#!/bin/sh
demo=$1 dir=$2 pictures=$3
mutter --headless --wayland --no-x11 --wayland-display kit-walk --virtual-monitor 1300x900 2> "$dir/mutter.log" &
screen=$!
for _ in $(seq 50); do [ -S "$XDG_RUNTIME_DIR/kit-walk" ] && break; sleep 0.1; done
export SERPENTS_CAMERA="videotestsrc is-live=true pattern=smpte"
export SERPENTS_SCREEN="videotestsrc is-live=true pattern=ball num-buffers=120"
export SERPENTS_MICROPHONE="audiotestsrc is-live=true wave=red-noise volume=0.2"
# What GTK's own dialogs remember is kept nowhere.
export GSETTINGS_BACKEND=memory
export WAYLAND_DISPLAY=kit-walk GDK_BACKEND=wayland XDG_CONFIG_HOME="$dir/config" LANG=en_US.UTF-8 GTK_A11Y=none
unset LC_ALL LANGUAGE
[ -n "$pictures" ] && all="$pictures/all" plain="$pictures/plain" link="$pictures/link" || all= plain= link=
DEMO_DATA_DIR="$dir/all" ${all:+env DEMO_PICTURES="$all"} timeout 230 "$demo" --walk > "$dir/all.log" 2>&1 &
first=$!
DEMO_DATA_DIR="$dir/plain" ${plain:+env DEMO_PICTURES="$plain"} timeout 230 "$demo" --walk --plain > "$dir/plain.log" 2>&1 &
second=$!
# This one with coloured icons.
mkdir -p "$dir/link"
echo '{"theme": "builtin:vivid"}' > "$dir/link/appearance.json"
DEMO_DATA_DIR="$dir/link" ${link:+env DEMO_PICTURES="$link"} timeout 230 "$demo" --walk --link > "$dir/link.log" 2>&1 &
third=$!
result=0
DEMO_DATA_DIR="$dir/end" timeout 60 "$demo" --walk --end > "$dir/end.log" 2>&1 &
fourth=$!
wait $fourth || { echo "FAILED  ended with $?" >> "$dir/end.log"; result=1; }
wait $first || result=1
wait $second || result=1
wait $third || result=1
kill $screen
exit $result
X
# The pointer has to be on its window: on a screen with nothing else.
sed -n '1,/^unset LC_ALL/p' "$dir/inside.sh" > "$dir/alone.sh"
cat >> "$dir/alone.sh" <<'X'
result=0
DEMO_DATA_DIR="$dir/fling" timeout 100 "$demo" --walk --fling > "$dir/fling.log" 2>&1 || result=1
kill $screen
exit $result
X
mkdir -m 700 "$dir/run2"
sed "s#$dir/run<#$dir/run2<#" "$dir/bus.conf" > "$dir/bus2.conf"
env -u DISPLAY -u WAYLAND_DISPLAY XDG_RUNTIME_DIR="$dir/run2" dbus-run-session --config-file="$dir/bus2.conf" -- sh "$dir/alone.sh" "$demo" "$dir" "" &
fling=$!
result=0
env -u DISPLAY -u WAYLAND_DISPLAY XDG_RUNTIME_DIR="$dir/run" dbus-run-session --config-file="$dir/bus.conf" -- sh "$dir/inside.sh" "$demo" "$dir" "${1:-}" || result=1
wait $fling || result=1
for run in all plain link end fling; do echo "== $run"; cat "$dir/$run.log"; done
exit $result
