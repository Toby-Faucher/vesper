// The welcome steps' quick mic check (Welcome.svelte): the level as a row of bars for a few seconds, then a verdict.
export const MIC_BARS = 14;
/** How long the check listens before it lets the mic go. */
export const MIC_CHECK_MS = 5000;
/** The quietest level that counts as hearing you: the speaking ring's threshold (an RMS of 0.02) in dBFS. */
export const HEARD_DB = -34;

/** Lit bars for a level in dBFS: -60 or below lights none, 0 lights all. */
export const micBars = (db: number): number => Math.max(0, Math.min(MIC_BARS, Math.round(((db + 60) / 60) * MIC_BARS)));

/** What the check says when it stops, from the loudest level it heard. */
export function micVerdict(peakDb: number): string {
  if (peakDb >= -3) return 'Sounds good, but loud. If friends hear crackle, turn the input down.';
  if (peakDb >= HEARD_DB) return 'Sounds good. Your level peaked in the green.';
  return 'We heard very little. Check the microphone, or pick another one.';
}
