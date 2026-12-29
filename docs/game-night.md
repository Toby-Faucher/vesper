# Game night

A game that runs on your own machine is in a Vesper call: everyone sees and hears it, and one person at a time plays it with their
gamepad ([ADR 0026](decisions/0026-game-night.md)). This is a prototype, and it is off until you set it up.

**Read [What is not safe yet](#what-is-not-safe-yet) before a friend plays.** Whoever has the pad acts on the game's machine as you.

## How it fits

```text
player's gamepad -- data channel "pad" --> relay -- data channel "pad" --> sender --> the game
everyone         <-- H.264 and Opus ------ relay <-- UDP ----------------- sender <-- its picture and sound
moderator        -- game_on, game_pad ---> server -- /ws/game ------------> sender
```

The sender is not in this repository. [Brisk](https://github.com/Toby-Faucher/brisk) has one, `brisk-vesper`, for a stream that runs there.

## Turn it on

1. On the server: `vesper-server game-token`. It prints a token and a `VESPER_GAME_TOKEN_SHA256=...` line.
2. Put the line in the server's settings ([env.md](env.md)) and restart it. With Docker it goes into `.env`.
3. Put the token in a file on the game's machine that only its user can read, and start the sender there.

To turn it off, empty the variable and restart. Nothing is stored.

## In the call

- A moderator in a group room presses **Bring a game in** in the call bar. The game comes in as "Game".
- That person is its host. Under the picture they press **Give ... the pad**. It lists the people whose app can send one: the web app, for now.
- The player connects a gamepad and presses a button on it, because a browser shows a pad only after that. They open the picture in full screen.
- **Take the pad back** works at once, for the host and for any moderator. The player has **Give the pad back**.
- When the connection of the host or the player to the server drops, the pad is taken back at once and nothing stays pressed. The call waits 60 seconds for them. When they are back, the host gives the pad again.
- When the player leaves the call, everything they pressed is let go. When the host leaves, or presses **Turn off the game**, the game is out of the call.
- When the game's own media connection breaks, even for a moment, or its sender joins again, the game leaves the call and nothing stays pressed. The host is told so, and brings it in again.
- Nothing is pressed while the player's page is hidden or another window has the focus.

## What the player can send

The buttons, triggers and sticks of one pad, without Guide. The relay checks it for each message (`vesper-sfu/src/game.rs`). No key, mouse or clipboard message exists.

A message is 16 bytes, little-endian: `seq u32`, `buttons u16`, `lt u8`, `rt u8`, `lx i16`, `ly i16`, `rx i16`, `ry i16`, with XInput's button bits and up as positive. The game gets it
without `seq`. One byte in its place means: nobody plays, let go of everything.

## What is not safe yet

- **The picture and the pad do not stop when the game is not in front.** If it quits or crashes, the player sees and steers what is behind it: Steam, or a desktop.
- **Steam is signed in as you**, unless you gave the machine an account of its own: its store, its friends, its chats.
- Some pads or settings open Steam with other buttons than Guide. A long press on Back does so in some streaming hosts. Not checked.
- **The server does not see every broken connection at once.** A closed one it does. When the host's network goes silent instead, the relay misses it after about 20 seconds and the server after at most 50, and until then the player plays on. Any moderator can take the pad back meanwhile. A player whose network is silent sends nothing, and the game lets go after 1 second.
- **Whoever holds the game token can fill the server's memory**, with H.264 pictures that never end. The memory is freed when that connection ends. A person in the call cannot: the relay drops their H.264 before it is put together. So keep the token as safe as a password, and turn the setting off when you do not play.

So stay in the call, watch, and have **Take the pad back** at hand.

## Limits

- The desktop app shows no picture of it: it decodes VP8 only. It has the sound.
- One game, one player at a time.
- A game takes its whole bitrate of the server's upload for each viewer.
- The server refuses a stream over 60 fps or 30 Mbit/s and says so to the host. Set the sender's machine below both.
- Firefox: not verified with H.264.

## Measured

Verified on 2026-12-29 on one Linux machine with stand-ins: a made-up 1080p60 picture at 7 to 8 Mbit/s and sound in place of the game,
Brisk's own bridge code and sender, this server, and two Chromium 159 windows on virtual screens with a scripted pad. Each browser had its own network
with 1 ms jitter and 0.05 % loss each way. Decoding was on the processor, and the machine's load was 1.4 to 5.3. Milliseconds, middle value / slowest 1 in 20:

| Round trip | Press to picture, player | Press to game | Game to screen, watcher |
|---|---|---|---|
| 5 ms | 41 / 60 (241 presses) | 7 / 8 | 42 / 59 |
| 10 ms | 53 / 64 (707) | 9 / 11 | 56 / 71 |
| 20 ms | 55 / 67 (237) | 14 / 15 | 52 / 67 |

No press was lost. The picture ran at about 60 fps for both, with no freeze and one gap over 50 ms. Runs with the same settings differ by up to 7 ms in the middle value. The 10 ms row was measured
again after the last fixes to the server; the other two are from before them. Under 0.5 % of the sound was made up by the browser.
"Picture" here means the screen's memory: the game's own delay, a real screen and a wireless pad come on top. H.264 in the High profile gave the same (47 / 62 at 10 ms, 76 presses).

In the same setup, at 10 and 20 ms, the last three at 10 ms only:

| What | Result |
|---|---|
| 200 pad messages from someone who does not have the pad | none arrived |
| Guide, unknown bits, shapes of keys and mouse moves, too long, text | none arrived |
| Taken back in the middle of a press, 10 times each | let go after 5 to 14 ms, nothing after that |
| The player leaves in the middle of a press | let go after 8 to 11 ms |
| The player's window loses the focus | let go after 5 to 9 ms |
| The player's line is cut | let go after 1 second (the game's side does it) |
| The host leaves | the game leaves the call |
| The host's WebSocket breaks in the middle of a press, 5 times | let go after 27 to 53 ms, then 5 presses and 200 messages made by hand: none arrived. The picture went on |
| The player's WebSocket breaks, the same way, 3 times | let go after 26 to 29 ms, then the same: none arrived |
| Someone in the call sends 99 MB of H.264 that never ends, in 10 seconds | the server stays at 63 MB. Without the drop at the socket it went from 63 to 166 MB |

Not verified: a real game, Sunshine's own H.264, a graphics card's encoder or decoder, a real gamepad, a real monitor, the internet, Firefox, Safari, phones.
