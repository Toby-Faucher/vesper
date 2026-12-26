# 0012. The desktop app encodes its screen with libvpx, linked statically

Status: accepted, 2026-11-16; the bitrate is set in place since [ADR 0016](0016-share-follows-the-link.md). Supersedes the encoder part of [ADR 0011](0011-desktop-screen-share-send.md); its capture, threads,
peer connection and quality options stand.

Context: ADR 0011 chose `vp8-encoder`, pure Rust and single threaded, and said libvpx was the upgrade if 1080p was too slow. Measured
with `share_bench` (`desktop/src/voice/share.rs`) on an i7-12700, a release build, the image viewer scene scrolling 8 px a frame:
`vp8-encoder` took 17 to 18 ms for a 1080p frame, and turning the captured picture into I420 (scalar Rust at the source size,
then scaled) took another 5 ms at 1080p, 21 ms from 1440p and 33 ms from 4K. A 1440p screen sent sharp topped out near 26 fps and
a 4K screen near 20. The wire stays VP8: the SFU and the web viewers must not change.

Decision:

- **Encoder: libvpx 1.17.0** through `vpx-rs` (BSD-2-Clause, a safe API; libvpx is BSD-3-Clause) in realtime mode: one pass, no lag,
  constant bitrate, cpu-used -6 (a fixed speed 6, WebRTC's VP8 setting), screen content mode, error resilient, one thread up to 1080p at 60
  fps and two above (up to 8, half the cores, until 2026-11-29; see below), no automatic keyframes (a viewer's PLI or a new encoder makes one). Times are on the 90 kHz RTP clock, so a new frame
  rate needs nothing. The rate buffer starts full (libvpx's default starts it at 4 s of an optimal 5 and underspends until it
  fills). A new bitrate starts a new encoder (vpx-rs cannot change it in place), which costs one keyframe when the share dialog's
  bitrate is changed.
- **Linked statically on both systems**, so the Linux tarball and AppImage do not depend on a distro's libvpx soname.
  `scripts/build-libvpx.sh` puts it in `desktop/.libvpx/` and `desktop/.cargo/config.toml` points the build there. Linux: built from
  the pinned v1.17.0 source tarball (sha256 checked) with nasm, runtime CPU detection on. Windows: vcpkg's libvpx, triplet
  `x64-windows-static` built for release only (a static library on the static C runtime, `/MT`, as `desktop/.cargo/config.toml` asks
  rustc for; it was `x64-windows-static-md` on the dynamic runtime until static CRT, so the exe needs no VC++ redistributable). CI caches the folder,
  keyed on the script.
- **Two crates patched in `desktop/vendor/`**: `vpx-rs` 0.2.1 passed cpu-used as a pointer, so libvpx clamped its bits to 16 or -16
  and ignored the speed asked for; `env-libvpx-sys` 5.1.3 uses bindgen 0.68, which wrote libvpx's config structs as opaque with
  libclang 23 (Arch). Each `PATCHED.txt` says what changed.
- **Conversion**: a bigger screen is scaled down in RGB first (`fast_image_resize`, box filter, as `vp8-encoder`'s scaler averaged the
  area), then turned into I420 with `yuv` (SIMD, BT.601 limited range, as before). The sent size is always even (I420 needs it) and an
  odd edge is cropped.
- `vp8-encoder` stays as a dev-dependency: the tests' fake sharers use it.

Why:

- `share_bench` before and after, per frame (convert+scale, then encode, at 8 Mbps, scrolling):

  | Screen, sent at | Before | After |
  |---|---|---|
  | 1080p, 1920x1080 | 4.7 + 16.9 ms | 0.5 + 2.4 ms |
  | 1440p, 1920x1080 | 20.6 + 18.2 ms | 3.9 + 2.2 ms |
  | 4K, 1920x1080 | 32.7 + 18.1 ms | 4.8 + 2.3 ms |
  | 1080p, 1280x720 | 10.2 + 12.2 ms | 1.5 + 2.2 ms |
  | 1440p, 1280x720 | 14.3 + 7.7 ms | 1.9 + 1.2 ms |
  | 4K, 1280x720 | 28.0 + 13.6 ms | 3.2 + 2.3 ms |

- Quality for the bytes, as luma PSNR against the encoder's input after the viewers' decoder (`vp8-decoder`), both encoders fed
  the new conversion, scrolling. At 8 Mbps (40 frames, PSNR of frames 5 to 39) libvpx is sharper with fewer bytes everywhere,
  for example 1080p sent at 1080p 55.8 dB at 20 KB a frame before, 57.0 dB at 11 KB after; 4K sent at 1080p 54.6 dB at 17 KB,
  55.6 dB at 9 KB. At 2 Mbps (150 frames, a 7 KB budget) `vp8-encoder` overshoots to 8 KB and libvpx keeps to 7 KB or less:
  1080p at 1080p 51.6 dB before, 50.0 dB after; 1080p at 720p 44.5, 44.1; 1440p at 1080p 52.8, 53.6; 1440p at 720p 53.4,
  55.3 (at 4 KB); 4K at 1080p 50.9, 50.9; 4K at 720p 45.5, 45.8. So at a tight bitrate a 1080p screen sent at 1080p is
  1.6 dB softer, with fewer bytes; the others are equal or better.
- cpu-used -8 and faster were no quicker on a scroll, sent about twice the bytes and lost 3 to 11 dB; -6 is also WebRTC's choice.
  WebRTC's small rate buffer (0.5 s to 1 s) capped the keyframe at half the size and lost up to 8 dB here, so it is not used
  (changed on 2026-12-25, below).

Consequences:

- Every desktop build needs `scripts/build-libvpx.sh` first ([dev.md](../dev.md)). On Linux that is a C compiler, make and nasm (or
  the pinned nasm it builds); on Windows, vcpkg, which the GitHub runners have. A cold CI cache adds the libvpx build (about 20 s
  on Linux, a few minutes through vcpkg on Windows).
- The Windows libvpx version is whatever the runner's vcpkg port ships (the script prints it); only the Linux build is pinned.
- libvpx is C, so `unsafe` code now runs in the encoder (inside `vpx-rs` and libvpx, not in our crate, where `unsafe` stays
  forbidden).
- `desktop/package/THIRD-PARTY.txt` carries libvpx's and vpx-rs's licences and says where `env-libvpx-sys`'s MPL source is.

Verified: on Linux (Arch, the dev machine): `share_bench` above; `colours_survive_the_conversion_and_the_codec` decodes libvpx's VP8
with `vp8-decoder` and checks the colours; `desktop/tests/share.rs` and the other desktop tests pass. CI builds, lints and tests the
desktop app on Linux and Windows, and the `desktop-package` run builds the four packages. Not verified: a real share from a real
Windows PC or from Toby's Framework 12 laptop (slower cores, so the timings above will be higher there), across a real network,
or the packages started on another distro.

## 2026-11-29: one encoder thread

The encoder had half the cores, up to 8 threads. Each thread more costs CPU, and on a busy machine a lot more: libvpx's
threads likely spin while they wait for each other's rows. `share_bench` (release, a page of text, 4 s at the preset's
frame rate) with a thread count forced for the run, CPU time of the process per encoded frame, and the wall time:

| Machine | Threads | 1080p60 scrolling: CPU, wall | 1440p15 scrolling: CPU, wall | 1080p60 bitrate sent (of 4 Mbps) |
|---|---|---|---|---|
| GitHub runner, 4 vCPU (Xeon 6975P-C), quiet, 2 runs | 1 | 8.0 to 8.5 ms, 8.1 ms | 15.1 to 15.3 ms, 15.2 to 15.4 ms | |
| | 2 | 11.8 to 11.9 ms, 6.7 ms | 16.4 to 17.5 ms, 9.8 ms | |
| | 4 or 8 | 16.3 to 16.6 ms, 5.2 to 5.4 ms | 25.4 to 27.0 ms, 9.2 to 9.3 ms | |
| bawn (i7-12700, 20 threads), load 9 | 1 | 7.7 ms, 7.9 ms | 29.2 ms, 30.3 ms | 3785 kbps |
| | 8 | 23.4 ms, 5.1 ms | 25.9 ms, 6.0 ms | 5146 kbps |
| bawn, load 20 to 42 | 1 | 14.7 to 15.3 ms, 15.0 to 15.5 ms | 28.3 to 30.2 ms, 28.4 to 29.8 ms | 3785 kbps |
| | 2 | 28.2 to 35.0 ms, 21.3 to 29.0 ms | 43.4 to 51.7 ms, 32.6 to 42.0 ms | 4727 kbps |
| | 4 | 135.5 to 148.6 ms, 50.4 to 61.8 ms | 128.6 to 168.8 ms, 49.1 to 66.8 ms | 4908 kbps |
| | 8 | 283 to 480 ms, 59 to 129 ms | 399 to 427 ms, 80 to 94 ms | 5146 kbps |

So the encoder takes one thread up to 1080p at 60 fps (both presets) and two above it (`threads` in
`desktop/src/voice/share.rs`). A share at 1080p60 then takes about half a core on these machines instead of one to many.
Quality is the same or better on bawn: at 1080p60 luma PSNR is within 0.4 dB at every count (26.3 to 26.6 dB scrolling,
48.4 to 49.7 dB still); at 1440p15 scrolling one thread gave 31.3 dB and eight 29.3 dB. With more
threads libvpx also sent more than its target (5146 kbps of 4000 at 8 threads, 3785 at one). A new frame rate keeps the
encoder's threads; only a new size picks them again.

Not verified: a slow laptop (the Framework 12) at 1080p60 on one thread, where 8 ms a frame may be 15 or more; it then
sends fewer frames rather than falling behind (the encode loop takes the newest picture).

## 2026-11-29: a still screen is not encoded again once it is sharp

The fixed count of frames here (`SETTLE`) is replaced by the section of 2026-12-25.

X11 capture sends a picture every frame, changed or not, and each was converted and encoded. libvpx sharpens a still picture
with each frame it encodes: `share_bench`'s page of text right after a scroll went from 26 dB to 50 dB of luma PSNR in about
180 frames at 1080p60 (3 s), and from 31 to 50 dB in about 120 frames at 1440p15 (8 s). Encoding it at a lower frame rate does
not sharpen it as fast per second: at 5 fps 1080p reached 42 dB after 3 s, at 2 fps 34 dB.

So the encoder takes `SETTLE` (180) frames of a picture after it changes, or from a keyframe on, then skips the same picture
until it changes (`Shot::same_picture`) or a viewer asks for a keyframe. A still screen then sends nothing, and the share's
figures read 0 fps. Measured with the real send path and a still 1080p page at 60 pictures a second (load 27 to 30, two runs
each): the process used 85% of a core before, 12% after, most of it the test screen copying each picture.

Damage-driven capture (Windows, most Wayland compositors) sends no picture while nothing changes, so before this the encoder
stopped at once, before the picture was sharp: a text page that stopped after a scroll stayed at about 25 to 29 dB, blurry,
until something changed. Now the encoder takes the picture it holds again at the frame rate until `SETTLE`, converted once.
Measured with the real send path and a fake damage-driven screen that scrolls a text page for 1 s, then sends nothing (load
27 to 30, two runs each; the viewer's decoder, luma PSNR of the picture the viewer keeps against the last one shown):

| Preset | Before | After | Frames after the scroll | CPU for them |
|---|---|---|---|---|
| Smooth, 1080p60 | 25.3 dB | 48.8 to 52.6 dB | 175 to 178, about 3 s | 2.35 to 2.76 s |
| Sharp, 1440p15 | 25.3 to 29.3 dB | 51.5 to 53.0 dB | 177 to 178, about 12 s | 4.5 to 4.7 s |

Not measured on a real Windows or Wayland share.

## 2026-12-25: a frame is encoded when it shows something new or makes the picture sharper

A share heats up the sharer's computer, and most of its frames showed nothing new. The encoder made one every tick of the
frame rate for 3 s after any change, so someone typing cost 60 encodes a second, and a 24 fps video cost 60 too.

`Pace` in `desktop/src/voice/share.rs` now decides when a frame is encoded:

- A changed picture is encoded at once, at most at the share's frame rate, unless the link still needs more than 1 s for the
  frames before. A long scroll takes more than the bitrate at any quantizer; its frames then come slower instead of ever later.
- The same picture is encoded again to make it sharper: every 33 ms while it is coarse (quantizer 30 or more), else every
  100 ms, and only when the link is nearly done with the frames before. It stops after 4 fine frames in a row (quantizer 6 or
  less), or 60 frames.
- When encoding a changed picture takes longer than a tick on average, the rate is halved, evenly, down to a quarter. The full
  rate is tried again after 2 s, then after longer waits (32 s at most) while it keeps failing.

What libvpx is told changed with it:

- Its rate buffer is 2 s, not 5. With 5 s a long scroll ran seconds of bitrate ahead, and the page it stopped at stayed blurred
  that much longer. The keyframe is smaller and the frames right after it fill in the rest.
- The cost is on a link that suddenly shrinks to 1 Mbps (`a_desktop_share_follows_a_squeezed_upload`): the picture froze once, for
  0.7 to 1.2 s, in 8 of 48 runs, and in none of 24 with a frame every tick. A 1 s rate buffer was worse (8 of 24). Likely cause:
  single frames are bigger, so more is on its way when the link shrinks.
- That freeze is one lost packet that is not sent again for up to 1 s. str0m stops all resends while they are over 15 % of what a
  stream sent in the last second. At 50 or 90 % one of 48 runs froze that long at 1 Mbps (30 % changed nothing), but at 600 kbps
  and 50 % the link dropped 4 times as many packets in the first 8 s (378, not 94, 32 runs each), and voice is on that link too.
  So 15 % stays.
- A changed picture counts for 66 ms of the bitrate at most (or one tick, if that is longer), however long ago the last frame was,
  and a frame that sharpens a picture gets 150 ms of it. With the real time, one letter after a pause went out as a burst of 150
  to 370 KB.
- libvpx is told that a frame that sharpens a picture lasts 25 ms, at every frame rate. With a tick of 30 fps in its place it kept
  to coarse quantizers while someone typed, so the picture was encoded 25 times a second, not 12, and was no sharper (`BENCH=pace`
  with `BENCH_FPS=30`, five typing speeds). Why it does that is not known.
- Blocks that barely differ from the last frame are copied (`static-thresh` 1). It takes about 30 % off a mostly still frame.

Measured on bawn (i7-12700) with `BENCH=pace` (`share_bench`, [dev.md](../dev.md)): 38 s of someone's screen, a screenshot of a
terminal at 1920x1200 sent Smooth. "Before" is a frame every tick, with the new libvpx settings. Luma PSNR of what the viewer sees
at each moment against the screen, and the encoder's time a second:

| Link | | Page changes | Typing | 24 fps video | After a scroll | Encoder, all of it |
|---|---|---|---|---|---|---|
| 5 Mbps | before | 30.0 dB, 312 ms | 41.8 dB, 344 ms | 17.6 dB, 525 ms | 30.3 dB, 331 ms | 386 ms |
| | after | 30.7 dB, 77 ms | 44.0 dB, 119 ms | 17.8 dB, 260 ms | 34.6 dB, 137 ms | 180 ms |
| 4 Mbps | before | 28.4 dB, 305 ms | 35.8 dB, 346 ms | 17.5 dB, 534 ms | 23.0 dB, 323 ms | 386 ms |
| | after | 29.5 dB, 73 ms | 40.9 dB, 100 ms | 17.7 dB, 247 ms | 31.3 dB, 141 ms | 164 ms |
| 1.25 Mbps, share at 1 Mbps | before | 24.1 dB, 340 ms | 25.7 dB, 297 ms | 17.4 dB, 462 ms | 19.0 dB, 216 ms | 347 ms |
| | after | 22.7 dB, 73 ms | 30.2 dB, 111 ms | 17.7 dB, 175 ms | 23.5 dB, 102 ms | 112 ms |

The latest a frame arrived, in that order of links: 1.5, 3.0 and 10.1 s before, 1.4, 1.8 and 1.7 s after.

Small changes to the timing move a cell by 1 to 2 dB either way, so only typing and the page after a scroll differ in quality. A
long scroll costs the same here, where every tick has a new picture.

A real share between two desktop apps (headless sway, wlroots portal, 1920x1200, one run each, the app before this change against
this), CPU of the sharer's app, compositor, portal and PipeWire together as a share of one core, call included:

| | Smooth before | Smooth after | Sharp before | Sharp after |
|---|---|---|---|---|
| Typing | 62 % | 51 % | 46 % | 32 % |
| 24 fps video | 90 % | 75 % | | |
| Scrolling | 116 % | 87 % | 74 % | 70 % |
| Still | 29 % | 28 % | | |

The clock was about half as fast in the "Smooth after" typing run, so its saving is larger than it looks: the encoder's thread
went from 45 % to 21 %. In the long Smooth scroll a frame reached the viewer 417 ms after it was encoded before and 9 ms after
(median).

That portal gave about 24 pictures a second, so "before" mostly encoded repeats. Not measured: Windows, X11, a laptop, and a
portal that gives 60 pictures a second.
