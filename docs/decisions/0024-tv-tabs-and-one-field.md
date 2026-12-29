# 0024. The TV's browser has tabs, and one field takes every address

Status: accepted, 2026-12-28. Changes parts of [0022](0022-vesper-tv.md) and [0023](0023-tv-browser.md). Numbers: [docs/tv.md](../tv.md#measured).

Context: the TV's browser was one page with a form under it: what it is, a name, a link, a vote. People want what a browser has: tabs,
back and forward, and an address bar.

Decision:

- **One field.** The server decides what the text is (`TvSet::meant`): a link to a YouTube video, the name of a file in the TV's
  folder, an address, or words to search for (DuckDuckGo). The person picks no kind and gives no name.
- **The holder needs no vote for an address.** They go anywhere already, by clicking links. From everyone else the same field is a suggestion, with
  votes as before. The countdown is behind a button.
- **The tabs are drawn by Vesper, not by Chromium.** Chromium stays in kiosk mode, so its own bar, menus and settings are not on the
  screen. The program that starts it (`vesper-tv page`) steers it through its DevTools pipe (`tv/src/tabs.rs`).
- **What looks like someone's own address is refused, not searched for**: `localhost`, a name with a port, a password before an `@`, `https:/` with one slash.
- **A pipe, not a port.** Only that program has its two ends. No page, no other user and nothing on the network can connect to it. It needs the policy
  `DeveloperToolsAvailability` at 1, because with 2 Chromium does not show its pages to the pipe either. DevTools on the screen stay closed: `devtools://` is on the block list,
  so Chromium shows "not allowed" in their place, and `input.rs` drops the keys for them.
- **Every page is a tab, whoever opened it**: the field, a link, a script. A window of its own is made full screen and is a tab too.
- **Five tabs at most.** A sixth is closed as it comes up. If the memory runs out all the same, the kernel ends one page and
  Chromium goes on; that tab loads again when it is shown.
- **Tabs that are not shown are frozen**: no scripts and no sound. A video in one is paused, and stays so until someone plays it.
- **Chromium mutes them too.** A page that is busy without end never hears that it is frozen, and played on. Only an extension may mute a tab. Our policy lets
  none in but the ad blocker ([0025](0025-tv-ad-blocker.md)), and that stays. Chromium has one built in ("Google Hangouts"), with a worker that only the pipe can reach, so the program has that one do it, twice a
  second and at each change. The mute is the browser's own, so no page can undo it. Until that worker has answered, there is one tab at most.
- **A browser that cannot mute any more is started again**, at the page on the screen; the other tabs go. The kernel may end that worker when the memory runs out, and Chromium does not
  bring it back: a hidden tab could be heard, and a tab that was muted stayed silent. The program waits about 3 seconds. A new browser whose worker never answers has one tab and is not
  started again for it, so this has an end.
- **No small windows in front** (picture-in-picture): they would go on over the other tabs. The kind a page fills itself is switched off. For videos there is
  no switch, so the program closes the window, from outside (`tv/src/above.rs`). A page with such a window takes no freeze, and Chromium does not try again, so afterwards a
  hidden tab is woken and frozen once more.
- **The field names the page on the screen.** A page can bring a tab back by its window's name, and Chromium does not say so. The program asks each tab twice a
  second whether it is seen, where the page cannot change the answer, and follows. It does not put the old tab in front again: that would break such links, and
  doing it all the time closes lists that are open on a page. A busy page does not answer. When the tab we took for the shown one says twice that it is not seen, the field is empty until
  another one answers.
- **All tabs share one empty profile**, which goes when the browser closes: with the last tab, something else on the TV, the end of the call, or the time limit.
- **The block list holds everywhere.** The server checks what is typed, the program lets only `http`, `https` and files of the folder through
  to the pipe, and Chromium's policy checks each load, in every tab, also after a redirect. The walls of 0023 do not change.
- **A tab's title and address come from the page**, so they are cut on the machine, and cut and cleaned at the server before the call gets them. Of an address over 1000 bytes only
  the site is told, and never a name before an `@`, which can look like another site. An address that cannot be told leaves the field empty: the last one does not stay. They carry the number of the browser they
  are about: what a browser said late is not shown in the next call.

Old and new together: `tv_go` and `tv_tab` need the feature `tv_tabs`. The machine says how many tabs it takes in `ready`; one from
before says nothing, and gets a new browser for each address as before. A server from before tabs is told of none.

The agent waits for nothing without an end. It holds what ends the browser (`guard.rs`), and what broke out of the browser can stop the stage and the
screen. So an order to the stage, an input to the screen and a message to the server each have a few seconds; after that the agent ends all of it.

Not chosen: an extension of our own for the mute. The policy that keeps extensions out keeps it out as well, and we did not want to loosen that. If Chromium drops the built-in one,
the TV goes on with one tab, and `web/e2e/tv-browser.mjs` fails.

Not chosen: Chromium's own tab strip and address bar. They come with its menus, settings and extension pages, and with an address bar that skips the server's words.
