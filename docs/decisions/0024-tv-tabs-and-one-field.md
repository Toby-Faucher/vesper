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
- **A pipe, not a port.** Only that program has its two ends. No page, no other user and nothing on the network can connect to it. It needs the policy
  `DeveloperToolsAvailability` at 1, because with 2 Chromium does not show its pages to the pipe either. DevTools on the screen stay closed: `devtools://` is on the block list,
  so Chromium shows "not allowed" in their place, and `input.rs` drops the keys for them.
- **Every page is a tab, whoever opened it**: the field, a link, a script. A window of its own is made full screen and is a tab too.
- **Five tabs at most.** A sixth is closed as it comes up. If the memory runs out all the same, the kernel ends one page and
  Chromium goes on; that tab loads again when it is shown.
- **Tabs that are not shown are frozen**: no scripts and no sound. A video in one is paused, and stays so until someone plays it.
- **All tabs share one empty profile**, which goes when the browser closes: with the last tab, something else on the TV, the end of the call, or the time limit.
- **The block list holds everywhere.** The server checks what is typed, the program lets only `http`, `https` and files of the folder through
  to the pipe, and Chromium's policy checks each load, in every tab, also after a redirect. The walls of 0023 do not change.
- **A tab's title and address come from the page**, so they are cut and cleaned at the server before the call gets them. They carry the number of the browser they
  are about: what a browser said late is not shown in the next call.

Old and new together: `tv_go` and `tv_tab` need the feature `tv_tabs`. The machine says how many tabs it takes in `ready`; one from
before says nothing, and gets a new browser for each address as before. A server from before tabs is told of none.

Not chosen: Chromium's own tab strip and address bar. They come with its menus, settings and extension pages, and with an address bar that skips the server's words.
