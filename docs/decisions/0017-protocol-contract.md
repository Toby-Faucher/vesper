# 0017. Server and clients agree on a protocol version and a feature list

Status: accepted, 2026-11-29 (proposed 2026-11-28). For v3.0.0. Changes what MAJOR means for the wire in [versions.md](../versions.md).

Context: One version number covers the server, the web app and the wire. The web app always matches the server, because the
server serves it. The desktop app does not: it updates when its user restarts it, and some never do. Until now any changed
wire message was MAJOR, and the only answer a desktop app had to a newer server was "This server runs a newer Vesper"
(`desktop/src/model.rs`). A `hello` it cannot read ends in "this app cannot talk to" and nothing works. What protected the app
was care: new fields with `#[serde(default)]`, and clients that skip a message `type` they do not know. Nothing checked it, and
a changed shape (a new reaction kind inside `Message`, say) would drop whole messages in an older app without a word. Vesper
3.0 adds custom emoji, polls and a soundboard, all of which put new things on the wire.

Decision:

- **A protocol number.** `vesper_protocol::PROTOCOL` is a small integer, 3 from v3.0.0. It goes up only in a MAJOR release, and
  only when a message changes shape or goes away. Everything before this record is protocol 2 (v2.1.0 to v2.5.x; 1.x web tabs
  reload on a build change and are not a case). `MIN_PROTOCOL` is `PROTOCOL - 1`: the server serves the current protocol and
  the one before it (N-1). A minor release adds to the wire only behind a feature or as a field older clients may ignore.
- **The client says what it speaks, in the upgrade URL.** `/ws?protocol=3&features=custom_emoji,polls,soundboard`. The server
  writes first, so it must know before `hello`, and a browser cannot set headers on a WebSocket. No `protocol` means 2: that
  is every app built before this record. A `protocol` that is not a number is 400. Feature names the server does not know are
  ignored, so a newer app can ask for more.
- **The server picks, per socket.** The socket speaks `min(client, PROTOCOL)`. Below `MIN_PROTOCOL` it is refused (below).
  Its features are the ones both sides list; a protocol 2 socket has none. `hello` says what was picked: two new fields,
  `protocol` and `features`. `Me.server` (in `hello` and `GET /api/me`) gains `protocol` and `min_protocol`, so an app can tell
  before it connects. A server from before this record sends none of them; clients read that as protocol 2 and no features.
- **One adapter, at the socket's outbox.** `vesper_protocol::compat::Wire { protocol, features }` is fixed when the socket
  opens and is the only place that knows about versions. Everything the server sends to a socket goes through its `Outbox`,
  which asks `Wire::adapt(msg)`: the message as this socket reads it, or nothing. Everything a socket sends goes through
  `Wire::accept(msg)`, which refuses a message whose feature the socket did not get (`bad_message`). The rest of the server
  builds current messages only and never checks a version. Each message names its feature in `ServerMsg::feature()` and
  `ClientMsg::feature()`, an exhaustive `match` with no catch-all, so a new message does not compile until someone decides.
  When a 3.x message changes shape, the protocol 2 shape is frozen in the `v2` module of `compat.rs` and `adapt` converts to it; when 4.0
  drops protocol 2, that module goes. A test lists every message `type` protocol 2 knows and fails when a message outside it
  has no feature.
- **REST.** The clients send `Vesper-Protocol: 3` on every `/api` request. In 3.0 no REST body differs between 2 and 3, so the
  server does not read it yet. The first 3.x change to a REST body reads it and goes through the same `Wire`.
- **The web app** always speaks the server's protocol and asks for every feature it has. A tab left open across an upgrade
  still reloads on the build change, as before.
- **The desktop app** asks for its own protocol and features and shows a feature only when `hello.features` has it. Against a
  newer server that still serves it, it works and says "This server runs a newer Vesper. Update the app to use everything it
  has." Against an older server it works with what that server's `hello` gives.
- **Too old.** A socket that asks for less than `MIN_PROTOCOL` gets one `unsupported { protocol, min_protocol, server }` and is
  closed with 4005 (`CLOSE_UNSUPPORTED`). A 3.x app shows "This server runs a newer Vesper that this app cannot talk to.
  Update the app." and stops reconnecting. An app from before this record sends no `protocol`, so from 4.0 on it would be
  too old without knowing the word `unsupported`. It does know one thing: a `hello` it cannot read means "cannot talk to"
  (the desktop app since v2.1.0). So such a socket gets a `hello` with only `unsupported` in it, then the 4005 close.

Not chosen:

- **`Sec-WebSocket-Protocol`.** Browsers can send it, but the server must echo one back, a mismatch fails the upgrade with no
  message the user can read, and the tungstenite client must be told too. A query string is simpler on all three.
- **Checks spread through the handlers** (`if wire.protocol < 3`). That is what this record exists to avoid: one place to look
  and one place to delete when N-1 moves.
- **The app version as the contract.** A patch release would look like a protocol change, and the server cannot know what a
  given version reads.
- **Serving every older protocol.** Each one keeps a frozen copy of old types alive. One step back covers an app that missed
  one major update. Older ones must update once.

Costs: a frozen copy of every message whose shape changes, kept for one major release. The feature list is one more thing to
keep in step on web and desktop. A 2.x desktop app on a 3.0 server never sees emoji, polls or the soundboard, and does not say
why beyond the existing "Update the app" notice. A 2.x app on a 4.0 server sees "cannot talk to" and retries in the
background until it is updated.

Verified: how this is tested is in the pull requests that build it. Not verified: a real 2.5 desktop build against a 3.0
server (the tests play a protocol 2 client with the server's own test client, not the old app).
