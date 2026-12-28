// The words of a share's sound. Their own file, so voice.svelte.ts gets `noSound` from the call chunk (call-stack.ts).
export const SOUND_MESSAGES = {
  share: 'Share sound',
  tab: "A browser tab's sound. For a game, an app or your whole screen, use the Vesper desktop app.",
  all: "A browser tab's sound, or your whole screen's where your system allows it. The call is left out. For one app, use the Vesper desktop app.",
  none: 'This browser cannot share sound. Chrome and Edge can, and so can the Vesper desktop app.',
  late: 'This share has no sound. To add it, stop the share and start it again.',
  mute: 'Mute the sound of this screen',
  volume: (name: string) => `Volume of ${name}'s screen`,
  noSound: 'Your share has no sound: none came with what you picked.',
};
