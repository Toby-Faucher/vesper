# Known issues

Things found in review that were left on purpose, because they are small, rare or wait on a bigger piece of work.
Last updated 2026-11-26. Nothing here was run in a headed browser or a real deploy (the e2e runs headless Chromium). Fix an item, then delete its line in the same commit.

## Security and abuse

- **Plain HTTP connections are not capped in number.** Each one is closed after 10 s without a full request head, but there is no limit per
  address; the cap of 256 sockets counts upgraded sockets only.
- **`/metrics` has no auth.** It is off by default and on its own port (`VESPER_METRICS_BIND`); anyone who reaches that port reads
  the counts (no user or room names). Keep it on loopback or the LAN, firewalled to the scraper ([deploy.md](deploy.md#metrics)).
- **There is no response timeout.** A client that reads a download (up to `VESPER_UPLOAD_MAX_MB`, 100 MiB by default) very slowly keeps its connection until it is done.
- **An upload must finish in 10 minutes.** At the default cap of 100 MiB that is about 175 KB/s (1.4 Mbit/s) on average, so a
  100 MiB file on a slower uplink fails near the end with `upload too slow`.
- **Uploads in flight can pass the quota on disk for a while.** The quota is checked again under a lock before a file is kept, so it is never
  passed for good, but each upload streams to `uploads/tmp` first: up to `VESPER_UPLOAD_MAX_MB` (100 MiB by default) per upload in
  flight, so about 1 GiB for one user's burst of 10. A `Content-Length` that cannot fit is refused before any byte is read.
- **A request cancelled during the upload row insert can leave a row with no file.** It counts against the quota until the 24 h sweep
  removes it (it is never attached, since the uploader's request failed).
- **Search timing shows a little about hidden rooms.** Matches in rooms you cannot see are skipped one by one while the index is walked,
  so many newer hidden matches make a search slower (measured 2 ms against 20 ms at 100k messages). A very weak signal at this scale,
  and the search limit (10, then 1 a second) slows any probing.
- **The client address trusts headers from private peers.** When the TCP peer is loopback or private, the server takes a valid `CF-Connecting-IP`,
  else the last `X-Forwarded-For` entry, else the peer; from any other peer it ignores both. Through Cloudflare this is the real client, because
  Cloudflare overwrites `CF-Connecting-IP`. If the app is ever reached on a private network without Cloudflare (the HTTP port open on the LAN, or
  Caddy without the tunnel), a LAN client can set `CF-Connecting-IP` itself and dodge or spend another address's login and invite limits. The
  login limit per username still allows each address only 5 tries for one name, then 1 a minute. Unit-tested (`client_ip` in `auth.rs`); not verified on the deploy.
  If Caddy ever drops `CF-Connecting-IP`, every client looks like the tunnel's address and all share one per-IP limit; the per-username limit
  still holds. Keep Caddy's default headers ([deploy.md](deploy.md#network)).
- **Password reset is by hand.** There is no email. The owner (or a moderator, for a member) makes a one-use reset link
  in Admin > Members and sends it; the owner's own way back in is `vesper-server reset-password` on the host
  ([deploy.md](deploy.md#password-recovery)). Whoever holds the link can set the password, so it must reach the right
  person. The reset page does not say whose account it is for.
- **A moderator can take over a member's account through a reset link.** They make a link for the member (typing their
  own password), use it themself and sign in as that member. It is not silent: the member is signed out everywhere and
  their password stops working; the owner's Members table lists every reset used in the last 30 days with who made it;
  the server log has both account ids. The taker sees the "your password was reset" notice first, so the member is told
  only after they get back in through a new link (that reset shows the earlier ones again). The owner can give the member
  a new link and ban the moderator, which ends every live link the moderator made. The owner can do the same to anyone.
- **Uploads are not scanned for viruses.** Images, audio and video are served inline only after their magic bytes match, everything
  else is a download with `Content-Disposition: attachment` and a sandbox CSP, but the file itself is passed on as uploaded.
- **Whether audio or video plays depends on the browser.** The server checks only the container, not the codec. A file the browser
  cannot decode (HEVC video in Firefox, for one) shows the file card with Download instead. An mp4 with an unknown brand is served
  as `video/mp4`, and audio in a WebM or mp4 container gets a video player. Not verified: playback, seeking and the fallback in a
  real browser.
- **An old upload someone already downloaded may stay a download for them.** Files kept before v1.8.0 get their image or media
  type at the next server start, but the URL does not change, and the response a browser cached before then says
  `application/octet-stream`, `attachment` and `immutable` for a year. That browser can reuse it for the new player instead of
  asking again. Whether it then still plays is not verified. Clearing the site's data in that browser fixes it.
- **Rooms cannot be deleted, only archived.** An archived room's messages and files stay in the database and count toward disk use. Its search index rows stay too.
- **Passkeys are new and only tested with a software authenticator.** The server tests use a P-256 key made in the test, not a real
  authenticator or browser, so a real phone, security key or password manager is not verified. Passkeys are sign in only: the password
  stays and is the recovery path.
- **Passkeys stay when a password is reset.** A reset ends every session but does not remove passkeys, so someone who holds a passkey
  keeps being able to sign in. Remove it in Settings. A banned account cannot sign in with a passkey (it is refused at sign in), and
  deleting the account row deletes its passkeys. At most 10 per account. Passkeys need a domain name in `VESPER_ORIGIN`
  (an IP address host turns them off). Challenges are held in memory for 5 minutes, so a restart drops one in flight and the person
  tries again. The login page asks for the passkey with the browser's own dialog; there is no autofill (conditional UI) sign in.
  No attestation is checked (any authenticator is accepted).
- **A moderator disconnect does not keep anyone out.** The sessions stay valid and the client may reconnect at once; a ban is the way to keep someone out.

## Server behaviour

- **One lock serialises joins.** It is held while the SFU joins and while an old session closes (up to 2 s), for every room at once. Fine for 12 people. A signed-in user can slow others by rejoining in a loop, up to the socket limit of 5 messages a second.
- **A voice join that races a role change can keep access until the next change.** The join reads the role before it takes the join lock, and the change takes the user out of voice only if they were in it by then. The window is a few milliseconds. A room change in that window is caught: the join checks the newest copy of the room before it enters the user.
- **A second join refused by the SFU ends the first call.** The room cap, a dead SFU and a malformed offer are refused while the first call stays up. An offer that passes those checks but that the SFU still refuses, or a room change caught at the last check, comes after the old session ended, since the SFU keys sessions by user.
- **A socket keeps the role it had at the upgrade until the next user update.** A role change between the upgrade and the hub add reaches that socket's room filter only with the next change to that user.
- **A display name change does not reach voice presence** until the user joins again (`peer_joined` carries the name from the join).
- **An open socket outlives a session that expires.** A session unused for 90 days stops working for requests, but a socket opened on it stays until it closes. Logout, revoke, password change and ban do close it.
- **Admin > Server does not show the advertised address or its age.** The server does not record when the address last changed.
- **The Admin > Server push failure count lives in memory.** A restart starts it at 0.
- **The app badge from the service worker is a plain mark, not a number.** The worker does not know the count; the page sets the number when it opens.
- **A changed public IP needs a rejoin.** The name is re-resolved every 60 s, but only new sessions use the new address. A failed lookup at start advertises nothing until the next refresh, with a warning every 60 s.
- **Without `VESPER_PUBLIC_HOST`, `VESPER_UDP_PORT_PUBLIC` is ignored**, and a `0.0.0.0` bind is advertised as is, with a warning.
- **The ping interval (25 s) and the socket queue (256 messages) have no environment variable.**
- **Static files:** a missing extensionless path under `/assets/` returns `index.html` with the `immutable` cache header. Replies 206 and 304 under `/assets/` get `no-cache`. Base images in `deploy/Dockerfile` are pinned by digest (v1.4), so they get no security updates until someone bumps the digests on purpose. Precompressed `.br` and `.gz` files (v1.4) are served only for files read from `web/dist`; the SPA fallback page (`index.html` for a path like `/r/1`) goes out as it is. Whether this gains anything behind the Cloudflare tunnel, which may compress too, is not measured.
- **The SFU wakes every 10 ms when idle.** Cheap, but it is not zero.
- **Tests:** the rejoin race test is a regression guard, not a proof (the lock order is the proof).
- **A room's shares are capped in total.** Each share counts its bitrate (128 kbps more with sound) once per other person in the call, and the sum may not pass 120 000 kbps (for example 4 people sharing 10 Mbps each). A share that would go over gets the bitrate that is left, and the sharer sees "Your screen share was lowered to ... Mbps". Only when less than 500 kbps is left is it refused with "Too many screens are being shared right now." The server logs the numbers each time. The number is the highest tested load that held voice at 95% in the [video load test](testing/latency.md#video-load) on two cores. It is checked only when a share starts, so people who join later raise the total without a re-check. It scales with the number of viewers, so a 12-person room with one 10 Mbps share (110 000) is allowed, though only 4-person rooms were measured. It is measured on a Core i7-12700, not on the production VM. The suggested bitrate stops at 10 Mbps, so four people can share at the suggestion.
- **Voice and video share one UDP socket and one SFU thread.** Under heavy video the socket's receive buffer can fill and drop packets, voice with them. From v2.4.0 the SFU asks for a 4 MiB buffer (`VESPER_UDP_RECV_BUFFER_KB`) and reads up to 32 packets per system call on Linux (`recvmmsg`). With that, 4 x 20 Mbps on loopback went from about 16% voice loss to under 1%, and 4 x 30 and 6 x 20 Mbps passed too, with no packet dropped at the server's socket. The buffer is what fixes it; the batches only save some CPU (see the [video load test](testing/latency.md#receive-buffer-and-batched-reads)). The kernel caps the buffer at `net.core.rmem_max`, 212992 bytes on most hosts, and the server then warns at start. Without a raised `net.core.rmem_max` on the host ([deploy.md](deploy.md#network)) the old loss stays. The room's share cap (120 000 kbps) is unchanged: a higher cap is Toby's call, and nothing past 6 people was measured. Not verified: the Dockge VM's `net.core.rmem_max`, and any of this on a real network.
- **Screen share has one video layer for every viewer.** There is no simulcast. A viewer on a bad link asks for keyframes, and every viewer gets them. The SFU sends a sharer at most one request per 500 ms (`SfuConfig::keyframe_interval`, no environment variable), so the others pay for at most two extra keyframes a second. Measured with test clients over loopback (`keyframe_requests_are_rate_limited_per_sharer`), not with a browser or a real bad link.
- **Share sound depends on what the system can capture without the call in it.** Chrome and Edge share a tab's sound, and a whole screen's only where the browser can leave the page's own sound out (`restrictOwnAudio`). Chrome on Linux gives no sound with a screen. Firefox and Safari give none at all (from docs: Mozilla bug 1541425). The desktop app shares it on Windows 10 version 2004 and later and on Linux with PipeWire, not on a Mac. The share dialog says so in each case ([ADR 0021](decisions/0021-share-sound.md)).
- **The desktop app shares every other program's sound, also when one window is shared.** A music player or another voice app is heard too. Turn "Share sound" off, or stop the other program.
- **A lowered app is shared lowered.** With "Other apps" lowered during a call (Settings > Voice), a game's sound in a share gets quieter while someone talks: it is captured at the volume it plays at (read in the code, not heard).
- **A program that hides whose sound it plays is not in a share.** On Linux a stream with no process id, and what a filter, loopback or mixer program (EasyEffects, for one) plays, is left out, because the call could be in it. The programs behind such a filter are captured before it.
- **A share you hear is still sent to you while you look elsewhere.** It stops when you hide it, mute it or turn its volume to 0; until then the sharer encodes the picture too.
- **Share sound to change mid-share.** The web can add sound to a running share only by starting it again: the browser gives sound with its picker only.
- **Not verified for share sound:** a real call, a real tab, screen or game, Windows (CI compiles the capture and runs no sound card), Firefox and Safari as viewers, and how it sounds.
- **An exclusive fullscreen game can capture as a black picture.** Use borderless windowed mode. Not tried with a real game.
- **Screen share is VP8 only, and a client that joined without a video m-line cannot watch.** The m-lines are fixed at join, so an audio-only client gets none and must rejoin to watch.
- **A share past 35 Mbps for 5 s is cut.** The SFU counts a second above 35 Mbps; one second at or under resets the count. Then it sends `ShareCut` and the share ends.
- **A viewer's watch list belongs to the viewer.** It survives the sharer stopping, restarting or leaving, so a new share from the same person is watched again without a click. `watch off` always applies.
- **Pointer messages use the per-socket budget** (5 messages a second shared with everything else the socket sends), not a limit of their own.
- **Firefox caps the share bitrate by video size** (10, 5 or 2.5 Mbps) and a page can only lower it. See the [design](superpowers/specs/2026-11-09-screen-share-design.md#firefox-zen-is-firefox).
- **An older Firefox has no pop-out button in the share panel.** Firefox 160 has `requestPictureInPicture` (checked), so it gets the button, and a hidden tab stops watching after 10 s as in Chromium (measured, [watch-cost.md](testing/watch-cost.md)). Where it is missing the button is hidden and a hidden tab still counts as watching, because the page cannot see Firefox's own pop-out; the sharer then keeps encoding for a viewer who may not be looking. Firefox's own pop-out closes when the viewer leaves the room page.
- **Not verified:** Firefox or Zen in a real share, a real network, a real call, the Dockge VM and Windows browsers. The e2e (`web/e2e/share.mjs`) runs three headless Chromium pages with a stubbed canvas screen; one joins after the share started.

## Web client

- **Web Push is verified with a fake push service only.** Google, Mozilla, Apple and Microsoft were not reached; a notification on screen
  and a click on it were not seen (headless Chromium). iOS needs Vesper on the Home Screen. Desktop Firefox gets push but cannot install
  Vesper as an app (no manifest install in Firefox). There is no offline mode: the service worker caches nothing.
- **Past 256 pending sends, pushes are dropped**, with a debug log line only. A storm of mentions loses some notifications rather than delaying them all.
- **"Started voice" pushes are limited in memory.** A server restart forgets which people got one in the last 10 minutes.
- **A push can arrive while a tab is open but asleep.** A push goes only to accounts with no socket open, but a tab whose socket dropped
  (a laptop waking up) counts as closed until it reconnects.

- **"Your current password is not right." relies on the server's message.** A wrong current password is a 403 with the generic `forbidden` code; the client tells it apart from other 403s by the message text "wrong password". A server wording change would show the plain forbidden text instead.
- **Some image boxes still change shape when the image loads.** An image whose header the server cannot read has no size, so the timeline keeps a 360 x 280 box and resizes it on load; the reader's place is kept, but rows under an image in view can move. The desktop app does not turn a JPEG by its EXIF orientation, so a photo taken on its side shows sideways there and its box changes when it loads (the web turns it, as the server's size does).
- **The keyboard, focus and motion checks run in headless Chromium only.** Safari does not focus a clicked button (the image viewer focuses it itself); other focus returns are not checked there.

- **A very slow first visit can still fall back.** The denoiser files (about 10 MB, see Denoiser) start downloading when the page loads, and the worker waits 20 s after Join. A link that cannot fetch them in that time gets browser suppression for that call.
- **Not tried in real Chrome or Firefox.** Firefox may refuse a mic and AudioContext rate mismatch, which forces the browser fallback every time.
- **The noise gate, the limiter and the input boost work in DeepFilterNet mode only.** In browser and off mode the raw mic track is sent; in RNNoise mode they are left off on purpose, to match the Settings controls. The gate switch is disabled outside DeepFilterNet mode. After an automatic fallback to browser mode the setting stays on but does nothing. With the gate on, the Settings meter shows the gated sound, so the noise under the marker is not visible; turn the gate off to set the marker.
- **Soft word starts under the marker are muted.** The gate opens on the first frame above the marker, so a quiet "s" or "h" before it can lose up to about 1.5 dB over the first 20 ms (measured on corpus speech).
- **In Chromium the hand-over from the browser filter to DeepFilterNet opens the mic a second time.** The old track runs until the new one has sound, so there is no gap, but the new track's echo canceller starts from scratch, so echo can leak for a moment if others talk then. A browser that asks for mic permission each time could ask again. When the second track is silent or fails, both filters stay stacked for the call (`swap skipped: ...`). Not heard in a real browser; not tried on Edge on Windows, where the first silent reopen was seen.
- **The switch from the passthrough to DeepFilterNet is a cut.** When the worker connects, the worklet goes from the passed-through mic to silence until 30 ms are queued, then fades in; the step to silence is not faded. It predates the underrun fade.
- **The gate has no automatic threshold.** Fluxer's rule (open above 3 times the 10th percentile of frame RMS over 2 s) was tried for #104 and not shipped: after DeepFilterNet the floor is near digital silence, so the threshold sat at its 3e-6 RMS clamp and the gate never closed. Gate lab check on dev-0016 and dev-0022: noise between words cut 0.0 dB (the marker: 5.9 dB and all of it), speech and onsets unchanged. The marker stays the only threshold.
- **The gate and limiter are not blind-listened.** They were measured on synthetic signals and on denoised corpus speech (see [dev.md](dev.md#noise-gate-and-limiter-lab-check)), not heard by Toby.
- **DTX applies at the next join.** The client cannot renegotiate it mid-call.
- **Retry microphone is tested with a fake device only.** The e2e ends Chromium's fake mic by hand; a real unplug, a revoked permission and an OS reclaim were not tried.
- **Stale mode reason on unmute.** The capture watcher can replay an old fallback reason after an unmute.
- **After a failed join, the page's guard against messages from an old socket stays set for a short window.** It clears when the next join starts.
- **No fade on dropped output frames.** An underrun fades out and back in over 2.5 ms, but a frame dropped from a full queue (above 80 ms, or the trim) is cut, which can click.
- **Boost is lost when the mode falls back to the browser**, and the status line says so.
- **A track swap can leave the new track out of sync with mute or push to talk for one tick.** Room re-applies the state after the mode change.
- **Firefox may fire a button click on Space key-up** after push to talk captured the key.
- **Stored per-person volumes are never pruned.** `navigator.locks` missing only logs a warning.
- **Unhandled edge cases:** a teardown that races a joining call can leave a poll timer running, and an `AudioContext` constructor that throws is not caught. Both are rare.
- **Your recent calls misses a call that does not end in the app.** The summary is posted when the call ends in the page (Leave, a kick, a
  dropped socket, sign out); closing the tab or a crash loses it, and so does a failed post (not retried). Loss, jitter and round trip are
  averages of the 2 s polls; the concealed share counts only the people still in the call at the last poll. "Browser filter while it loaded"
  means the load took at least 1 s. The reason is the last fallback or mic problem of the call, also when it recovered.
- **The connection test reports only the local candidate type.**
- **Chat history is trimmed only at the bottom.** A room keeps its newest 500 messages while it is read at the bottom (older ones load again on scroll up). A reader who scrolls far up keeps every page loaded until they come back down. Rooms visited earlier stay in memory, capped the same way, until the next reconnect.
- **The light scheme was checked on screen on the component gallery only** (headless Chromium, `/_gallery?primitives`), not on the shell, a call, the call bar, toasts, images or markdown. Contrast is checked by numbers in `tokens.test.ts` and `accent.test.ts`. The scheme choice and the first-paint script were not tried in Firefox or Safari.

## Direct messages

- **The ring prompt and sound are not verified in a browser.** The server logic has integration tests; the prompt, the focus move and the tone were not seen or heard. A browser that has had no click or key on the page yet may keep the tone silent (autoplay policy); the prompt still shows.
- **A ring is not repeated.** If the other person misses the 30 s, only the push (when no tab was open) and the sidebar indicator are left, until the caller leaves and joins again.
- **A tab that is open gets no push.** The in-page notification (when the tab is hidden and permission is granted) is the only alert then, and it needs the mentions switch (or the direct messages switch, for a DM).
- **Not end-to-end encrypted.** The server's owner can read the database.
- **The sender's picture in a push is not verified in a browser.** The worker fetches it as a data URL; any failure shows the default icon.
- **Not verified:** DMs and DM voice in a real browser. The server side is covered by `tests/dms.rs` and unit tests; the web side by unit tests and `svelte-check` only.

## Denoiser

- **The first download is about 10 MB:** the wasm is 10.9 MB, sent as a 2.2 MB gzip copy (a 1.3 MB brotli copy where the browser accepts it, from `npm run build`), plus the 8.0 MB model, which is already gzip. It was 23.3 MB with the wasm sent as is. The model was never inside the wasm: the linker drops the unused copy, so leaving out `deep_filter`'s `wasm` feature saved only 4 kB. The 4.4 MB name section was the waste. The rest is tract's code. The gzip copy needs a browser that sends `Accept-Encoding: gzip`, and Caddy and Cloudflare must pass `Content-Encoding` through: not verified on the live host. The model is the larger part now and is not smaller.
- **No panic hook in the wasm**, so a Rust panic shows as an opaque error. The build drops the name section, so a wasm stack trace shows function numbers, not names.
- **Added delay is not measured.** The output queue starts at 30 ms and may grow to 80 ms, on top of the algorithm's lookahead. From the code we estimate about 30 ms more than before the larger buffers. The [checkpoint](testing/checkpoint.md) must measure it.
- **`ndarray` and the `tract-core` pin in `vesper-dsp` are not optional**, although only the `tract` feature needs them. A featureless build pulls them in for nothing.
- **The no-sound warnings work only in deepfilter and rnnoise mode.** In browser or off mode, also after a fallback, there are no pipeline numbers, so neither warning shows.
- **The output queue only grows after jitter.** After a bad patch it can sit at 60 to 80 ms until it drops a frame. Diagnostics shows it as `Queue`.
- **Thresholds are untuned:** the fallback trips at 20 late frames out of 100, with a 30 ms budget, after a 3 s warm-up. The numbers come from one laptop (2.1 ms average per frame there). The fallback is one-way for the rest of the call.

## Desktop client (v2, in progress)

- Linux: another program of the same user can send a D-Bus message that cuts the app off from the tray, notifications, portals and
  the keyring (RUSTSEC-2026-0724 in `zbus` 5). Accepted until `tray-icon` and `keyring` allow `zbus` 6.9; review by 2027-02-28 (`deny.toml`).
- The jitter buffer takes 20 ms Opus packets only. A sender on 10 ms packets would sound chopped: two packets share one slot
  and half of them are dropped. Vesper's web app and desktop app both send 20 ms ([ADR 0014](decisions/0014-opus-packets-stay-20-ms.md)).
- Echo cancellation (AEC3 through `sonora`) was only tested on a synthetic room, not with real speakers and a real mic. If it
  falls behind it turns off for the rest of the call. There is no input gain yet.
- A lost device is noticed by a cpal stream error, or for a mic, 2 s without samples. Which errors WASAPI and ALSA give on a
  real unplug was not tried. A lost device that stays away leaves the call silent on that side until it comes back.
- The first call in DeepFilterNet mode downloads the 8 MB model from the server; until it is in, and on a server without
  `/dsp/` (a dev server without `scripts/build-dsp.sh`), the noise gate runs and the call bar says so. The fallback after slow
  frames is one way for the rest of the call, as on the web. The noise gate has no threshold setting (fixed at -50 dBFS).
- RNNoise (Settings > Voice) is built into the app and needs no download. It falls back to the noise gate the same way.
  Nobody has listened to it on a real call, on the web or the desktop; only the unit tests on synthetic noise ran.
- Lowering other apps (Settings > Voice > Other apps) is unit-tested with a fake mixer only. Not verified: a real
  PulseAudio or PipeWire session, a real Windows volume mixer, and a crash with apps lowered. The mixer may remember a
  lowered volume for an app whose stream ended while lowered (PulseAudio's and WirePlumber's stream restore, the Windows
  volume mixer); Vesper puts such an app back when it plays again within 10 minutes, or at the next start, and not after
  that. Linux needs `pactl` 16 or newer; without it Settings says so and nothing is lowered.
- Push to talk needs X11 for a global key on Linux; on Wayland it works only while the window has focus. Mute and
  deafen work from anywhere there through a key bind of the desktop that runs `vesper-desktop --toggle-mute` or
  `--toggle-deafen`. Holding the key past the desktop's repeat delay (600 ms in mango) toggles it back. There is no command
  for push to talk: after a bound key's release, mango 0.12.8 repeats the bind of its press (seen, and in its source), which
  would open the mic again. On macOS it needs
  Accessibility access. A game running as administrator on Windows may hide its keys from the app (not tried).
- Settings > App says what the close button does: quit but keep a call going (the default), always go to the tray, or always
  quit. On Wayland, going to the tray hides the window (a patch in the vendored gpui) while something shows tray icons;
  Show Vesper, a click on the icon or a second launch brings it back. With no tray it is minimised, and mango and sway
  ignore that: the window stays up while the app counts it as out of sight. "Start in the tray" opens the window after
  20 s when no tray came up. On Windows, macOS and X11 going to the tray minimises (GPUI 0.2.2 cannot hide a window),
  so it stays in the taskbar. On a Linux desktop without a tray host there is no tray icon.
  On Wayland an app cannot raise its own window. A tray host may pass a token with its click that lets Vesper do it; one
  that passes none leaves a visible window where it is, at most marked as wanting attention. A hidden window opens as a
  new one either way. In a call the icon has a red slash while you are muted or deafened, and its menu says Mute or Unmute.
  Verified in a headless mango 0.12.8 with waybar: close, the icon's click over D-Bus, a second launch, and a close with
  no tray; and, in a call with a second app, 30 s hidden with audio going both ways, my share going on and the watched
  one stopping and coming back. The microphone and the shared screen were fakes. Not verified: a real mouse on a real tray, a token from a tray, GNOME and KDE.
- The app draws its own minimise, maximise and close at the top right on Windows and Linux (macOS keeps its title bar).
  On Linux it asks for client-side decorations; a tiled window goes full screen instead of maximising, and sway and
  Hyprland ignore minimise. The edges of a floating window on Linux do not resize it (the compositor's own keys do).
  Verified: the buttons render (parity screenshots in a headless sway). Not verified: dragging, double click and the
  buttons on a real desktop, and the Windows title bar (only CI builds it).
- Chat text selects and copies as on the web: a drag runs across paragraphs and messages (the list scrolls when it
  passes the top or bottom edge), double click takes a word, triple click one text, Shift+click extends, and Ctrl+A
  (Cmd+A) after a click in the list selects every loaded message. Ctrl+C copies the selection, one line per text: day
  rows, reply quotes, names, times, Pinned, message text, code and its language, (edited), file names and sizes. The
  pins panel and search results select too, one panel at a time. Reactions, buttons and the hover time beside a
  grouped message do not. A search result's marks are square now (a text highlight has no corners). Verified by
  headless GPUI tests (a drag across two messages, Ctrl+A with rows scrolled out, Ctrl+A in the composer), not with a
  real mouse; the scroll past the list's edge is not verified at all.
- A second launch brings the running app to the front and exits (a Unix socket, a named pipe on Windows). On Wayland it
  passes on the activation token its launcher gave it (`XDG_ACTIVATION_TOKEN`), which compositors honour where they
  refuse the app's own; a launch from a terminal has none, and the Show Vesper limit applies. Hyprland ignores every
  activation unless `misc:focus_on_activate = true`. Verified on Linux by unit tests; the activation on a real
  compositor and the Windows pipe are not verified.
- An incoming DM call plays the web's ring sound every 2.5 s, and the tray's tooltip says who calls; the window is not
  raised. The ring has no on and off switch or volume in Settings, and the other call sounds (join, leave, mute) are missing.
  Not verified on real speakers.
- Dialogs take the focus and every click under them, and Esc closes the topmost dialog, card, menu or ring, but Tab is not
  kept inside a dialog.
- Notifications: a mention or a direct message shows a system notification (freedesktop on Linux, a toast on Windows), and so
  does a DM call while the window is in the background; a click opens the room. On Windows the toast says "Vesper" with
  its icon: at every start the app registers its app id `Vesper.Desktop` under
  `HKCU\Software\Classes\AppUserModelId` (no admin) and writes `vesper.png` beside Vesper.exe if it is missing. The
  installer writes the same key, and its uninstaller removes the key and the picture. A portable copy leaves both behind
  when its folder is deleted. If the key cannot be written, toasts fall back to PowerShell's app id and say "Windows
  PowerShell". The unread count (mentions, plus unread messages in DMs) is in the window title as on the web, a red dot on
  the tray icon and on the Windows taskbar button (an overlay icon, set through a patch in the vendored gpui since the
  crates forbid `unsafe`), and on Linux the launcher's count (`com.canonical.Unity.LauncherEntry`, for `vesper.desktop`:
  KDE, Dash to Dock, Plank). Verified: the rules, the count and the dot's pixels by unit tests.
  On Linux a notification goes away once its room has nothing unread (read here or on another device) or its call stops
  ringing; on Windows it stays in the notification centre. On Wayland a click brings the window up only when the
  notification server sends an activation token with it (`ActivationToken`, version 1.2 of the spec).
  Verified on a private D-Bus with a stand-in server: show, click with a token, and close. Not verified: a notification
  on a real desktop, a click on one, and anything on Windows (CI only compiles it).
- The window's size, place and maximised state are kept in the settings file and restored at the next start; a place that
  is on no screen now is dropped and the window is centred at its old size. On Wayland the place is the compositor's.
- Mute and deafen keys (Settings > Voice, under Keyboard shortcuts) act during a call, on the same key thread as push to
  talk, with the same limits on Wayland and macOS.
- The log is `vesper.log` in `Vesper/logs` under the local data dir (`%LOCALAPPDATA%` on Windows, `~/.local/share` on
  Linux), moved to `vesper.log.1` past 1 MB. It holds the app's info lines (the microphone and speakers it opened, with their rate and format), other crates' warnings, capture and sound device errors, and panics; no message
  text, names, cookies or passwords. Settings > App > Copy diagnostics copies the version, system, graphics card, sound
  devices and the last 100 log lines.
- Not verified: real keys, a real tray, start with the computer, real audio through DeepFilterNet, and running on Windows.
- A server newer than the app: the app cannot update itself the way the web reloads. On a newer server version it shows
  "This server runs a newer Vesper. Update the app..." in the banner and keeps working; a `hello` it cannot read shows that it
  cannot talk to the server. A socket message of a kind it does not know is skipped. From 3.0 the app says its protocol and
  features when it opens the socket ([ADR 0017](decisions/0017-protocol-contract.md)): a server one major version ahead
  still serves it, without the features the app does not have; a server further ahead sends `unsupported` (close 4005), and
  the app says it cannot talk to the server and stops reconnecting until it is updated. A 2.x app on a 3.0 server works, with
  no custom emoji, polls or soundboard. Not verified: a real 2.5 build against a 3.0 server (the server tests play one).
- The call's UDP socket is IPv4 only, so an SFU reachable only over IPv6 does not connect.
- Not verified on real devices or across a real network with NAT: the voice tests run on loopback with fake audio.
- Screen share from the desktop app ([ADR 0011](decisions/0011-desktop-screen-share-send.md)): the pure Rust VP8 encoder is single
  threaded, so a 1080p share runs at about 20 fps (from the encoder's own figures, not measured here). On Windows and X11 the
  share dialog lists the screens and windows by name, without thumbnails, and keeps the last choice until the app quits. X11
  leaves the cursor out, and a minimised window sends nothing until it is back. On Wayland a picture whose buffer is not a plain mapped one (DMA-BUF
  only) is skipped. Only the test pattern was sent end to end; the real captures are not verified (Windows is only compiled in CI).
  The X11 list was seen to name the screen in a headless sway's Xwayland; the window list needs a window manager that keeps
  `_NET_CLIENT_LIST`, and the capture needs a real X server (Xwayland's root has no picture): neither verified.
- Screen share: the desktop app watches one share at a time, at fit size, without the web's layouts,
  1:1, zoom, pop-out or pointer. GPUI 0.2.2 cannot tell whether its window is visible, so the app counts the share as not
- Screen share: the desktop app can watch, not share. It shows the shares as the web does (Grid, Focus and Dock, chat
  beside them, hide, point, zoom, full screen, pop out, the figures line and the buttons' tooltips). The pop-out is a
  normal window, not kept on top (GPUI 0.2.2 cannot), and its pictures come as sent. The tooltips show by the mouse after
  GPUI's 500 ms, not centred under the button after 400 ms. Each share decodes on a thread of
  its own, at the size its tile is drawn. GPUI 0.2.2 cannot tell whether its window is visible, so the app counts the share as not
  shown when it minimised the window itself, or when pictures came for 2 s and no frame was drawn; the sharer is then told
  to stop after the 10 s grace, and the next frame drawn watches again. Whether a window behind a game stops drawing
  depends on the system (not verified). Verified on this machine (debug build, headless sway): three web shares at
  2560x1440 in each layout. The pop-out and the figures line are verified by a headless GPUI test only. Not verified: a real
  60 fps share on a screen, the pop-out window on a real desktop, Windows, and macOS.
- Chat: a reply's quote scrolls to the original only when it is loaded (the web also loads it from the server). No search,
  no person cards from a mention (a mention is styled but cannot be clicked), and no "any symbol" reaction box. Day labels
  are in English. Drafts are kept per room in memory only, as on the web.
- Files: audio and video open in the system's player; there are no inline players and no image viewer. A plain file can only
  be saved, not opened from the app. Pictures over 20 MB show as a card. A GIF shows its first frame. Not verified: dropping
  files from Explorer or a Linux file manager (the chat's drop overlay and its routing are verified by a headless GPUI
  test, with no paths in it: GPUI gives tests no way to make them), pasting a picture, the save dialog and the system's viewer on Windows.

## Build and deploy

- **`scripts/build-dsp.sh` writes straight into `web/public/dsp`.** If `wasm-bindgen` fails half way, the folder is partial.
- **The load test assumes 100 clock ticks per second** when it computes server CPU, and reads `/proc`, so it is Linux only. The docs say so.
- **Not verified:** the Docker build, Dockge, the router forward, Caddy, and the systemd hardening options. See [deploy.md](deploy.md#not-verified).
