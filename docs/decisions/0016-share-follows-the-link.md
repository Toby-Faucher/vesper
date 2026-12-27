# 0016. A screen share follows the link it is sent on

Status: accepted, 2026-11-28. Changes the bitrate part of [ADR 0012](0012-desktop-share-libvpx.md) and the "one layer" part of
[ADR 0009](0009-video-in-the-sfu.md); builds on [ADR 0013](0013-share-presets.md) (the presets set the most a share sends).

Context: The web app's share already follows its upload: the browser's own bandwidth estimate drives its encoder. The desktop app
sent a fixed bitrate. Its str0m peer had no bandwidth estimate (BWE), and vpx-rs could not change libvpx's bitrate without a new
encoder and a keyframe. On an upload slower than the share's bitrate the link dropped packets for as long as the share ran, and
viewers saw a frozen picture.

Decision (the desktop sender's bitrate):

- **str0m's BWE is on** for the desktop's peer. It estimates the upload from the SFU's transport-wide feedback (TWCC), with
  str0m's delay- and loss-based controllers (a port of libwebrtc's). The estimate was str0m's mean of the last 3 s (its
  default) until 2026-12-25 (below).
- **The encoder follows the estimate** (`Follow` in `desktop/src/voice/share.rs`): 95 % of the estimate less 80 kbps of voice,
  never above the share's own bitrate (the preset's or the share dialog's) and never under 300 kbps. Down as soon as the estimate
  drops by more than 5 %, up at most once a second. Without an estimate (no feedback) the share sends its own bitrate, as before.
- **The bitrate changes in place**: a patched vpx-rs calls `vpx_codec_enc_config_set`, as libwebrtc's VP8 `SetRates` does. No
  new encoder, no keyframe, also for the share dialog's bitrate.
- **Each time the encoder turns on** (someone starts watching), the estimate starts again from the share's own bitrate, so a
  share on a fast upload starts as sharp as before, and str0m brings it down within a second on a slower one. While watched,
  str0m probes for room for the share's own bitrate.

Decision (each viewer):

- **Shares are VP8 in three temporal layers (L1T3)**: layer 0 is every 4th frame, layer 1 the frames between, layer 2 the rest
  (0, 2, 1, 2). No frame refers to a higher layer, so without the top layer a viewer gets half the frames, without the top two a
  quarter, each still decodable. One encoding, so the sharer does no more work (ADR 0009's reason against simulcast stands).
  - The web asks for it with `scalabilityMode: 'L1T3'` on the share's transceiver (`join.ts`). A browser that refuses the mode
    sends one layer, as before; the SFU then forwards everything.
  - The desktop encoder sets each frame's reference buffers itself, as libvpx's `vp8_scalable_patterns` does (`share.rs`).
    libwebrtc's split of the bitrate: 40, 20, 40 %. str0m's VP8 packetizer cannot write VP8's own layer field (`TID`), so each
    frame's layer goes in the dependency descriptor (DD) header extension (`desktop/src/voice/layers.rs`); the SFU offers it.
- **The SFU reads each frame's layer** from the DD when there is one, else from VP8's payload descriptor (`TID`, `Y`), and keeps
  a per-viewer, per-track filter (`crates/vesper-sfu/src/layers.rs`): down a layer at any frame, up one at a switch point of that
  layer (VP8's `Y` bit, DD's `Switch`) or a keyframe. It writes each frame again with new picture ids, so a viewer sees a plain
  stream at a lower frame rate.
- **The layers follow each viewer's loss**, from its RTCP receiver reports (str0m's stats, every second): a report with more than
  5 % loss takes a layer away. After a backoff (4 s, doubled up to 32 s each time a step up fails) one layer goes back on trial
  for 4 s, and more than 2 % loss in that time takes it away again. Reports in the 1.5 s after a change still count packets from
  before it and are not acted on. A viewer that loses nothing keeps every layer.
