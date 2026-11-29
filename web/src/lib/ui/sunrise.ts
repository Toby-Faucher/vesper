// The call connecting, on the main pane's foot (Shell.svelte, the --sun-* tokens). While you join, or a dropped call
// reconnects, the band breathes. When the call comes up the sun rises once and fades into the static band; then
// nothing moves while the call runs. Leaving, or a join that fails, just stops.
export type Sun = 'breathe' | 'rise' | null;

// Under reduced motion there is no rise: the call comes up straight to the static band (a rise cut to a hundredth of a
// millisecond is still a transform animation, and nothing may move).
export function sun(prev: Sun, o: { connecting: boolean; joined: boolean; reduced?: boolean }): Sun {
  if (o.connecting) return 'breathe';
  if (prev === 'breathe' && o.joined) return o.reduced ? null : 'rise';
  if (prev === 'rise' && o.joined) return 'rise'; // held until its animation ends (Shell clears it)
  return null;
}
