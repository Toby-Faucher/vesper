# 0023. The TV's browser runs in a machine of its own and joins as a participant

Status: proposed, 2026-12-27, not built yet. Threat model: [the Vesper TV spec](../superpowers/specs/2026-12-27-vesper-tv-design.md).

Context: part of what a call watches on its TV ([0022](0022-vesper-tv.md)) needs a real browser that everyone sees and one
person controls. Friends drive it, so assume it gets misused.

Decision:

- **A small virtual machine**, not a container on the server's host. The browser has its own kernel, and the network rules can sit
  outside it.
- **It joins the call as its own participant, "Vesper TV"**, through the normal share path: one VP8 screen share with stereo
  sound. Clients that can watch a share can watch it, without the `tv` feature too.
- **Its own credential**, for its own endpoint only. It is not an account: no chat, no user list, no session. The server keeps
  the credential's SHA-256.
- **Input goes through the server**, which checks the remote for each message and limits the rate.
- **Network rules that hold when the machine itself is taken over.** Rules inside the guest are enough for a test. Before it runs
  for real, something outside the guest must block private addresses. Which block, and what it touches, is Toby's decision.

Not chosen: Neko (Apache-2.0), which does much of this well, but brings its own server, its own accounts and its own WebRTC next
to ours. A headless browser with a tab capture extension, because extensions and a tab's own capture API are one more thing a site
can reach.