- **Not str0m's bandwidth estimate in the SFU.** With BWE on, str0m also paces each viewer's media to 1.1 times the estimate, and
  it cannot pace without it. In the load test the estimates of free viewers dipped (a loaded test machine reads as a queue), the
  pacer held their video back, and they lost up to half their frames. An estimate also grows only a little above what is sent,
  so a viewer held under the top layer never showed room for it. Loss only shows a link that is really full.

Why:

- Measured with the load test, release build, on the dev machine (load average 15 to 40):
  `vesper-loadtest --speakers 4 --seconds 30 --sharers 1 --share-mbps 6 --layers 1 --squeeze-kbps 4000`. One person shares 6 Mbps
  of fake L1T3 frames at 60 fps; the last viewer's download is squeezed to 4 Mbps behind a 200 ms queue (in the fake client,
  `set_download_kbps`); frame rates over the run's second half. "Before" is the v2.4.0 server (main), which forwards every frame.

  | | Free viewers | Squeezed viewer | Its link dropped | Its voice loss | Server CPU |
  |---|---|---|---|---|---|
  | Before (2 runs) | 52.1 fps, gaps p95 23 ms | 5.1 to 5.9 fps, gaps p95 732 to 757 ms | 11 442 datagrams | 12.2 to 12.6 % | 3.3 % |
  | After (3 runs) | 51.5 to 51.9 fps, gaps p95 23 ms | 19.9 to 20.3 fps, gaps p50 38 ms, p95 82 to 85 ms | 2213 to 2288 | 1.7 to 2.6 % | 3.1 % |

  The sharer sends about 52 fps on that machine, so the free viewers get every frame, before and after. The squeezed viewer's
  longest gap after was 1.4 to 1.5 s: a step up on trial that did not fit, until its loss showed in a report.
- `a_viewer_without_the_top_layers_decodes_the_same_pictures` (`share.rs`): with layer 2, or layers 1 and 2, dropped, every
  remaining frame of the desktop encoder decodes to the same picture, bit for bit, as in the whole stream.
- `a_squeezed_viewer_gets_fewer_layers_and_the_others_every_frame` (`crates/vesper-sfu/tests/forwarding.rs`): the same scene in a
  test, with looser bounds for a debug build on a loaded machine.

Why (desktop sender):

- Measured by `a_desktop_share_follows_a_squeezed_upload` (`desktop/tests/share.rs`): a real server and SFU on loopback, the
  media through a test relay that squeezes the upload (`vesper_sfu::testing::link`, a rate limit behind a 200 ms queue), a share
  of faint noise at 320x180, 30 fps and 2.5 Mbps (it takes every bit it is given), squeezed to 1 Mbps for 14 s. On the dev
  machine, debug build, load average about 38; "before" is the same test with str0m's BWE turned off:

  | | encoder sends (kbps, per 2 s) | the upload dropped | viewer decoded |
  |---|---|---|---|
  | Before (fixed bitrate), squeezed 8 s, then 6 s | 2966, 2827, 2935, 2567, then 2538, 2764, 2895 | 2448, then 1847 datagrams | 3, then 0 pictures |
  | After, squeezed 8 s, then 6 s | 384, 816, 703, 569, then 568, 406, 830 | 0, then 0 | 168, then 121 pictures |

- libvpx's output follows `set_bitrate` with no keyframe (`a_new_bitrate_is_taken_in_place_without_a_keyframe`): 1881 kbps at
  2000, then 545 kbps at 500.
- libwebrtc sends its encoder at the estimate less audio; sending well under the estimate keeps a sender "application limited",
  and the estimate then hardly climbs. 85 % was tried first and held a free link's estimate down.

Consequences:

- A browser receiving a share from a client on a slow link is not helped: that is the sender's own estimate (the browser's, or
  the desktop's above). Layers help each viewer whose own download is the slow part.
- A squeezed viewer pays a short stall each time a step up fails, at most once per backoff (up to every 32 s).
- Temporal layers cost the encoder some compression: a frame refers to an older one than the newest. Not measured here.
- Firefox's support of `scalabilityMode` for VP8, Chrome's, and the web sender with it: not verified (no browser on the dev
  machine). Without it the web sends one layer, as before.

