# 0023. The TV's browser runs in a machine of its own and joins as a participant

Status: accepted, 2026-12-27. Built and tested in virtual machines on the dev server; not on Proxmox. Set-up, checks and numbers: [docs/tv.md](../tv.md). Threat model: [the Vesper TV spec](../superpowers/specs/2026-12-27-vesper-tv-design.md).

Context: part of what a call watches on its TV ([0022](0022-vesper-tv.md)) needs a real browser that everyone sees and one
person controls. Friends drive it, so assume it gets misused.

Decision:

- **A small virtual machine**, not a container on the server's host. The browser has its own kernel, and the network rules can sit
  outside it.
- **It joins the call as its own participant, "Vesper TV"**, through the normal share path: one VP8 screen share with stereo
  sound. Clients that can watch a share can watch it, without the `tv` feature too.
- **Its own credential**, for its own endpoint only. It is not an account: no chat, no user list, no session. The server keeps
  the credential's SHA-256.
- **Input goes through the server**, which checks the remote for each message and limits the rate. When the remote passes, input
  that still waits is thrown away, at the server and in the machine. Some of a former holder's last input can still count when the line
  between them stalls just then: what is on the way cannot be taken back. The machine reads what has come, up to 64 inputs at a time, before it acts.
- **Each page is a systemd service of its own**, started by a socket and not by the browser's user, who would need rights for that. A
  control group that this user made could be left by a process that broke out; systemd's cannot.
- **systemd ends a page, not a program of the browser's user.** Code that got out of Chromium's sandbox runs as that user and can stop
  (`SIGSTOP`) what else does, so a page that had to end itself might never end. The page's service and the screen's are bound to a small third
  one, which runs as the agent's user for as long as the agent holds a connection. Each page gets a new screen too, so the viewers' picture is
  gone for a moment between two pages.
- **Two walls.** Inside, nftables by user: only the browser's user reaches the internet, only the agent's reaches the server's media port. Each user
  looks names up itself (no `nscd`, no `resolved`), because a shared resolver would hide who asks. Outside, on the machine's host, an
  nftables `bridge` table that names only the machine's port and holds when someone is root inside. Frames to the reserved addresses
  01:80:c2:00:00:02, :03 and :0e skip that table and come to the host itself, so an `inet` and an `arp` table drop what comes in on that port. It needs no hypervisor
  firewall and touches no other machine. It also keeps the machine off the home's own public address, by the distance of the answer and not
  by the address, which changes: a list to refresh would be wrong between two looks, and would need a service outside to ask. Putting it on a host is Toby's decision.
- **The agent sends media to the server's address on the home network**, not the public one in the answer (`VESPER_TV_MEDIA`), so the
  media does not leave the house and the walls open one UDP port. Its WebSocket goes to Vesper's public address: on the home network the
  server's web port can be a proxy with other sites behind it, which the machine must not reach.
- **The machine keeps nothing.** It starts from a CD image, with the token on a small second disk. A restart is a new machine.

Not chosen: Neko (Apache-2.0), which does much of this well, but brings its own server, its own accounts and its own WebRTC next
to ours. A headless browser with a tab capture extension, because extensions and a tab's own capture API are one more thing a site
can reach.
