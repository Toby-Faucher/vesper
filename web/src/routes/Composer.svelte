<script lang="ts">
  // The message box at the bottom of a room: an auto-growing text box (Enter sends, Shift+Enter adds a line, Up in an
  // empty box edits your last message), the reply bar, attachments, the @ mention list and the formatting help. One
  // 16 px line above the box holds, in order: the offline line, a send error, the too-long line, or who is typing, so
  // nothing moves when one appears. Drafts live in chat.drafts by room, in memory only. Names are untrusted: text nodes.
  // The box is a contenteditable that holds only text, line breaks and one <img> per custom emoji (lib/ui/editbox.ts):
  // the draft is read back from it with `:name:` for each picture, so copies, drafts and the sent message keep the text.
  // A typed or pasted `:name:` of a known emoji becomes its picture by execCommand, so undo and redo take it back. Every
  // other edit is the browser's (caret, selection, IME, spelling); beforeinput turns away the formatting a rich box
  // would take (Ctrl+B, pasted HTML), and a box that holds anything else anyway is rewritten from its text.
  // Live preview: the box's own text is transparent (only while the layer matches, see `live`) and a mirror layer under
  // it draws the same characters, styled by decorate() (markers dimmed, content styled), with a blank of the picture's
  // size where the box has one. The layer may only change colour, background and decoration, never glyph widths.
  import { untrack } from 'svelte';
  import { motion, ms, reduced, token } from '../lib/ui/motion';
  import { ApiFailure, errorText } from '../lib/api';
  import { TYPING_EVERY_MS, chat, lastOwn, send, typers } from '../lib/chat.svelte';
  import { avatarSlot } from '../lib/ui/avatar';
  import type { Message } from '../lib/gen/Message';
  import { emoji, emojiUrl, findEmoji } from '../lib/emoji.svelte';
  import { decorate, parse } from '../lib/markdown';
  import { boxParts, isFlat, layerRuns, picName, pointAt, readBox, toConvert, type BoxNode } from '../lib/ui/editbox';
  import { session } from '../lib/session.svelte';
  import { findRoom } from '../lib/state';
  import * as I from '../lib/ui/icons';
  import { isSendKey } from '../lib/ui/keys';
  import { UI_MESSAGES } from '../lib/ui/messages';
  import { loadUsers } from '../lib/ui/users';
  import { groupMentions, mentionQuery, mentionable, plain, typingLine } from '../lib/ui/timeline';
  import Avatar from '../lib/ui/c/Avatar.svelte';
  import Icon from '../lib/ui/c/Icon.svelte';
  import IconButton from '../lib/ui/c/IconButton.svelte';
  import Popover from '../lib/ui/c/Popover.svelte';
  import { isGenericPaste, pastedName } from '../lib/ui/attachments';
  import { tray } from '../lib/ui/tray.svelte';
  import UploadTray from './UploadTray.svelte';
  import EmojiPicker, { PICKER_POPOVER_WIDTH, preloadPicker } from './EmojiPicker.svelte';
  import NewPoll from './NewPoll.svelte';

  let { roomId, replyTo = $bindable(null) }: { roomId: number; replyTo?: Message | null } = $props();

  const MAX = 4000; // the server's limit, in characters
  const COUNT_FROM = 3600; // the counter shows from here
  // The types the server shows inline (it decides from the bytes; this only picks what a paste takes). Never SVG.
  const PASTE_TYPES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp', 'audio/mpeg', 'audio/mp4', 'audio/x-m4a', 'audio/ogg',
    'audio/wav', 'audio/x-wav', 'audio/flac', 'audio/webm', 'video/mp4', 'video/quicktime', 'video/webm'];
  const uid = $props.id();

  let el = $state<HTMLDivElement>();
  let mirror = $state<HTMLDivElement>();
  let helpEl = $state<HTMLButtonElement | null>(null);
  let help = $state({ mounted: false, open: false });
  let emojiEl = $state<HTMLButtonElement | null>(null);
  let emojiPop = $state({ mounted: false, open: false });
  let poll = $state({ mounted: false, open: false });
  const polls = $derived(session.features.includes('polls'));
  let error = $state('');
  let sending = $state(false);
  let lastTyping = 0;
  let now = $state(Date.now());
  let mention = $state<{ start: number; q: string } | null>(null);
  let active = $state(0);
  let dismissed = -1; // the @ that Esc closed: its list stays shut until the caret leaves it
  let seenRefocus = chat.refocus;

  const myId = $derived(session.state.me?.user.user_id ?? '');
  const room = $derived(findRoom(session.state, roomId));
  const draft = $derived(chat.drafts[roomId] ?? '');
  const name = (id: string) => session.state.users[id]?.display_name ?? 'Someone';
  // Where the box has pictures, as text ranges: read from the box at each change, so the layer leaves their room.
  let pics = $state<{ s: number; e: number }[]>([]);
  // A parse that throws leaves the layer empty, and the check below then keeps the box's own text visible.
  const runs = $derived.by(() => {
    try {
      return layerRuns(decorate(draft), pics);
    } catch {
      return [];
    }
  });
  // The box's text turns transparent only while the layer is in the page and shows exactly the draft (less the pictures).
  let live = $state(false);
  $effect(() => {
    const want = runs.map((r) => r.v).join('');
    live = !!mirror?.isConnected && mirror.textContent === `${want} ` && want.length + pics.reduce((n, p) => n + p.e - p.s, 0) === draft.length;
  });
  const count = $derived([...draft.trim().normalize('NFC')].length);
  const over = $derived(count - MAX);
  const online = $derived(session.online);
  const files = $derived(tray.of(roomId));
  const busy = $derived(tray.busy(roomId));
  const done = $derived(tray.done(roomId));
  // Uploads still running in rooms you left, so a room change never hides them.
  const away = $derived(tray.elsewhere(roomId).map((id) => findRoom(session.state, id)?.name ?? 'another room'));
  // Polite, and only when the count changes: not per progress step. A failure has its own alert in the row.
  const trayLine = $derived(busy ? UI_MESSAGES.uploading(files.filter((i) => i.state === 'queued' || i.state === 'uploading').length) : done.length ? UI_MESSAGES.filesReady(done.length) : '');
  const canSend = $derived(online && over <= 0 && !busy && !sending && (!!draft.trim() || done.length > 0));
  const groups = $derived(mention && room ? groupMentions(mention.q, room.kind === 'dm') : []);
  // The list: @everyone and @here first, then people. Each option is one name to insert.
  const people = $derived(mention && room ? [...groups, ...mentionable(mention.q, Object.values(session.state.users), room, myId)] : []);
  const listOpen = $derived(people.length > 0);
  const typingIds = $derived(typers(chat.state, roomId, now).filter((id) => id !== myId));
  const typing = $derived(typingLine(typingIds.map(name)));
  // The picture only for one typer (always so in a DM); several people get the dots alone.
  const typer = $derived(typingIds.length === 1 ? session.state.users[typingIds[0]] : undefined);
  // Shown with the typing text only: not while the offline, error or too-long line holds the slot.
  const showTyping = $derived(!!typing && !(!online || error || over > 0));
  const notice = $derived(!online ? UI_MESSAGES.composerOffline : error || (over > 0 ? UI_MESSAGES.tooLong(over) : ''));
  // The typing dots, in the typist's colour (one typer), hop once per typing event: a fast typer looks fast and a pause
  // looks like a pause. Nothing loops; still between events and under reduced motion.
  let dotsEl = $state<HTMLElement>();
  $effect(() => {
    void chat.state.typingAt?.[roomId];
    if (!dotsEl || reduced()) return;
    [...dotsEl.children].forEach((d, k) =>
      d.animate({ transform: ['translateY(0)', 'translateY(-3px)', 'translateY(0)'] }, { duration: ms('--dur-3'), delay: k * 50, easing: token('--ease-out') }));
  });
  // The line ends when its last typer goes quiet (TYPING_QUIET_MS after their last event): wake up then, not only on the
  // 1 s clock.
  $effect(() => {
    const t = Date.now();
    const ends = Object.values(chat.state.typing[roomId] ?? {}).filter((u) => u > t);
    if (!ends.length) return;
    const id = setTimeout(() => (now = Date.now()), Math.min(...ends) - t + 1);
    return () => clearTimeout(id);
  });

  $effect(() => {
    const t = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(t);
  });

  // A new room: the reply and the mention list belong to the old one. The draft and the files are kept by room.
  $effect(() => {
    void roomId;
    untrack(() => {
      replyTo = null;
      error = '';
      mention = null;
    });
  });

  // Someone who signed up after this tab connected is not in hello's list: ask once when a name is needed.
  $effect(() => {
    if (mention || typingIds.some((id) => !session.state.users[id])) loadUsers().catch(() => {});
  });

  // The box follows the draft when the draft changes elsewhere (a room change, a send, the first load of the emoji):
  // rewritten from the text, with the caret at the end. Typing reads the box into the draft, so then they match.
  $effect(() => {
    const d = draft;
    void emoji.list;
    untrack(() => {
      if (!el) return;
      // A box that says the draft is left alone while focused (its pictures come as the person types), else when it
      // already has the pictures the draft would get.
      if (box().text === d && (document.activeElement === el || boxParts(d, known).filter((p) => p.t === 'pic').length === readPics().length)) return;
      write(d);
    });
  });

  $effect(() => {
    void draft;
    sync();
  });

  const sync = () => mirror && el && (mirror.scrollTop = el.scrollTop);

  // An edit started from here (Up) ended: focus comes back.
  $effect(() => {
    const n = chat.refocus;
    untrack(() => {
      if (n !== seenRefocus) el?.focus();
      seenRefocus = n;
    });
  });

  export function focus() {
    if (!el) return;
    el.focus();
    if (!caret()) select(draft.length); // a box focused from outside starts at the end, as a textarea did
  }

  // ---- The box (see the top). Offsets are in the draft's text; a picture counts as its `:name:`.
  const known = (n: string) => !!findEmoji(n);
  const node = (n: Node) => n as unknown as BoxNode;
  const box = () => readBox(node(el!));
  const readPics = () => box().leaves.filter((l) => l.pic).map(({ s, e }) => ({ s, e }));

  /** Rewrites the box from `text`: its undo history starts again. The caret goes to the end when it is focused. */
  function write(text: string) {
    if (!el) return;
    el.replaceChildren(...boxParts(text, known).map((p) => (p.t === 'text' ? document.createTextNode(p.v) : picture(p.name))));
    pics = readPics();
    if (document.activeElement === el) select(text.length);
  }

  function picture(name: string): HTMLImageElement {
    const img = document.createElement('img');
    img.src = emojiUrl(findEmoji(name)!);
    dress(img);
    return img;
  }
  // The alt is the text a reader hears; a picture made by execCommand gets it here too.
  const dress = (img: HTMLImageElement) => {
    img.alt = `:${picName(img.getAttribute('src'))}:`;
    img.draggable = false;
  };

  /** The selection in the box as text offsets, or null when it is elsewhere. */
  function caret(): { a: number; b: number } | null {
    const sel = getSelection();
    if (!el || !sel?.rangeCount) return null;
    const r = sel.getRangeAt(0);
    if (!el.contains(r.startContainer) || !el.contains(r.endContainer)) return null;
    const at = (n: Node, off: number) => {
      const pre = document.createRange();
      pre.selectNodeContents(el!);
      pre.setEnd(n, off);
      return readBox(node(pre.cloneContents()), false).text.length;
    };
    return { a: at(r.startContainer, r.startOffset), b: at(r.endContainer, r.endOffset) };
  }

  function select(a: number, b = a) {
    if (!el) return;
    const p = pointAt(node(el), a);
    const q = pointAt(node(el), b);
    const r = document.createRange();
    r.setStart(p.node as unknown as Node, p.off);
    r.setEnd(q.node as unknown as Node, q.off);
    const sel = getSelection();
    sel?.removeAllRanges();
    sel?.addRange(r);
  }

  // The selection when focus left (the emoji picker takes it): an insert goes there.
  let saved = { a: 0, b: 0 };
  $effect(() => {
    const keep = () => {
      const c = document.activeElement === el ? caret() : null;
      if (c) saved = c;
    };
    document.addEventListener('selectionchange', keep);
    return () => document.removeEventListener('selectionchange', keep);
  });

  // Where the edit in hand began, so only the emoji it touched turn into pictures. Null: an edit that came without a
  // beforeinput (a script's execCommand), which may turn any of them up to the caret.
  let from: number | null = null;
  let converting = false;

  /** Turns the known emoji that the edit from `a` to the caret touched into pictures, each by execCommand (undoable). */
  function convert(a: number) {
    const c = caret();
    if (!el || !c || c.a !== c.b) return;
    const { text, leaves } = box();
    const spots = toConvert(text, leaves, known, a, c.b);
    if (!spots.length) return;
    converting = true;
    try {
      for (const t of spots.reverse()) {
        select(t.s, t.e);
        document.execCommand('insertImage', false, emojiUrl(findEmoji(t.name)!));
      }
      for (const img of el.querySelectorAll('img:not([alt])')) dress(img as HTMLImageElement);
    } finally {
      converting = false;
    }
    select(c.b);
    pics = readPics();
  }

  /** Types `text` over the selection as the browser would (undoable): line breaks as line breaks, never markup. */
  function insertText(text: string) {
    const c = caret();
    from = c?.a ?? 0;
    const lines = text.replace(/\r\n?/g, '\n').split('\n');
    if (c && c.a !== c.b && !lines[0]) document.execCommand('delete');
    lines.forEach((line, i) => {
      if (i) document.execCommand('insertLineBreak');
      if (line) document.execCommand('insertText', false, line);
    });
  }

  // The edits the box takes. The rest (bold, lists, links, pasted or dropped HTML) would put markup in it.
  const EDITS = /^(insertText|insertReplacementText|insertLineBreak|insertCompositionText|insertFromComposition|insertTranspose|delete.*|history.*)$/;
  function onBeforeInput(e: InputEvent) {
    const t = e.inputType;
    if (t === 'insertParagraph') {
      e.preventDefault();
      document.execCommand('insertLineBreak');
    } else if (t === 'insertFromDrop') {
      e.preventDefault();
      const text = e.dataTransfer?.getData('text/plain');
      const r = e.getTargetRanges()[0];
      if (text && r) {
        const range = document.createRange();
        range.setStart(r.startContainer, r.startOffset);
        range.setEnd(r.endContainer, r.endOffset);
        getSelection()?.removeAllRanges();
        getSelection()?.addRange(range);
        insertText(text);
      }
    } else if (!EDITS.test(t)) {
      e.preventDefault();
    } else {
      from = caret()?.a ?? null;
    }
  }

  function onBoxInput(e: Event) {
    if (!el || converting) return;
    const ie = e as InputEvent;
    const { text } = box();
    if (!isFlat(node(el))) {
      // Markup the browser added anyway: the text stays, the markup goes.
      const c = caret();
      write(text);
      if (c) select(c.b);
    }
    setDraft(text);
    pics = readPics();
    // After this handler: an edit made by execCommand (a paste, a pick) may not run another inside its own input event.
    const start = from ?? 0;
    from = null;
    if (!ie.isComposing && !ie.inputType?.startsWith('history')) queueMicrotask(() => convert(start));
    onInput();
  }

  // A copy takes the text, with `:name:` for each picture.
  function onCopy(e: ClipboardEvent, cut = false) {
    const sel = getSelection();
    if (!sel?.rangeCount || sel.isCollapsed) return;
    e.preventDefault();
    e.clipboardData?.setData('text/plain', readBox(node(sel.getRangeAt(0).cloneContents()), false).text);
    if (cut) document.execCommand('delete');
  }

  // A picture that does not load (a deleted emoji) shows its name again.
  function onPicError(e: Event) {
    const img = e.target as HTMLElement;
    if (img.nodeName !== 'IMG' || !el?.contains(img)) return;
    img.replaceWith(document.createTextNode(img.getAttribute('alt') ?? ''));
    pics = readPics();
  }

  function setDraft(v: string) {
    chat.drafts[roomId] = v;
  }

  async function submit(e?: Event) {
    e?.preventDefault();
    if (!canSend) return;
    const room = roomId;
    const text = draft;
    const taken = done; // a file that finishes during the send stays for the next one
    const atts = taken.map((i) => i.attachment!);
    const body = text.trim(); // empty with files: a message of files has no text
    sending = true;
    error = '';
    try {
      await send(room, body, replyTo?.id ?? null, atts.map((a) => a.id));
      if (chat.drafts[room] === text) chat.drafts[room] = ''; // text typed while it was sending stays
      replyTo = null;
      tray.sent(taken.map((i) => i.key));
      mention = null;
      chat.latest++; // follow your own message, also from an older slice after a jump
    } catch (err) {
      // The draft is kept, so a retry is one key away.
      error = err instanceof ApiFailure && err.code === 'conflict' ? UI_MESSAGES.attachFailed : errorText(err);
    } finally {
      sending = false;
    }
  }

  function findMention() {
    const c = caret();
    if (!c) return;
    const m = c.a === c.b ? mentionQuery(draft, c.a) : null;
    if (m?.start !== mention?.start) active = 0;
    if (m && m.start === dismissed) {
      mention = null;
      return;
    }
    dismissed = -1;
    mention = m;
  }

  function pick(username: string) {
    const c = caret();
    if (!mention || !el || !c) return;
    select(mention.start, c.b);
    mention = null;
    insertText(`@${username} `);
  }

  /** Puts `text` where the selection was (over it), with a space before it when it would touch a word. */
  function insert(text: string) {
    if (!el) return;
    el.focus();
    const { a, b } = saved;
    select(a, b);
    const pad = a > 0 && !/\s/.test(draft[a - 1]) ? ' ' : '';
    insertText(pad + text);
  }

  function onKey(e: KeyboardEvent) {
    if (listOpen && !e.isComposing) {
      const n = people.length;
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        active = (active + (e.key === 'ArrowDown' ? 1 : n - 1)) % n;
        return;
      }
      if ((e.key === 'Enter' && !e.shiftKey && e.keyCode !== 229) || (e.key === 'Tab' && !e.shiftKey)) {
        e.preventDefault();
        void pick(people[Math.min(active, n - 1)].username);
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        dismissed = mention!.start;
        mention = null;
        return;
      }
    }
    if (e.key === 'Escape' && replyTo) {
      e.preventDefault();
      e.stopPropagation();
      replyTo = null;
    } else if (e.key === 'ArrowUp' && !e.shiftKey && !e.altKey && !e.ctrlKey && !e.metaKey && draft === '' && !files.length) {
      const m = lastOwn(roomId, myId);
      if (!m) return;
      e.preventDefault();
      chat.edit = m.id;
    } else if (isSendKey(e)) {
      e.preventDefault();
      void submit();
    }
  }

  function onInput() {
    findMention();
    const t = Date.now();
    if (error) error = '';
    if (!draft.trim() || t - lastTyping < TYPING_EVERY_MS || !online) return;
    lastTyping = t;
    session.sig?.send({ type: 'typing', room_id: roomId });
  }

  function attach(files: File[]) {
    if (files.length) tray.add(roomId, files);
  }

  const pastedNames = new Set<string>(); // names given this session, so a sent one is not reused in the same minute
  function onPaste(e: ClipboardEvent) {
    const files = [...(e.clipboardData?.files ?? [])].filter((f) => PASTE_TYPES.includes(f.type));
    e.preventDefault(); // never the HTML: the box takes the plain text, or the files
    if (!files.length) {
      const text = e.clipboardData?.getData('text/plain');
      if (text) insertText(text);
      return;
    }
    // Browsers name every pasted clipboard image image.png: give it a distinct name (a file with a real name keeps it).
    const taken = new Set([...pastedNames, ...tray.items.map((i) => i.file.name)]);
    attach(files.map((f) => {
      if (!isGenericPaste(f.name)) return f;
      const name = pastedName(f.type, new Date(), taken);
      taken.add(name);
      pastedNames.add(name);
      return new File([f], name, { type: f.type, lastModified: f.lastModified });
    }));
  }

  function cancelReply() {
    replyTo = null;
    el?.focus();
  }
