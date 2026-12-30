// The call machinery, out of the first load. voice.svelte.ts loads it when the app is idle after start, when Join voice
// is hovered, focused or pressed, and at the latest in join() itself.
export { Playback } from './playback';
export { createCapture } from './audio/capture';
export { joinRoom } from './join';
export { summarize } from './diag';
export { CallTally } from './call-summary';
export { quality } from './ui/quality';
export { linkSamples, ownSample, stepLink } from './ui/link-stats';
export { applyShare, capture, h264Works } from './share/send';
export { applySound, followSound } from './share/sound';
export { SOUND_MESSAGES } from './share/sound-messages';
export { withoutSound } from './share/sound-stats';
export { captureFps } from './share/capture-rate';
export { resetWatches } from './share/watch';
export { ceilingKbps, engineOf, suggestKbps } from './share/ceiling';
export { PRESET_KBPS, fitted } from './share/presets';
export { default as CallBar } from '../routes/CallBar.svelte';
export { default as Sun } from '../routes/Sun.svelte'; // the main pane's foot while a call connects
export { default as CallStage } from '../routes/CallStage.svelte'; // the shares and the TV show only in my call's room
