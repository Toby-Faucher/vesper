# What watching a screen share costs in the web app

Measured 2026-12-27 on v3.1.0 for Firefox (Zen is Firefox). Result: nothing in the page's own code or styles is worth changing.
The cost is the DeepFilterNet noise filter of your own microphone (part of any call), software VP8 decoding, and the picture's frame rate.

## How

`web/e2e/share-cost.mjs --side watch`: a real server, a Firefox 160 sharer (1920x1200 screen, a moving test video, sent at
1821x1138 in 4 Mbps) and a Firefox 160 watcher in a 1440x900 window (the share is drawn at 1114x626), on bawn's i7-12700 with
its Intel UHD 770. Two runs side by side on separate performance cores, 12 s each. bawn was shared with other jobs, so the main
figure is user-space instructions (G/s, billions a second): repeats differ by about 1 %. CPU time is in % of one core and moved by up to 10 points.

## Ranked costs

Firefox, watching a Smooth share at 60 fps, DeepFilterNet on. Total 2.78 G/s, 68 % CPU (3 runs, 2.76 to 2.79).

| Cost | G/s | CPU | Where | Part of watching? |
|---|---|---|---|---|
| VP8 decoding, in software | 1.13 | 16 % | media decoder process | yes |
| DeepFilterNet on your own mic | 1.09 | 14 % | tab, worker | no, any call |
| The rest of the call (audio, WebRTC, page) | 0.35 | 19 % | mostly tab | no |
| Drawing the video | 0.14 | 12 %, and about 36 % of the GPU's time | main process | yes |
| Receiving the video, in the tab | 0.04 | 3 % | tab | yes |

The mic filter is the difference between DeepFilterNet and the browser's filter at 30 fps. The call is a run with no share.

| Case (DeepFilterNet unless said) | Runs | Total G/s | Decoder G/s | CPU | GPU render |
|---|---|---|---|---|---|
| Smooth, 60 fps (the desktop app's default) | 3 | 2.78 | 1.13 | 68 % | 36 % |
| Smooth, 30 fps (the web app's default) | 3 | 2.30 | 0.70 | 56 % | 19 % |
| Sharp, 15 fps, 1920x1200 | 2 | 1.99 | 0.44 | 51 % | 13 % |
| In the call, no share | 2 | 1.44 | 0 | 34 % | 0 % |
| Smooth 30, muted | 2 | 2.31 | 0.70 | 48 % | 19 % |
| Smooth 30, RNNoise | 2 | 1.22 | 0.71 | 36 % | 20 % |
| Smooth 30, the browser's filter | 2 | 1.18 | 0.70 | 33 to 40 % | 18 to 26 % |
| Chromium, Smooth 30 | 1 | 2.06 | in the renderer | 65 % | 5 % |
| Chromium, Smooth 30, the browser's filter | 1 | 1.12 | in the renderer | 49 % | 5 % |

## Ruled out

- **Rounded corners, the labels and toolbar over the video, the panel's clip, the glow.** Taken away with injected styles, the
  instructions stay the same (medians 1.13 to 1.19 G/s against 1.15 with the browser's filter at 30 fps, one or two runs each) and
  GPU time shows no saving.
- **Stats, speaking marks, the call timer.** The tab's main thread takes about 2 % of a core in all.
- **A hidden tab.** The decoder is at 0 in a background tab: the app stops watching after 10 s, because Firefox 160 has
  `requestPictureInPicture`. A Firefox without it keeps decoding ([known issues](../known-issues.md)).

## Why the decoder is slow, and what would help

Vesper's shares are VP8 only. bawn's GPU driver lists no VP8 decoder (`vainfo`), but it has H.264, HEVC, VP9 and AV1. The laptop's
i3-1315U has the same generation of video hardware, so the same is expected there (not checked). A separate two-connection page
in the same Firefox, 4 Mbps, one 8 s run each (the sending half could not keep up, so frame rates differ):

| Codec | Got | Decoder process | GPU video engine |
|---|---|---|---|
| VP8 | 1920x1080, 7.8 fps | 0.499 G/s, 11.7 % CPU | not used |
| VP8 | 1280x720, 15.4 fps | 0.441 G/s, 10.4 % CPU | not used |
| VP9 | 1920x1080, 7.3 fps | 0.764 G/s, 11.4 % CPU | not used |
| H.264 | 1280x720, 12.1 fps | 0.010 G/s, 1.9 % CPU | listed, under 0.1 % |
| AV1 | 1920x1080, 14.3 fps | 0.007 G/s, 1.1 % CPU | 1.3 % |

## Proposals (none is built)

1. **Now, no code: RNNoise in Settings, Voice.** Takes 1.08 of 2.30 G/s off at 30 fps. It filters less well than DeepFilterNet.
2. **Smallest code change: a viewer can ask for at most 30 fps.** Shares already go out in three temporal layers and the SFU
   already drops layers per viewer ([ADR 0016](../decisions/0016-share-follows-the-link.md)). An optional `max_fps` on `watch` would
   cap the layer. For a 60 fps share it should save what 60 to 30 fps saves above: 0.48 G/s and about half the GPU time. Needs
   the protocol, the SFU and a control in the tile. The picture moves less smoothly, so it is a choice, not a default.
3. **The biggest gain for watching: shares in H.264 or AV1**, which this GPU decodes. It needs the SFU, both senders, the desktop
   decoder and a new way to drop layers (today's reads VP8), and a fallback for people whose machine cannot decode or encode it.
4. **A muted mic still runs DeepFilterNet**, on purpose: the "You are muted" hint listens to its output. Listening another way
   would let the filter rest while muted.

## Not measured

The laptop itself, Zen's own window effects, a real network, and a game running beside it.
