# UI design principles

Principles only, so later work does not invent. Last updated 2026-11-03.

Who it is for: a voice room for a few friends on desktop Chrome or Firefox. Dark by default, with a light scheme in Settings. No mobile layout.

## Principles

1. **Status is honest.** An indicator shows a real signal: connected only when the socket and the peer connection are up, speaking only when the level says so. No optimistic or decorative states.
2. **A fallback is named.** When the denoiser fails and the browser filter takes over, say so in one line with the reason. The `Noise suppression: <mode> (<reason>)` line is the pattern. Never switch quietly.
3. **Errors say what happened and what to do.** "Microphone blocked. Allow it in the address bar." Device messages live in one table (`DEVICE_MESSAGES` in `web/src/lib/devices.ts`). Errors use `role="alert"`. Routine status uses `role="status"`.
4. **Missing data shows a dash and a short reason**, not an error box.
5. **The call screen is cheap.** No animation or effect that costs CPU while audio runs. Motion only on state changes, and none under `prefers-reduced-motion`.
6. **Keyboard works.** Every control is reachable with Tab and shows a visible focus ring (`:focus-visible` in `web/src/app.css`). A text field's ring is its border in the focus colour plus the focus line along its foot. Inputs without a visible label get an `aria-label`.
7. **Copy is plain.** `scripts/check-wording.sh` checks the strings in `web/src`.
8. **Size is watched.** `web/scripts/size-check.mjs` fails the build when, in gzip, the first load JS passes 70 kB, any lazy chunk 35 kB, all JS 225 kB (raised from 150 on 2026-11-02, from 170 on 2026-11-14 by Toby, and from 200 on 2026-11-29 for the emoji picker: only lazily loaded code adds to it, and the first-load ratchet protects what people wait for), the first load CSS 12 kB or all CSS 38 kB (raised from 20 on 2026-11-14, and from 24 on 2026-12-31 for the Ink theme, which loads only when it is on). What loads before the first click is the number that counts, for JS and for CSS. The wasm and the model are not counted.

## Not goals

Anything that hides a failure. A spinner with no cause. Sound or visual effects on the mic path. Settings nobody asked for.

## Layout and components

Written 2026-11-01, after the visual check of every screen.

**The shell.** One left sidebar, the main pane, and nothing on the right. Since 3.0 (Horizon) both are inset panels with a
14 px radius on a darker canvas, 8 px gutters around and between them, and a soft glow band along the foot of each while you are in a call. The
sidebar is 264 px wide. Its header holds the
logo and the switcher button (Ctrl+K). Under it is the Rooms list. Each row is 32 px and shows the room name,
an unread count and an amber `@n` pill for mentions. People in voice are listed under their room, with avatar, name, a mute or
deafen icon and the speaking cue. In your own call each row also ends in a connection icon: three green bars good, two fair, one in
the warning colour poor, all faint while measuring. Its name says "Connection to alice: good"; the tooltip and the person card
give the figures in words. Your own row with Settings sits at the bottom. The sidebar hides fully with `Ctrl+\`. It never
shrinks to a row of icons. The main pane has a 48 px header with the room name, Pins, Search and Join voice. Join voice is the amber primary only when you are in no call. It is drawn as the accent in a gradient (`--accent-hover`
to `--accent`) with a heavier headphone icon (stroke 2.25), and takes a soft glow on hover (the `call` variant of
`Button.svelte`, `Variant::Call` on the desktop). While you are in a
call, the call is a tray docked across the foot of the main pane, in the glow, so it covers nothing. Its row holds the
room and timer, the controls, the people, the noise suppression mode, Call details and Leave; a notice or an error gets a
second line. The tray can still fold to a small pill. Message text is 15/23 px, a step above the UI's 13/20.
Settings and Admin use the same shell: a list of sections on the left of the pane and one page of controls. The page
title is 20 px, a step above its 16 px sections. A list of choices (Colour scheme) is one bordered box with hairlines
between the rows, not a stack of boxes. An empty room says "No messages yet." at the foot of the list, left aligned with the
message text, where the first message will land; only a missing room or page centres its empty state. The welcome steps ask one
thing at a time (name, colour, a quick mic check, mentions) and show "Step 1 of 4" next to their buttons, not above the heading.

**The tokens rule.** A component uses role names only (`bg-app`, `text-fg-2`, `bg-accent`, `text-danger`). Raw steps and
hex values live only in [`web/src/styles/tokens.css`](../web/src/styles/tokens.css). Sizes follow the 4 px scale. Text uses six
sizes (12, 13, 14, 16, 20 and 24 px). Names, headings and unread rooms use the strong weight (600). Buttons, labels and
table heads use 500, which Segoe UI and Liberation Sans draw as regular. The rest is 400. Counts, times and stats use
tabular figures. Message text is the one exception to the six sizes: 15 px on a 23 px line (`--text-chat`).

**The colour rules.**
- The accent is amber (the logo colour) unless the person picks another in Settings > Appearance. Below, "amber" means
  the accent.
- Amber means one of five things: the primary action, focus, a selection marker, a mention, or the unread line. A view has
  one amber fill at most. Text on an amber fill is near-black (white in the light scheme).
- Selected text has the accent at 30% opacity behind it (`--selection` in `tokens.css`), in both schemes, on the page,
  in inputs and in the composer. Over the page that is `#533f0d` in dark and `#ddd0b1` in light for amber. The desktop app
  uses the same: the accent at alpha 0.30 over the surface.
