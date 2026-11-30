# 0020. The desktop jitter buffer follows the network

Status: proposed, 2026-11-29. Toby decides. Built behind no switch; `VESPER_JITTER=fixed` brings back the old buffer for 3.0.

Context: the desktop app held every remote voice for a fixed 60 ms (`desktop/src/voice/jitter/fixed.rs`). That is too much on a
good link and too little on a bad one, and [ADR 0014](0014-opus-packets-stay-20-ms.md) named it the largest fixed delay to cut
first. The buffer also filed each packet under its RTP time divided by 960, so a sender on 10 ms packets played 10 ms on, 10 ms off.
The web app is not part of this: the browser's own buffer (NetEq) already adapts.

## Decision

`desktop/src/voice/jitter.rs`, one buffer per remote voice, with ideas from NetEq (libwebrtc `delay_manager.cc`), in our own code:

- **Estimate.** Each packet's offset is its arrival time minus its RTP time. The smallest offset in the last 5 s is the fastest
  path; a packet's delay is its offset above that. The estimate is the 99th percentile of those delays over the 5 s.
- **Target.** The estimate plus 10 ms, kept between 20 and 200 ms. It starts at 40 ms. It rises at once (fast attack) and falls by
  at most 5 ms a second (slow release).
- **Moving to the target without a click.** The buffer skips a packet (decoded, not played, so the decoder stays in step) or
  waits a packet's length (Opus concealment) only in a pause: 200 ms of decoded audio in a row under the speaking threshold. A
  skipped packet that decodes with sound in it is played after all. (3.0.0 moved after one quiet packet; see the amendment.)
- **A missing packet.** It is lost once it is due (its delay has passed the target) and something newer came. Before that, or with
  nothing newer held, it is waited for with concealment: a late packet is more likely than a lost one. This is also how the delay
  grows while someone talks. After 100 ms of concealment the wait goes on in silence; after 400 ms the voice counts as stopped (a
  mute) and the buffer fills again. A hole of 100 ms or more before the next packet held is a gap in the stream, not a loss: the
  buffer starts again on that packet, at the target (see the amendment).
- **Packet length** comes from the Opus TOC byte (RFC 6716, 3.1), so 2.5 to 120 ms packets play whole. The engine asks the buffer
  until it has 20 ms, and keeps what is left of a longer packet for the next turn.
- **Bounds.** More than 500 ms held drops the oldest packets. A packet more than 1 s away from the newest one starts a new stream.
- **Fallback.** `VESPER_JITTER=fixed` uses the 2.x buffer, unchanged ([env.md](../env.md)). It goes in the release after 3.0.

## Why

The simulation in `desktop/src/voice/jitter/sim.rs` (`cargo test -p vesper-desktop jitter::sim -- --nocapture`) plays the same
packets through both buffers, pulled every 20 ms as the engine does. Each path is a one-way delay of 30 ms plus jitter, or a loss,
from a seeded generator, so the numbers are the same on every run. The sender talks in turns of 0.8 to 3 s with 0.3 to 1.5 s of
silence between them. Three runs of 300 s a path, each on its own seed:

- Clean: about 1 ms of jitter (exponential), no loss.
- Lossy: 3% random loss, about 4 ms of jitter.
- Bursty: loss in bursts (Gilbert-Elliott), and 3 s of 25 ms jitter in every 8 s.
- Spiky: 2 ms of jitter, and every 2 to 6 s a stall of 150 to 350 ms whose packets then come at once.

Latency is how long after it was sent a packet plays, less the 30 ms base: the buffer's delay and the jitter. Late loss is packets
that came but never played, of those sent. A glitch is a run of 20 ms turns in which speech was cut (concealed, skipped or silent);
on Lossy most of them are the network's losses, which no buffer can fill.

| Path | Buffer | Latency, mean | Latency, p95 | Late loss | Glitches | Speech cut |
|---|---|---|---|---|---|---|
| Clean | fixed 60 ms | 57.3 ms | 57.3 ms | 0.00% | 0 | 0.0 s |
| Clean | adaptive | 37.4 ms | 37.3 ms | 0.00% | 0 | 0.0 s |
| Lossy | fixed 60 ms | 57.3 ms | 57.3 ms | 0.00% | 841 | 17.4 s |
| Lossy | adaptive | 38.4 ms | 50.6 ms | 0.01% | 844 | 18.2 s |
| Bursty | fixed 60 ms | 84.0 ms | 84.0 ms | 1.91% | 827 | 21.1 s |
| Bursty | adaptive | 115.7 ms | 144.0 ms | 0.43% | 446 | 13.3 s |
| Spiky | fixed 60 ms | 195.2 ms | 197.3 ms | 1.31% | 97 | 7.6 s |
| Spiky | adaptive | 214.2 ms | 277.3 ms | 0.00% | 93 | 6.9 s |

- On a good link the delay drops by 20 ms (57 to 37 ms), with nothing more lost.
- On a bad link it buys fewer lost packets and cuts with more delay: on Bursty late loss falls from 1.9% to 0.4% and cuts nearly
  halve, for 32 ms more. On Spiky no packet is lost late. The fixed buffer's delay was not fixed either: each time it ran dry it
  filled again from the late packets, so it crept up to 84 ms and 195 ms and never came down.
