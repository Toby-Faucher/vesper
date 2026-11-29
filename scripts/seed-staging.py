#!/usr/bin/env python3
"""Fill an empty staging server with test data, through the same REST API the apps use.

Usage: vesper-server create-owner | scripts/seed-staging.py <base url> <origin> <owner username>

  <base url>  where this script reaches the server, e.g. http://10.0.0.163:18180
  <origin>    the server's VESPER_ORIGIN (sent as Origin, which every change needs)
  <owner>     the owner's username, the same as VESPER_DEV_AUTOLOGIN

stdin holds the owner invite link from `vesper-server create-owner`. The script makes the owner and four members
(random passwords, never printed or kept: staging signs in with VESPER_DEV_AUTOLOGIN), two more rooms, chat
history with replies and reactions, five custom emoji, an open poll with votes and four soundboard clips. Pictures
and clips are drawn here (circles and tones), so it needs nothing but Python 3. Run it once, on an empty server.
"""

import io
import json
import math
import secrets
import struct
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import wave
import zlib


class Api:
    def __init__(self, base, origin):
        self.base = base.rstrip("/")
        self.origin = origin
        self.cookie = None

    def call(self, method, path, body=None, raw=None, ctype=None):
        data, headers = None, {"Origin": self.origin}
        if body is not None:
            data, headers["Content-Type"] = json.dumps(body).encode(), "application/json"
        elif raw is not None:
            data, headers["Content-Type"] = raw, ctype
        if self.cookie:
            headers["Cookie"] = self.cookie
        for _ in range(20):
            req = urllib.request.Request(self.base + path, data=data, method=method, headers=headers)
            try:
                with urllib.request.urlopen(req, timeout=60) as r:
                    for c in r.headers.get_all("Set-Cookie") or []:
                        if "Max-Age=0" not in c:
                            self.cookie = c.split(";", 1)[0]
                    text = r.read()
                    return json.loads(text) if text else None
            except urllib.error.HTTPError as e:
                if e.code == 429:  # rate limited: wait and try again
                    time.sleep(float(e.headers.get("Retry-After") or 5))
                    continue
                sys.exit(f"{method} {path}: {e.code} {e.read()[:300]!r}")
        sys.exit(f"{method} {path}: still rate limited")


def png(size, rgb, ring):
    """A filled circle of colour `rgb` with a lighter ring, on a clear background."""
    rows = []
    c = (size - 1) / 2
    for y in range(size):
        row = bytearray([0])
        for x in range(size):
            d = math.hypot(x - c, y - c) / c
            if d > 1:
                row += bytes(4)
            elif ring[0] < d < ring[1]:
                row += bytes([255, 255, 255, 230])
            else:
                row += bytes([*rgb, 255])
        rows.append(bytes(row))

    def chunk(kind, payload):
        out = kind + payload
        return struct.pack(">I", len(payload)) + out + struct.pack(">I", zlib.crc32(out))

    head = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head)
            + chunk(b"IDAT", zlib.compress(b"".join(rows))) + chunk(b"IEND", b""))


