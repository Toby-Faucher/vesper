# A share in H.264 on Windows: manual test

The tests use an encoder in software that says it is hardware (`web/e2e/share-h264.mjs`). What they cannot show is a real graphics
card: whether Chrome uses it, how many layers it keeps, what a share costs a game and how the picture looks. How it works
is in [ADR 0027](../decisions/0027-h264-shares.md).

Not verified yet. Record the date, card and result here when it is run.

## Steps

One person shares from Chrome on Windows and a friend watches in a browser, on a server with `VESPER_SHARE_H264=1`
([env.md](../env.md)). The friend must not use the desktop app, except where a step says so: it keeps the share on VP8.

1. **Which encoder:** share a game (Smooth) while the friend watches. Settings > Diagnostics should say `sent h264 (hardware)`. In `chrome://webrtc-internals`, open the `outbound-rtp` entry with `kind=video`: note `encoderImplementation` (`MediaFoundationVideoEncodeAccelerator` or the like) and `powerEfficientEncoder=true`.
2. **Layers kept:** note `scalabilityMode` in the same entry. `L1T3` is all three, `L1T2` or `L1T1` is fewer.
3. **Size and rate:** `frameWidth`, `frameHeight` and `framesPerSecond` are what the share dialog says.
4. **Game fps:** same scene, a minute each, with the game's own counter or `Win+G`: no share, share in VP8 (the friend opens the desktop app and watches there too), share in H.264.
5. **Fallback:** the friend opens the share in the desktop app as well. The picture goes on and Diagnostics says `sent vp8`. When they close it, `sent h264` comes back.
6. **A slow viewer:** with the friend's download limited to about 2 Mbps the relay sends them fewer frames. Does the picture stay whole on a decoder in hardware?
7. **Dropped frames:** in the server's `/metrics`, `vesper_sfu_media_dropped_total{kind="video",reason="pieces"}` stays 0. If it grows, the encoder cuts its pictures into more pieces than the relay takes: note the card and the number, and unset `VESPER_SHARE_H264`.
8. **The friend:** Diagnostics says `watched h264 (hardware)`. Is text sharp, and does the picture freeze?

If step 1 says `sent vp8`, the browser does not offer this card for it: copy the Diagnostics report.

To end the test, unset `VESPER_SHARE_H264` and restart the server.

## Results

| Date | Card, driver, Chrome | Encoder, layers | Game fps: no share, VP8, H.264 | Dropped (`pieces`) | Result |
|---|---|---|---|---|---|
