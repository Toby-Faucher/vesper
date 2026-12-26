# 0013. Sharp and Smooth are presets of frame rate, size and bitrate, the same on web and desktop

Status: accepted, 2026-11-28; Smooth's bitrate lowered to 4 Mbps on 2026-11-29, and its frame rate on the web to 30 fps on 2026-12-25 (both below). Changes goal 2 of the [screen share spec](../superpowers/specs/2026-11-09-screen-share-design.md)
(a share at the screen's own size) and the quality options of [ADR 0011](0011-desktop-screen-share-send.md).

Context: "Keep text sharp" and "Keep motion smooth" only set the browser's content hint and degradation preference. The web sent
Sharp at 60 fps and at the screen's own size, so a 4K screen went out at 4K and 60 fps in at most 10 Mbps. The desktop app capped
Sharp at 1080p and Smooth at 720p, both at the frame rate picked (30 or 60). Other apps send text at a high size and a low frame
rate:

- LiveKit's screen presets (`ScreenSharePresets`, client-sdk-js `src/room/track/options.ts`): 1080p at 15 fps in 2.5 Mbps, 1080p at
  30 fps in 5 Mbps, the screen's own size at 30 fps in 7 Mbps. Capture defaults to 1080p, and screen share to `maintain-resolution`.
- Jitsi (lib-jitsi-meet `ScreenObtainer.ts`, `StandardVideoQualitySettings.ts`): screens at 5 fps by default with the content hint
  `detail` (`motion` above 5 fps), 2.5 Mbps for a screen in every codec.

Decision:

| | Sharp: text, code, slides | Smooth: video, games |
|---|---|---|
| Frame rate | 15 fps | 60 fps; on the web 30 fps since 2026-12-25 |
| Size | up to 1440p (2560x1440 worth of pixels, any shape) | up to 1080p (1920x1080 worth of pixels) |
| Bitrate | 4 Mbps | 4 Mbps (8 Mbps, and 5 Mbps at 30 fps or less, until 2026-11-29) |
| Web content hint, degradation | `detail`, `maintain-resolution` | `motion`, `maintain-framerate` |

- The same on both clients: `web/src/lib/share/presets.ts` and `desktop/src/voice/share.rs` (`preset`, `PRESET_KBPS`, `Size`).
  Each has a test with the same numbers.
- Sharp's 4 Mbps is LiveKit's 1080p15 (2.5 Mbps) scaled to 1440p's 1.8 times the pixels. Smooth's 5 Mbps is LiveKit's 1080p30;
  60 fps gets 8 Mbps, the web's old unmeasured suggestion.
- The dialog asks "What are you sharing?" first. The choice sets the frame rate, size and bitrate; each can then be changed:
  5, 15, 30 or 60 fps; up to 1080p, up to 1440p, or "The screen's own size"; 0.5 to 30 Mbps. A changed preset or frame rate moves
  the bitrate too, until the person moves the slider; then their bitrate is kept and saved.
- On the web the upload test still limits the bitrate (half the upload, at most 10 Mbps) and so does Firefox's ceiling, now for the
  size sent, not the size captured. The web captures the screen at its own size and the encoder scales it down
  (`scaleResolutionDownBy`), so the size can change while sharing and works the same in Firefox.
- The server takes 1 to 60 fps in `share_start` (it took only 30 or 60). It only shows the number; the room budget counts bitrate.
- Saved choices from before: Sharp keeps Sharp and takes the preset's frame rate (nearly everyone had the old default of 60), Smooth
  keeps its 30 or 60 fps, both take the preset's size, and the saved bitrate is dropped (it was the old suggestion). Web:
  `vesper.share` gets `v: 2`; desktop: `share_version: 2` in the settings file.

Measured on bawn (i7-12700), 2026-11-28, with the machine busy (load 30 to 50 from other jobs), so times are not valid:

- Desktop, `share_bench` (release, libvpx, a page of made-up text scrolling 8 px a frame or still, 4 s at the preset's frame rate).
  What libvpx sent: Sharp 2.9 to 3.7 Mbps scrolling and 0.5 to 2.7 Mbps still, of 4 Mbps; Smooth 60 fps 6.7 to 7.2 Mbps
  scrolling and about 1 Mbps still, of 8 Mbps; Smooth 30 fps 4.1 to 4.3 Mbps scrolling, of 5 Mbps. Luma PSNR still: 50 to 55 dB.
  Scrolling text from a 4K screen sent at 1440p in 4 Mbps came out at 25 dB, so text that scrolls fast blurs; still text is sharp.
  The frame times (80 to 170 ms) are the busy machine's: ADR 0012 measured about 3 ms for a 1080p frame on the idle machine.
- Web, Chromium 158 headless, a fake 3840x2160 screen of text sent over two RTCPeerConnections in one page with each preset's
  encoding: Sharp went out at 2560x1440, Smooth at 1280x720 or 960x540 (Chromium lowered it under the CPU load, as
  `maintain-framerate` allows), the old Sharp at 3840x2160. Frame rates (4 to 17 fps) were limited by the busy CPU, so they say
  nothing about the presets.

Not verified: a real screen and a real call on either client, Firefox, Windows, and frame rates and frame times on an idle machine.

Consequences: text looks the same or sharper for less upload, and a 4K screen no longer asks for 4K at 60 fps. Fast scrolling or
video in Sharp shows at 15 fps, which is what Smooth is for. A 4K screen in Sharp sends 1440p: "The screen's own size" is there
for small text on a big screen.

## 2026-11-29: Smooth starts at 4 Mbps

Smooth now starts at 4 Mbps at every frame rate, as Sharp does. Toby chose it after the squeeze test (`web/e2e/share-squeeze.mjs`):
a web sender at 8 Mbps whose upload drops to 1 Mbps sends about a second of video into a link that cannot take it, and the
viewer freezes for about 5 s. At 4 Mbps the relay dropped about half as many packets, and the frame rate came back sooner.
Picture quality on a free link is lower: the encoder's QP rose from 38 to 59 at 1080p60 and from 7 to 20 at 720p30 on the
test's hard synthetic picture. The runs and the table are in [latency.md](../testing/latency.md#a-web-sender-on-a-squeezed-upload).
The desktop app follows its upload's estimate itself (ADR 0016), but takes the same number so the presets stay the same.
The person can still raise the bitrate in the share dialog.

## 2026-12-25: Smooth starts at 30 fps on the web

Smooth now starts at 30 fps in the web app. Toby chose it from the table below: a share heats up the sharer's laptop, and 30 fps
costs it less. 60 fps stays in the share dialog.

Firefox sharing 1920x1200 at 4 Mbps with one viewer (`web/e2e/share-cost.mjs`, on bawn, i7-12700). Billions of CPU cycles a second
for all of the sharer's browser, call included. Two runs each for 60 and 30 fps, one for Sharp:

| Content | Smooth at 60 fps | Smooth at 30 fps | Sharp (15 fps) |
|---|---|---|---|
| Scrolling | 9.9; the viewer got 32 fps | 8.1 (18 % less); 30 fps | 5.1 |
| Video | 10.3; 60 fps, QP 79 | 6.4 (38 % less); 30 fps, QP 64 | 4.2 |
| Still screen | 8.4 | 4.8 (43 % less) | 3.0 |

- What it costs: video and games move at 30 fps. The viewer did get 60 in the video test, so the difference can be seen. Each frame
  is sharper, because it gets twice the bits.
- A saved 60 fps is kept. The browser saves the frame rate with every share, picked by hand or not, so everyone who shared with
  Smooth before keeps 60 until they pick 30, or pick Sharp and then Smooth again.
- The desktop app's Smooth still starts at 60 fps.

Not verified: Zen, a laptop, and a viewer with a real screen (it was headless Chromium).
