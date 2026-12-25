#!/usr/bin/env bash
# What a screen share costs this computer: run it while you share. Linux, no root, changes nothing, sends nothing.
#   bash scripts/share-heat.sh [seconds]      (60 by default)
# Prints the CPU time of each program and of the busiest threads, the GPU engines in use, temperature, clock speeds,
# heat throttling, battery power, and whether the GPU can encode video. Paste all of it back.
# Program names are printed; nothing else about what is open.
set -u
export LC_ALL=C
secs=${1:-60}
case $secs in '' | *[!0-9]*) echo "usage: share-heat.sh [seconds]" >&2; exit 2 ;; esac
[ "$secs" -ge 4 ] || secs=4

one() { local v=; [ -r "$1" ] && read -r v <"$1" 2>/dev/null; echo "${v:-}"; }

# "p|t <key> <name> <ticks> <parent pid>" for every process and every thread. The name may hold spaces and brackets, so the fields
# are counted from the last ")".
cpu() {
  grep -s . /proc/[0-9]*/stat /proc/[0-9]*/task/[0-9]*/stat | awk '{
    split($0, a, "/"); pid = a[3]; tid = (a[4] == "task") ? a[5] : "-"
    i = index($0, "("); rest = substr($0, i + 1); n = 0
    for (j = length(rest); j > 0; j--) if (substr(rest, j, 1) == ")") { n = j; break }
    name = substr(rest, 1, n - 1); gsub(/[ \t]/, "_", name); split(substr(rest, n + 2), f, " ")
    print (tid == "-" ? "p" : "t"), pid "/" tid, name, f[12] + f[13], f[2]
  }'
}
# "<pid> <client> <engine> <ns>" for my own programs that use the GPU (the kernel shows only those without root).
gpu() {
  grep -sE '^drm-(client-id|engine-[a-z-]+):' /proc/[0-9]*/fdinfo/* | awk '{
    split($0, a, "/"); pid = a[3]; sub(/^[^:]*:/, ""); k = $1; sub(/:$/, "", k)
    if (k == "drm-client-id") c = $2; else { sub(/^drm-engine-/, "", k); if (k !~ /capacity/) print pid, c, k, $2 }
  }' | sort -u -k1,3
}
pkg=
for z in /sys/class/thermal/thermal_zone*; do [ "$(one "$z/type")" = x86_pkg_temp ] && pkg=$z/temp; done
[ -n "$pkg" ] || for h in /sys/class/hwmon/hwmon*; do
  case $(one "$h/name") in coretemp | k10temp) pkg=$h/temp1_input ;; esac
done
gt=
for g in /sys/class/drm/card*/gt/gt0 /sys/class/drm/card*/device/tile0/gt0; do [ -d "$g" ] && gt=$g; done
bat=
for b in /sys/class/power_supply/BAT*; do [ -d "$b" ] && bat=$b; done
throttled() { cat /sys/devices/system/cpu/cpu0/thermal_throttle/package_throttle_count /sys/devices/system/cpu/cpu[0-9]*/thermal_throttle/core_throttle_count 2>/dev/null | awk '{s += $1} END {print s + 0}'; }
rc6() { one "$gt/rc6_residency_ms"; }
# One line of samples: temperature (m°C), mean and top clock (kHz), GPU clock (MHz), battery (µW, only on battery).
sample() {
  local w=0
  if [ -n "$bat" ] && [ "$(one "$bat/status")" = Discharging ]; then
    w=$(one "$bat/power_now")
    [ -n "$w" ] || w=$(($(one "$bat/current_now") * $(one "$bat/voltage_now") / 1000000))
  fi
  echo "$(one "$pkg") $(cat /sys/devices/system/cpu/cpu[0-9]*/cpufreq/scaling_cur_freq 2>/dev/null |
    awk '{s += $1; if ($1 > m) m = $1} END {print (NR ? int(s / NR) : 0), m + 0}') $(one "$gt/rps_act_freq_mhz") ${w:-0}" |
    awk '{print $1 + 0, $2 + 0, $3 + 0, (NF > 4 ? $4 : 0), $NF}'
}

echo "Vesper share check. Share your screen as usual, with someone watching it."
echo "Measuring for $secs s starts in 5 s. Leave this window open."
sleep "${SHARE_HEAT_WAIT:-5}"
c0=$(cpu) g0=$(gpu) t0=$(throttled) r0=$(rc6) start=$(date +%s%N) samples=
for ((i = 0; i < secs; i += 2)); do samples+="$(sample)"$'\n'; sleep 2; done
c1=$(cpu) g1=$(gpu) t1=$(throttled) r1=$(rc6) ms=$((($(date +%s%N) - start) / 1000000))

