import { describe, expect, it } from 'vitest';
import tokens from '../../styles/tokens.css?raw';
import app from '../../app.css?raw';
import ink from '../../styles/ink/ink.css?raw';
import { contrast as ratio, under } from './accent';
import { block } from './cssvars';

// Each look to check: the base block is Vesper dark; the light block or a theme overrides it. Ink's accent roles are !important.
const base = block(tokens, ':root');
const roles = (css: string, rule: string) => [...block(css, rule)].map(([k, v]): [string, string] => [k, v.replace(' !important', '')]);
const inkBase = new Map([...base, ...roles(ink, "html[data-theme='ink']")]);
const LOOKS: Record<string, Map<string, string>> = {
  'vesper dark': base,
  'vesper light': new Map([...base, ...block(tokens, "html[data-scheme='light']")]),
  ink: inkBase,
};

function resolve(vars: Map<string, string>, name: string, seen = 0): string {
  const v = vars.get(name);
  if (v === undefined) throw new Error(`${name} is not defined`);
  const ref = v.match(/^var\((--[\w-]+)\)$/);
  if (ref && seen < 10) return resolve(vars, ref[1], seen + 1);
  if (!/^#[0-9a-f]{6}$/i.test(v)) throw new Error(`${name} is not a hex colour: ${v}`);
  return v;
}

const slots = [1, 2, 3, 4, 5, 6, 7, 8].map((n) => `--avatar-${n}`);
// The pairs in the plan's "Measured contrast": text needs 4.5, UI parts (rings, swatches) 3.
const TEXT: [string, string][] = [
  ['--fg', '--bg-app'], ['--fg-2', '--bg-app'], ['--fg-2', '--bg-selected'], ['--fg-2', '--line'], ['--fg-3', '--bg-app'], ['--fg-3', '--bg-raised'],
  ['--fg-3', '--bg-sidebar'], ['--on-accent', '--accent'], ['--on-accent', '--accent-hover'], ['--accent-fg', '--bg-app'],
  ['--accent-fg', '--accent-subtle'], ['--on-danger', '--danger-solid'], ['--danger-fg', '--bg-app'], ['--warn-fg', '--bg-app'],
  ['--ok-fg', '--bg-app'], ['--info-fg', '--bg-app'], ...['--syn-kw', '--syn-str', '--syn-num', '--syn-ty', '--syn-com', '--fg-3'].map((s): [string, string] => [s, '--bg-element']), ...slots.map((s): [string, string] => ['--on-avatar', s]),
];
const UI: [string, string][] = [
  ['--focus', '--bg-sidebar'], ['--focus', '--bg-app'], ['--focus', '--bg-raised'],
  // The coloured icons: the restricted lock (sidebar rows, the selected one too, and the room header) and the green bars.
  ['--info-fg', '--bg-sidebar'], ['--info-fg', '--bg-selected'], ['--info-fg', '--bg-hover'],
  ['--ok-fg', '--bg-sidebar'], ['--ok-fg', '--bg-raised'], ['--ok-fg', '--bg-selected'],
  ...slots.flatMap((s): [string, string][] => [[s, '--bg-app'], [s, '--bg-sidebar']]),
];

describe.each(Object.entries(LOOKS))('%s', (_look, vars) => {
  const contrast = (a: string, b: string) => ratio(resolve(vars, a), resolve(vars, b));

  it('text_pairs_meet_4_5', () => {
    const low = TEXT.map(([f, b]) => [f, b, contrast(f, b)] as const).filter((p) => p[2] < 4.5);
    expect(low).toEqual([]);
  });

  it('ui_pairs_meet_3', () => {
    const low = UI.map(([f, b]) => [f, b, contrast(f, b)] as const).filter((p) => p[2] < 3);
    expect(low).toEqual([]);
  });

  // The glow band: text in the call tray and the sidebar's last rows sits on the panel with the glow over it. At the
  // band's brightest (the bottom edge, --glow-peak) every text grey still reads at 4.5:1.
  it('text_over_the_glow_peak_meets_4_5', () => {
    const peak = Number(vars.get('--glow-peak'));
    expect(peak).toBeGreaterThan(0);
    const low = ['--fg', '--fg-2', '--fg-3'].flatMap((f) => ['--bg-app', '--bg-sidebar'].map((b) => {
      const bg = under(resolve(vars, b), vars.get('--glow-rgb')!, peak);
      return [f, b, ratio(resolve(vars, f), bg)] as const;
    })).filter((p) => p[2] < 4.5);
    expect(low).toEqual([]);
  });

  // --fg-3 is borderline on hover rows and fails on selected ones: selected rows use --fg-2 for meta (checked above).
  it.runIf(_look.startsWith('vesper'))('fg_3_passes_on_hover_and_fails_on_selected', () => {
    expect(contrast('--fg-3', '--bg-hover')).toBeGreaterThanOrEqual(4.5);
    expect(contrast('--fg-3', '--bg-selected')).toBeLessThan(4.5);
  });
});

// Ink's white parts (menus, cards, dialogs, a mention) turn the roles over: the same text pairs, less the avatar slots, which
// sit on their own cut card there.
it('ink_paper_text_pairs_meet_4_5', () => {
  const paper = new Map([...inkBase, ...roles(ink, '& > main > div > .bg-raised')]);
  expect(paper.get('--bg-raised')).toBe('#f6f3ee');
  const pairs = [...TEXT.filter(([f]) => f !== '--on-avatar'), ['--fg', '--bg-hover'], ['--danger-fg', '--bg-hover']] as [string, string][];
  const low = pairs.map(([f, b]) => [f, b, ratio(resolve(paper, f), resolve(paper, b))] as const).filter((p) => p[2] < 4.5);
  expect(low).toEqual([]);
  expect(ratio(resolve(paper, '--focus'), resolve(paper, '--bg-raised'))).toBeGreaterThanOrEqual(3);
});

it('measured_values_match_the_plan', () => {
  const contrast = (a: string, b: string) => ratio(resolve(base, a), resolve(base, b));
  expect(contrast('--fg', '--bg-app')).toBeCloseTo(16.4, 0);
  expect(contrast('--on-accent', '--accent')).toBeCloseTo(10.0, 0);
});

it('the_light_glow_is_about_half_the_dark_one', () => {
  const light = block(tokens, "html[data-scheme='light']");
  expect(Number(light.get('--glow-peak')) / Number(base.get('--glow-peak'))).toBeCloseTo(0.5, 1);
});

it('panels_sit_on_a_darker_canvas', () => {
  for (const [look, vars] of Object.entries(LOOKS)) {
    if (!look.startsWith('vesper')) continue; // Ink has one flat ground and no panels
    expect(ratio(resolve(vars, '--bg-canvas'), resolve(vars, '--bg-app'))).toBeGreaterThan(1.05);
  }
});

it('light_redefines_roles_and_adds_none', () => {
  const light = block(tokens, "html[data-scheme='light']");
  expect([...light.keys()].filter((k) => !base.has(k))).toEqual([]);
});

it('every_role_in_the_theme_exists', () => {
  const theme = app.slice(app.indexOf('@theme'));
  const used = [...theme.matchAll(/var\((--[\w-]+)\)/g)].map((m) => m[1]);
  expect(used.length).toBeGreaterThan(30);
  expect(used.filter((v) => !base.has(v))).toEqual([]);
});
