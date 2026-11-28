# 0014. Opus packets stay at 20 ms

Status: proposed, 2026-11-28. Toby decides. Nothing changes in the apps.

Context: some voice apps send 10 ms Opus packets (ptime 10) instead of 20 ms to cut latency. The idea was queued for Vesper.

What Vesper does today:

- Web: `tuneOpus` (`web/src/lib/audio/opus.ts`) writes `a=ptime:20` into the local and the remote SDP. In Chrome the remote
  `ptime` sets the Opus frame size: libwebrtc's `GetFrameSizeMs` (`modules/audio_coding/codecs/opus/audio_encoder_opus.cc`) reads
  the `ptime` parameter and takes the next supported length (10, 20, 40, 60 ms). Read in the source, not tried in a browser (there
  is no browser on bawn). Firefox: unknown. The per-sender `ptime` in `RTCRtpEncodingParameters` is in webrtc-extensions only,
  marked "at risk"; whether Chrome ships it is unknown.
- Desktop: 20 ms everywhere. `FRAME` is 960 samples (`desktop/src/voice/mod.rs`), the engine runs every 20 ms
  (`engine.rs`), and the jitter buffer (`jitter.rs`) holds 20 ms frames with a fixed 60 ms delay.
- Server: the SFU forwards packets as they come. It does not care about the packet length.

## What 10 ms would gain

About 10 ms one way: the sender waits 10 ms instead of 20 ms before it can send a packet. The rest of the path stays the same:
DeepFilterNet adds 30 ms on the web, NetEq in the browser starts at an 80 ms target and adapts (libwebrtc `delay_manager.cc`),
and the desktop jitter buffer holds 60 ms. Mouth to ear has never been measured on a real call
([latency.md](../testing/latency.md#2-mouth-to-ear-latency-acoustic-loopback)), so the share of the total is not known.

## What it would cost

Measured on bawn (i7-12700), 2026-11-28, release build, loopback, with `vesper-loadtest --packet-ms 20` and `--packet-ms 10`.
There were 3 repeats of 10 s each, with a fresh server per run, and each 10 ms run ran right after its 20 ms pair. The machine
was busy (load average 15 to 27, and another agent ran load tests at the same time), so the CPU figures are noisy. Each cell is
the median of 3 runs.

| Speakers | Packets | Forwarded packets/s | Server CPU (% of one core) | CPU per packet (us) | Latency p50 / p99 (ms) | Jitter, worst pair (ms) | Audio, worst pair |
|---|---|---|---|---|---|---|---|
| 4 | 20 ms | 600 | 2.0 (1.4 to 2.1) | 33.3 | 4.12 / 9.34 | 1.79 | 100.0% |
| 4 | 10 ms | 1 148 | 2.7 (2.1 to 3.2) | 23.5 | 3.93 / 6.94 | 1.73 | 99.9% |
| 8 | 20 ms | 2 800 | 3.9 (3.5 to 4.3) | 13.9 | 2.62 / 7.34 | 1.97 | 100.0% |
| 8 | 10 ms | 5 516 | 6.9 (5.8 to 8.5) | 12.6 | 2.49 / 9.04 | 1.87 | 99.9% |
| 12 | 20 ms | 6 600 | 8.7 (7.3 to 10.6) | 13.1 | 3.15 / 23.9 | 3.21 | 100.0% |
| 12 | 10 ms | 12 898 | 15.6 (11.4 to 18.0) | 12.3 | 3.80 / 9.98 | 2.69 | 99.9% |

- Server CPU grows with packets: about 1.8 times at 8 and 12 speakers. The cost per packet stays the same. 15.6% of one core
  at 12 people is still low, but it is the full room cap.
- Forwarding latency and jitter at the server do not change in a way the noise lets us see.
- The load test sends 160 bytes per packet at both rates. Real 10 ms packets at 64 kbps carry 80, so the 10 ms runs moved twice
  the bytes; the CPU figure is, if anything, high.
- Bandwidth (worked out, not measured): each packet carries about 66 bytes of headers (IPv4 20, UDP 8, RTP 12, header
  extensions about 16, SRTP tag 10). At 64 kbps one voice is about 90 kbps on the wire with 20 ms packets and about 117 kbps
  with 10 ms packets, 29% more. With 12 people talking at once, each person downloads about 290 kbps more, and the server sends
  about 15.4 Mbps instead of 11.9.
- Not measured: Opus quality at 10 ms (`audiolab eval --opus ...,frame=10` can score it; the corpus is not on bawn), how NetEq
  behaves with 10 ms packets, and loss on a real network (twice the packets, each one a smaller piece of speech).

## A blocker on desktop

The desktop jitter buffer files a packet under its RTP time divided by 960. Two 10 ms packets get the same slot, and the second
replaces the first. Checked with a copy of `jitter.rs`: 100 packets of 10 ms each, popped once per 20 ms as the engine does,
gave 48 frames. From reading `engine.rs`: each frame decodes to 480 samples and the rest of the 960 is filled with zeros. A web
person on ptime 10 would sound chopped (10 ms on, 10 ms off) to everyone on desktop. Sending 10 ms from the desktop also needs
the engine to run every 10 ms; sending two packets per 20 ms turn would not cut the latency.

## Decision

Keep 20 ms on web and desktop. There is no setting and no "low latency" switch.

Why: about 10 ms out of a total nobody has measured, for nearly twice the server's packet work, 29% more bandwidth per voice,
and a desktop rework (engine turn, jitter buffer, every 20 ms constant in `voice/`) before anyone can send it.

What to do first:

1. Measure mouth to ear with the acoustic loopback test, web to web and desktop to desktop.
2. Cut the larger fixed delays first: the desktop jitter buffer's fixed 60 ms target, which could adapt.
3. Make the desktop jitter buffer read each packet's length (the Opus TOC byte gives the number of samples), so a 10 ms sender
   never chops audio. This is also the first step if 10 ms is tried later.

Revisit if the mouth-to-ear number shows packetization is a large share of the total.

Costs of this decision: 10 ms of latency stays on the table.
