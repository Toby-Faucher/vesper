#!/usr/bin/env bash
# share-cost-session.sh <WxH> <cmd...>: runs cmd inside a private Wayland session on the GPU: headless sway, dbus,
# pipewire, wireplumber, xdg-desktop-portal(-wlr) that picks HEADLESS-1 without asking. Its processes end with it; its
# folder (/tmp/vs.*, small) stays. Used by share-cost.mjs. The store paths are this NixOS dev machine's; set SWAY, PW,
# WP, DBUS, XDP, XDPW, MESA to other package roots elsewhere.
set -uo pipefail
N=/nix/store
SWAY=${SWAY:-$N/b4lfy07ihj3x965vphcz38nlh3l34jf2-sway-1.12} PW=${PW:-$N/lprrnpjp6l6iiv1x85g8527m3s8qk0wv-pipewire-1.6.6}
WP=${WP:-$N/cllmby66rksd0sdb7im8w2sj25dj6cpq-wireplumber-0.5.14} DBUS=${DBUS:-$N/zw6a8lqjjvyd4ar5wwf4qqy1c8cgszsy-dbus-1.16.2}
XDP=${XDP:-$N/hq1c8l5fl0xbr1ak1pac5i2ax6914121-xdg-desktop-portal-1.20.4} XDPW=${XDPW:-$N/kixbwwwm99bikaclm4yfb5350fp4sq1w-xdg-desktop-portal-wlr-0.8.2}
MESA=${MESA:-$N/smskpmw6v5nxd25kqdhi5sjjmxgs8qaz-mesa-26.1.8}
size=$1; shift
D=$(mktemp -d /tmp/vs.XXXXXX); chmod 700 "$D"
mkdir -p "$D/cfg/xdg-desktop-portal-wlr" "$D/cfg/xdg-desktop-portal" "$D/home" "$D/log"
export XDG_RUNTIME_DIR=$D HOME=$D/home XDG_CONFIG_HOME=$D/cfg XDG_CACHE_HOME=$D/home/.cache
export XDG_DATA_HOME=$D/home/.local/share XDG_STATE_HOME=$D/home/.local/state
export LIBGL_DRIVERS_PATH=$MESA/lib/dri GBM_BACKENDS_PATH=$MESA/lib/gbm __EGL_VENDOR_LIBRARY_DIRS=$MESA/share/glvnd/egl_vendor.d
export VK_ICD_FILENAMES=${VK_ICD_FILENAMES:-$MESA/share/vulkan/icd.d/intel_icd.x86_64.json}
export XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=wlroots XDG_DESKTOP_PORTAL_DIR=$XDPW/share/xdg-desktop-portal/portals SESSION_LOGS=$D/log
unset DISPLAY WAYLAND_DISPLAY
export SWAYMSG=$SWAY/bin/swaymsg SESSION_PID=$$
printf '[screencast]\noutput_name=HEADLESS-1\nchooser_type=none\nmax_fps=%s\n' "${XDPW_FPS:-60}" > "$D/cfg/xdg-desktop-portal-wlr/config"
printf '[preferred]\ndefault=wlr\n' > "$D/cfg/xdg-desktop-portal/portals.conf"
cat > "$D/bus.conf" <<X
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path=$D/bus</listen><auth>EXTERNAL</auth>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
X
pids=()
stop() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null; done; wait 2>/dev/null; }
trap stop EXIT; trap 'exit 1' INT TERM
export DBUS_SESSION_BUS_ADDRESS=unix:path=$D/bus
"$DBUS/bin/dbus-daemon" --config-file="$D/bus.conf" --nofork 2>"$D/log/bus" & pids+=($!)
cat > "$D/sway.conf" <<X
output HEADLESS-1 resolution $size scale ${SWAY_SCALE:-1}
default_border none
default_floating_border none
exec sh -c 'printf %s "\$WAYLAND_DISPLAY" > $D/disp'
${SWAY_EXTRA:-}
X
WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDER_DRM_DEVICE=/dev/dri/renderD128 WLR_RENDERER=gles2 \
  "$SWAY/bin/sway" ${SWAY_DEBUG:+-d} -c "$D/sway.conf" 2>"$D/log/sway" & pids+=($!); export SWAY_PID=$!
for _ in $(seq 80); do [ -s "$D/disp" ] && break; sleep .1; done
WAYLAND_DISPLAY=$(cat "$D/disp"); export WAYLAND_DISPLAY
SWAYSOCK=$(ls "$D"/sway-ipc.*.sock); export SWAYSOCK
"$PW/bin/pipewire" 2>"$D/log/pw" & pids+=($!); export PW_PID=$!
sleep .5
"$WP/bin/wireplumber" 2>"$D/log/wp" & pids+=($!)
# A sound server and a silent output, so a browser's audio context runs as on a desktop (the noise filter runs in it).
"$PW/bin/pipewire-pulse" 2>"$D/log/pulse" & pids+=($!)
sleep .3
"$PW/bin/pw-cli" create-node adapter '{ factory.name=support.null-audio-sink media.class=Audio/Sink object.linger=true node.name=null-sink audio.position=[FL FR] }' >/dev/null 2>&1
"$XDPW/libexec/xdg-desktop-portal-wlr" -l "${XDPW_LOG:-INFO}" 2>"$D/log/xdpw" & pids+=($!); export XDPW_PID=$!
sleep .5
"$XDP/libexec/xdg-permission-store" 2>/dev/null & pids+=($!)
"$XDP/libexec/xdg-desktop-portal" 2>"$D/log/xdp" & pids+=($!)
sleep 1
"$@"
