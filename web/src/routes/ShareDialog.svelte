<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import { shares } from '../lib/share/state.svelte';
  import { engineOf, ceilingKbps, suggestKbps, MIN_KBPS } from '../lib/share/ceiling';
  import { loadShareSettings, saveShareSettings } from '../lib/share/prefs';
  import { FPS, PRESETS, PRESET_KBPS, fitted, type Fps, type Prefer, type Size } from '../lib/share/presets';
  import { soundFrom } from '../lib/share/sound';
  import { uploadOnce } from '../lib/share/speedtest';
  import { startShare, updateShare } from '../lib/voice.svelte';
  import { SOUND_MESSAGES as S } from '../lib/share/sound-messages';
  import { UI_MESSAGES as M } from '../lib/ui/messages';
  import Button from '../lib/ui/c/Button.svelte';
  import Dialog from '../lib/ui/c/Dialog.svelte';
  import Field from '../lib/ui/c/Field.svelte';
  import Range from '../lib/ui/c/Range.svelte';
  import Select from '../lib/ui/c/Select.svelte';
  import Switch from '../lib/ui/c/Switch.svelte';
  // Settings for a share: before it starts (the picture size is the screen's, the upload is measured once a page load) or while it runs
  // (`edit`: the size is the captured track's, nothing is measured, so the test does not eat the share's own bandwidth).
  // Sharp or Smooth sets the frame rate, size and bitrate (presets.ts); each can then be changed.
  let { edit = false, onclose }: { edit?: boolean; onclose: () => void } = $props();

  const editing = untrack(() => edit); // the mode does not change while the dialog is open
  const saved = untrack(loadShareSettings);
  const mine = untrack(() => (edit ? shares.mine : null));
  const engine = engineOf(navigator.userAgent);
  const screenSize = untrack(() => {
    const t = mine?.track.getSettings();
    const r = window.devicePixelRatio || 1;
    return t?.width ? { w: t.width, h: t.height ?? 0 } : { w: screen.width * r, h: screen.height * r };
  });
  const mbps = (kbps: number) => +(kbps / 1000).toFixed(1);

  let prefer = $state<Prefer>(mine?.prefer ?? saved.prefer);
  let fps = $state<Fps>(mine?.fps ?? saved.fps);
  let size = $state<Size>(mine?.size ?? saved.size);
  const from = soundFrom();
  let sound = $state(mine?.soundOn ?? saved.sound);
  const sent = $derived(fitted(screenSize.w, screenSize.h, size));
  const ceiling = $derived(ceilingKbps(engine, sent.w, sent.h));
  let upload = $state<number | null | undefined>(editing ? null : undefined); // undefined: measuring
  const suggested = $derived(suggestKbps(upload ?? null, ceiling, PRESET_KBPS));
  // The person's own bitrate (saved, or the slider moved) stays; otherwise it follows the suggestion.
  let own = saved.kbps !== null;
  let kbps = $state(untrack(() => Math.min(ceiling, mine?.kbps ?? saved.kbps ?? suggested)));
  const follow = () => { kbps = own ? Math.min(kbps, ceiling) : suggested; };
  let closed = false;
  onDestroy(() => (closed = true));
  if (!editing) void uploadOnce().then((u) => {
    if (closed) return;
    upload = u;
    follow();
  });

  function pick(p: Prefer) {
    prefer = p;
    ({ fps, size } = PRESETS[p]);
    follow();
  }
  function go() {
    const s = { fps, kbps, prefer, size, sound };
    // A share without sound says nothing about the next one.
    saveShareSettings({ ...s, kbps: own ? kbps : null, sound: mine && !mine.sound ? saved.sound : sound });
    onclose();
    void (editing ? updateShare(s) : startShare(s));
  }
</script>

<Dialog open title={editing ? M.shareEditTitle : M.shareTitle} {onclose}>
  <div class="flex flex-col gap-4">
    <Field label={M.shareWhat}>
      <Select value={prefer} onchange={(e) => pick(e.currentTarget.value as Prefer)}>
        <option value="sharp">{M.sharePreferSharp}</option>
        <option value="smooth">{M.sharePreferSmooth}</option>
      </Select>
    </Field>
    <div class="grid grid-cols-2 gap-3">
      <Field label={M.shareFps}>
        <Select value={fps} onchange={(e) => { fps = +e.currentTarget.value as Fps; follow(); }}>
          {#each FPS as f (f)}<option value={f}>{f} fps</option>{/each}
        </Select>
      </Field>
      <Field label={M.shareSize}>
        <Select value={size} onchange={(e) => { size = e.currentTarget.value as Size; follow(); }}>
          <option value="1080">{M.shareUpTo(1080)}</option>
          <option value="1440">{M.shareUpTo(1440)}</option>
          <option value="full">{M.shareFullSize}</option>
        </Select>
      </Field>
    </div>
    <Field label={M.shareBitrate} value={M.shareMbps(mbps(kbps))}>
      <Range bind:value={kbps} oninput={() => (own = true)} min={MIN_KBPS} max={ceiling} step={500} aria-valuetext={M.shareMbps(mbps(kbps))} />
    </Field>
    {#if shares.canSound}
      {#if from === 'none'}<p class="text-xs text-fg-2">{S.none}</p>
      {:else if mine && !mine.sound}<p class="text-xs text-fg-2">{S.late}</p>
      {:else}<Switch bind:checked={sound} label={S.share} help={editing ? undefined : from === 'all' ? S.all : S.tab} />{/if}
    {/if}
    {#if !editing}
      <p class="text-xs text-fg-2" role="status">
        {#if upload === undefined}{M.shareMeasuring}
        {:else if upload === null}{M.shareMeasureFailed}
        {:else}{M.shareMeasured(mbps(upload), mbps(suggested))}{/if}
      </p>
    {/if}
    <a class="text-xs text-fg-2 underline underline-offset-2 hover:text-fg" href="https://speed.cloudflare.com" target="_blank" rel="noopener noreferrer">{M.shareSpeed}</a>
    {#if engine === 'firefox'}<p class="text-xs text-fg-2">{M.shareFirefox(mbps(ceiling))}</p>{/if}
    <div class="flex justify-end gap-2">
      <Button variant="ghost" onclick={onclose}>{M.shareCancel}</Button>
      <Button variant="primary" onclick={go}>{editing ? M.shareSave : M.shareStart}</Button>
    </div>
    <p class="text-xs text-fg-3">{M.shareNothing}</p>
  </div>
</Dialog>
