# Latency and load testing

## 1. Load test (packet loss and server CPU)

`vesper-loadtest` joins N synthetic speakers to one room over the real WebSocket protocol, each sends 20 ms Opus-sized packets for S seconds, and every speaker counts what it received from each other speaker. It exits 1 if any speaker received under 95% of its peers' packets (2 on setup errors). `--pid` adds the server's CPU over the run and its memory (`VmRSS` before and after, `VmHWM`); that reads `/proc/<pid>/`, so it is Linux only (and assumes 100 clock ticks per second).
It also prints the forwarding latency of every audio packet (p50, p95, p99, max) and the RFC 3550 jitter of each receiver-sender pair, from the send and arrival times of the fake clients, which share one clock. `--json FILE` writes these numbers as JSON.

`--packet-ms MS` sends a packet every MS ms instead of 20 (a throughput test), and `--reconnects N` drops N speakers' connections after the run and times their `resume`; with `--json` the join, media and resume times are in the file too. For the benchmark suite each minor release gets, use `just bench`: see [benchmarks](../benchmarks/README.md).

Against a local server on loopback with a throwaway data dir (ports are arbitrary high ones). Each speaker signs in with one
session token from `loadtest-accounts` and sends `Origin` on the upgrade. Room 1 is `general` on a fresh database.

```sh
cargo build --release -p vesper-server -p vesper-loadtest

DATA=$(mktemp -d)
VESPER_DATA_DIR=$DATA target/release/vesper-server loadtest-accounts --count 12 > $DATA/tokens
VESPER_DATA_DIR=$DATA VESPER_ORIGIN=http://127.0.0.1:47123 VESPER_HTTP_BIND=127.0.0.1:47123 \
  VESPER_UDP_BIND=127.0.0.1:47124 target/release/vesper-server &
SERVER=$!

target/release/vesper-loadtest --url ws://127.0.0.1:47123/ws --origin http://127.0.0.1:47123 \
  --tokens $DATA/tokens --room-id 1 --speakers 12 --seconds 30 --pid $SERVER
echo "exit=$?"

kill $SERVER; rm -rf $DATA
```

Options: `--speakers` and `--seconds` must be at least 1; one speaker is a trivial pass (no peers). Pass requires every speaker to get 95% of its peers' packets in aggregate AND from each individual peer (a dead peer fails at any room size). Each speaker sends about 48 packets/s in practice (not exactly 50), and the tool warns if one sent over 5% fewer than seconds*50. `--pid` is checked at start.

Recorded result (debug build, 12 speakers x 30 s on loopback): loss 0.00% for every speaker, server CPU 54.9% of one core. A debug build is pessimistic; use `--release` as above for real numbers.
With sessions (release build, 12 speakers on loopback, 2026-11-01, the commands above): 10 s run loss 0.00%, server CPU 16.7% of one core; 30 s run loss 0.00% for every speaker, server CPU 17.5% of one core. Both PASS.

The server's `no advertised addresses` warning is expected on loopback; the fake clients use host candidates. Run the load test on the same machine as the server: client and server CPU are then both on that box, so read the CPU figure as an upper bound.


### Network change and ICE restart

`--network-changes N` moves N speakers' media sockets to a new port after the run, one at a time while everyone talks, and times
how long until the speaker hears every other speaker and every other speaker hears it again. The old socket closes, as a network
change kills the old address. The WebSocket stays up. `--trigger` says what tells the speaker: `network` (it knows at once, like
the browser's `online` event or the desktop app's route check) or `lost` (ICE Disconnected, or nothing from the SFU for 5 s, as
the desktop app). `--recovery` is `restart` (`restart_ice` on the same call, [ADR 0015](../decisions/0015-ice-restart.md)) or
`rejoin` (a new join on a new socket, the fallback). The figures are in `--json` under `network_change`.

```sh
target/release/vesper-loadtest --url ws://127.0.0.1:47123/ws --origin http://127.0.0.1:47123 \
  --tokens $DATA/tokens --room-id 1 --speakers 4 --seconds 3 --network-changes 5 --trigger network --recovery restart
```

