<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { api, errorText } from '../lib/api';
  import { navigate, session } from '../lib/session.svelte';
  import { updateSettings, voice } from '../lib/voice.svelte';
  import { clampSettings } from '../lib/audio/settings';
  import { micStartError } from '../lib/devices';
  import { loadPrefs, permission, requestMentions } from '../lib/ui/notify';
  import { SLOT_HEX, avatarSlot, profilePatch } from '../lib/ui/avatar';
  import { MIC_BARS, MIC_CHECK_MS, micBars, micVerdict } from '../lib/ui/mic-check';
  import Avatar from '../lib/ui/c/Avatar.svelte';
  import Button from '../lib/ui/c/Button.svelte';
  import Field from '../lib/ui/c/Field.svelte';
  import Select from '../lib/ui/c/Select.svelte';
  import TextInput from '../lib/ui/c/TextInput.svelte';
  import AuthCard from './AuthCard.svelte';
  import Swatches from './Swatches.svelte';
  import type { UserInfo } from '../lib/gen/UserInfo';

  // First run, after signup (and again from Settings > Account), one small question at a time (3.0 motion, idea 11):
  // your name, your colour, a quick mic check, then mentions. The steps sit side by side and slide (--dur-step); the
  // avatar on top shows you as friends will, and pops when the colour changes. Every step can be skipped. No Esc: a
  // stray Esc in the name field must not throw away what was typed. It renders in the Shell's pane, so a call keeps
  // running while it is open.
  const STEPS = 4;
  const me = $derived(session.state.me!.user);
  let step = $state(1);
  let name = $state(session.state.me!.user.display_name);
  let slot = $state(avatarSlot(session.state.me!.user)); // 1 to 8
  let saving = $state(false);
  let saveError = $state('');
  const headings: HTMLElement[] = $state([]);
  // Read, never asked, on load: the browser asks only from the button below. `granted` here also means mentions are on.
  const current = () => (permission() === 'granted' && !loadPrefs().mentions ? 'default' : permission());
  let perm = $state(current());
  const PERMISSION_TEXT: Record<NotificationPermission | 'unsupported', string> = {
    default: '',
    granted: 'Notifications are on. You get one when someone mentions you.',
    denied: "Notifications are blocked for this site. You can allow them in the browser's site settings.",
    unsupported: 'This browser does not show notifications.',
  };

  // The avatar pops when the colour changes (not on the first draw).
  let pop = $state(false);
  let drawnSlot = untrack(() => slot);
  $effect(() => {
    if (slot === drawnSlot) return;
    drawnSlot = slot;
    pop = true;
    const t = setTimeout(() => (pop = false), 200);
    return () => clearTimeout(t);
  });

  async function go(to: number) {
    step = to;
    await tick();
    headings[to - 1]?.focus({ preventScroll: true }); // a scroll would move the track under the slide
  }
  const finish = () => navigate('/', true); // `/` opens the last room, else the first
  async function next(e: Event) {
    e.preventDefault();
    if (saving) return;
    if (step === 2) {
      // Name and colour are saved together, on the way out of the colour step.
      const patch = profilePatch(me, name, slot);
      saveError = '';
      if (Object.keys(patch).length) {
        saving = true;
        try {
          const user = await api<UserInfo>('PATCH', '/api/me', patch);
          session.state.me = { ...session.state.me!, user };
        } catch (err) {
          saveError = errorText(err);
        } finally {
          saving = false;
        }
        if (saveError) return;
      }
    }
    if (step === STEPS) finish();
    else await go(step + 1);
  }
  async function askNotifications() {
    await requestMentions(); // turns mentions on when allowed
    perm = current();
  }

  // The mic check: the real microphone's level for MIC_CHECK_MS, then it stops (the mic is let go). In a call it reads
  // the call's own stream and leaves it running.
  let mics = $state<MediaDeviceInfo[]>([]);
  let micId = $state(voice.settings.micId ?? '');
  let bars = $state(0);
  let db = $state(-100);
  let listening = $state(false);
  let micText = $state('We show your level for a few seconds, then stop.');
  let micError = $state('');
  let stopCheck: (() => void) | undefined;
  const listMics = () => navigator.mediaDevices?.enumerateDevices().then((l) => (mics = l.filter((d) => d.kind === 'audioinput')), () => {});
  function pickMic() {
    updateSettings(clampSettings({ ...voice.settings, micId: micId || null }));
  }
  async function micCheck() {
    stopCheck?.();
    micError = '';
    let stream = voice.mic;
    const own = !stream;
    try {
      stream ??= await navigator.mediaDevices.getUserMedia({ audio: micId ? { deviceId: { exact: micId } } : true });
    } catch (err) {
      micError = micStartError(err);
      return;
    }
    void listMics(); // names show once the mic is allowed
    const ctx = new AudioContext();
    const an = ctx.createAnalyser();
    an.fftSize = 1024;
    const src = ctx.createMediaStreamSource(stream);
    src.connect(an);
    const buf = new Float32Array(an.fftSize);
    let peak = -100;
    listening = true;
    micText = 'Listening...';
    const t = setInterval(() => {
      an.getFloatTimeDomainData(buf);
      let sum = 0;
      for (const v of buf) sum += v * v;
      db = Math.max(-100, Math.round(20 * Math.log10(Math.sqrt(sum / buf.length) || 1e-5)));
      peak = Math.max(peak, db);
      bars = micBars(db);
    }, 100);
    const end = setTimeout(() => stop(true), MIC_CHECK_MS);
    const stop = (done: boolean) => {
      clearInterval(t);
      clearTimeout(end);
      src.disconnect();
      void ctx.close().catch(() => {});
      if (own) stream.getTracks().forEach((x) => x.stop());
      [listening, bars, db, stopCheck] = [false, 0, -100, undefined];
      if (done) micText = micVerdict(peak);
    };
    stopCheck = () => stop(false);
  }
  onMount(() => {
    headings[0]?.focus({ preventScroll: true });
    void listMics();
    return () => stopCheck?.();
  });