echo
echo "== $(awk -F': ' '/model name/ {print $2; exit}' /proc/cpuinfo), $(nproc) threads, Linux $(uname -r), ${XDG_CURRENT_DESKTOP:-?} (${XDG_SESSION_TYPE:-?})"
echo "power: $(one "$bat/status"), governor $(one /sys/devices/system/cpu/cpu0/cpufreq/scaling_governor), $(one /sys/firmware/acpi/platform_profile)"
printf '%s' "$samples" | awk -v th=$((t1 - t0)) '
  { t += $1; if ($1 > tm) tm = $1; if (NR == 1) first = $1; last = $1; f += $2; if ($3 > fm) fm = $3; if (NR == 1 || $2 < fl) fl = $2
    g += $4; if ($5 > 0) { w += $5; wn++ } }
  END {
    printf "temperature: start %d, mean %d, top %d, end %d C\n", first / 1000, t / NR / 1000, tm / 1000, last / 1000
    printf "clock: mean of all cores %d MHz (lowest %d), fastest core %d MHz\n", f / NR / 1000, fl / 1000, fm / 1000
    printf "heat throttle events: %d\n", th
    if (wn) printf "battery: %.1f W\n", w / wn / 1000000; else print "battery: not measured (plugged in)"
    printf "GPU clock: mean %d MHz\n", g / NR }'
[ -n "$r0" ] && [ -n "$r1" ] && echo "GPU awake: $((100 - (r1 - r0) * 100 / ms)) % of the time"

hz=$(getconf CLK_TCK)
tag() { sed "s/^/$1 /"; }
list() { # list p|t <lines>: the busiest, as % of one core
  { tag a <<<"$c0"; tag b <<<"$c1"; } | awk -v want="$1" -v hz="$hz" -v ms="$ms" '
    $2 == "p" { split($3, q, "/"); proc[q[1]] = $4; up[q[1]] = $6 }
    $2 != want { next }
    $1 == "a" { was[$3] = $5; next }
    { d = $5 - was[$3]; if (d <= 0) next; split($3, q, "/")
      who[NR] = q[1] " " $4; d_[NR] = d; all += d }
    # A browser or Vesper runs as several processes: name the app before each, and add them up.
    function app(p, n) {
      for (n = 0; p > 1 && n < 9; n++) { if (proc[p] ~ /^\.?(zen|firefox|librewolf|chrom|brave|vesper|electron)/) a = proc[p]; p = up[p] }
      return a
    }
    END {
      for (n in who) {
        split(who[n], w, " "); a = ""; app(w[1]); p = proc[w[1]]; if (a != "" && a != p) p = a " > " p
        k = (want == "p") ? p : p " / " w[2]; sum[k] += d_[n]
        if (want == "p" && a != "") sum["ALL OF " a] += d_[n]
      }
      printf "%7.1f  TOTAL\n", all * 1000 / hz / ms * 100
      for (k in sum) printf "%7.1f  %s\n", sum[k] * 1000 / hz / ms * 100, k }' | sort -rn | head -n "$2"
}
echo "-- programs, % of one core"
list p 14
echo "-- threads, % of one core"
list t 16
echo "-- GPU engines, % busy, my own programs"
{ tag a <<<"$g0"; tag b <<<"$g1"; } | awk -v ms="$ms" 'NF == 5 {
    k = $2 " " $3 " " $4; if ($1 == "a") was[k] = $5; else { d = ($5 - was[k]) / 10000 / ms; if (d >= 0.1) sum[$2 " " $4] += d } }
  END { for (k in sum) { split(k, w, " "); f = "/proc/" w[1] "/comm"; n = "gone"; getline n < f; printf "%7.1f  %s %s\n", sum[k], n, w[2] } }' | sort -rn | head -8
echo "-- video encode on the GPU"
if command -v vainfo >/dev/null; then
  vainfo --display drm 2>/dev/null | awk '/EncSlice/ {gsub(/^ +/, ""); sub(/VAProfile/, ""); sub(/VAEntrypoint/, ""); print "  " $0; n++} END {if (!n) print "  none listed by vainfo"}'
else
  echo "  vainfo is not installed (package libva-utils); VAAPI drivers here:"
  found=$(ls /usr/lib/dri/*_drv_video.so /usr/lib64/dri/*_drv_video.so /usr/lib/x86_64-linux-gnu/dri/*_drv_video.so /run/opengl-driver/lib/dri/*_drv_video.so 2>/dev/null)
  echo "  ${found:-none found}" | sed 's|.*/|  |'
fi