- The knobs were chosen by running the same simulation over a grid (quantile 0.95, 0.98, 0.99 and 0.995; margin 10 or 20 ms;
  window 2, 5 or 10 s; release 2, 5 or 10 ms a second; the same seeds), with a test that was then removed. To try a setting
  again, build `Adaptive::new` with a `Tuning` in `compare`. Every setting with the 95th percentile cut speech more often than fixed on Spiky
  (105 to 151 glitches against 97). A margin of 20 ms added 12 ms on Lossy. A release of 2 ms a second lost a little less on
  Bursty for 6 ms more, and would take 90 s to come down after a bad minute. Higher quantiles and longer windows trade more
  delay for fewer cuts. Of the settings no worse than fixed on any path, this one is within 4 ms of the lowest delay on Bursty
  and Spiky (a 10 s window with 10 ms a second), and its 5 s window forgets a bad spell sooner.

Verified: the unit tests in `jitter.rs` (estimate, attack and release, waits, losses, skips only in silence, 10 ms packets, a new
stream, a stopped voice) and in `engine.rs` (10 ms Opus packets decode with no 10 ms holes), and the simulation above, all on the
dev machine. Not verified: a real call on a real bad network, and listening to how a wait or a skip sounds. The simulation's
network is a model; real Wi-Fi and mobile links differ.

## Costs

- After a long stall the late speech plays late, and the delay comes down only in the next pause. NetEq can also speed up speech
  (time stretching); this buffer cannot, so its delay after a spike is higher than the browser's.
- A wait during speech is heard as concealment, as a loss would be.
- A voice that stops (a mute) gets up to 100 ms of concealment, as before.
- Two buffers to keep for one release.

## Amendment, 2026-11-29: pauses in the stream

On prod 3.0.0, in a call from the desktop app, friends could not hear well. Two faults in this buffer, both missed by the simulation:

- **A pause was waited out.** The web app turns on Opus DTX (`join.ts`): in a pause the browser sends one packet every 400 ms. The buffer
  took each missing packet as a late one and waited without moving on, so after every pause it was 300 to 400 ms behind its
  target. It then skipped the next words to catch up, up to 10 packets (200 ms) in one 20 ms turn. A mute or push to talk leaves
  the same kind of gap. Now a hole of 100 ms or more before the next packet held starts the buffer again on that packet, at the
  target, as at the start of a call. `Stats::gaps` counts them.
- **"Quiet" was one packet.** The buffer moved whenever the last packet decoded was under -40 dBFS. In real speech about 27% of
  the frames inside words are (soft sounds, the ends of words), so it skipped and waited in the middle of words. Now it moves
  only after 200 ms of quiet (`Quiet`, in `jitter.rs`), and the engine plays a skipped packet that turns out to have sound.

The simulation could not see either: its packets are speech or silence by flag, and its sender always sent. It now pulls the
buffer as the engine does (the 200 ms rule, a loud skip played) and runs each path with a DTX sender too. A DTX sender must do
as well as a steady one on the same path (glitches within 5%, latency within 10 ms); fixed is no yardstick there, as each pause
refills it from scratch and it holds about 190 ms. Without the gap restart, a DTX sender's latency on Clean is 394 ms against
37 ms. `engine.rs` has a test with real Opus DTX through the engine's playout: on 3.0.0 its first word plays 407 ms late.

Measured off the repo, with 300 s of LibriSpeech dev-clean-2 speech (at -26 dBFS) through Opus at 64 kbps and the engine's
playout code, on the same seeded paths plus Home (6 ms jitter, 0.5% loss, a 40 to 120 ms spike every 5 to 15 s). Cuts are
places where speech was skipped, concealed or silenced, per minute of speech:

| Path | Sender | Fixed (2.x) | Adaptive, 3.0.0 | Adaptive, now |
|---|---|---|---|---|
| Clean | steady | 0.0 | 0.3 | 0.3 |
| Home | steady | 17.2 | 29.1 | 26.4 |
| Bursty | steady | 112.1 | 51.6 | 44.4 |
| Spiky | steady | 10.0 | 26.1 | 15.8 |
| Clean | DTX | 1.7 | 58.5 | 4.7 |
| Home | DTX | 18.1 | 79.7 | 27.3 |
| Bursty | DTX | 54.1 | 90.3 | 46.8 |
| Spiky | DTX | 13.7 | 54.1 | 18.4 |

On Clean with DTX, 3.0.0 skipped 724 speech packets in 300 s; now 15. Mean latency there went from 69 to 41 ms. Receiver timer
granularity (wake-ups on a 15.6 ms grid) and 300 ppm of clock drift either way change these by a few cuts a minute at most.

The adaptive buffer still cuts more than fixed on Home and Spiky: it holds less (61 against 77 ms on Home), so more packets come
after their turn. A 20 ms margin cuts Home to 24.4 for 7 ms more. That is a tuning choice for Toby, not part of this fix.

Verified on the dev machine: the unit tests, the simulation and the engine test above, and the table (a harness kept out of the
repo). Not verified: a real call between two desktop apps on a real network, and listening.