</script>

<AuthCard wide pane>
  <form onsubmit={next} class="flex flex-col gap-4">
    <div class="flex items-center gap-3" aria-hidden="true">
      <span class="who" class:pop><Avatar user={{ user_id: me.user_id, display_name: name || me.username, accent: SLOT_HEX[slot - 1] }} size={40} /></span>
      <span class="min-w-0 flex-1 truncate text-base font-medium text-fg">{name || me.username}</span>
      <span class="dots">{#each { length: STEPS } as _, i (i)}<i class:on={i + 1 === step}></i>{/each}</span>
    </div>
    <div class="overflow-hidden">
      <div class="track" style:transform="translateX({(1 - step) * 100}%)">
        <section inert={step !== 1}>
          <h1 bind:this={headings[0]} tabindex="-1" class="text-xl font-semibold text-fg outline-none">What should friends call you?</h1>
          <Field label="Display name" help="You can change it later in Settings." error={saveError || undefined}>
            <TextInput autocomplete="nickname" bind:value={name} required maxlength={32} />
          </Field>
        </section>
        <section inert={step !== 2}>
          <h1 bind:this={headings[1]} tabindex="-1" class="text-xl font-semibold text-fg outline-none">Pick your colour</h1>
          <Swatches bind:slot />
          <p class="text-sm text-fg-3">It is your avatar and your name in chat.</p>
          {#if saveError}<p class="text-sm text-danger" role="alert">{saveError}</p>{/if}
        </section>
        <section inert={step !== 3}>
          <h1 bind:this={headings[2]} tabindex="-1" class="text-xl font-semibold text-fg outline-none">Quick mic check</h1>
          {#if mics.length > 1}
            <Field label="Microphone">
              <Select bind:value={micId} onchange={pickMic}>
                <option value="">Default</option>
                {#each mics as m (m.deviceId)}{#if m.deviceId !== 'default'}<option value={m.deviceId}>{m.label || 'Microphone'}</option>{/if}{/each}
              </Select>
            </Field>
          {/if}
          <div class="flex items-center gap-3">
            <Button onclick={micCheck} disabled={listening}>Say something</Button>
            <div class="meter" role="meter" aria-label="Input level" aria-valuemin={-100} aria-valuemax={0} aria-valuenow={db} aria-valuetext={listening ? `${db} dBFS` : 'Not listening'}>
              {#each { length: MIC_BARS } as _, i (i)}<i class:lit={i < bars} class:hot={i < bars && i >= MIC_BARS - 3}></i>{/each}
            </div>
          </div>
          <p class="text-sm text-fg-3" role="status">{micText}</p>
          {#if micError}<p class="text-sm text-danger" role="alert">{micError}</p>{/if}
        </section>
        <section inert={step !== 4}>
          <h1 bind:this={headings[3]} tabindex="-1" class="text-xl font-semibold text-fg outline-none">Mentions</h1>
          <p class="text-fg-2">Get a browser notification when someone mentions you. Vesper does not notify you for anything else.</p>
          <!-- The live region stays rendered (empty while not asked), so its first text is announced. -->
          <div>
            {#if perm === 'default'}<Button onclick={askNotifications}>Turn on notifications</Button>{/if}
            <p role="status" class="text-fg-2">{PERMISSION_TEXT[perm]}</p>
          </div>
        </section>
      </div>
    </div>
    <!-- The step count sits with the buttons that move between steps, not above the heading. -->
    <div class="flex items-center gap-2 pt-1">
      <span class="-ml-3"><Button variant="ghost" onclick={finish}>Skip for now</Button></span>
      <span class="ml-auto mr-2 text-sm text-fg-3 tabular-nums">Step {step} of {STEPS}</span>
      {#if step > 1}<Button onclick={() => go(step - 1)}>Back</Button>{/if}
      <Button variant="primary" type="submit" loading={saving}>{step === STEPS ? 'Open Vesper' : 'Next'}</Button>
    </div>
  </form>
</AuthCard>

<style>
  /* The steps side by side; the track slides one width per step. Reduced motion: at once (app.css). */
  .track { display: flex; align-items: flex-start; transition: transform var(--dur-step) var(--ease-out); }
  section { display: flex; flex: 0 0 100%; min-width: 0; flex-direction: column; gap: 12px; padding: 2px; }
  .who { display: flex; transition: transform var(--dur-step) var(--ease-pop); }
  .who.pop { transform: scale(1.15); }
  .dots { display: flex; flex-shrink: 0; gap: 6px; }
  .dots i { width: 7px; height: 7px; border-radius: 4px; background: var(--line-strong); transition: width var(--dur-3) var(--ease-pop), background-color var(--dur-2) var(--ease-out); }
  .dots i.on { width: 20px; background: var(--accent); }
  /* The level as 14 bars: green, the last three warm. They move only during the 5 s test you start (10 times a second). */
  .meter { display: flex; height: 32px; align-items: flex-end; gap: 3px; }
  .meter i { width: 8px; height: 100%; border-radius: 2px; background: var(--bg-selected); }
  .meter i.lit { background: var(--ok-fg); }
  .meter i.hot { background: var(--accent); }
</style>
