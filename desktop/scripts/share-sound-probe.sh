#!/usr/bin/env bash
# Checks what a share's sound captures on Linux, on a private PipeWire with a null sink: a real daemon and session manager,
# no sound card, and nothing of the desktop's own. Needs pipewire, wireplumber and pw-cli. Usage: share-sound-probe.sh [probe binary]
set -euo pipefail
cd "$(dirname "$0")/.."
probe=${1:-target/debug/examples/share_sound_probe}
[ -x "$probe" ] || { echo "build it first: cargo build --example share_sound_probe" >&2; exit 2; }
run=$(mktemp -d)
export XDG_RUNTIME_DIR=$run/run XDG_STATE_HOME=$run/state XDG_CONFIG_HOME=$run/config PIPEWIRE_RUNTIME_DIR=$run/run
unset PIPEWIRE_REMOTE DBUS_SESSION_BUS_ADDRESS
mkdir -p "$XDG_STATE_HOME" "$XDG_CONFIG_HOME"
mkdir -m 700 "$XDG_RUNTIME_DIR"
pids=()
trap 'kill "${pids[@]}" 2>/dev/null; wait 2>/dev/null; rm -rf "$run"' EXIT
pipewire > "$run/pipewire.log" 2>&1 & pids+=($!)
for _ in $(seq 50); do [ -S "$XDG_RUNTIME_DIR/pipewire-0" ] && break; sleep 0.1; done
wireplumber > "$run/wireplumber.log" 2>&1 & pids+=($!)
pw-cli create-node adapter '{ factory.name=support.null-audio-sink node.name=probe-sink media.class=Audio/Sink object.linger=true audio.position=[FL FR] }' > /dev/null
sleep 1
"$probe" || { tail -n 20 "$run"/*.log; exit 1; }
