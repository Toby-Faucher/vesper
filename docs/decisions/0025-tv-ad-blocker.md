# 0025. The TV's browser has an ad blocker

Status: proposed, 2026-12-29. Changes one line of [0024](0024-tv-tabs-and-one-field.md): the policy now lets in one extension. What it covers and
what it costs: [docs/tv.md](../tv.md#ads).

Context: the TV's browser showed every ad and loaded every tracker, on a screen that the whole call watches. Nobody in the call can
install anything in it, and each page starts from nothing.

Decision:

- **uBlock Origin Lite, as its authors release it.** It blocks requests and also hides what is left of an ad on the page. A list of names at the DNS or the firewall
  does only the first, and only for whole sites. Blocking over the DevTools pipe would be ours to write, for each frame and worker.
- **Not the full uBlock Origin.** It is a Manifest V2 extension, and this Chromium takes none.
- **Its strongest mode, "complete",** which also hides ads by names that many sites share. It needs the same access as the mode before it: both read
  every page. On top of its own default lists it has the one for cookie banners, because the TV is a new visitor at each start and every site asks again. The other lists for annoyances are
  off: they take away more that a site may need.
- **It is ready before the first page.** An extension that the policy installs comes some seconds after the start, and the whole first page loads with its ads. So the image's build
  starts Chromium once, sets the blocker up and keeps that part of the profile (`tv/nix/adblock`). Each page's profile starts as a copy of it.
- **Its settings are in that profile, not in a managed policy.** Chromium gives an extension its managed settings about 5 seconds late, and the blocker then sets itself up again.
- **Only this one.** `ExtensionInstallBlocklist` stays at `*`, and the policy forces in one id from a file of the image. The key that signed the package is made in the build and
  thrown away, so nobody can sign another version of it, and each build has another id.
- **Nobody opens its pages.** They are on the block list like Chromium's own, and the four that it lets websites open are taken off its manifest. Its "strict blocking" is off:
  that puts a page with buttons in place of a blocked site.
- **Its lists are as old as the image.** It fetches nothing by itself, so the walls of 0023 stay as they are.
- **Nothing is done to hide it.** A site can tell that it is there. Its stock lists have rules against some scripts that look for ad blockers, and we add none.

Not done: a way to load one page without it. That is a new order from the holder to the machine, so it needs a change of the protocol.
