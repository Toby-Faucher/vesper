# 0022. A call's shared TV: votes, one remote, and a clock on the server

Status: proposed, 2026-12-27. Design and threat model: [the Vesper TV spec](../superpowers/specs/2026-12-27-vesper-tv-design.md).
The browser part is [0023](0023-tv-browser.md).

Context: Toby wants a call to watch things together without anyone sharing their own screen. The group is about four friends.
Some of what they watch may be sent on by us (Toby's own files, open websites). YouTube's terms allow its embedded player and
not a retransmission. Services with copy protection allow neither.

Decision:

- **One TV per call, kept in memory by the server** (`crates/vesper-server/src/tv.rs`), next to the call's presence. It is gone
  when the call empties, after 4 hours, and when the server restarts. No database.
- **The whole state on every change.** `tv_state` carries the list, the votes, the holder and the clock. A list has at most 20
  entries, so patches would save little and could drift.
- **Votes open things.** A suggestion opens when more than half of the people in the call voted for it. A vote of someone who
  leaves is dropped, and nothing opens only because someone left. The holder can open what leads.
- **One remote.** `Voice::tv` checks the holder for each message. Moderators may take the remote and turn the TV off.
- **A clock in relative time.** `TvClock` says playing or not, the position, and how long until it starts to move, all as of
  the moment it was sent. A client counts on from when it arrives. So the clocks of the machines do not matter, and the error
  is the one-way network delay.
- **YouTube plays in YouTube's own player, one per viewer.** Each page follows the clock with play, pause and seek. It seeks
  only when it is more than 1.5 s off, because each seek interrupts the video.
- **The player is driven with `postMessage`, without YouTube's script.** Their `iframe_api` script would need `script-src
  https://www.youtube.com` on the page that holds the session, which would let that script act as the person. The frame alone
  needs only `frame-src https://www.youtube-nocookie.com`. The messages are the ones YouTube's script sends.
- **YouTube is off until the server has a YouTube API key.** YouTube's developer policies (III.E.4.j) say an app must look up
  the "made for kids" status of each video it embeds. The server does that lookup with a key of its own; without the key it
  refuses YouTube links and the page says so (decided 2026-12-27).
- **A countdown card for everything else.** It is the same clock with a count in of 3 s, each time it starts or goes on.
- **Behind the feature `tv`** ([0017](0017-protocol-contract.md)). Apps without it get none of it. `PROTOCOL` stays 3.
- **The desktop app** has no web view, so it cannot show the player. It says what is on, takes votes, and opens Vesper in
  the browser for the rest. Someone who gets the remote there can start, pause, close and turn off. This is new after v3.2.0, whose app
  did not ask for the feature, so its people did not count for votes. Now they do. Only people whose app has the TV count
  for votes, so nobody on an older app can block one by not seeing it.

What is loosened, and why:

- With a key set, the page's CSP gets `frame-src https://www.youtube-nocookie.com`. Before, `default-src 'self'` allowed no other frame. The
  frame is another origin and cannot read our page.
- That one frame has `referrerpolicy="strict-origin-when-cross-origin"`, because YouTube refuses a player with no `Referer`
  (error 153). It sends our origin and no path. The `Referrer-Policy: no-referrer` header stays for everything else.

Not chosen:

- **YouTube in the TV's browser**, sent to the call. Not allowed by its terms.
- **Each client votes and counts on its own.** Two clients could open two things.
- **Correcting drift with the playback rate.** Smoother, but it changes how the video sounds, and 1.5 s is close enough for
  people who talk about a scene.

Consequences:

- An advertisement on one viewer's player puts that viewer behind. The page catches up when the video goes on.
- `postMessage` commands could change without notice. Then the player still plays, and following the clock stops.
- A server restart loses the list.
- The video's title comes from YouTube and lives as long as the TV, at most 4 hours. Their policy allows 30 days.

Verified, 2026-12-28, for YouTube: with YouTube's real player in two Chromium browsers and a stand-in for its lookup, two viewers stayed 212 ms apart
at most after a late start, a short skip, a pause and a passed remote. YouTube sends an automated browser only the first part of a video, so
long skips are checked with a stand-in player only. Not verified: the lookup with a real key, advertisements, Firefox, Safari.

For the rest see the pull requests that build it.
