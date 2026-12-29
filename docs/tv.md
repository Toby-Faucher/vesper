# The TV's machine

A call's TV ([ADR 0022](decisions/0022-vesper-tv.md)) can show websites and video files when the server has a TV machine: a small
virtual machine with one browser ([ADR 0023](decisions/0023-tv-browser.md)). It joins the call as "Vesper TV" and shares its screen
with sound. The person with the remote uses it with their own mouse and keyboard. Without the machine everything else works and
the TV offers no websites or files.

What it is for: your own video files, ordinary open websites, looking at something together. It has no Widevine, and the known
streaming services and YouTube are blocked in it. Use the countdown card for those.

## How it fits

```text
person with the remote -- tv_input --> server -- /ws/tv --> agent -- XTEST --> X screen <-- Chromium
everyone who watches  <-- share, VP8 and Opus -- server <-- UDP -- agent <-- screen and sound --'
```

`tv/` is one program with four roles, for two users of the machine:

- `vesper-tv stage`, user `tv-browser`: the X screen (Xvfb) and the sound server. It runs nothing while no page is on.
- `vesper-tv page`, user `tv-browser`: one Chromium with a new profile in memory, which has the ad blocker in it and nothing else. In the machine each page is a systemd service of its
  own, one at a time. It steers the tabs over Chromium's DevTools pipe, which nothing else can reach
  ([ADR 0024](decisions/0024-tv-tabs-and-one-field.md)). When the page closes, systemd ends everything that it started, also what got out of Chromium's sandbox, and
  deletes its profile and its `/tmp`.
- `vesper-tv guard`, user `tv-agent`: lasts as long as the agent's connection to it. The two services above are bound to it, so systemd kills
  them when the agent lets go: at the end of each page, and when the agent ends. That holds when code that got out of the sandbox has
  stopped all the programs of its user. The next page starts once nothing of the last one is left.
- `vesper-tv agent`, user `tv-agent`: has the token, talks to the server, encodes the screen and gives the input to X. It never runs a
  page, and the browser's user can read neither its token nor its memory.

`tv/nix/module.nix` is the whole machine as a NixOS module: the services, the browser's policy (`tv/policy.json`), the ad blocker (`tv/nix/adblock`), and the
firewall. `tv/nix/image.nix` makes a CD image of it.

## Tabs

The person with the remote has tabs, back, forward, reload and one address bar above the picture. In the bar: an address goes there, the name of a video
file plays it, a YouTube link goes to YouTube's own player, and words are looked for on DuckDuckGo. With the picture in focus Ctrl+L
goes to the bar, Ctrl+R reloads, and Alt with an arrow goes back or forward. Ctrl+T and Ctrl+W stay with the person's own browser.

Words that look like an address at home or a password are refused, not looked for.

Five tabs at most. Tabs that are not shown are frozen, and Chromium mutes them, and a video in one stays paused when it is shown again. All of it is
gone when the browser closes. A machine whose CD is from before tabs goes on without them: rebuild the CD to get them.

## Ads

The browser has an ad blocker, uBlock Origin Lite, in its strongest mode ([ADR 0025](decisions/0025-tv-ad-blocker.md)). It is on from the first page, in every
tab, and nobody in the call sets anything up or sees anything of it. It stops requests to ad and tracker servers and hides what is left of an ad on the page. It
also hides many cookie banners.

**What still shows ads:**

- **YouTube.** The TV does not show YouTube in this browser: each person's own browser or app has YouTube's own player, and `youtube.com` is blocked
  in the machine. So YouTube's ads come as they do for that person anywhere else. A blocker in someone's own browser is theirs alone.
- **Ads that a site sends from its own address**, like the rest of its page or inside its video, unless a list names them. Which sites that is was not tried.
- **Ads newer than the image.** The lists change every few days, and the ones here stay as they were when the image was built.
- **Files from the video folder.** Nothing is taken out of a film.
- **Sites that object to a blocker** may show a notice, or nothing. We do nothing to hide the blocker from them. Its stock lists have some rules of that kind.

Tested against pages of our own only. No claim is made about any real website.

**What it may do.** It can read and change every page in this browser (`<all_urls>`), block requests, run its scripts in pages and keep its settings.
That is as much as a page's own scripts can, for all sites at once, so its authors are trusted with what is typed on the TV. It has no right to
downloads, the history, cookies, other extensions or programs. The firewall holds for it as for any page, and its profile goes with the page.

**What a hostile page gains.** It can tell that the blocker is there, and its number. It cannot open the blocker's pages, in a frame, a window or by a redirect, and nothing it can say to it
switches it off. A bug in the blocker's scripts would be one more way to reach other tabs of the same browser.

**A site that breaks with it** cannot be opened without it yet. Until there is a way, that site needs someone's screen share.

**New lists** come with a new image: put the newest version and its sha256 in `tv/nix/adblock/default.nix` (the command is at its top) whenever
`tv/nix/nixpkgs.nix` gets a newer commit. The build stops if the blocker does not come up as it should, or if its manifest lets websites open something new.

