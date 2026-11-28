/** The moderator mute lengths a person card offers. No `seconds`: it holds until a moderator lifts it. */
export const FORCE_MUTE_CHOICES: { label: string; long: string; seconds?: number }[] = [
  { label: '15 min', long: 'for 15 minutes', seconds: 15 * 60 },
  { label: '1 h', long: 'for 1 hour', seconds: 3600 },
  { label: 'Until lifted', long: 'until a moderator lifts it' },
];

/** The call bar's notice while a moderator holds a force-mute. A timed one says when it ends, with the day if not today. */
export function forceMutedText(until: number | null, now = Date.now()): string {
  if (until === null) return 'A moderator muted you.';
  const end = new Date(until);
  const today = end.toDateString() === new Date(now).toDateString();
  const time = end.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
  const day = today ? '' : `${end.toLocaleDateString([], { weekday: 'long' })} `;
  return `A moderator muted you until ${day}${time}.`;
}
