// The Ink theme (lib/ui/theme.ts loads it): its stylesheet, and the one thing CSS cannot do.
import './shapes.css';
import './ink.css';
import { setCollapsed } from '../../lib/ui/sidebar.svelte';

/** On a phone the room list covers the window, so opening something from it puts it away. */
export function start(): () => void {
  const onclick = (e: MouseEvent) => {
    if (!matchMedia('(max-width: 700px)').matches || !(e.target as Element).closest?.('#sidebar :is(nav a, .cog, [role="menuitem"])')) return;
    setTimeout(() => setCollapsed(true)); // after the click has opened it
  };
  document.addEventListener('click', onclick);
  return () => document.removeEventListener('click', onclick);
}
