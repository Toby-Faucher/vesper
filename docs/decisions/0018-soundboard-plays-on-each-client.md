# 0018. Soundboard clips play on each client, from a cached file, on a play event

Status: proposed, 2026-11-29. For v3.0.0.

Context: Vesper 3.0 adds a soundboard: short clips that anyone in a call can play for everyone in it. Toby chose it on
2026-11-28 ("soundboard yeah and uploadable"). A clip must never go through the mic path, which stays mic, echo
cancellation, gain, DeepFilterNet, Opus: the denoiser would eat it, and a muted user could not play one. Each listener sets
their own clip volume. There were three ways to get the sound to everyone:

1. **A clip track forwarded by the SFU.** The player's client sends the clip as a second audio track; the SFU forwards it
   like a mic.
2. **A server mix.** The server decodes the clip and sends it into the call as one more stream.
3. **Playback on each client.** Every client keeps the clips. A `play_sound` from one client becomes a `sound_play` to
   everyone in the call, and each client plays its own copy.

Decision: **3, playback on each client.**

- The server stores each clip once, as Ogg Opus, transcoded at upload (mono, 48 kHz, at most 5 s). Clients fetch a clip by
  id and version (`GET /api/sounds/{id}/audio?v=`), which is immutable, so the browser and the desktop app cache it.
- A client sends `play_sound { sound_id }` while it is in a call. The server checks the clip exists and the player's rate
  limit, then sends `sound_play { sound_id, user_id }` to everyone in that call, the player too. Each client plays the clip
  on its speakers, apart from the call's mix, at its own clip volume. A deafened client does not play it.
- The player hears it when the server's message comes back, like everyone else, so a refused play is never heard.
- `sounds_changed { sounds }` tells every socket when a clip is added, renamed or removed.
- All three messages need the `soundboard` feature ([ADR 0017](0017-protocol-contract.md)), so a 2.x app never gets them.

Why:

- **Nothing touches the media path.** No new track in the SDP, no change to str0m or the SFU's forwarding, no bandwidth
  estimate to share with the voice, and no way for the clip to reach the mic chain.
- **Cheapest.** A play is a 60 byte message. A forwarded track would send the clip's audio to the SFU and out to every
  listener on every play; a server mix would also decode and encode on the server, per play.
- **Clip volume is local by nature.** Each client plays its own copy at its own level. With a track it would be one more
  remote stream to keep apart from the mic in every client.
- **Quality does not depend on the call.** The clip is not squeezed by the voice bitrate or by packet loss.
- **The rate limit and the permission live on the server.** A modified client can only ask; the server decides who hears
  it.

Not chosen:

- **SFU track (1).** It needs a second audio sender in every client, renegotiation when it starts, a way for receivers to
  tell a clip track from a mic track, and it costs a stream per play. It is the only option that reaches a 2.x app, but
  ADR 0017 says a 2.x app gets no soundboard at all.
- **Server mix (2).** It needs an Opus encoder and a media sender in the SFU, which today only forwards packets. It turns the
  SFU into a mixer for one feature, and per-listener volume would need a separate stream per listener anyway.

Costs:

- Everyone in the call must have the clip. A client fetches the list when it joins and caches the files. A clip not yet in
  the cache plays as soon as it arrives (a 5 s Opus clip is about 40 kB), so a first play can start late on a slow link.
- Listeners do not start at exactly the same moment: each hears the clip after its own network delay to the server, tens of
  milliseconds apart. For a 5 s clip this does not matter.
- A 2.x app in the same call hears nothing when someone plays a clip.
- Clips are not in a call recording, because Vesper has none.

Verified: how this is tested is in the pull requests that build it. Not verified: playback of Ogg Opus in Safari (the web
app decodes it with `decodeAudioData`; Chrome and Firefox do).
