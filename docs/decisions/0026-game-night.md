# 0026. Game night: a game joins the call, and one person plays it

Status: proposed, 2026-12-29. A first prototype, off by default. How to turn it on, what it does and what is not safe yet: [docs/game-night.md](../game-night.md).

Context: a game runs on someone's own machine, which already encodes its screen in H.264 for them. Friends in a call should see it, and one of
them should play it with a gamepad. A share of a share would encode everything twice, and a browser holds a picture back to make it smooth, which a
player feels at each press.

Decision:

- **The game's machine joins as its own participant, "Game"**, as the TV does ([0023](0023-tv-browser.md)): with a token of its own, for `/ws/game` only, and on a
  session that only sends. It is no account. A client that can watch a share can watch it, without the `game` feature too.
- **H.264, from a game only.** The relay offers H.264 to everyone once the setting is on, because it must be agreed on before a game comes, but it drops H.264 that
  a person sends, packet by packet and before str0m sees it: str0m gathers the pieces of a picture without a limit until its end comes. A game's own H.264 has that problem still, so the game token is trusted with the server's memory. Shares stay VP8 with their layers ([0016](0016-share-follows-the-link.md)). A game's picture has no layers, so a viewer on a slow link gets all of it or a broken picture.
- **The player's browser holds nothing back.** The relay puts the `playout-delay` header on the frames for the player with 0 and 0. A watcher gets none and keeps the browser's own
  buffer. A browser keeps what it was told last, so someone who gives the pad back is told 0 to 10 s, which is WebRTC's own default.
- **The pad goes over a data channel beside the media**, not over the WebSocket, which goes through a proxy on some servers. The channel loses what is late. Each message is the
  whole pad with a number that only goes up, so a lost one is made good by the next.
- **The relay is the one gate.** It passes on a message only from the player of that game, only when it is exactly a pad, at most 500 a second, and without the Guide button,
  which opens Steam's own screen. It has no message for a key, a mouse or a clipboard, so a page that was changed cannot send one.
- **Who decides: whoever brought the game in.** A moderator brings it in and is its host. The host hands the pad to one person at a time. The host, any moderator and the player can end
  that at once. Not the TV's rule, where the holder passes the remote on and a free one is anyone's: who holds a pad acts on someone's own computer, so nobody gets it by
  asking, by voting or from another player.
- **The game goes with its host.** When the host leaves the call it is out of the call. When the player leaves, nobody has the pad.
- **If in doubt, input stops.** When the socket of the host or the player drops, the pad is taken back, though the call keeps their place for a minute: the media goes on without
  the socket, and a host without one could not take the pad back. Handing it out again is one press. For the same reason a game that joins a second time, after its media connection broke, is out of the call and not back in it.
- **"Let go" is a message of its own.** The relay sends it to the game each time the pad changes hands or its channel closes. If it cannot be delivered, the game's session ends, and
  the end of a session means the same to the machine. A player who is cut off sends nothing more: the machine lets go after a second without a word, so the page repeats the pad ten times a second.
- **Behind a setting that is off.** Without `VESPER_GAME_TOKEN_SHA256` there is no `/ws/game`, no `game` in a `hello`, no H.264, no playout delay and no data channel in an answer, and an offer with
  a data channel is refused as before.
- **No new protocol number.** `game` is a feature ([0017](0017-protocol-contract.md)). An app without it hears nothing of the game but a participant who shares.

Not chosen: opening the game's own page in the TV's browser, which encodes twice and has no pad. A direct line from the player to the game's machine, which puts that machine on the internet to save
about 2 ms. `jitterBufferTarget`, the page's own way to ask for a small buffer: it did nothing for the picture.
