#!/bin/sh
# Tries the UI with made-up chats (serpents-demo --walk), once with all optional
# features, once without, and once from the linking on, on a screen of its own
# that nobody sees. Needs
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
export WAYLAND_DISPLAY=kit-walk GDK_BACKEND=wayland XDG_CONFIG_HOME="$dir/config" LANG=en_US.UTF-8 GTK_A11Y=none
unset LC_ALL LANGUAGE
[ -n "$pictures" ] && all="$pictures/all" plain="$pictures/plain" link="$pictures/link" || all= plain= link=
DEMO_DATA_DIR="$dir/all" ${all:+env DEMO_PICTURES="$all"} timeout 100 "$demo" --walk > "$dir/all.log" 2>&1 &
first=$!
DEMO_DATA_DIR="$dir/plain" ${plain:+env DEMO_PICTURES="$plain"} timeout 100 "$demo" --walk --plain > "$dir/plain.log" 2>&1 &
second=$!
# This one with coloured icons.
mkdir -p "$dir/link"
echo '{"theme": "builtin:vivid"}' > "$dir/link/appearance.json"
DEMO_DATA_DIR="$dir/link" ${link:+env DEMO_PICTURES="$link"} timeout 100 "$demo" --walk --link > "$dir/link.log" 2>&1 &
third=$!
result=0
wait $first || result=1
wait $second || result=1
wait $third || result=1
kill $screen
exit $result
X
result=0
env -u DISPLAY -u WAYLAND_DISPLAY XDG_RUNTIME_DIR="$dir/run" dbus-run-session --config-file="$dir/bus.conf" -- sh "$dir/inside.sh" "$demo" "$dir" "${1:-}" || result=1
for run in all plain link; do echo "== $run"; cat "$dir/$run.log"; done
exit $result