</script>

<div class="shrink-0 px-4 pb-4">
  <div class="slot">
    {#if online && error}<p class="truncate text-danger" role="alert" title={error}>{error}</p>{/if}
    <!-- Always rendered, so a new text is announced: the offline and too-long lines, else who is typing (that changes when
         someone starts or stops, not per key press). -->
    <p class="truncate" class:hidden={online && !!error} class:text-danger={over > 0} class:text-fg-2={!online && over <= 0}
      class:text-fg-3={online && over <= 0} role="status" title={notice || undefined}>{#if showTyping}<span class="ind" aria-hidden="true" in:motion={'row'} out:motion={'row'}>{#if typer}<span class="av"><Avatar user={typer} size={20} /></span>{/if}<span class="dots" bind:this={dotsEl} style:--dot={typer ? `var(--avatar-${avatarSlot(typer)})` : undefined}><i></i><i></i><i></i></span></span>{/if}{online && error ? '' : notice || typing}</p>
  </div>

  <span class="sr-only" role="status">{trayLine}</span>
  <form class="box" data-composer data-focus-line onsubmit={submit}>
    {#if replyTo}
      <div class="bar" in:motion={'swap'}>
        <Icon d={I.reply} size={16} />
        <p class="min-w-0 flex-1 truncate">
          Replying to <span class="font-medium text-fg">{name(replyTo.author_id)}</span>
          <span class="ml-2 text-fg-2">{plain(parse(replyTo.body)) || 'a message with a file'}</span>
        </p>
        <button type="button" class="mini-x" aria-label="Cancel reply" onclick={cancelReply}><Icon d={I.x} size={16} /></button>
      </div>
    {/if}
    {#if away.length}
      <p class="away"><Icon d={I.upload} size={16} /><span class="truncate">Uploading in {away.join(', ')}</span></p>
    {/if}
    {#if files.length}<UploadTray {tray} items={files} />{/if}

    <div class="row">
      <!-- The native picker stays in the page for the keyboard (Tab reaches it, Space opens it), drawn as the icon. -->
      <label class="attach" data-tip="Attach a file" data-tip-up>
        <Icon d={I.paperclip} />
        <span class="sr-only">Attach a file</span>
        <input type="file" multiple class="sr-only"
          onchange={(e) => { attach([...(e.currentTarget.files ?? [])]); e.currentTarget.value = ''; }} />
      </label>
      <div class="field" class:live>
      <!-- The trailing space keeps a last empty line as tall as the box's. A picture's blank has the picture's size. -->
      {#if !draft}<div class="ph" aria-hidden="true">Message {room?.name ?? ''}</div>{/if}
      <div class="mirror" aria-hidden="true" bind:this={mirror}>{#each runs as r}{#if r.pic}<span class="pic {r.k}"></span>{:else}<span class={r.k}>{r.v}</span>{/if}{/each}{' '}</div>
      <div bind:this={el} class="ed" contenteditable="true" role="textbox" tabindex="0" aria-multiline="true" aria-label="Message"
        aria-placeholder="Message {room?.name ?? ''}" aria-autocomplete="list" aria-controls={listOpen ? `${uid}-people` : undefined}
        aria-activedescendant={listOpen ? `${uid}-p${active}` : undefined}
        onkeydown={onKey} onbeforeinput={onBeforeInput} oninput={onBoxInput} onpaste={onPaste} oncopy={(e) => onCopy(e)}
        oncut={(e) => onCopy(e, true)} onclick={findMention} onerrorcapture={onPicError}
        onkeyup={(e) => (e.key.startsWith('Arrow') || e.key === 'Home' || e.key === 'End') && !listOpen && findMention()}
        onblur={() => (mention = null)} onscroll={sync}></div>
      </div>
      {#if count >= COUNT_FROM}
        <span class="count" class:over={over > 0}>{count}/{MAX}</span>
      {/if}
      {#if polls}<IconButton icon={I.poll} label="New poll" onclick={() => (poll = { mounted: true, open: true })} />{/if}
      <IconButton icon={I.smile} label="Emoji" bind:el={emojiEl} onpointerenter={preloadPicker} onfocus={preloadPicker} onclick={() => (emojiPop = { mounted: true, open: !emojiPop.open })} />
      <IconButton icon={I.help} label="Formatting help" bind:el={helpEl} onclick={() => (help = { mounted: true, open: !help.open })} />
      <button type="submit" class="send" aria-label="Send" aria-disabled={!canSend} aria-busy={sending || undefined} data-tip={busy ? UI_MESSAGES.waitUploads : 'Send'} data-tip-up>
        <Icon d={I.send} />
      </button>
    </div>

    {#if listOpen}
      <ul class="people" id="{uid}-people" role="listbox" aria-label="People" in:motion={'pop'} out:motion={'pop'}>
        {#each people as p, i (p.username)}
          <!-- The box keeps focus and the keys (aria-activedescendant); a click picks without taking it. -->
          <!-- svelte-ignore a11y_click_events_have_key_events -->
          <li id="{uid}-p{i}" role="option" aria-selected={i === active} class:on={i === active}
            onpointerdown={(e) => e.preventDefault()} onclick={() => pick(p.username)} onpointermove={() => (active = i)}>
            {#if 'label' in p}
              <span class="group"><Icon d={I.users} size={16} /></span>
              <span class="truncate text-fg">@{p.username}</span>
              <span class="truncate text-fg-2">{p.label}</span>
            {:else}
              <Avatar user={p} size={20} />
              <span class="truncate text-fg">{p.display_name}</span>
              <span class="truncate text-fg-2">@{p.username}</span>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  </form>
</div>

{#if emojiPop.mounted}
  <Popover anchor={emojiEl} open={emojiPop.open} side="top" label="Emoji" width={PICKER_POPOVER_WIDTH} onclose={() => (emojiPop.open = false)}
    onopen={(p) => p.querySelector<HTMLElement>('input')?.focus()}>
    <EmojiPicker onpick={(t) => { emojiPop.open = false; void insert(t); }} />
  </Popover>
{/if}

{#if poll.mounted}
  <NewPoll {roomId} open={poll.open} onclose={() => (poll.open = false)} />
{/if}

{#if help.mounted}
  <Popover anchor={helpEl} open={help.open} side="top" label="Formatting" onclose={() => (help.open = false)}>
    <div class="help">
      <p class="mb-1 font-medium text-fg">Formatting</p>
      <dl>
        <dt><code>**bold**</code></dt><dd><strong class="font-medium text-fg">bold</strong></dd>
        <dt><code>*italic*</code></dt><dd><em>italic</em></dd>
        <dt><code>~~strike~~</code></dt><dd><s>strike</s></dd>
        <dt><code>`code`</code></dt><dd><code>code</code></dd>
        <dt><code>```rust</code> lines <code>```</code></dt><dd>code block</dd>
        <dt><code># title</code></dt><dd>heading</dd>
        <dt><code>&gt; text</code></dt><dd>quote</dd>
        <dt><code>- item</code>, <code>1. item</code></dt><dd>list</dd>
        <dt><code>---</code></dt><dd>rule</dd>
        <dt><code>https://...</code></dt><dd>link</dd>
        <dt><code>@name</code></dt><dd>mention</dd>
        <dt><code>@everyone</code>, <code>@here</code></dt><dd>everyone, or everyone online</dd>
        <dt><code>:name:</code></dt><dd>one of the group's emoji</dd>
      </dl>
      <p class="mt-2 text-fg-2">HTML and images show as typed. Enter sends, Shift+Enter adds a line, Up edits your last message.</p>
    </div>
  </Popover>
{/if}

<style>
  .slot { position: relative; height: 16px; margin: 0 0 4px; font-size: 12px; line-height: 16px; } /* flush with the box edge */
  /* The typing mark sits inside the fixed 16 px line, so the list never moves. The picture is the 20 px Avatar scaled to 16. */
  .ind { display: inline-flex; align-items: center; gap: 4px; margin-right: 6px; vertical-align: top; height: 16px; }
  .av { width: 16px; height: 16px; }
  .av > :global(*) { transform: scale(0.8); transform-origin: 0 0; }
  .dots { display: inline-flex; gap: 3px; }
  .dots i { width: 4px; height: 4px; border-radius: 50%; background: var(--dot, currentColor); }
  .box {
    position: relative;
    border: 1px solid var(--line);
    border-radius: var(--radius-lg);
    background: var(--bg-element);
    transition: border-color var(--dur-1) var(--ease-out);
  }
  .box:hover { border-color: var(--line-strong); }
  /* The box carries the text box's focus ring: its border in the focus colour and the focus line, a 2 px accent line along
     its foot that grows out from where you clicked (focus-line.ts sets --ox), --dur-3 ease-out. */
  .box:has(.ed:focus-visible) { border-color: var(--focus); }
  .box::after {
    content: '';
    position: absolute;
    left: 12px;
    right: 12px;
    bottom: -1px;
    height: 2px;
    border-radius: 2px;
    background: var(--accent);
    transform: scaleX(0);
    transform-origin: var(--ox, 0%) 50%;
    transition: transform var(--dur-3) var(--ease-out);
    pointer-events: none;
  }
  .box:has(.ed:focus-visible)::after { transform: scaleX(1); }
  .bar {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 32px;
    padding: 0 4px 0 12px;
    border-bottom: 1px solid var(--line-subtle);
    color: var(--fg-2);
    font-size: 12px;
    line-height: 16px;
  }
  .away { display: flex; align-items: center; gap: 8px; height: 32px; padding: 0 12px; border-bottom: 1px solid var(--line-subtle); color: var(--fg-2); font-size: 12px; line-height: 16px; }
  .row { display: flex; align-items: flex-end; gap: 4px; padding: 4px; }
  .field { position: relative; flex: 1; min-width: 0; }
  .ed, .mirror {
    padding: 6px 4px;
    font-size: 14px;
    line-height: 20px;
    white-space: pre-wrap;
    overflow-wrap: break-word;
    overflow-y: auto;
  }
  /* 1 to 10 lines of 20 px plus 12 px padding, then it scrolls. */
  .ed {
    position: relative;
    display: block;
    width: 100%;
    min-height: 32px;
    max-height: calc(10 * 20px + 12px);
    background: transparent;
    color: var(--fg);
    outline: none;
  }
  /* A picture takes 20 px, top to bottom of its line, so a line is as tall with one as without. The layer's blank is the same. */
  .ed :global(img), .mirror .pic { display: inline-block; width: 20px; height: 20px; margin: 0 1px; vertical-align: top; object-fit: contain; }
  /* Only while the layer matches the draft (live): otherwise the box draws its own text and the layer hides. */
  .live .ed { color: transparent; caret-color: var(--fg); }
  .live .ed::selection, .live .ed :global(*::selection) { background: var(--selection); color: transparent; } /* see-through: the layer's text shows */
  .ph { position: absolute; inset: 0; padding: 6px 4px; overflow: hidden; color: var(--fg-3); font-size: 14px; line-height: 20px; white-space: nowrap; text-overflow: ellipsis; pointer-events: none; }
  .field:not(.live) .mirror { visibility: hidden; }
  /* Same box, same scroll range, so the same lines wrap; its scrollbar is hidden under the text box's. */
  .mirror { position: absolute; inset: 0; color: var(--fg); pointer-events: none; scrollbar-color: transparent transparent; }
  .mirror :global(.mk) { color: var(--fg-3); }
  /* Bold by a stroke, not a weight: a heavier face is wider and would pull the text away from the caret. */
  .mirror :global(.b), .mirror :global(.h) { -webkit-text-stroke: 0.04em currentColor; }
  .mirror :global(.h) { color: var(--fg); }
  /* shortcut: italic is not slanted here, a real italic face has other widths; it shows by its dimmed markers only. */
  .mirror :global(.s) { text-decoration: line-through; }
  .mirror :global(.code), .mirror :global(.pre) { border-radius: var(--radius-sm); background: var(--bg-selected); }
  .mirror :global(.q) { color: var(--fg-2); }
  .mirror :global(.link) { text-decoration: underline; text-underline-offset: 2px; }
  /* Forced colours repaint the box's text: then it is the only layer. */
  @media (forced-colors: active) {
    .mirror { display: none; }
    .ed { color: CanvasText; }
  }
  .attach, .send {
    display: inline-flex;
    flex-shrink: 0;
    align-items: center;
    justify-content: center;
    border-radius: var(--radius);
    color: var(--fg-2);
    transition: background-color var(--dur-1) var(--ease-out), color var(--dur-1) var(--ease-out);
  }
  .attach, .send { width: 32px; height: 32px; cursor: pointer; }
  .attach:hover { background: var(--bg-hover); color: var(--fg); }
  .attach:has(input:focus-visible) { outline: 2px solid var(--focus); outline-offset: 2px; }
  .send { color: var(--accent-fg); }
  .send:hover { background: var(--bg-hover); }
  .send[aria-disabled='true'] { cursor: default; color: var(--fg-disabled); background: none; }
  .count { padding: 0 4px; color: var(--fg-2); font-size: 12px; line-height: 32px; font-variant-numeric: tabular-nums; }
  .count.over { color: var(--danger-fg); }
  .people {
    position: absolute;
    bottom: calc(100% + 4px);
    left: 0;
    width: 320px;
    max-height: 296px;
    overflow-y: auto;
    padding: 4px;
    border: 1px solid var(--line-subtle);
    border-radius: var(--radius-lg);
    background: var(--bg-raised);
    box-shadow: var(--shadow-float);
    font-size: 13px;
    line-height: 20px;
  }
  .people li {
    display: flex;
    height: 32px;
    align-items: center;
    gap: 8px;
    padding: 0 8px;
    border-radius: var(--radius);
    cursor: pointer;
  }
  .group { display: inline-flex; flex-shrink: 0; align-items: center; justify-content: center; width: 20px; height: 20px; color: var(--fg-2); }
  .people li.on { background: var(--line); } /* as the switcher's keyboard row: --bg-selected is too faint on --bg-raised */
  .help { width: 288px; padding: 8px; }
  .help dl { display: grid; grid-template-columns: auto 1fr; gap: 4px 16px; align-items: baseline; }
  .help dd { color: var(--fg-2); }
  .help code { padding: 0 4px; border-radius: var(--radius-sm); background: var(--bg-element); font-family: var(--font-mono); font-size: 12px; }
  @media (prefers-reduced-motion: reduce) {
    .box, .attach, .send { transition: none; }
    .ind { display: none; } /* text only */
  }
</style>
