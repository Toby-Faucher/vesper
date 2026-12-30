# Decisions

One short record per decision that is costly to undo. Each has a status, the context, what was decided, why, and what it costs.
To change a decision, add a new record that supersedes the old one and set the old status to "superseded by NNNN". Do not rewrite history.

| # | Decision | Status |
|---|---|---|
| [0001](0001-str0m-sfu.md) | A Rust SFU on str0m | accepted |
| [0002](0002-deepfilternet-wasm.md) | DeepFilterNet runs in the browser as WASM | accepted |
| [0003](0003-shared-join-key.md) | One shared join key until accounts exist | superseded by 0007 |
| [0004](0004-no-csp-yet.md) | No Content-Security-Policy yet | superseded by 0008 |
| [0005](0005-sqlite-sqlx.md) | SQLite with sqlx for accounts and text chat | accepted, built in 2026-11-01 plan |
| [0006](0006-quality-checkpoint-gate.md) | Later plans wait for the manual quality checkpoint | accepted |
| [0007](0007-accounts-and-sessions.md) | Accounts, invites and session cookies | accepted |
| [0008](0008-csp.md) | A strict Content-Security-Policy sent by the server | accepted |
| [0009](0009-video-in-the-sfu.md) | The SFU forwards one VP8 screen per person | accepted, one layer superseded by 0016 |
| [0010](0010-gpui-desktop-client.md) | A native desktop client in GPUI, beside the web app | accepted |
| [0011](0011-desktop-screen-share-send.md) | The desktop app sends its screen as VP8 from a pure Rust encoder | accepted, encoder superseded by 0012 |
| [0012](0012-desktop-share-libvpx.md) | The desktop app encodes its screen with libvpx, linked statically | accepted |
| [0013](0013-share-presets.md) | Sharp and Smooth are presets of frame rate, size and bitrate, the same on web and desktop (but Smooth starts at 30 fps on the web, 60 on desktop) | accepted |
| [0014](0014-opus-packets-stay-20-ms.md) | Opus packets stay at 20 ms, no 10 ms option | proposed |
| [0015](0015-ice-restart.md) | A lost media connection is restarted, not rejoined | accepted |
| [0016](0016-share-follows-the-link.md) | A screen share follows the sender's upload, and each viewer gets the temporal layers its link takes | accepted |
| [0017](0017-protocol-contract.md) | Server and clients agree on a protocol version and a feature list; the server serves N-1 | accepted |
| [0018](0018-soundboard-plays-on-each-client.md) | Soundboard clips play on each client, from a cached file, on a play event | proposed |
| [0019](0019-libvpx-decodes-shares.md) | The desktop app decodes screen shares with libvpx, behind checks | accepted |
| [0020](0020-adaptive-jitter-buffer.md) | The desktop jitter buffer follows the network | proposed |
| [0021](0021-share-sound.md) | A screen share carries its sound on a second audio line, for its watchers only | proposed |
| [0022](0022-vesper-tv.md) | A call's shared TV: votes, one remote, and a clock on the server | proposed |
| [0023](0023-tv-browser.md) | The TV's browser runs in a machine of its own and joins as a participant | proposed |
| [0024](0024-tv-tabs-and-one-field.md) | The TV's browser has tabs, and one field takes every address | accepted |
| [0025](0025-tv-ad-blocker.md) | The TV's browser has an ad blocker | proposed |
| [0026](0026-game-night.md) | A game joins the call in H.264, and one person plays it with a gamepad | proposed |
| [0027](0027-h264-shares.md) | A screen share can be H.264 while everyone who watches shows it | proposed |

The design itself is in [the spec](../superpowers/specs/2026-10-30-vesper-design.md).