Measured on 2026-11-28 (release build, loopback, i7-12700, 4 speakers, 5 changes each, a fresh server per row, on top of
`9b8efc2`):

| Trigger | Recovery | Detected (median) | Audio back both ways (median, max) |
|---|---|---|---|
| `network` | `restart` | 0 ms | 362 ms, 366 ms |
| `network` | `rejoin` | 0 ms | 32 ms, 44 ms |
| `lost` | `restart` | 4986 ms | 5339 ms, 5356 ms |
| `lost` | `rejoin` | 4993 ms | 5031 ms, 5049 ms |

Before ICE restart nothing brought the media back by itself. The SFU ended the session about 19 s after the change (the
`a_network_change_without_a_restart_ends_the_session` test in `crates/vesper-sfu/tests/forwarding.rs`). The web app then said
"Your call ended", and the desktop app ended the call too. str0m's own ICE Disconnected came after about 23 s on the client, so
a client could not even see the loss before the SFU gave up. That is why the desktop app counts 5 s with no packet as lost media.
An idle call hears the SFU at least every 3 s: str0m sends STUN keepalives at its longest retransmit interval (3 s), and the
longest gap measured on loopback over 30 s of a call where nobody talked was 2.8 s (a one-off run, not a kept test).

What the numbers say:

- With a restart, ICE is connected again about 20 ms after the ask on loopback. Most of the rest is str0m holding audio after
  the sequence gap the outage left: a stream waits for 15 more packets (300 ms at 20 ms) before it delivers past a gap
  (`reordering_size_audio`). The SFU does this after any loss burst, not only here. A rejoin starts new streams, so it has no gap,
  and on loopback its extra round trips (a DTLS handshake, an offer and answer for every other person) cost nothing. That is why
  the rejoin is faster in this table.
- The restart keeps the call: the others see no leave and no join and keep the person's track, and shares and watches stay. On a
  real network each round trip the rejoin adds costs time. Not measured: a rejoin and a restart over a real network, and a real
  browser.
## Video load

Voice and video share one SFU thread, so a screen share must never make voice break up. `vesper-loadtest` can add sharers: `--sharers N` (default 0) makes the first N speakers share a screen, and `--share-mbps M` (default 10, 1 to 30) sets the rate. Every speaker watches every sharer. Sharers send 60 frames a second of `M * 1_000_000 / 8 / 60` bytes each. The readiness gate counts audio tracks only. PASS is still the audio rule (95% in aggregate and from each peer); video delivery is printed per viewer and sharer and does not decide PASS. The "video" figure is frames received out of frames queued (`seconds * 60`); the fake sender paces at about 57 frames a second in practice, so a pair that lost nothing still shows about 93 to 95%.

`--layers 1` makes the sharers send three temporal layers (L1T3), each frame's layer in a dependency descriptor as the desktop app
sends it. `--squeeze-kbps K` squeezes the last speaker's download to K kbps behind a 200 ms queue, in the fake client (no root, no
tc). Each viewer then prints its frame rate from the first sharer over the run's second half, the gaps between frames, and what
the squeezed link dropped; the JSON has them as `video_rates`. [ADR 0016](../decisions/0016-share-follows-the-link.md) has a run.

Run it as in section 1, with the server and the load test pinned to separate cores (`taskset -c SERVERCPUS target/release/vesper-server`, `taskset -c 4-11 target/release/vesper-loadtest ...`) and extra flags, for example `--speakers 4 --sharers 2 --share-mbps 10 --seconds 30 --pid $SERVER`.

Measured 2026-11-10, release build, loopback, 30 s, 4 speakers. CPU: Intel Core i7-12700. "E-cores" is `taskset -c 16,17` (the closer proxy for the 2 vCPU Ryzen 7 3700X VM); "P-cores" is `taskset -c 0,2` (two physical cores). Server CPU is percent of one core.

