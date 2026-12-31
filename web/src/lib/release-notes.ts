// What changed, for the "What's new" popup after an update. Written for the people who use Vesper, not for developers:
// one short line per change, nothing about the wire, migrations or the code. Each release adds its own entry here
// (docs/versions.md, "How a release is cut"), and the oldest go when the web app needs the room. A lazy chunk with
// routes/WhatsNew.svelte.
import { newer } from './whats-new';

export type Note = { version: string; items: string[] };

/** The notes of the versions after `seen` up to `current`, newest first. Null when there is nothing to show: a first
 * visit (no `seen`), a bad stored value, the same version, a rollback, or no notes for those versions. */
export function whatsNew(seen: string | null, current: string, notes: readonly Note[]): Note[] | null {
  if (!newer(current, seen)) return null;
  const out = notes.filter((n) => newer(n.version, seen) && !newer(n.version, current));
  out.sort((a, b) => (newer(a.version, b.version) ? -1 : newer(b.version, a.version) ? 1 : 0));
  return out.length ? out : null;
}

export const RELEASE_NOTES: readonly Note[] = [
  {
    version: '3.6.0',
    items: [
      'New theme, Ink (ultra beta): Settings > Appearance > Theme. Off at first.',
      'The TV can block ads, once your server owner rebuilds the TV\'s machine.',
      'Screen shares can be H.264 if your server owner switches it on.',
      'Game night, a prototype: it is off unless your server owner sets it up.',
      'A shut chat beside a screen share no longer marks messages as read.',
    ],
  },
  {
    version: '3.5.0',
    items: [
      'The TV\'s picture is bigger and fits your window.',
      'New theater mode: the chat tucks away and the picture takes its room.',
      'With the remote, one press on a name passes it on.',
      'Full screen keeps the controls and shows who has the remote.',
      'While nothing is on, you can go back to addresses you typed before.',
      'Turn off the TV is now in the menu under the picture.',
    ],
  },
  {
    version: '3.4.0',
    items: [
      'The TV\'s browser has tabs, once your server owner rebuilds the TV\'s machine.',
      'One address bar takes a website, a search, a YouTube link or a file name.',
      'With the remote, what you type opens at once. Others suggest and vote.',
      'A tab that is not shown is paused and muted.',
      'Where the TV can open things, the countdown is behind its own button.',
      'On a phone, the chat now sits under the TV.',
    ],
  },
  {
    version: '3.3.0',
    items: [
      'Desktop: the app now shows the call\'s TV, and you can vote from it.',
      'Desktop: with the remote you can play, pause, close and turn off the TV.',
      'The TV can play YouTube in step, if your server owner switches it on.',
      'The TV can open websites and videos, if your server owner sets that up.',
      'When the TV says no to something, it now says why.',
    ],
  },
  {
    version: '3.2.0',
    items: [
      'Screen shares can have sound, with its own volume and mute for each viewer.',
      'Chrome and Edge can share a tab\'s sound. Firefox and Safari share none.',
      'Desktop: share sound needs Linux with PipeWire, or Windows 10 2004 or later.',
      'Calls in group rooms have a TV: suggest, vote, and count down together.',
      'The TV is in the web app only for now. The desktop app does not show it.',
      'A shared screen gets its full frame rate back after a bad connection.',
      'Linux desktop: no more crash when a watched share changes size or ends.',
    ],
  },
  {
    version: '3.1.0',
    items: [
      'A poll vote no longer flips back after a reconnect or on a slow connection.',
      'Old messages load right after a reconnect, and "Load older" keeps your place.',
      'Smooth screen share now starts at 30 fps in the browser. You can still pick 60.',
      'Your screen share uses less of your computer while nobody watches.',
      'Firefox: a call that connects on the second try now has sound and video.',
      'The typing line shows for the right time after someone sends a message.',
      'Desktop: a screen you share no longer freezes. Update the app you share from.',
      'Desktop: screen sharing uses your upload better, so scrolling no longer lags.',
      'Desktop: sharing, watching and chatting use less of your computer.',
      'Desktop: small text in a shared screen is easier to read.',
      'Desktop: switching a share from Sharp to Smooth now makes it smooth.',
      'Desktop: the System theme changes as soon as your computer does.',
      'Linux desktop: close to tray now hides the window, and the icon shows mute.',
      'Linux desktop: a notification click can open Vesper, and read ones go away.',
      'Linux desktop: set a key in your system to mute or deafen from any window.',
      'Windows desktop: if Vesper cannot start, it now says why.',
      'Windows desktop: Vesper no longer needs Microsoft\'s C++ runtime installed.',
    ],
  },
];
