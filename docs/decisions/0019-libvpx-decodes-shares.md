# 0019. The desktop app decodes screen shares with libvpx, behind checks

Status: accepted, 2026-11-29 (Toby). The pure Rust decoder stays as a fallback for v2.6 only.

Context: the desktop app decoded each watched share with `vp8-decoder`, pure Rust: 5 to 17 ms for a 1080p frame, a large part
of a viewer's CPU. libvpx, already linked for the share encoder ([ADR 0012](0012-desktop-share-libvpx.md)), decodes VP8 about
3 times faster by estimate (measured below: 1.5 to 1.8 times). But the decoder parses video from other people in the call: untrusted input, now read by C code. Toby took that
trade on 2026-11-29, on the condition that it is done with care.

Decision:

- **Decoder: libvpx 1.17.0**, the newest release, through the vendored `vpx-rs`, in `desktop/vp8` (`vesper-vp8`). One thread, no
  post-processing, no error concealment, no input fragments.
- **Pinned and checked.** `scripts/build-libvpx.sh` builds the same tarball (sha256) on Linux, and on Windows pins vcpkg's port to
  it with an overlay (vcpkg's own port was 1.16.0, without 1.17.0's VP8 decoder fixes). The test `the_pinned_libvpx_is_linked`
  fails on both systems when another version is linked, and at run time a libvpx older than 1.17.0 is never used: the app falls
  back to the Rust decoder.
- **Checks before libvpx sees a frame**, in Rust: at most 8 MB; a VP8 header (version 0 to 3, a keyframe's start code, a first
  partition that fits in the frame); a keyframe of at most 4096x2304 in area (the Rust decoder's limit, so both take the same
  streams); and an interframe only after a keyframe this decoder took. A frame that fails is never handed over.
- **A decoder per share**, on that share's own thread, as before. libvpx's state is dropped after any error and on each keyframe
  of a new size, so the next keyframe starts a fresh decoder: a bad stream leaves nothing behind, and libvpx's resize paths are
  never used. Each picture is checked to be 8-bit I420 of the size the keyframe said, with planes long enough for its strides.
- **Three fixes to `vpx-rs`'s decoder side** (`desktop/vendor/vpx-rs/PATCHED.txt`): a decoded image borrows the decoder, so the
  next decode cannot start while it is alive (0.2.1 let it outlive the buffers it pointed into); each plane's slice covers its
  visible rows only (0.2.1's V plane slice ran past the end of libvpx's frame buffer); and a call for the version linked.
- **Fallback:** `VESPER_VP8_DECODER=rust` decodes with `vp8-decoder` as before ([env.md](../env.md)). It goes in the release
  after v2.6.

Why:

- `watch_bench` (the end of `share_bench` in `desktop/src/voice/share.rs`, `BENCH=watch`, release, a page of made-up text scrolling 8 px a frame at 30 fps, 4 Mbps, 120
  frames), CPU time per frame on the dev machine (bawn, pinned to cores 0 to 15, busy; the fastest of three rounds, the same in
  two runs within 0.5 ms):

  | Size | Rust decode | libvpx decode | Rust decode + BGRA | libvpx decode + BGRA | Viewer at 30 fps, Rust / libvpx |
  |---|---|---|---|---|---|
  | 1280x720 | 4.1 ms | 2.7 ms | 4.6 ms | 3.2 ms | 14% / 10% of a core |
  | 1920x1080 | 6.8 ms | 4.1 ms | 8.3 ms | 5.4 ms | 25% / 16% |
  | 2560x1440 | 10.7 ms | 6.1 ms | 13.1 ms | 8.5 ms | 39% / 25% |

  libvpx decodes 1.5 times as fast at 720p and 1.7 to 1.8 times at 1080p and 1440p: less than the 3 times estimated, as
  `vp8-decoder` already has SSE2 paths. A viewer's whole thread (decode and BGRA) costs about a third less.

- **The same pictures.** VP8 decoding is exact, and the two decoders give byte-identical I420 on every valid stream tried:
  the share encoder's own output at 362x202 (`both_decoders_give_the_same_picture_of_a_share`), `vp8-encoder`'s at three sizes
  odd and even (`both_decoders_give_the_same_picture`), and 120 frames each at 720p, 1080p and 1440p in `watch_bench`, which
  fails if any differs.
- **Fuzzed.** `desktop/vp8/fuzz` (cargo-fuzz) feeds streams of frames through the libvpx path, with libvpx itself built with
  AddressSanitizer and coverage ([dev.md](../dev.md)). On bawn, 2026-11-29: about 62 minutes in two runs, 6 workers at nice 15, 561,000 streams, 0
  crashes, out-of-memory errors or timeouts; 1,902 coverage edges, a corpus of 1,074 streams grown from 15 seeds.
- libvpx's own VP8 decoder is fuzzed continuously by OSS-Fuzz and ships in every browser; the Rust decoder has neither.

Risks left:

- **A libvpx bug we have not found**: memory corruption in a C parser fed by other call members. The checks above narrow what
  reaches it; they do not make it safe. A new libvpx release with a VP8 decoder fix means a bump of `VERSION` and of the test.
  After 1.17.0, libvpx's main branch fixed three more VP8 decoder bugs: two in the multithreaded decoder and one with input
  fragments, neither of which the app uses; the third rejects oversized keyframes before allocating, which our own size check
  does first.
- **Pixels on corrupt streams can differ** between the two decoders. A differential fuzz run found frames that both accept and
  decode a few pixels apart, all from mutated (invalid) streams. Not a safety problem; the cause was not looked into.
- **Not verified:** the Windows build of the overlay port on a Windows machine (CI builds it), and a real call between two
  machines.
