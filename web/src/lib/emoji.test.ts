import { describe, expect, it, vi } from 'vitest';

// session.svelte reads `location` when it loads.
vi.hoisted(() => vi.stubGlobal('location', { pathname: '/', search: '', hash: '', protocol: 'http:', host: 'x' }));
vi.mock('./api', () => ({ api: vi.fn(async () => ({ emoji: [{ name: 'pog', version: 'v1', added_by: 'a', created_at: 1 }], adders: 'moderators', max: 200 })) }));

import { api } from './api';
import { flushSync } from 'svelte';
import { emoji, emojiOf, emojiToken, emojiUrl, findEmoji } from './emoji.svelte';
import { decorate } from './markdown';
import { emojiName, fitSize } from './emoji-edit';
import { session } from './session.svelte';

describe('custom emoji', () => {
  it('reads a reaction token', () => {
    expect(emojiToken(':sambruh:')).toBe('sambruh');
    for (const s of ['👍', 'sambruh', ':Sam:', ':a:', ':a b:', '::']) expect(emojiToken(s)).toBeNull();
  });

  it('names the emoji in the composer runs', () => {
    expect(decorate('a :pog::fire: **:ok:** 10:30 :no').map(emojiOf).filter(Boolean)).toEqual(['pog', 'fire', 'ok']);
    expect(emojiOf({ v: ':pog:', k: 'b emo' })).toBe('pog');
    for (const k of ['', 'mk', 'demo', 'emo b']) expect(emojiOf({ v: ':pog:', k })).toBeNull();
  });

  it('loads the list only when the socket has the feature, and takes each new list', async () => {
    // A hello without the feature: nothing is fetched.
    session.features = ['polls'];
    session.emoji = null;
    flushSync();
    expect(api).not.toHaveBeenCalled();
    expect(emoji.on).toBe(false);
    // A hello with it: the list is fetched once.
    session.features = ['custom_emoji'];
    flushSync();
    await vi.waitFor(() => expect(emoji.list.map((e) => e.name)).toEqual(['pog']));
    expect(api).toHaveBeenCalledTimes(1);
    expect(emoji.adders).toBe('moderators');
    expect(findEmoji('pog')?.version).toBe('v1');
    expect(emojiUrl(findEmoji('pog')!)).toBe('/api/emoji/pog?v=v1');
    // emoji_changed (the session sets the list).
    session.emoji = [];
    flushSync();
    expect(findEmoji('pog')).toBeUndefined();
  });

  it('names a picture from its file name', () => {
    expect(emojiName('Sam Bruh!.PNG')).toBe('sam_bruh');
    expect(emojiName('__x__.webp')).toBe('x');
    expect(emojiName('a'.repeat(40) + '.png')).toHaveLength(32);
  });

  it('fits a picture in 128 px and never enlarges it', () => {
    expect(fitSize(512, 512)).toEqual([128, 128]);
    expect(fitSize(1000, 250)).toEqual([128, 32]);
    expect(fitSize(64, 40)).toEqual([64, 40]);
    expect(fitSize(10000, 1)).toEqual([128, 1]);
  });
});