- Warnings use their own orange plus an icon and words. They never use amber.
- A person's colour shows only on their avatar and their speaking ring. Names, text, row borders and messages stay grey.
  There are no role colours.
- Room names have no `#` in front.
- Colour is never the only cue. Speaking also shows a static bar icon, and muted shows an icon.
- Icons are grey, except the few whose meaning has a colour (2026-11-28, Toby: "Yeah that is good, let's work on
  that… the colored icons"): green (`--ok-fg`) for a good connection, red (`--danger-fg`) for muted, deafened and Leave, and blue
  (`--info-fg`) for the lock on a restricted room. An icon on a filled button (Join voice, Accept, Decline) takes the button's
  text colour. Icons are never amber, so the accent keeps its five meanings. Each icon means one thing: the shield is Admin,
  a restricted room has the lock, and a direct message has no icon (it is not end-to-end encrypted, and a shield would say it is).

**The accent choice.** Per account: `accounts.ui_accent`, sent in `UserInfo`, so it follows the person to every device and
paints from `/api/me` before the shell renders (the last value is kept in `vesper.accent` for the sign in page). It is one
of 8 presets (amber, rose, orchid, violet, indigo, sky, teal, lime) or a custom `#rrggbb`. The server checks only the form; a
custom colour must pass the contrast rules in `web/src/lib/ui/accent.ts` (near-black text on the fill and on its hover 4.5:1,
the fill 3:1 on the page, sidebar and panels, link text 4.5:1 on the page and on the soft fill). Settings refuses one that does not,
shows the ratio and offers the nearest allowed colour, and a stored one that fails paints amber. `roles()` in `accent.ts` derives every
accent role (`--accent`, `--accent-hover`, `--accent-fg`, `--accent-subtle`, `--accent-line`, `--focus`) from the one fill and
sets them on `<html>`; `accent.test.ts` checks each preset. The logo and the tab icon follow the accent: `tint()` gives a colour
matrix that moves amber to the fill and keeps every grey, applied to the logo by the `#logo-tint` SVG filter in `index.html`
(set before the first paint, so the logo never shows amber first) and to the 32 px favicon on a canvas (`favicon.ts`, lazy:
it fetches the PNG and makes a `blob:` URL). Amber leaves both files untouched. The avatar colours, the notification icon and the speaking ring do not
change. There is no coral: it sat between the danger red and the warning orange.

**The switch point.** The look is chosen in two places on `<html>`, both set before the app mounts: `data-scheme` (`dark` or `light`)
by `web/src/lib/ui/scheme.ts`, and `data-theme` by `web/src/lib/ui/theme.ts`, which is absent for the plain Vesper look. Components
read neither. The older Persona, Cozy, BBS and Aurora styles were removed, and `main.ts` deletes their `vesper.style` key.

**Themes** (web only). Settings > Appearance > Theme, per device (`vesper.theme`), off by default. A theme is one entry in `THEMES`
(`theme.ts`): a name, the one scheme it is drawn in (the Colour scheme choice waits while it is on) and a lazy module with its
stylesheet, so nothing of it loads for anyone else. `main.ts` waits for it, at most 2 s, before it mounts. To add one: write the
stylesheet with every rule under `html[data-theme='<id>']`, add the entry, add the scheme and page colour to
`public/scheme-init.js`, and add its colours to `LOOKS` in `tokens.test.ts` (text 4.5:1, UI 3:1).

**Ink** (ultra beta, `web/src/styles/ink/`). Flat black and white, one yellow and one red, hard edges, blades that taper to points.
It redefines the tokens, so a screen it has no drawing for is the normal layout in its colours. The drawn parts are clips on
pseudo-elements. `node scripts/ink.mjs` (from `web/`) draws them: each outline as a `polygon()` of percentages plus pixels, so a
shape follows its box and its nicks keep their size, the fixed pieces of the ground as SVG files, and the blade lettering as a
small font (A to Z; other characters use the next font). No code runs for it, apart from closing the room list on a phone. White
parts (menus, cards, dialogs, a message that names you) turn the roles over. In a call the tray is a column on the right, or a
strip under the chat on a phone. Barlow and Sofia Sans Extra Condensed are self-hosted, latin only (SIL OFL 1.1, the licences
are next to the files). The accent choice does not apply in Ink.

What Ink costs, measured 2026-12-31 in headless Chromium 159 with software drawing: two viewers in one call at the same time, a
third person talking (about 6.5 speaking changes a second), in per cent of one core. Not measured on a real GPU.

| | Main thread, off / Ink | Page process, off / Ink | Drawing process, off / Ink |
| --- | --- | --- | --- |
| Talking (3 x 8 s) | 7.7 / 9.3 | 28.3 / 30.1 | 5.2 / 4.5 |
| Quiet call (6 s) | 3.2 / 3.6 | 20.0 / 20.8 | 1.5 / 0.8 |
| Talking and a 720p30 share (2 x 7 s) | 6.3 / 7.1 | 38.9 / 30.1 | 23.6 / 9.1 |

The share is drawn smaller in Ink (the call column takes width), so its last row is not a like for like saving. A 70 ms pop on each
speaking change took the page process to about 40 and was dropped: talking is one hard cut.

**Colour scheme.** Settings > Appearance > Colour scheme: Dark, Light or System (follows `prefers-color-scheme`, and a change of the
system setting applies at once). Per device, in `localStorage` (`vesper.scheme`), no server change. The default is Dark, so the
look people have stays. `index.html` loads `public/scheme-init.js`, a small blocking script (a file, because the CSP forbids inline script) that sets `data-scheme` and the `theme-color` meta before the first
paint, so there is no flash; `scheme.ts` repeats the rules and keeps the tab colour right after a change. The base block of
`tokens.css` is dark; `html[data-scheme='light']` at the end of it redefines the grey steps, the accent roles, danger, warn, ok,
the avatar slots, code colours and the shadow, and sets `color-scheme: light` (native controls, scrollbars and the select list).
Components need no light rules: they use roles only. Light surfaces are warm white (`#fbfaf8` page, `#f4f2ef` sidebar, `#ffffff`
panels and inputs).

Light accent: a light page cannot take the dark preset fills (amber is 1.9:1 on it). So `roles(fill, 'light')` in `accent.ts`
darkens the fill, in the same hue, until white text on it passes 4.5:1, makes the hover darker, and finds a link colour that passes
4.5:1 on the page and on the soft fill. In light the text on an accent fill is white (`--on-accent`), in dark it stays near-black.
Settings still checks a custom colour in dark only (the stored value is the same on every device); a colour that passes there
always paints in light, which `accent.test.ts` checks for the presets and a grid of colours. The logo and the tab icon keep the
unchanged accent colour: the logo has its own dark ring, so it reads on a light sidebar. This was not checked on screen.

## Tokens

Colours, type, radii and motion live in [`web/src/styles/tokens.css`](../web/src/styles/tokens.css): the base block (Vesper dark) and the
light block. The look is chosen by `data-scheme` on `<html>` (see the switch point above). Components never read them.
`web/src/app.css` maps the roles to Tailwind names (`bg-app`, `text-fg-3`, `bg-accent`, `text-danger` ...) and turns the default
Tailwind palette off, so a class like `bg-neutral-800` does not exist. `web/src/lib/ui/no-raw-colours.test.ts` fails on a hex value,
`rgb()`, `hsl()`, `oklch()` or a palette class outside `tokens.css`, and `tokens.test.ts` checks the contrast of each text and UI pair in every look (dark and light so far).

**3.0, Horizon.** The 3.0 look (direction B of the mockups in `docs/design/3.0-refresh-mockups.html` on the branch `design/3.0-refresh-mockups`) adds these roles: `--bg-canvas` (the
darker ground the panels sit on), `--gutter`, `--sidebar-w`, `--row-h`, `--radius-bar`, `--text-chat` and `--lh-chat` (15/23
message text), `--font-num`, and the glow: `--glow-rgb`, `--glow-peak`, `--glow-tail`, `--glow-edge`, `--glow-h` and
`--glow-band`. The glow is a band of light along the foot of both panels, a bright edge over a long faint tail. It
shows only in a call: it fades in over `--dur-glow` (600 ms) on joining and out over `--dur-glow-out` (400 ms) on leaving,
through the registered number `--glow-on`. Under reduced motion it switches at once. Its colour
follows the accent: `roles()` in `accent.ts` turns the fill's Oklab hue 25 degrees and darkens it 8 % (amber gives
`243 138 44`). `--glow-peak` is the band's total alpha at the bottom edge: 0.12 in dark, 0.06 in light. `tokens.test.ts`
checks that `--fg`, `--fg-2` and `--fg-3` keep 4.5:1 over the panels with the glow at its peak, and `accent.test.ts` checks
it for every preset in both schemes. The desktop copies the values into `Tokens` (`desktop/src/ui/theme.rs`), and a test
there reads `tokens.css` and fails when the two differ. On the desktop each panel draws the band as two GPUI linear gradients in Oklab
(`glow_band` in `desktop/src/ui/c.rs`). GPUI does not dither, so the band steps one 8-bit level at a time, in bands about
10 to 20 px tall that show only with the contrast raised; Chromium dithers its gradients. Seen in captures of the
headless parity run (software Vulkan), not on a real screen. There is no theme picker in 3.0; a later theme is one more block of
raw values and its glow.

