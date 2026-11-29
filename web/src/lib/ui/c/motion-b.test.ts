import { expect, it } from 'vitest';
import button from './Button.svelte?raw';
import sw from './Switch.svelte?raw';
import app from '../../../app.css?raw';
import tokens from '../../../styles/tokens.css?raw';

// 3.0 motion, ideas 2 and 8. No DOM in the tests, so the markup and the styles are checked.
it('a_soft_light_follows_the_pointer_on_filled_and_outlined_buttons_only_on_hover', () => {
  expect(button).toContain("onpointermove={(e) => { const r = e.currentTarget.getBoundingClientRect(); e.currentTarget.style.setProperty('--x'");
  expect(button).toMatch(/\.primary::before, \.call::before, \.secondary::before \{/);
  expect(button).not.toMatch(/\.ghost::before|\.danger::before/);
  expect(button).toMatch(/radial-gradient\(120px circle at var\(--x, 50%\) var\(--y, 50%\), var\(--btn-light\)/);
  expect(button).toMatch(/opacity: 0;/); // nothing at rest
  expect(button).toMatch(/:hover:enabled:not\(\[aria-disabled='true'\]\)::before \{ opacity: 1; \}/);
  expect(button).toMatch(/prefers-reduced-motion: reduce\) \{ \.btn::before \{ display: none; \} \}/);
  expect(tokens).toMatch(/--btn-light: /);
});

it('the_switch_knob_springs_and_stretches_while_held', () => {
  expect(sw).toMatch(/transition: transform var\(--dur-spring\) var\(--ease-pop\), width var\(--dur-stretch\)/);
  expect(sw).toMatch(/input:active:enabled::before \{ width: 15px; \}/);
  expect(sw).toMatch(/input:checked:active:enabled::before \{ transform: translateX\(9px\); \}/); // stretched toward the left edge
  expect(tokens).toMatch(/--dur-spring: 320ms; --dur-stretch: 140ms;/);
});

it('a_checkbox_draws_its_check_and_springs_when_pressed', () => {
  expect(app).toMatch(/:not\(\[role='switch'\]\)::after \{[^}]*clip-path: inset\(0 100% 0 0\)/);
  expect(app).toMatch(/:not\(\[role='switch'\]\):checked::after \{ clip-path: inset\(0 0 0 0\); \}/);
  expect(app).toMatch(/transition: clip-path var\(--dur-3\) var\(--ease-out\) var\(--dur-1\)/);
  expect(app).toMatch(/:not\(\[role='switch'\]\):active:enabled \{ transform: scale\(0\.86\); \}/);
});
