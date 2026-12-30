import { defineConfig } from 'vitest/config';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';

export default defineConfig(({ mode }) => ({
  plugins: [tailwindcss(), svelte()],
  // The call code is one lazy chunk, also for the settings and diagnostics pages that share parts of it: split per
  // module it cost 0.6 kB gzip more in all, in small chunks that compress badly (measured 2026-11-01).
  // The share panel and its tiles are in it too: they show only in a call, and alone they split Icon.svelte out of the
  // first load (measured 2026-11-09).
  // `controls` is the same for small parts that several pages share: a chunk each cost 0.9 kB gzip more in all (2026-12-28).
  // `signin` too: the pages of a new or lost account share their forms, and nobody opens them often (1.6 kB, 2026-12-30).
  // `text` too: its two files always load together (0.3 kB).
  build: { rolldownOptions: { output: { codeSplitting: { includeDependenciesRecursively: false, groups: [{ name: 'text', test: /\/src\/lib\/(ui\/timeline|markdown)\.ts/ }, { name: 'controls', test: /\/src\/lib\/(ui\/c\/(Select|Switch|Range|Swatches)\.svelte|ui\/(messages|motion-lazy)\.ts)/ }, { name: 'signin', test: /\/src\/routes\/(Signup|Reset|Welcome)\.svelte/ }, { name: 'call', test: /\/src\/(lib\/(call-stack|join|playback|diag|audio\/capture|audio\/opus|ui\/link-stats|ui\/quality|ui\/sunrise|share\/(pip|geometry|struggle|line|icons|watch)|game\/(pad|state\.svelte)|tv\/(state\.svelte|clock|input|youtube|recent))\.ts|routes\/(CallBar|Sun|SharePanel|ShareTile|CallStage|GameBar|TvPanel|TvCountdown|TvScreen|TvYouTube|TvRemote|TvStart|YouTubeTerms)\.svelte)/ }] } } } },
  // Proxied requests keep the browser's Origin (http://localhost:5173), so the server needs VESPER_ORIGIN set to it.
  server: { proxy: { '/ws': { target: 'ws://localhost:8080', ws: true }, '/api': 'http://localhost:8080' } },
  // css: tokens.test.ts reads tokens.css and app.css as ?raw text; vitest returns CSS as empty otherwise.
  // client-env, the browser condition and inlining svelte: tests get Svelte's client build, so $effect runs (voice.test.ts).
  test: { pool: 'threads', include: ['src/**/*.test.ts', 'scripts/*.test.mjs'], css: true, environment: './src/client-env.ts', server: { deps: { inline: ['svelte'] } } },
  resolve: mode === 'test' ? { conditions: ['browser'] } : undefined,
}));