| Load | Server pinning | Server CPU | Audio, worst pair | Video, min pair | Result |
|---|---|---|---|---|---|
| 12 speakers, no share | E-cores | 26.8% | 95% or more (not recorded) | n/a | PASS |
| 2 sharers x 10 Mbps | E-cores | 27.4% | 99.7% | 93.5% | PASS |
| 2 sharers x 10 Mbps | P-cores | 17.1% | 95% or more (not recorded) | 93.9% | PASS |
| 4 sharers x 10 Mbps | E-cores | 40.2% | 99.6% | 95.1% | PASS |
| 4 sharers x 10 Mbps | P-cores | 28.4% | 99.9% | 94.7% | PASS |
| 4 sharers x 20 Mbps | E-cores | 48.6% to 49.0% | 87.9% (loss 11.8%), 2 runs | 75.2% to 76.3% | FAIL |
| 4 sharers x 20 Mbps | P-cores | 44.9% to 45.1% | 93.2% (loss 5.6% to 6.6%), 2 runs | 66.7% to 72.7% | FAIL |
| 4 sharers x 20 Mbps, cap raised locally, drop counters read | E-cores | 48.9% | 86.9% (loss 12.70% to 12.89%), 1 run | 75.7% | FAIL |

The 4 x 20 Mbps rows were taken before the cap existed; on this build the third 20 Mbps share is refused, and the load test then exits 2 with the server's error. Only 4-person rooms were measured, and the cap scales with viewers, so a larger room with one share can pass the cap untested. The usual load (2 sharers x 10 Mbps) and 4 x 10 Mbps (120 000 kbps counted per viewer) pass. The worst load (4 x 20 Mbps, 240 000 kbps counted per viewer) fails on both pinnings, so the server caps a room's shares in total at 120 000 kbps (`MAX_ROOM_SHARE_KBPS` in `voice.rs`; see [known issues](../known-issues.md)). The cap is the highest tested load that passed; loads between 120 000 and 240 000 were not tested.

The failing runs did not show a saturated core (server CPU stayed under 50% of one core). The drop counters below show where the loss is. The load test was not run on the Dockge VM; that is Toby's call. The i7-12700 E-cores are estimated, not measured, to match a 3700X thread.

**Where the 4 x 20 Mbps loss is** (measured 2026-11-10, the last row above: one run, E-cores, with `MAX_ROOM_SHARE_KBPS` raised locally for the run and then put back). The UDP drop counters were read before and after the run, and once a second during it, since the load test's sockets close when it exits: the `drops` column of `/proc/net/udp` per socket (the `d` field of `ss -uapm`), and `nstat -az UdpRcvbufErrors UdpSndbufErrors UdpInErrors` for the whole machine.

- The server's media socket dropped 50 146 packets, about 1 600 a second from the second second of the run on. Its receive buffer was the kernel default, 212 992 bytes.
- The load test's four sockets dropped none while the run lasted. Two of them dropped 1 400 and 187 in the last sample, after the load test had begun to close its sockets.
- `UdpRcvbufErrors` rose by 51 733, the sum of the drops above. `UdpSndbufErrors` stayed at 0.

