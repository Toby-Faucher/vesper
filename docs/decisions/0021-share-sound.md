# 0021. A screen share carries its sound on a second audio line

Status: proposed, 2026-12-28. Toby asked for it on 2026-12-27. Extends [ADR 0009](0009-video-in-the-sfu.md) (one audio and at most
one video m-line) and uses the feature list of [ADR 0017](0017-protocol-contract.md).

Context: a shared game, video or app was silent. The microphone's path cannot carry its sound: it is mono, with echo cancellation and
a noise filter, and everyone in the call hears it. The sound of a share must be stereo, untouched, only for the people who watch, and
must not hold the call's own playback, or the others hear themselves.

## Decision

- **One more m-line, fixed at join.** With the feature `share_sound` a join offer may have a second audio m-line. In the offer's order
  the first audio m-line is the voice and the second the share's sound. It needs the video m-line, and each of the three needs an
  `a=mid` of its own. Every other shape is still `BadOffer`, so one client still makes the SFU hold at most three tracks. A socket
  without the feature that offers one is refused in `Wire::accept`, as before. Starting or stopping sound renegotiates nothing.
- **Older clients see nothing new.** Only a client whose own offer had the m-line is offered others' share sound. `ShareInfo.sound` and
  `share_start.sound` are fields an older client ignores or leaves out (then false).
- **No microphone is needed.** A participant without one offers its voice m-line as `inactive`: the others then get no voice track of it.
- **Gated like the picture.** Sound goes from a sharer to a viewer while the sharer shares, `SfuHandle::set_share_sound` is on and the
  viewer watches. All of it is per session. A force-mute drops the sound too (not the picture), so a share is no way round one.
- **A stream of its own.** For a client with the m-line, a screen and its sound have the MSID stream id `<user_id>-share`, and the voice
  keeps `<user_id>`. A browser plays the tracks of one stream in sync, so it lines up those two and leaves the voice alone. An older
  client still gets the screen as `<user_id>`.
- **Sync from the sharer's clock.** The SFU's sender reports said when each frame arrived. A picture takes longer to encode than sound,
  so viewers would have been told to play them that far apart. `clock.rs` works out from the sharer's own reports when each was
  captured, and writes that into the SFU's reports. Reports it cannot believe (more than 1 s off) are ignored.
- **A share's times never start near 0.** str0m sends a viewer sender reports with RTP time 0 before a share's first frame. The desktop
  app's times start at 0 too, so a browser believed those reports and played the picture later and later, over 1 s after 20 s. The SFU
  moves a share's RTP times by 2^30 ticks for its viewers when they start within 2^26 of 0 (`shift_from_zero` in `clock.rs`). A browser
  drops a report that far off. The fix is in the SFU because it also covers desktop apps that are already installed.
- **Format.** Opus, 48 kHz, stereo, 20 ms packets, 128 kbps, no DTX. The receiver plays it at its own volume (0 to 100 %) and mute, with no
  levelling or limiter.
- **Budget.** A share with sound counts 128 kbps more per viewer in the room's total, and its bytes count toward the 35 Mbps ceiling.
  Voice is sent with a higher priority than share sound, and that with a higher one than the picture (web). On the desktop the sound is taken
  off the upload estimate before the picture's bitrate is set.
- **What is captured, and never our own playback:**
  - Web, Chromium: a tab's own sound. A whole screen's only when the browser has `restrictOwnAudio` and the captured track says it is
    on. A window's is not asked for, because it can be the whole browser's. Anything else that arrives is stopped.
  - Web, Firefox and Safari: none. The dialog says so.
  - Desktop, Linux: a PipeWire stream linked to each program's playback, except ours. A program is left out when it is this process,
    when nobody says which process it is, and when it plays on what others gave it (a filter, a loopback, a mixer with a device of its
    own). Without PipeWire the dialog says so.
  - Desktop, Windows 10 version 2004 and later: WASAPI process loopback of everything but our process and its children. The vendored
    `wasapi` crate has it with a safe API.
  - Desktop, macOS: none. The dialog says so.
- **A share goes on being heard.** A share with sound that was on screen is watched on behind another tab, room or window until it is
  hidden or muted, or its volume is 0. Hiding it silences it at once.

Not chosen:

- **Mixing it into the voice track.** It would be mono, filtered, heard by everyone, and could not have its own volume.
- **Capturing the speakers and taking the call out again.** What is taken out is never exactly what came out.
- **A renegotiation when a share starts with sound.** It would queue behind an unanswered offer (ADR 0009).
- **Only the shared window's sound on the desktop.** The portal on Wayland does not say which program was picked. Everything but Vesper is
  the same on every system.
- **`-share` ids for older clients too.** They would look for a person with that id.

Costs: every client with the feature holds one more m-line per other such client, even when nobody shares. While someone listens to a
share they do not look at, the sharer goes on encoding the picture for them.

Verified: see [the measurements](../testing/latency.md#share-sound). In short, with str0m test clients through the SFU: who gets the sound and
who does not, older and audio-only clients, hostile offers, a force-mute, the ceiling, a rejoin, and lip sync within 2 ms when the
picture is 80 ms late. With two headless Chromium: stereo end to end, volume, mute and stop (`web/e2e/share-sound.mjs`). With a real
PipeWire on a null sink: another program is captured and our own playback is not (`desktop/scripts/share-sound-probe.sh`).
Not verified: a real call, real speakers and microphone, a real tab or screen in the browser's picker, Windows (CI compiles it), Firefox and
Safari, and PipeWire's session on a real desktop.