To see every role, the type scale, the radii and the focus ring, run `npm --prefix web run dev` and open `/_gallery` (dev server only).

## Motion

Every animation goes through [`web/src/lib/ui/motion.ts`](../web/src/lib/ui/motion.ts) as a named preset, played by anime.js's WAAPI
build (`waapi.animate` only). Only `opacity` and `transform` move, except the jump flash, which fades a background colour, the
theme reveal (a `clip-path` on the view transition), the call bar's morph (its size) and a voice row joining or leaving (its
height); those three use the browser's own `element.animate`. Effects too big for the first load live in `motion-late.ts`, which
loads in one chunk with anime.js.
anime.js is not in the first load: it loads right after start, and until it arrives every preset is instant (the jump flash
is the instant change it has under reduced motion).

| Preset | Pose | Used by |
| --- | --- | --- |
| `pop` | scale 0.97, 160 ms | popovers, menus, dialogs including the switcher and search (open, and an empty box with their fill fading out on close), the mention list, the drop overlay; the CSS tooltip does the same pose in CSS |
| `rise` | 6 px up, 220 ms (under the timeline's 8 px bottom margin, so it keeps following) | the call bar, a new message, the timeline pills |
| `swap` | 4 px up, 160 ms | a settings or admin section, the connection bar, the reply bar |
| `row` | 8 px from the left, 160 ms | an unpinned row leaving |
| `bump` | scale 0.6 with a small overshoot, 160 ms | a reaction coming or going; a sidebar unread count |

**The welcome steps** (3.0, `Welcome.svelte`): the four steps sit side by side and slide one width per step
(`--dur-step`, 320 ms, ease-out); only the shown one takes focus or clicks (the others are `inert`). The avatar and name on
top show you as friends will and update as you type or pick; the avatar pops on a new colour and the step dots stretch to
the current one. The mic check reads the real microphone (the call's own stream when you are in one) for 5 s as 14 bars,
then lets it go and says what it heard. Name and colour are saved together on leaving the colour step. Reduced motion:
the steps change at once.

Enter eases out (`--ease-out`, `--ease-pop` for `bump`); exit runs the pose backwards in 120 ms, easing in.

**The room switch** (`room-switch.ts`, in the chat chunk): opening another room crossfades the header (and the
composer) in place over `--dur-2`, then the messages on screen rise 10 px and fade in one after another, newest first,
24 ms apart, each over `--dur-2` x 1.1, starting at `--dur-2` x 0.3. At most nine rows move; the rest, and rows off
screen, are there at once. It replaces the `swap` preset there. Each room opens where it always has (the New row, else
the bottom). In a call the switch is instant, so the call screen stays cheap; under reduced motion the pane fades in over
100 ms. The desktop does the same with the rows its list draws.

**People in the voice list** (`member`, a Svelte transition in `PresenceList.svelte`): a person who joins opens their row
first (its height, the first half of `--dur-3`), then the row slides 8 px in from the left as it fades in, and the avatar
pops from scale 0.4 with `--ease-pop` over `--dur-2`. A person who leaves greys out (opacity 0.4 and grayscale), then the
row fades and closes, `--dur-3` in all, easing in. The rows below move with it instead of jumping; the height lays out only
the sidebar, once per join or leave. Folded, the avatar's place in the stack opens and closes sideways. The desktop draws the
same without the avatar pop and the grey filter (GPUI has no element scale or filter), so the fade carries it. The call
tray's people are not part of this.

Four effects after shadcn-labs transition-kit, rebuilt here without the package:

- **Theme reveal** (`reveal`): a click on Dark, Light or System spreads the new scheme as a circle from the pointer, a view
  transition with the new page clipped to a growing `circle()`, `--dur-reveal` (400 ms, the one whole-window motion, and rare)
  ease-out. Arrow keys switch at once, and so does a browser without view transitions. The desktop cannot draw the window
  twice: its circle is the new page colour over the old look, then the new look fades in under it (`--dur-out`).
- **Sliding selectors** (`slides`, an attachment): the picked option's fill glides to the next one like a pill (`glide`,
  `--dur-3` with a little overshoot on arrival, `--ease-glide`, place and width) in the Settings and Admin section lists and the search's All rooms / This room. It follows
  `aria-current="page"` or `aria-pressed="true"` with a MutationObserver.
- **Number flip** (`roll`, `Roll.svelte`): each changed digit rolls out and the new one in, both `--dur-2` ease-out, up when
  the number grows. Sidebar unread and mention counts (the badge still pops in when it appears), the pins count and the
  call timer. Counts that come with the first hello do not roll.
- **Call pill and popovers from their trigger**: the call bar's chevron makes it a pill (the room, the mic, the timer; per
  device, `vesper.callbar`, the desktop's `call_small`). Hover or focus opens it to the full bar over the timeline; it
  closes 300 ms after the pointer and focus leave, and a notice or an error keeps it full. The change morphs the box
  (`morph`: size and corners, `--dur-3` ease-out, content fading in over `--dur-2`); size moves here because the bar floats
  over the pane, so only its own box lays out again. Popovers and menus scale from the middle of their anchor's facing
  edge (`transform-origin`); dialogs stay centred. The desktop's popovers fade only (GPUI has no element scale).

**Buttons, switches and checks** (3.0): a primary, call or secondary button carries a soft light under the pointer while
hovered (a radial gradient at the pointer, `--btn-light` on a fill, `--btn-light-line` on an outline, whose border also turns
`--accent-line`); nothing runs at rest, and reduced motion shows none. A switch's knob lands with `--ease-pop` over
`--dur-spring` (320 ms) and stretches toward its way while held (`--dur-stretch`). A checkbox fills with the accent and its
check draws in from the left (`--dur-3` after `--dur-1`); it shrinks a little while pressed.

**The room list's spotlight** (`spotlight`, in `motion-late.ts`): a soft warm light (140 px, `--spot-fill`) follows the pointer
over the room list, and the rows near it catch it on their edge (a 1 px ring, `--spot-line`). It is a fixed background,
moved at most once a frame, and only while the pointer is over the list. It is off while you are in a call (a repaint per
move is not worth it there), under reduced motion and for touch. Web only: GPUI has no radial gradient or mask, so the desktop keeps
its plain hover fill.

**The focus line**: a focused text field (`input.control`, `textarea.control`) and the composer get a 2 px accent line
along their foot that grows out from where you clicked, `--dur-3` ease-out (from the start for keyboard focus). With the
border in the focus colour it is the field's focus ring, so those fields draw no outline. `focus-line` in `motion-late.ts`
records where the press fell (`--ox`); until that chunk loads the line grows from the start. Reduced motion: it shows at
once. The mockup's floating label is left out: Vesper's fields put the label above the field (`Field.svelte`), where it
already stays readable, so there is no placeholder label to float. The desktop draws the line on the composer (the
`composer-box`), growing from the press.

**The switcher (Ctrl K)** pops open like every dialog. The letters that match the query are amber in the strong weight (in
the light scheme the active row keeps its text colour and underlines them in amber, since amber there is 3.3:1 on the
marker). The active row is a marker under the list: its fill and a 2 px amber bar at the left. It slides to the next row
on an arrow key or the pointer (the selection pill's `--dur-3` and `--ease-glide`, a CSS transition) and jumps when the list changes (typing, opening).
Reduced motion: it jumps. The desktop switcher has the same marks, bar and slide.

**The reaction pop** (`reaction-motion.ts`, in the chat chunk): the reaction picker grows out of the React button (6 px
up and from scale 0.92, `--dur-2` with `--ease-pop`) instead of the plain `pop`. The emoji under the pointer in any emoji
picker lifts (2 px up, scale 1.15, a CSS transition with `--ease-pop`). A pill's count rolls like the other counts (`Roll`).
When you add your reaction, by a tap on its pill or a pick in the picker, five 4 px accent dots fly out over the pill's top
and fade (`--dur-3` plus `--dur-2`). Only your own reaction sparks; someone else's only bumps. Reduced motion: no grow move
and no sparks; the lift is instant and the count fades. The desktop does the same with a 6 px rise for the grow (no element scale), a 30 px emoji for the lift,
and the count's existing bump.

Also: the fold chevron of a room's people turns over `--dur-2` (one icon rotated, not two swapped), and the reply bar
comes in with `swap`. An unpinned row leaves with `row`. The call timer counts from when the bar appeared on this
device, m:ss, then h:mm:ss. The selected room's fill
glides to the next room (`glide`, the same pill), and its marker, a 3 px amber bar in the sidebar's gutter, rides on it. Buttons sink a little while pressed and hover changes colour: both plain CSS on the same tokens.
The sidebar row the mouse is heading for (prefetch on intent) takes half the hover fill, a CSS colour change over
`--dur-1`; hover replaces it.
A message row's highlight (hover, keyboard focus, editing, a mention) is a CSS fade of its background: in over 160 ms, out over
220 ms, so moving between rows crossfades; the focus ring itself shows at once. The jump flash fades in, holds and fades out
(`flash`). Hiding the sidebar slides it out to the left and the main pane follows its edge; showing it slides both back
(`slide`). The grid takes its final columns once at the start and only transforms move after that; the leaving sidebar is
inert at once and hidden when the slide ends. The saved hidden state at load does not slide.

**3.0 motion, the call screen** (`Sun.svelte`, `CallBar.svelte`, the `--sun-*`, `--dur-slash` and `--dur-shake` tokens):

- **Connecting.** While you join, or a dropped call reconnects, the band at the foot of the main pane breathes (opacity
  0.45 to 1, `--dur-breathe` each way). When the call is up a soft sun rises once from the foot (`--dur-sunrise`, 1.2 s:
  up in the first half, then it fades into the static band). One layer under the pane's content, opacity and transform
  only, and then nothing while the call runs. Reduced motion: a still band while connecting and no rise.
- **Mute and deafen** keep their icon and draw a slash over it in `--dur-slash` (180 ms), and take it back the same way.
  Since 3.0 deafen mutes you too, so deafen draws the slash on both icons (see Deafen mutes too, below).
- **Talking while muted** (the level `muted-speech.ts` already reads, at most once a minute): the mic button shakes once
  (`--dur-shake`) and "You're muted" shows over it while the notice lasts. Screen readers hear "You are muted. Unmute to be
  heard." A folded call bar opens for it.
- **Deafen mutes too** (3.0, as in Discord; the rules are `call.ts` on the web and `Call::shown_muted` in `model.rs` on the
  desktop, unit-tested in both). Deafen turns the mic off as well, and the mute button shows muted: its label is Unmute
  and its slash is drawn. Undeafen gives back the mute you had: muted before deafening, still muted after. Unmute while
  deafened undeafens too. Others see you muted and deafened (`set_voice_state` sends `muted: true` while deafened, no wire
  change, so older servers and apps read it as before). A moderator's force-mute holds through all of this: Mute stays
  disabled, and undeafen leaves you muted.
- **Speaking marks** are state, never motion. The avatar ring stays in the sidebar and the call tray (small avatars, where a
  ring reads best). Every name shown for a speaker gets a 2 px accent bar under it and the accent text colour (the sidebar
  list, a share tile's label), so the mark is a shape and not only a colour. A share tile whose owner speaks gets an accent
  edge (its border plus a 1 px outline inside, drawn over the picture).

**Soundboard pads** (`Soundboard.svelte`, the `--pad-*`, `--led-off` and `--dur-press` tokens) press like the keys of an
old radio: each sits on a 5 px floor that a click or its Alt+n key takes down to 1 px, moving the pad 4 px (70 ms). While
a clip plays, for everyone in the call, its pad's LED is lit in the accent and a 2 px bar fills once along its foot over the
clip's real length; a replay starts the bar again. Screen readers hear "playing" in the pad's name. Reduced motion keeps
the LED and the press position, with no bar.

**The typing dots**: the three dots before "alice is typing" are in the typer's colour (their avatar slot; `--fg-3` for
several typers) and hop once per typing event, 3 px up and back over `--dur-3`, each 50 ms after the one before. Typing
goes out once per keystroke, at most every 250 ms, so a fast typer looks fast and a pause looks like a pause. Nothing
loops: between events the dots are still, and the line ends 1.5 s after the last event (`architecture.md` has the
timing). Reduced motion: still dots. The desktop draws the same (`motion::hop`).

Rules: under `prefers-reduced-motion` every preset, the voice list's join and leave and the number flip are an 80 ms opacity fade, and the glide, the slides,
the theme reveal, the call bar's morph, the chevron, the jump flash, the row highlight, the intent fill and the sidebar are instant. Nothing
animates on a speaking change; the ring toggles instantly (a fade once cost about 60 percent more CPU in a call). History and "Load older"
do not animate; a room open plays only the room switch below (nine rows at most), and live arrivals rise, three at most. The rooms, counts and people that come with the first hello appear
at once (`settle()`), and at most three transitions start in one task. A dialog or popover closes at once, so focus moves on; the fading
box is empty (no text twice in the page) and hidden from screen readers. A leaving element is inert at once, so it takes no focus,
click or second Enter. Nothing with `role="status"` animates its text. Typing never animates: the composer's text and caret stay put.

**Empty states and bad links** (3.0): an empty room ("No messages yet."), a search with no results and an invite link
that no longer works show the amber face (`Face.svelte`, the `--face-*` tokens). It blinks every 5 s and turns to look at
the pointer: the face is a sphere, the pointer sets a target turn through `tanh`, and a critically damped spring eases
toward it, so it never overshoots; the loop runs only while it moves. While you are in a call it holds still (no blink, no
turn), and under reduced motion it turns at once and does not blink. A missing page or room shows an empty doorway with a
crossed-out sign (`Gone.svelte`, lazy) that swings toward the pointer (`--dur-swing`, `--ease-swing`), still in a call.

## Components

The primitives live in [`web/src/lib/ui/c/`](../web/src/lib/ui/c/): buttons, fields, switch, range, dialog, popover, menu, avatar,
badge, status line, empty state. Dialogs are native `<dialog>` with `showModal()` (among them "What's new" after an update, `web/src/routes/WhatsNew.svelte`); popovers and menus use the Popover API and
`place()` in `web/src/lib/ui/place.ts`. The CSS tooltip (`data-tip`) goes through `place()` too
(`web/src/lib/ui/tip.ts`), so it flips or shifts to stay on screen. Per-user colour is an avatar slot from `web/src/lib/ui/avatar.ts`. An avatar shows the person's picture when they set one (Settings > Account), else their initials on the slot colour; the speaking ring (in the accent colour, not the slot colour) and the mute glyph draw the same around either. Icons are Lucide paths in
`web/src/lib/ui/icons.ts`; the screen share ones are in `web/src/lib/share/icons.ts`, in the lazy call chunk. `/_gallery?primitives` shows each one in its states.

**3.0 motion B on the desktop** (GPUI draws no radial gradient, mask or element scale, so some of it is drawn another way;
the tokens are mirrored in `desktop/src/ui/theme.rs`):

- **Connecting** (`sidebar.rs`): the main pane's glow band breathes while you join, wait to rejoin or reconnect, and on
  connect a sun rises once (`c::sun_rise`: two linear gradients, the full pane high, instead of the web's radial one).
- **Mute and deafen** (`call.rs`): the icon stays and a slash draws over it, a box over the icon that grows from its top
  left in `--dur-slash`. Talking while muted shakes the mic once and shows "You're muted" over it instead of in the status
  line. Deafen draws the slash on both icons, as on the web.
- **Speaking marks**: the ring stays on the avatars in the sidebar and the tray. A speaker's name in the sidebar and on a
  share tile gets the 2 px accent bar (`c::name_bar`), and the tile an accent edge. All instant.
- **Soundboard pads** (`board.rs`): a 4 px press with the floor shadow going from 5 to 1 px, the LED, and the bar that
  fills once over the clip's length.
- **Buttons, switches, checks** (`c.rs`): a hovered primary or secondary button gets an amber shadow (the web's pointer
  light is a radial gradient). The switch knob springs and stretches while held. The member picker's check draws in
  from the left; it does not shrink while pressed.
- **The face** (`face.rs`): on the empty room and on a search with no results. It turns toward the pointer with the web's
  sphere and spring math, drawn from rounded quads and a stroked path; the shading is a linear gradient (GPUI has no
  radial one). Frames are drawn only while it moves. Its blink is two frames, and a timer wakes the window only at each
  change. In a call it holds still; under reduced motion it turns at once and does not blink.

Reduced motion on the desktop follows `Motion::reduced` the same way as the web: a still band and no rise, no shake, no
pad bar, no blink, and everything else at once.

## Checked

The tokens (contrast in `tokens.test.ts`, colours only through roles in `no-raw-colours.test.ts`), errors shown only as table sentences
(`no-raw-errors.test.ts`), and the browser tests in `web/e2e/ui.mjs`: the keyboard paths of the primitives, a keyboard-only walk with
a focus ring on every Tab stop, reduced motion and layout shift. Headless Chromium only.

## Not done yet

A linter or formatter for the web code, a screen reader pass, and the keyboard and focus paths in Firefox and Safari.
