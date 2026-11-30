import { expect, it } from 'vitest';
import { HEARD_DB, MIC_BARS, micBars, micVerdict } from './mic-check';
import { SPEECH_RMS } from '../audio/muted-speech';
import welcome from '../../routes/Welcome.svelte?raw';

it('bars_follow_the_level_from_minus_60_to_0_dbfs', () => {
  expect(micBars(-100)).toBe(0);
  expect(micBars(-60)).toBe(0);
  expect(micBars(-30)).toBe(MIC_BARS / 2);
  expect(micBars(0)).toBe(MIC_BARS);
  expect(micBars(6)).toBe(MIC_BARS);
});

it('heard_means_the_speaking_threshold', () => {
  expect(Math.round(20 * Math.log10(SPEECH_RMS))).toBe(HEARD_DB);
  expect(micVerdict(-80)).toMatch(/heard very little/);
  expect(micVerdict(-20)).toMatch(/^Sounds good\./);
  expect(micVerdict(-1)).toMatch(/loud/);
});

it('the_check_lets_the_mic_go_after_a_few_seconds_but_never_stops_the_calls_own', () => {
  expect(welcome).toContain('const end = setTimeout(() => stop(true), MIC_CHECK_MS);');
  expect(welcome).toContain('if (own) stream.getTracks().forEach((x) => x.stop());');
  expect(welcome).toContain('let stream = voice.mic;');
  expect(welcome).toContain('return () => stopCheck?.();'); // leaving the page stops it too
});

it('the_steps_slide_and_only_the_shown_one_takes_focus_or_clicks', () => {
  expect(welcome).toContain('style:transform="translateX({(1 - step) * 100}%)"');
  expect(welcome).toMatch(/\.track \{[^}]*transition: transform var\(--dur-step\) var\(--ease-out\)/);
  for (let n = 1; n <= 4; n++) expect(welcome).toContain(`<section inert={step !== ${n}}>`);
  expect(welcome).toContain('focus({ preventScroll: true })');
});
