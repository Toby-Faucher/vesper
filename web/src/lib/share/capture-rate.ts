// How fast my screen is captured. Firefox captures and converts it at the full rate while nobody watches. Pure:
// voice.svelte.ts applies the rate. In the call chunk.

/** The capture rate while nobody watches: half the share's. Not lower: the encoder's rate control still counts on the
 * slow rate when the full one comes back, overshoots, and frames queue. Measured in Firefox 160 at 60 fps: after 1 fps
 * a new watcher got a quarter of the frames or fewer for up to 3 s; after 30 it got as many as with no slowing. */
export const slowFps = (fps: number): number => Math.ceil(fps / 2);

/** The capture rate to ask for. `fps` is the share's own. */
export const captureFps = (fps: number, watchers: number): number => (watchers === 0 ? slowFps(fps) : fps);