- On a free link, how fast the estimate climbs back depends on the machine. On the dev machine under load (load average 25 to 48
  on 20 threads) loopback round trips reached 200 to 500 ms, which str0m reads as a queue: the free link's estimate stayed near
  0.6 to 1.3 Mbps in some runs. So the test checks the squeezed link only and prints the rest. A real network: not verified.
- `str0m` is optimised in the desktop's dev profile, as the decoder and the echo canceller are; unoptimised, the debug SFU in the
  tests fell behind and its delays looked like a queue.
- The relay (`vesper_sfu::testing::link::Relay`) is test support: a UDP relay between the clients and the SFU, advertised as the
  SFU's address, that can squeeze each direction.

## 2026-12-25: the desktop sends as fast as the estimate allows, and hears of a slower link at once

str0m's pacer gives one packet, then wants the time again at once. The engine's loop waited on its socket in between, for a
millisecond at least and longer in practice, so a share got no faster than about 3.5 Mbps on any link. A long scroll takes 5 to
11 Mbps (libvpx's coarsest quantizer still makes that), and the rest waited in str0m's queue. The queue also held the estimate
down, which is the "stayed near 0.6 to 1.3 Mbps" above. The loop now handles the timeouts that are due before it reads the
socket again (`poll` in `desktop/src/voice/engine.rs`).

Two real desktop apps on one machine (bawn, release build, 17 s of a dense page scrolling, 1920x1200), the time from a frame's
encoding to its arrival at the viewer:

| | Smooth, before | Smooth, after | Sharp, before | Sharp, after |
|---|---|---|---|---|
| At the end of the scroll | 12.5 s | 11 ms | 6.4 s | 25 ms |
| Median | 6.3 s | 16 ms | 3.7 s | 15 ms |

The first 1 to 5 s are still up to 1.4 s late, while the estimate climbs.

With that, a share is well over 1 Mbps when its link drops to that, and two more things showed:

- **The estimate is not averaged any more** (`set_bwe_smoothing(false)`). With str0m's mean of 3 s the encoder heard of the
  slower link that much later. `a_desktop_share_follows_a_squeezed_upload`, squeezed to 1 Mbps, 8 runs each: the first 8 s lost
  0 to 1093 packets with the mean, 0 to 44 without; the next 6 s up to 579, then 0. On the free link before it both reached the
  same bitrate.
- **The call's socket asks for a receive buffer of 1 MiB.** The packets of a burst now come as fast as the link is, and a viewer's
  default buffer (about 100 KB of packets on Linux, 64 KB on Windows) lost 110 and 264 of them in the two scrolls above; none
  with the bigger one. Linux grants at most `net.core.rmem_max`, about 208 KiB unless raised.

Not verified: a real network, Windows.

## 2026-12-27: a viewer gets the top layer back without a keyframe

A viewer of a share from Chromium who was thinned on a bad link came back to half the frame rate, and stayed there until the
next keyframe. The SFU let a layer back in only at a frame whose DD says `Switch` for that layer. Chromium 158 says that of its
layer 1 frames (every other one), and never of layer 2: those are all `Discardable`. The desktop app marks its own, so its shares
were not affected.

- **The filter now reads which frames a frame refers to**, also in the DD, and holds a frame back only if it is above the
  viewer's layer or refers to a frame this viewer was not sent. A keyframe starts the list again. Without a DD it still waits for
  VP8's `Y` bit. The choice of layers (loss, backoff, trial) is the same as before.
- **What Chromium sends**, captured in the SFU: L1T3 with a DD on every frame, and nothing in VP8's own `TID` and `Y`. The tests in
  `layers.rs` use those descriptors.

Verified on bawn with headless Chromium 158 on both sides (the numbers are in
[testing/latency.md](../testing/latency.md#a-viewer-on-a-squeezed-download)). Verified that the decoder is safe: a captured share
of 1801 frames, thinned to layer 0 or 1 and back every 37 frames, decoded with libvpx. All 1363 frames that went out gave the same
picture, bit for bit, as in the whole stream. A filter that looks only at the layer number got 40 pictures wrong.

Not verified: a real network, Chrome on Windows, a browser with hardware VP8.
