# 0015. A lost media connection is restarted, not rejoined

Status: accepted, 2026-11-28. Builds on [ADR 0001](0001-str0m-sfu.md) (the str0m SFU).

Context: When a client's network changes (Wi-Fi to cellular, a VPN up or down, a new address), its ICE candidates are dead. Until now
the SFU ended a session as soon as str0m said ICE was Disconnected, about 19 s after the last packet. The web app then showed
"Your call ended", and the desktop app ended the call after 10 s of lost ICE. The only way back was a new join: a new session,
a leave and a join for everyone in the room, and new m-lines in every other client.

Decision:

- **The client asks, the SFU restarts.** A new client message `restart_ice` asks for an ICE restart (RFC 8445 section 9). The
  SFU puts new ICE credentials in its next offer (str0m's `SdpApi::ice_restart`, keeping its own host candidates). That is at
  once, or once an outstanding offer is answered, because the SFU makes one offer at a time. The client answers it like any
  offer. The new remote credentials make the client restart ICE and gather its candidates again. The SFU learns the client's new
  address from the checks, as a peer-reflexive candidate. The call, its tracks and DTLS stay, so nobody else sees anything.
  This follows mediasoup: its server's `webRtcTransport.restartIce()` makes new ICE parameters on the client's request, and the
  client's `transport.restartIce({ iceParameters })` applies them
  ([mediasoup API](https://mediasoup.org/documentation/v3/mediasoup/api/),
  [mediasoup-client API](https://mediasoup.org/documentation/v3/mediasoup-client/api/)). Here the parameters travel in the SDP
  offer, the only signaling the SFU has.
- **Server side.** While a restart is asked for or runs, ICE Disconnected does not end the session. Once the restart offer is
  answered, the session has `SfuConfig::ice_restart_timeout` (15 s) to connect, else it ends as a lost one does. `joined` says
  `ice_restart: true`, so a desktop app can tell an older server, which would answer `bad_message`.
- **When a client asks.** At once when it sees its media lost: the browser's ICE going disconnected or failed, or for the
  desktop app 5 s with no packet from the SFU (str0m's own ICE Disconnected comes after about 23 s, later than the SFU
  gives up). And at once when it sees a new network: the browser's `online` event, or the desktop app's route to the SFU
  moving to another local address (checked once a second). It asks again every 5 s while the media is down, and after 20 s
  it gives up and joins the room again (the old fallback). A socket that dropped too is resumed first (`resume`), then the
  client asks on the new socket. How soon a browser says disconnected is not measured here.
- **Not chosen:** a client-made offer with `iceRestart`. The SFU is the offerer after the join, so a client offer could cross an
  SFU offer (glare), which the SFU would have to roll back. Asking for an SFU offer keeps one offerer.

Costs: one more client message and SFU state. A restart briefly stops media on a path that still worked, since str0m drops its
candidate pairs at the restart: a client that sees a new network asks even if the old path still runs. The fallback rejoin
still exists and still costs a leave and a join. On loopback a restart brings audio back in about 360 ms and a rejoin in
about 30 ms: ICE connects again in about 20 ms, but str0m holds audio for 15 packets after the gap the outage left, which a
rejoin's new streams do not have ([testing/latency.md](../testing/latency.md)). Over a real network the rejoin's extra round
trips count; that is not measured.

Verified: SFU and server tests with str0m clients over loopback (`crates/vesper-sfu/tests/forwarding.rs`,
`crates/vesper-server/tests/signaling.rs`), and recovery times from `vesper-loadtest --network-changes`
([testing/latency.md](../testing/latency.md)). Not verified: a real browser restarting ICE against the SFU, a real network change.