## The two walls

**Inside** (`module.nix`, nftables by user). The browser reaches public IPv4 addresses on TCP 80 and 443 and UDP 443, and two public
DNS servers. The agent reaches public addresses on TCP 443, for its connection to Vesper, and one port of the home network: the
server's media port. Private ranges, the tailnet range, link-local and
metadata addresses are refused, IPv6 is off, and nothing listens. This wall falls if someone becomes root in the machine.

**Outside** (`tv/nix/proxmox/host-wall.nft`, on the machine's host). The same limits on the machine's port of the bridge, in a table of its own
that names only that port. Two small tables beside it (`inet` and `arp`) drop what a bridge hands to its host past those rules: frames
to a few reserved addresses. It also drops packets that do not come from the machine's own MAC and IPv4 address. Root inside the
machine cannot change it. The server's web port on the home network is not open to the machine: a proxy there often has other sites
behind it. The agent uses Vesper's public address like everyone else, so that address must not be the home's own (see below). Do not run the machine for friends without it.

## Set it up

1. On the server: `vesper-server tv-token`. Put the printed `VESPER_TV_TOKEN_SHA256` in the server's environment
   ([env.md](env.md)) and restart it. With Docker that is the `.env` next to `compose.yaml`, then `docker compose up -d` (`restart` does not
   read it again); a `compose.yaml` of your own must list the variable too, as `deploy/compose.yaml` does. Keep the token itself for step 3. To take the machine's access away, change or unset the hash.
2. Build the image, not on the machine's host: `nix-build tv/nix/image.nix --argstr url wss://<host>/ws/tv --argstr address <server's
   IPv4 on this network> --argstr ip <machine's IPv4>/24 --argstr gateway <router>`. Add `--arg mediaPort <n>` if `VESPER_UDP_BIND` is
   not port 40000.
3. Make the seed, a small ext4 image labelled `TVSEED` that holds one file, `token`, owned by root with mode 0400:
   `mke2fs -q -t ext4 -L TVSEED -E root_owner=0:0 -d <folder> seed.img 8M`. Delete the folder after.
4. Videos, if any: a second image or disk labelled `TVVIDEOS`, with the files at its top. It is mounted read-only.
5. Create the machine: 2 cores, 2 GB, the image as its CD, the seed (and videos) as disks, one network port. Give it a fixed MAC.
6. Load the outside wall with the machine's port, MAC and addresses filled in, before the machine's first start ("On Proxmox" below).
7. Check from inside before anyone uses it, with the wall inside switched off: `tv/nix/test.nix` has the list.

### On Proxmox

Not done yet; written for a host with `vmbr0` and the Vesper server in another VM. `<id>` is the machine's number, its port is
`tap<id>i0` when its network device has `firewall=0`.

1. Put the filled-in `host-wall.nft` in `/etc/vesper-tv/`, and the two services of `tv/nix/proxmox/` in `/etc/systemd/system/` (they say
   machine 120). The machine itself has `onboot 0`.
2. Keep the machine out of the host's backup jobs: a job for "all" guests takes new ones too. There is nothing on it to keep, and a backup
   locks it.
3. `systemctl enable --now vesper-tv-wall`, create the machine, then `systemctl enable --now vesper-tv-machine`.

`vesper-tv-wall` loads the rules before any guest starts and looks every 2 seconds that all three tables are still there, because `nft flush ruleset`
or a start of `nftables.service` takes them away. If it cannot load them again, it fails, and the machine is stopped with it.
The stop ignores a lock on the machine, and if Proxmox's own command fails or hangs, systemd kills the machine's process. Tested with a stand-in
for that command, not on Proxmox.
Stopping it stops the machine too. The rules match by the port's name, so they hold when the machine restarts and its port is made anew.

**The home's own public address** answers from inside the home as well: it is the router, with its login page. It can change, so the
wall does not hold a copy of it. It drops every answer that comes from less than 4 routers away, told by the packet's TTL. The
router's own answers come from 0 away, a forwarded service's from 1 or 2, and the internet's from 5 or more (97 sites, measured from bawn). A
packet can still go out to that address, but no answer comes back, so no TCP connection comes about. If Vesper's name points at the
home's own address, and not at a proxy such as Cloudflare, the machine cannot reach Vesper. It would miss a home service
that sends with an unusual first TTL. Check it from inside the machine when the router or the internet provider changes.

### Remove it

1. On the server: unset `VESPER_TV_TOKEN_SHA256` and restart (with Docker as in step 1 above). The TV offers no websites or files from then on; the rest stays.
2. On the host: `systemctl disable --now vesper-tv-machine vesper-tv-wall`, `nft delete table <family> vesper_tv`
   for `bridge`, `inet` and `arp`, then `qm destroy <id> --purge`.
3. Delete `/etc/vesper-tv`, the two service files, the image and the seed, then `systemctl daemon-reload`. Take the machine's number out of the backup job's list.

There is no login, no SSH and no update inside the machine. To update it, take a newer commit in `tv/nix/nixpkgs.nix` and the newest ad blocker in `tv/nix/adblock/default.nix`, build a new image
and restart from that. Do it often: the image's Chromium is as old as that commit. A restart
forgets everything.

## Test

`web/e2e/tv-browser.mjs` runs the TV without a virtual machine: a server, the two roles, and two people in Chromium. It needs `Xvfb`,
`pulseaudio`, `parec` and `chromium` on the PATH, the web build, and `cargo build --release` in `tv/`.

`tv/nix/test.nix` runs the same script against the real machine, beside a small world of a home network, a tailnet address, a metadata
address and a public site, with the wall outside on a bridge between them. Then it tries to get out: as the browser's user, as the
agent, and as root with the inside wall gone, also with frames made by hand. It checks that a page's service leaves nothing behind, also when all programs of the browser's user are frozen: with stand-ins for the agent, and with the agent itself against a stand-in for the server. It takes the outside wall away at the end to show that the wall is what stopped it.
The command is at its top. It needs KVM and is not in CI. `scripts/check-tv.sh` (CI: the desktop job) checks the program alone.

`tv/nix/image-test.nix` starts the CD image with a seed disk, as in "Set it up", and checks that it reaches its server with the token.

## Measured

On bawn (20 threads), 2026-12-28, in the virtual machine of `tv/nix/test.nix` with 2 cores and 2 GB, through both walls. The viewers are
two Chromium in another virtual machine on the same host, so the network adds next to nothing.

| | |
|---|---|
| Memory used, no page | about 250 MB |
| Memory used, most, 1080p film and up to five light tabs | 755 to 761 MB (1208 MB or more still available) |
| Memory of the browser alone, real sites: 1, 2, 3, 4, 5, 6 tabs | 323, 388, 656, 998, 1054, 1057 MB (it may take 1500) |
| Processor, moving test page | about 40 % of both cores |
| Processor, 1080p 60 fps VP9 film | 62 to 67 % of both cores on average, 86 % for the second it starts |
| Processor, no page | 1 % |
| The ad blocker: memory used in the machine, one page of our own | 490 to 508 MB with it, 454 to 472 MB without |
| The ad blocker: memory of the browser alone, light pages, 1 and 5 tabs | 359 and 470 MB with it, 290 and 340 MB without |
| The ad blocker: from asking for a page to its first request | 0.49 to 0.51 s with it, 0.45 to 0.48 s without (medians of 5, two runs) |
| From the start of the CD image to its server | 19 to 25 s, a 931 MB image (911 MB without the ad blocker) |
| Picture sent, film | 30 fps, 4.8 to 5.4 Mbps (the default ceiling, `VESPER_TV_KBPS`) |
| Picture sent, test page | 30 fps, 0.5 to 0.8 Mbps |
| From the last vote to the page | 1.1 to 1.6 s |
| Picture, from the page to a viewer's screen | 55 to 92 ms |
| Sound, from the page to a viewer's output | 81 to 115 ms |
| A press, until the holder sees what it did | 108 to 130 ms (73 to 170) |

The browser's memory was measured on bawn itself, in a control group with the page service's limit (archive.org, Wikipedia, BBC, Vimeo, GitHub, and
IMDb's "are you human" page as the sixth). With a limit of 620 MB the kernel ended two of the pages, and the browser and its other tabs went on.

The rows about the ad blocker are from 2026-12-29. The browser alone was measured on bawn itself, outside the machine. The mode before the strongest, without the
list for cookie banners, took 330 and 404 MB there. With the ad blocker the end to end test used 1614 MB at the most, with 355 MB left. The other rows are from before it.

Checked in that test: ads and trackers of a page of ours do not load, from the first page and in a new tab, and its own content does; without the ad blocker they all come. Checked too: a page's user, the agent, and root with the inside wall gone reach no home, tailnet, metadata or host address, nor the home's own public one,
and all of those answer once the outside wall is taken away. Files outside the video folder, Chromium's own pages and YouTube do not open,
and a download leaves no file. The same holds for what the address bar is told to open, and no more than five tabs come up.
Windows, links, back and forward from a page get to nothing blocked either: YouTube, Netflix, a home address as a plain number, inside an IPv6 address and behind a public name,
files, Chromium's own pages, and `data:`. 25 pages of 400 MB, five at a time, do not end the TV (at the most 1724 MB used and 246 MB left; the kernel ended two of them). A page cannot be heard behind another tab with a small window (picture-in-picture),
a named window, or by being busy without end, also in a frame of another site; and an address of 300 KB ends nothing.

Not checked: the ad blocker on any real website, a real graphics-heavy website, a film over 60 seconds, Firefox and the desktop app as viewers of the TV, viewers over the
internet, and all of it on Proxmox.