So the voice loss is at the server's receive buffer. The SFU thread reads its one socket too slowly for this load, and voice packets that arrive behind the video are dropped with it. The CPU figure is an average over the run, so it does not rule out bursts. Likely, not verified: the fake senders write each 41 kB frame at once, so the four sharers' frames arrive in bursts that the buffer cannot hold. A bigger buffer was tried later and fixes it: see [Receive buffer and batched reads](#receive-buffer-and-batched-reads).

### Receive buffer and batched reads

Measured 2026-11-26 on the same i7-12700 (bawn), release build, loopback, 30 s, server on `taskset -c 16,17`, load test on `taskset -c 4-11`, with `MAX_ROOM_SHARE_KBPS` raised locally for the runs and then put back (the cap refuses these loads). Three builds: v2.3.2 as it was (one `recv_from` per loop, kernel default buffer), the 4 MiB buffer only, and the buffer plus `recvmmsg` batches of 32 (this release). `net.core.rmem_max` on bawn is 4194304, so the 4 MiB was granted in full (the log reads `granted 8388608`). "Server drops" is the `drops` field of the server's socket in `/proc/net/udp`, read before and after the run. "Audio loss" is speaker 0's, from the load test's output; every run marked PASS had every speaker at 95% or more. Other agents share bawn, so the 1-minute load average was 2.5 to 4 during most runs.

| Load | Build | Runs | Server drops | Audio loss | Video, min pair | Server CPU | Result |
|---|---|---|---|---|---|---|---|
| 4 x 20 Mbps | v2.3.2 | 1 | 59 251 | 16.8% | 73.6% | 48.9% | FAIL |
| 4 x 20 Mbps | buffer, `VESPER_UDP_RECV_BUFFER_KB=0` (old buffer) | 2 | 57 575 to 58 133 | 15.2% to 16.1% | 73.2% to 73.7% | 48.0% to 48.9% | FAIL |
| 4 x 20 Mbps | batches, `VESPER_UDP_RECV_BUFFER_KB=0` (old buffer) | 1 | 58 368 | 15.2% | 49.6% | 41.5% | FAIL |
| 4 x 20 Mbps | buffer | 5 | 0 | 0.00% to 0.95% | 90.9% to 95.4% | 28.5% to 38.9% | PASS |
| 4 x 20 Mbps | buffer and batches | 4 | 0 | 0.00% to 0.29% | 93.8% to 94.9% | 29.7% to 36.9% | PASS |
| 4 x 30 Mbps | buffer | 5 | 0 | 0.20% or less | 92.3% to 95.3% | 34.3% to 39.7% | PASS |
| 4 x 30 Mbps | buffer and batches | 3 | 0 | 0.02% or less | 94.3% to 95.0% | 30.2% to 38.0% | PASS |
| 6 x 20 Mbps (6 people) | buffer | 5 | 0 | 0.00% | 94.1% to 96.2% | 53.3% to 58.5% | PASS |
| 6 x 20 Mbps (6 people) | buffer and batches | 4 | 0 | 0.00% | 95.8% to 97.0% | 47.8% to 51.2% | PASS |

Left out: three runs of the build with batches where another process loaded the machine mid run (load average 11 to 16 afterwards). 4 x 30 Mbps: 0 server drops and 1.3% loss, then 1 639 drops and 2.8% loss; 6 x 20 Mbps: 61 335 drops and 15% loss. No run of the buffer only build was hit by such a jump, so these say nothing about batches either way. They show that the SFU thread still drops packets when something else takes its cores.

What this shows:

- The buffer is the fix. With the default 212 992 bytes the server dropped about 2 000 packets a second at 4 x 20 Mbps, voice with them, batches or not. With 4 MiB it dropped none at 4 x 20, 4 x 30 and 6 x 20 Mbps. Server CPU fell too, likely because fewer lost packets means fewer retransmissions and keyframe requests (not verified).
- The batches save some CPU. At 6 x 20 Mbps, in the three runs taken back to back with the buffer only build (same quiet spell), the batched build was lower each time: a mean of 49.3% of one core against 56.1%. At 4 x 20 and 4 x 30 Mbps the difference is inside the noise of a shared machine. Loss did not change.

To repeat it: build `vesper-server` and `vesper-loadtest` as in section 1, start the server with `taskset -c 16,17` and the `VESPER_UDP_RECV_BUFFER_KB` to test, read the `drops` column of `/proc/net/udp` for the server's port, run `taskset -c 4-11 target/release/vesper-loadtest ... --speakers 4 --sharers 4 --share-mbps 20 --seconds 30 --pid $SERVER`, and read the drops again.

### Batched sends

Since #270 the SFU sends the datagrams of one loop pass together, up to 32 per `sendmmsg` on Linux, where it made one `send_to`
each. Measured 2026-11-29 on bawn, release build, loopback, 20 s, the server under `perf stat -e cpu_core/instructions/u` on
cores 0 to 15, `vesper-loadtest --pid`. Main (65e3c5e) and the batched build alternated. "Kernel" is the server's system time.

| Load average | Case | Server CPU, one `send_to` each | Batched | Kernel, one each | Batched | Runs |
|---|---|---|---|---|---|---|
| 27 to 49 | 12 speakers | 8.6 to 8.9% | 7.3 to 7.4% | 1.00 to 1.10 s | 0.74 to 0.81 s | 3 |
| 27 to 49 | 4 speakers, 4 sharers x 10 Mbps | 13.2 to 14.9% | 12.2 to 12.6% | 1.58 to 1.96 s | 1.41 to 1.50 s | 3 |
| 8 to 9 | 12 speakers | 4.9 to 5.2% | 4.9 to 5.1% | 0.57 to 0.58 s | 0.62 to 0.63 s | 2 |
| 8 to 9 | 4 speakers, 4 sharers x 10 Mbps | 9.2 to 9.4% | 9.0 to 9.3% | 0.95 to 0.96 s | 1.12 to 1.17 s | 2 |

What it shows: on a busy machine batching saves about 10 to 15% of the server's CPU, all of it kernel time. On a quiet one it
saves nothing measurable, and kernel time was a little higher. Forwarding latency did not change on the quiet machine (p50
2.16 ms, p95 4.1 ms with 4 sharers, both builds). User instructions were the same within noise in every run. Not measured:
the Dockge VM.

### A web sender on a squeezed upload

`web/e2e/share-squeeze.mjs` (part of `npm run e2e`) measures what a browser sharer does when its upload gets slow, and what a
viewer sees. Alice shares a fake 1280x720 screen that changes every frame; bob watches. Alice's upload goes through a UDP relay in
the script (`e2e/relay.mjs`, a rate limit behind a 200 ms queue; the server advertises the relay with `VESPER_PUBLIC_HOST` and
`VESPER_UDP_PORT_PUBLIC`): free for 10 s, 1 Mbps for 15 s, free for 15 s, once with Sharp and once with Smooth. It prints both
sides' WebRTC stats every second and a summary of each stretch. It fails only if no video gets through. `PRESETS=smooth` runs
only the presets named, `KBPS=4000` moves the bitrate slider there, and `SCREEN=1920x1080@60` draws the fake screen at another
size and frame rate. `SENDER=firefox` shares
from Playwright's Firefox, where it is installed (CI installs Chromium only). Locally, `E2E_CHROMIUM` can point at a Chromium
Playwright did not download.

One run on the dev machine, 2026-11-28, headless Chromium (Playwright's 1217 build) and the v2.4.0 server, load average 40 to 50.
Chromium's encoder was short of CPU even on the free link (7 to 17 fps where 15 and 30 were asked for), so take the frame rates
as rough; the bitrates, sizes and QP are what the encoder chose.

| | Free (10 s) | Squeezed to 1 Mbps (15 s) | Free again (15 s) |
|---|---|---|---|
| Sharp: sent, bob's fps, QP, size | 1674 kbps, 10.6 fps, QP 15, 1280x720 | 419 kbps, 5.3 fps (1 in the first second), QP 91 to 106, 1280x720 | 563 kbps, 4.5 fps, QP back to 15 after 14 s |
| Sharp: freezes, keyframes | 1 (324 ms) | 2 (1131 ms), in the first 2 s; no keyframe asked | 1 (668 ms) |
| Smooth: sent, bob's fps, QP, size | 887 kbps, 15.8 fps, QP 69, 1280x720 | 562 kbps, 21.7 fps, QP 70 to 106, 960x540 then 640x360 | 775 kbps, 20.5 fps, still 640x360 after 15 s |
| Smooth: freezes, keyframes | 3 (686 ms) | 1 (280 ms); 2 keyframes, one per size change | 7 (1942 ms) |

What it shows, for Chromium:

- The browser's own estimate reacts within about a second (target 4 Mbps to 300 to 500 kbps). The relay dropped 56 datagrams
  in that second with Sharp, none with Smooth. No keyframe requests (PLI) in any stretch: the picture does not break up and wait
  for a keyframe.
- Sharp keeps the size and the frame rate it can, so the picture turns blocky: QP goes to its maximum (106 here) at 1280x720,
  and text stops being readable. Smooth keeps the frame rate and halves the size twice.
- Recovery is slow: the estimate climbs a few percent a second. Sharp's QP took about 14 s to come back; Smooth was still at
  640x360 after 15 s.
- Not measured: Firefox (its stats have no `targetBitrate` or `qualityLimitationReason`), a real network, and an unloaded machine.

#### A viewer on a squeezed download

`LINK=down` squeezes the viewer's download instead, to 2.5 Mbps for 15 s (`SQUEEZE_KBPS` changes it), then leaves it free for 40 s.
It starts once Alice sends at her full bitrate, so that a change of size, which brings a keyframe, does not hide a viewer that is
stuck. The SFU takes temporal layers away from Bob and has to give them back
([ADR 0016](../decisions/0016-share-follows-the-link.md)).

`LINK=down SCREEN=640x360@30 PRESETS=smooth`, headless Chromium 158 on both sides, release server, bawn at load average 19 to 26,
4 runs each, 2026-12-27. "Before" is v3.1.0's SFU. The two builds ran side by side.

| | Before | After |
|---|---|---|
| Bob's fps, free | 29.3 to 29.8 | 29.3 to 30.0 |
| Bob's fps, squeezed | 7.2 to 7.8 | 6.3 to 7.8 |
| Bob's fps, free again, last 5 s | 14.6 to 15.0 | 28.8 to 29.8 |
| Back to 80 % of the free rate after | never in 40 s (4 of 4) | 9 to 13 s |
| Freezes, squeezed | 4 to 7 (5.0 to 7.6 s) | 4 to 7 (4.9 to 9.8 s) |
| Freezes and keyframe requests, free again | 0 | 0 |

The 9 to 13 s are the backoff and the trial of each layer. The freezes at the start of the squeeze are the same problem before and
after: the full 4 Mbps go into a 2.5 Mbps link until the first reports of loss.

#### Smooth's bitrate

Smooth started at 8 Mbps at 60 fps until 2026-11-29 ([ADR 0013](../decisions/0013-share-presets.md)). To pick a lower start,
the script ran on GitHub's runners (ubuntu-24.04, Chromium 1217; bawn's load starved Chromium's encoder) with `PRESETS=smooth`
and each `KBPS`, on two screens: 720p at 30 fps and 1080p at 60 fps. Three runs each. Numbers are the mean of the three.
"Frozen" is the viewer's total freeze time in the 15 s squeeze; "back" is the seconds until the viewer's frame rate is 80 % of
the free stretch's again, counted from the squeeze (never: not within the 15 s). QP is the viewer's on the free link: higher is
blockier (VP8's scale goes to 127). The picture is 200 coloured squares that all move every frame, much harder than a real
screen, so the QP is the worst case.

| Screen | Bitrate | QP, free | Frozen, squeezed | Packets dropped | fps, squeezed | Back |
|---|---|---|---|---|---|---|
| 720p30 | 8000 | 7 | 4.1 s | 904 | 11.7 | 13 to 14 s |
| 720p30 | 6000 | 13 | 4.9 s | 703 | 12.0 | 11 to 14 s |
| 720p30 | 5000 | 16 | 3.0 s | 356 | 17.1 | 11 to 12 s |
| 720p30 | **4000** | 20 | 3.3 s | 618 | 16.6 | 8 to 9 s |
| 720p30 | 3000 | 34 | 2.1 s | 312 | 22.8 | 6 s |
| 1080p60 | 8000 | 38 | 5.4 s | 1170 | 9.3 | never |
| 1080p60 | 6000 | 55 | 5.1 s | 864 | 9.5 | never |
| 1080p60 | 5000 | 66 | 5.2 s | 860 | 8.9 | never |
| 1080p60 | **4000** | 59 | 4.9 s | 632 | 13.2 | 15 s, or never (1 of 3) |
| 1080p60 | 3000 | 76 | 2.7 s | 287 | 21.7 | 15 s |

What it shows:

- Less before the drop means less lost in the second the estimate takes to react: 4 Mbps drops about half the packets 8 Mbps
  does, and the frame rate comes back sooner. Total freeze time falls less (10 to 20 %): most of it is in the first seconds.
- 3 Mbps freezes least, but its QP at 1080p60 (76) is blocky even on a free link. 4 Mbps is the lowest that keeps the free
  picture near 8 Mbps's at 720p.
- 1080p60 at 4 Mbps came out at a lower QP than at 5 Mbps in all three runs. Not explained; the rest of the column rises as
  expected.
- Not measured: a real screen or game, Firefox, a real network.

## Share sound

A share can carry stereo sound ([ADR 0021](../decisions/0021-share-sound.md)). Measured 2026-12-28 in a VM with 8 cores, on loopback.

**Voice beside it.** `vesper-loadtest --share-sound 1` gives every share a second Opus track at 128 kbps. Release build, 4 speakers, all
sharing 10 Mbps, 20 s, server on `taskset -c 0,1`, load test on `taskset -c 2-7`, two runs of each, taking turns:

| | Without sound | With sound |
|---|---|---|
| Voice lost | 0.00 % | 0.00 % |
| Voice forwarding p50 / p95 / p99 | 2.0 / 3.6 to 3.7 / 4.6 to 4.9 ms | 2.1 / 3.9 to 4.1 / 5.1 to 5.3 ms |
| Voice jitter, mean | 1.0 ms | 1.1 to 1.3 ms |
| Share sound received | none | 3000 of 3000 packets per viewer |
| Server CPU, of one core | 20.2 to 20.6 % | 23.1 % |

**Picture and sound together.**

| What | How | Sound after picture |
|---|---|---|
| The SFU's sender reports | `picture_and_sound_keep_the_sharers_timing` (`crates/vesper-sfu/tests/forwarding.rs`): each picture is 80 ms late, sound is not; the capture times a viewer reads from the reports | within 2 ms; 80 ms by arrival times |
| Chromium to Chromium | `web/e2e/share-sound.mjs`, headless: a tab flashes white and clicks from one clock; the flash is timed by `requestVideoFrameCallback`, the click in what the page plays | median 32 to 43 ms over 7 runs of 8 to 12 flashes, 30 ms of it the output. One more run, beside a compiler on every core, spread from -489 to 394 ms |
| Desktop to desktop | `picture_and_sound_reach_a_desktop_viewer_together` (`desktop/tests/share.rs`), debug build: a white picture and a tone that start together, until both are at the viewer | median 51 to 58 ms over 16 changes, without the speakers' own buffer |

A viewer notices sound that is late by more than about 125 ms, or early by more than about 45 ms (ITU-R BT.1359). Not measured: a real
screen, speakers and network. The desktop viewer does not line the two up; it plays each as soon as it can.

**What Linux captures.** `desktop/scripts/share-sound-probe.sh` starts a private PipeWire and WirePlumber with a null sink (build the
example first: `cargo build --example share_sound_probe` in `desktop/`). Its own process plays 440 Hz, as Vesper plays the call, and a second
program 880 Hz at 0.4 on the left. The capture had the second at 0.400 on the left and 0 on the right, and 440 Hz at under 1e-15. A third
program that started later came in by itself.

## 2. Mouth-to-ear latency: acoustic loopback

This measures the whole path including capture, DeepFilterNet, Opus, network, jitter buffer and playback, which WebRTC stats cannot see.

1. Put machine A and machine B in the same room, both in the same voice room, B on speakers (not headphones) so a third device can hear it. A's microphone must hear A's own speaker (laptop speakers are fine) so a click played on A is picked up and sent.
2. Place a recorder (phone voice memo, or a third machine) where it hears both A's speaker and B's speaker about equally.
3. Generate a click: `python3 docs/testing/click_offset.py --make-click click.wav`, then play it on A (`ffplay -nodisp -autoexit click.wav`).
4. A's mic sends it; B plays it. The recording contains two clicks: first from A's speaker, then B's playback. The gap is the mouth-to-ear latency (plus about 3 ms per metre of speaker distance difference).
5. Measure the gap in Audacity (select between the two click onsets; the selection length is shown at the bottom), or run `python3 docs/testing/click_offset.py recording.wav` (16-bit WAV, stdlib only; convert other formats with `ffmpeg -i memo.m4a -ac 1 recording.wav`). Pass a second argument (0..1) to change the detection threshold if it finds the wrong clicks. Repeat 5 to 10 times and report the median.

Caveats: browser echo cancellation may suppress a very short click on B, so use a few repeats or a 50 ms tone burst if clicks vanish. The script was checked here only against a synthetic recording (two clicks 187 ms apart, reported 187.0 ms), not against a real call.

## 3. WebRTC stats instead

When you only need network behaviour (RTT, jitter, packet loss) and not the full path, open the Diagnostics page in the client during a call. It shows RTT, jitter and loss from `getStats()`. Use it for before/after comparisons of network changes (section 4), for remote users you cannot stand next to, and for long soak runs. Use the acoustic method for anything involving the audio pipeline (denoiser mode, Opus settings, jitter buffer).

## 4. Simulating loss and jitter with `tc netem`

For a two-browser call use [bad-network.md](bad-network.md) and `scripts/netem-call.sh` instead: it shapes only the media into the SFU and runs root steps through `sudoq`. The recipe below shapes all of `lo`, for the load test.

**These commands need root (shown with `sudo`). Do not run this on a machine you reach over the network: `lo` is shared by everything on the box, and it affects everything using loopback, including SSH tunnels to localhost. The recipe is unverified (never run by the author).** The recipe below uses `lo`, with server and load test both on 127.0.0.1 as in section 1.

Add 5% loss and 20 ms delay with 10 ms jitter on loopback:

```sh
sudo tc qdisc add dev lo root netem loss 5% delay 20ms 10ms
tc qdisc show dev lo          # confirm
# ... run vesper-loadtest as in section 1 ...
```

Change values in place with `sudo tc qdisc change dev lo root netem loss 10% delay 40ms 20ms`.

**Remove it afterwards (always):**

```sh
sudo tc qdisc del dev lo root
tc qdisc show dev lo          # should show no netem
```

Note netem on `lo` applies to both directions of every loopback packet (including the WebSocket signaling), so expect roughly double the configured delay end to end and loss on both legs. With 5% loss each way, the load test is expected to FAIL its 95% bar; that is the point of the exercise (it proves the harness detects loss).

A dummy interface does NOT work as a substitute: traffic between two local addresses is routed over `lo`, so netem on the dummy device does nothing. Shaping a non-loopback path needs two network namespaces joined by a veth pair (unverified, not described here; not run).

## Prefetch on intent

`npm --prefix web run bench:intent` runs the real `project` rule from `web/src/lib/ui/intent.ts` and the 80 ms hover rule on
simulated mouse moves. Each move is a minimum-jerk path with a slight arc and 1 px of jitter, timed by Fitts's law, sampled
at 60 Hz, then a 120 ms rest before the click. The layout is the sidebar's: 15 rows of 28 px. 400 moves per case, seeded.
"Lead" is how long before the click the target room's fetch starts. "Wrong" is other rooms fetched per move.

Measured 2026-11-14 on the dev machine:

| Case | Hover lead (median) | Hover + velocity lead (median, p10) | Wrong, hover | Wrong, hover + velocity |
| --- | --- | --- | --- | --- |
| Main pane to a row | 160 ms | 401 ms, 234 ms | 0.47 | 2.84 |
| Row to another row | 157 ms | 375 ms, 321 ms | 1.66 | 5.95 |
| Within the main pane | none | none | 0 | 0 |

Variants tried and dropped: checking three points along the projection, nearest first (lead 297 ms, wrong 2.15), the same
row on 3 samples in a row (257 ms, 1.17), and only while slowing down (293 ms, 2.02). A wrong room costs one history GET,
once per session, since a loaded room is cached. The test fails if the lead gain drops under 150 ms or wrong passes 3.5.

Not verified: real mouse paths. The model has no overshoot, no corrections and no pauses, so real numbers will be lower.
The ms saved in a browser depend on how long the history GET takes, which was not measured.