def tone(notes, ms=180):
    """A 48 kHz mono WAV: each frequency in `notes` for `ms`, with a short fade so it does not click."""
    rate, frames = 48000, bytearray()
    n = rate * ms // 1000
    for f in notes:
        for i in range(n):
            fade = min(1.0, i / 480, (n - i) / 480)
            frames += struct.pack("<h", int(12000 * fade * math.sin(2 * math.pi * f * i / rate)))
    buf = io.BytesIO()
    with wave.open(buf, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(bytes(frames))
    return buf.getvalue()


MEMBERS = [
    ("mira", "Mira", "#e5737a", "Plays bass, badly."),
    ("jonas", "Jonas", "#5fb3a1", "Here for the polls."),
    ("priya", "Priya", "#d9a441", "Screen shares in 4K, sorry."),
    ("ellis", "Ellis", "#8a7cf0", "Mostly lurking."),
]

EMOJI = {
    "vesper": ((124, 140, 255), (0.55, 0.7)),
    "gg": ((76, 175, 80), (0.3, 0.45)),
    "fire": ((244, 120, 40), (0.75, 0.9)),
    "sus": ((220, 60, 60), (0.15, 0.35)),
    "chill": ((70, 160, 220), (0.45, 0.6)),
}

SOUNDS = {
    "Ta-da": [523, 659, 784, 1047],
    "Sad trombone": [392, 370, 349, 330],
    "Ding": [1319],
    "Alarm": [880, 660, 880, 660, 880],
}


def main():
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    base, origin, owner_name = sys.argv[1:]
    link = sys.stdin.read().strip()
    if "#" not in link:
        sys.exit("stdin: expected the owner invite link from `vesper-server create-owner`")
    code = link.rsplit("#", 1)[1]

    def signup(invite, username, display):
        a = Api(base, origin)
        a.call("POST", "/api/signup", {"invite": invite, "username": username,
                                       "password": secrets.token_urlsafe(24), "display_name": display})
        return a

    owner = signup(code, owner_name, owner_name.capitalize())
    invite = owner.call("POST", "/api/invites", {"role": "member", "max_uses": len(MEMBERS), "expires_hours": 1})
    member_code = invite["url"].rsplit("#", 1)[1]
    people = {owner_name: owner}
    for username, display, accent, bio in MEMBERS:
        a = signup(member_code, username, display)
        a.call("PATCH", "/api/me", {"accent": accent, "bio": bio})
        rgb = tuple(int(accent[i:i + 2], 16) for i in (1, 3, 5))
        a.call("PUT", "/api/me/avatar", raw=png(128, rgb, (0.5, 0.62)), ctype="image/png")
        people[username] = a
    print(f"accounts: {owner_name} (owner) and {len(MEMBERS)} members")

    for name, (rgb, ring) in EMOJI.items():
        owner.call("PUT", f"/api/emoji/{name}", raw=png(96, rgb, ring), ctype="image/png")
    print(f"custom emoji: {', '.join(EMOJI)}")

    for name, notes in SOUNDS.items():
        owner.call("POST", "/api/sounds?" + urllib.parse.urlencode({"name": name}), raw=tone(notes),
                   ctype="audio/wav")
    print(f"soundboard clips: {', '.join(SOUNDS)}")

    for name in ["games", "music"]:
        owner.call("POST", "/api/rooms", {"name": name})
    rooms = {r["name"]: r["id"] for r in owner.call("GET", "/api/rooms")}

    def say(who, room, text, reply_to=None):
        return people[who].call("POST", f"/api/rooms/{rooms[room]}/messages",
                                {"body": text, "reply_to": reply_to, "attachments": []})

    def react(who, msg, emoji):
        people[who].call("PUT", f"/api/messages/{msg['id']}/reaction", {"emoji": emoji, "on": True})

    hi = say("mira", "general", "Morning all! Is the new version up yet?")
    say(owner_name, "general", "It is. This is the 3.0 staging server, poke at everything.", hi["id"])
    m = say("jonas", "general", "There are custom emoji now :vesper: :gg:")
    react("priya", m, ":fire:")
    react("ellis", m, ":vesper:")
    react("mira", m, "\N{PARTY POPPER}")
    say("priya", "general", "**Markdown** still works, and `code` too.\n\n```rust\nfn main() { println!(\"hi\"); }\n```")
    m = say("ellis", "general", "Someone try the soundboard in a call, I want to hear the sad trombone.")
    react("jonas", m, ":sus:")
    say("mira", "general", "@everyone voice at 8?")
    say("jonas", "hangout", "Anyone watching the match tonight?")
    say("priya", "hangout", "Only the second half :chill:")
    say("ellis", "games", "Lobby is open, bring snacks.")
    m = say("mira", "games", "gg last night :gg:")
    react("jonas", m, ":gg:")
    react(owner_name, m, "\N{THUMBS UP SIGN}")
    say("priya", "music", "New playlist is up, mostly synthwave.")
    say("jonas", "music", "Adding some jazz to balance it out.")

    poll = people["jonas"].call("POST", f"/api/rooms/{rooms['general']}/messages", {
        "body": "", "attachments": [],
        "poll": {"question": "What do we play on Friday?", "options": ["Co-op shooter", "Racing", "Board game night", "Just talk"]},
    })
    for who, option in [("mira", 0), ("priya", 2), ("ellis", 0), ("jonas", 1)]:
        people[who].call("PUT", f"/api/messages/{poll['id']}/vote", {"option": option})
    print(f"rooms: {', '.join(rooms)}, with messages, reactions and an open poll (4 votes)")


if __name__ == "__main__":
    main()
