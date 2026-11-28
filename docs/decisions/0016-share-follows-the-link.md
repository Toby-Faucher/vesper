# 0016. A screen share follows the link it is sent on

Status: accepted, 2026-11-28. Changes the bitrate part of [ADR 0012](0012-desktop-share-libvpx.md); builds on
[ADR 0013](0013-share-presets.md) (the presets set the most a share sends).

Context: The web app's share already follows its upload: the browser's own bandwidth estimate drives its encoder. The desktop app
sent a fixed bitrate. Its str0m peer had no bandwidth estimate (BWE), and vpx-rs could not change libvpx's bitrate without a new
encoder and a keyframe. On an upload slower than the share's bitrate the link dropped packets for as long as the share ran, and
viewers saw a frozen picture.

Decision (desktop sender):

- **str0m's BWE is on** for the desktop's peer. It estimates the upload from the SFU's transport-wide feedback (TWCC), with
  str0m's delay- and loss-based controllers (a port of libwebrtc's). The estimate is str0m's mean of the last 3 s (its default).
- **The encoder follows the estimate** (`Follow` in `desktop/src/voice/share.rs`): 95 % of the estimate less 80 kbps of voice,
  never above the share's own bitrate (the preset's or the share dialog's) and never under 300 kbps. Down as soon as the estimate
  drops by more than 5 %, up at most once a second. Without an estimate (no feedback) the share sends its own bitrate, as before.
- **The bitrate changes in place**: a patched vpx-rs calls `vpx_codec_enc_config_set`, as libwebrtc's VP8 `SetRates` does. No
  new encoder, no keyframe, also for the share dialog's bitrate.
- **Each time the encoder turns on** (someone starts watching), the estimate starts again from the share's own bitrate, so a
  share on a fast upload starts as sharp as before, and str0m brings it down within a second on a slower one. While watched,
  str0m probes for room for the share's own bitrate.

Why:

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

- On a free link, how fast the estimate climbs back depends on the machine. On the dev machine under load (load average 25 to 48
  on 20 threads) loopback round trips reached 200 to 500 ms, which str0m reads as a queue: the free link's estimate stayed near
  0.6 to 1.3 Mbps in some runs. So the test checks the squeezed link only and prints the rest. A real network: not verified.
- `str0m` is optimised in the desktop's dev profile, as the decoder and the echo canceller are; unoptimised, the debug SFU in the
  tests fell behind and its delays looked like a queue.
- The relay (`vesper_sfu::testing::link::Relay`) is test support: a UDP relay between the clients and the SFU, advertised as the
  SFU's address, that can squeeze each direction.
