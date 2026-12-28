# Vesper TV: design

Status: 2026-12-27, being built on `feat/vesper-tv`. Toby's go for building it: 2026-12-27. Going live is a separate go.
Decisions: [ADR 0022](../../decisions/0022-vesper-tv.md) (the TV, voting, the remote, the clock, YouTube, countdown) and
[ADR 0023](../../decisions/0023-tv-browser.md) (the browser in its own machine).

## What it is

A call has one shared TV. Anyone in the call turns it on. People suggest things and vote. One person holds the remote and can
pass it. Everyone watches together, and nobody has to share their own screen. The group is about four friends.

| What | How it is watched | Who sends the picture |
|---|---|---|
| A YouTube video | YouTube's own player in each viewer's Vesper page | YouTube, to each viewer |
| A countdown card | Each person starts it on their own account at "3, 2, 1, play" | The service, to each viewer |
| A website | The TV's browser, sent as a screen share with stereo sound | The TV |
| A video file of Toby's | The same browser, from a read-only folder | The TV |

## Rules of the TV

1. The person who turns it on holds the remote.
2. A suggestion counts as a vote. More than half of the people in the call (whose app has the TV) open it, at once, in place of what is on.
3. The holder may open a suggestion that has the most votes (a tie counts) without waiting.
4. Only the holder plays, pauses, skips, closes what is on, passes the remote, and uses the TV's mouse and keyboard.
5. When the holder leaves the call, the remote is free and anyone takes it. A moderator may take it at any time.
6. The holder turns the TV off, or a moderator, or anyone while the remote is free. It turns itself off when the call empties
   and after 4 hours.
7. Group rooms only, as screen shares are.

The server checks each rule for every message. The page only hides buttons that would be refused.

## Not in scope

Crunchyroll, Netflix and other copy-protected services in the TV's browser. Their terms ban sending the picture on, the browser
has no Widevine, and there is no workaround for it here. The countdown card is for those. YouTube is not opened in the TV's
browser either: its terms allow the embedded player and not a retransmission.

## YouTube: what the policies ask, and what we do

Read on 2026-12-27: the [Developer Policies](https://developers.google.com/youtube/terms/developer-policies), the
[Required Minimum Functionality](https://developers.google.com/youtube/terms/required-minimum-functionality), the
[IFrame API reference](https://developers.google.com/youtube/iframe_api_reference) and the
[player parameters](https://developers.google.com/youtube/player_parameters). Nothing read there forbids keeping play, pause
and skip in step between viewers.

| They ask | We do |
|---|---|
| At least 200 x 200 px, nothing in front of the player | The player is never smaller, and the controls sit under it |
| A `Referer` header | `referrerpolicy="strict-origin-when-cross-origin"` on this one frame |
| No automatic start until more than half of the player is visible | The page checks that before it starts or goes on |
| No player that the person cannot see (III.I.9) | Nothing starts in a hidden tab, and leaving the room's page removes the player |
| The person's own consent before playback is triggered for them (III.C.2, III.I.2) | The player loads only after each viewer presses "Watch with the call", once per TV. The card says what it does |
| A link to YouTube's terms and Google's privacy policy (III.A) | Both are on that card and under the player |
| No change to the player, its ads or its sound | We use its documented commands only: play, pause, seek |
| Look up each video's "made for kids" status (III.E.4.j) and turn tracking off for those | The server looks it up with its own API key. No key, no YouTube |

The "made for kids" lookup needs a YouTube Data API key. The server has an optional setting for it. Without a key YouTube is
switched off, with a plain message. Toby makes a key if he wants YouTube on. We track nobody on any video.

## Threat model for the TV's browser

Friends drive a real browser on Toby's hardware. Assume a friend's account is stolen, or a site attacks the browser.

| Threat | What stops it | What is left |
|---|---|---|
| The browser reads the home network, the tailnet, the Proxmox host, other VMs or a metadata address | A firewall that lets the machine reach public addresses, its DNS and the Vesper server only. Tested from inside | Rules inside the machine fall if its kernel is taken over. Rules outside it do not. ADR 0023 says which are where |
| A break out of the browser | Chromium's sandbox on, its own user with no rights, no root, a separate machine | A chain of a browser and a kernel bug. It then has the TV's credential and the public internet |
| The TV's credential is stolen | It is good for `/ws/tv` only: it joins a call only when that call opened the browser, and has no account, no chat, no user list, no room list | Someone could play the TV until the credential is changed |
| A person without the remote controls it | The server checks the holder for each input message, and limits the rate | None known |
| Passwords or files left behind | A new profile for each session in memory, no password manager, no downloads, no file access but the video folder | What someone types is seen by the whole call. The page says so |
| Someone signs in to a streaming service on it | No Widevine, and the known services are blocked by policy | Other sites can still be signed in to, for one session |
| The machine is used to attack or send spam | It works only while a call has it open, with one person at the remote, and mail ports are closed | It is Toby's public address. A misuse would look like his |
| It eats the host | Fixed memory and cores, one session at a time, 4 hours at most | |
