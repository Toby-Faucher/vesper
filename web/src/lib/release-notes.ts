// What changed, for the "What's new" popup after an update. Written for the people who use Vesper, not for developers:
// one short line per change, nothing about the wire, migrations or the code. Each release adds its own entry here
// (docs/versions.md, "How a release is cut"). A lazy chunk with routes/WhatsNew.svelte.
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
  {
    version: '3.0.1',
    items: [
      'The call bar fits a narrow window without cutting its text.',
      'Desktop: voice no longer lags or skips words after a pause.',
      'Desktop: a screen share you watch no longer flickers.',
      'Desktop: the buttons on a screen share stay while you point at them.',
      'Desktop: the Ctrl+K hint line fits inside its panel.',
    ],
  },
  {
    version: '3.0.0',
    items: [
      'Custom emoji: add your own in Admin > Emoji, use them in messages and reactions.',
      'Polls: ask a question from the composer and vote in the chat.',
      'Soundboard: play short clips in a call from the call tray.',
      'Emoji look the same everywhere, with Twemoji.',
      'A new layout, and motion that stays still if you turn motion off.',
      'Pictures keep their place while they load.',
      'Deafen also mutes your mic, and undeafen gives it back as it was.',
      'Desktop: voice adapts to your network, and screen shares decode faster.',
    ],
  },
  {
    version: '2.5.0',
    items: [
      'Screen shares hold up better when someone has a slow connection.',
      'Desktop: a shared screen adjusts to your upload speed.',
      'Desktop: profile pictures and pictures in chat show at once on start.',
      'Desktop: the image viewer opens with the picture already there.',
      'Desktop: the call bar now shows the room name.',
    ],
  },
  {
    version: '2.4.0',
    items: [
      'Screen share asks what you share: Sharp for text and code, Smooth for video.',
      'Calls come back faster after a network change, with no leave or join.',
      'Moderators can mute someone for 15 minutes or an hour.',
      'Talk while muted and Vesper tells you.',
      'Desktop: updates are signed and download in the background.',
      'Desktop: other apps can get quieter while people talk.',
      'Icons take the colour of their meaning; a restricted room shows a lock.',
    ],
  },
  {
    version: '2.3.2',
    items: [
      'Calls ride out a short network drop: nobody leaves and voice keeps going.',
      'Desktop: sending a screen share is much faster on large screens.',
      'Desktop: clicks work again after a dragged file goes nowhere.',
      'Desktop: the window buttons no longer cover a full screen share.',
    ],
  },
  {
    version: '2.3.1',
    items: [
      'Desktop: drag across many messages to select them, and Ctrl+A selects the chat.',
      'Desktop: quotes, times, file names, pins and search results can be selected.',
      'Windows: notifications say Vesper, and the taskbar icon shows unread messages.',
    ],
  },
  {
    version: '2.3.0',
    items: [
      'The desktop app updates itself when you click Update and restart.',
      'A Windows installer, and an AppImage for Linux.',
      'Desktop notifications, and an unread dot on the tray icon.',
      'Start in the tray, choose what closing does, and set mute and deafen keys.',
      'Pick a screen or window to share on Windows and X11.',
      'Drop files on the chat, and pop a share out into its own window.',
      'Your share reads "Sharing" while nobody watches.',
    ],
  },
  {
    version: '2.2.0',
    items: [
      'Share your screen from the desktop app, on Windows and Linux.',
      'Shares in the desktop app play smoothly, fit the window and tile like here.',
      'New: @everyone pings the room, @here pings who is online.',
      'Files sent without text no longer show their names as a message.',
      'Failed uploads try again by themselves.',
      'A new share is lowered to fit, instead of "too many screens".',
      'RNNoise is a new noise cancellation choice.',
      'Selected text uses your accent colour.',
    ],
  },
  {
    version: '2.1.0',
    items: [
      'Vesper now has a desktop app for Windows and Linux.',
      'Get it in Settings, Desktop app. Push to talk works while you play.',
    ],
  },
  {
    version: '1.8.3',
    items: [
      'A sound plays when someone joins or leaves your call.',
      'No sound? Turn it on in Settings, Notifications.',
      'Joining, leaving and losing a call sound louder, so you hear them.',
      'Moderators can stop a screen share from the person card.',
    ],
  },
  { version: '1.8.2', items: ["You'll see what's new here after each update."] },
  {
    version: '1.8.1',
    items: [
      'Videos open big in the viewer, like pictures.',
      'Older audio and video files in chat now play too.',
      'Files can be up to 100 MB.',
      'The room your mouse is heading for lights up a little.',
    ],
  },
  {
    version: '1.8.0',
    items: ['Audio and video play right in the chat.', 'Rooms start loading before you click them, so they open faster.'],
  },
];
