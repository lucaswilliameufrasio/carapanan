import { afterEach, describe, expect, it, vi } from 'vitest';
import { Failure, post } from './api.ts';
import { type Entry, merge, type Talk } from './talk.ts';

function news(total: number, entries: Entry[]): Talk {
  return { total, entries } as Talk;
}

describe('merge', () => {
  it('Should replace an entry that grew and keep the others', () => {
    const first = merge(
      undefined,
      news(2, [
        { index: 0, type: 'user', text: 'oi' },
        { index: 1, type: 'answer', text: 'o', open: true },
      ]),
    );
    const second = merge(first, news(2, [{ index: 1, type: 'answer', text: 'olá', open: false }]));
    expect(second.entries.map((entry) => 'text' in entry && entry.text)).toEqual(['oi', 'olá']);
    expect(first.entries[1]).toMatchObject({ text: 'o' });
  });

  it('Should keep the models until the server sends others', () => {
    const models = [{ value: 'a', resolved: 'a', name: 'A', description: '', efforts: [] }];
    const first = merge(undefined, { ...news(0, []), models });
    expect(merge(first, news(0, [])).models).toEqual(models);
    expect(merge(first, { ...news(0, []), models: [] }).models).toEqual([]);
  });

  it('Should drop a message the server took back', () => {
    const first = merge(undefined, news(1, [{ index: 0, type: 'user', text: 'oi' }]));
    expect(merge(first, news(0, [])).entries).toEqual([]);
  });
});

describe('post', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('Should say when the computer did not answer and never send twice', async () => {
    const fetch = vi.fn().mockRejectedValue(new TypeError('network'));
    vi.stubGlobal('fetch', fetch);
    await expect(post('talks')).rejects.toMatchObject({ code: 'offline' });
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it('Should keep the reason of a refusal and not trust an unknown code', async () => {
    const answer = (body: unknown) => () => Promise.resolve(Response.json(body, { status: 422 }));
    vi.stubGlobal('fetch', answer({ error: 'refused', message: 'motivo' }));
    await expect(post('talks')).rejects.toEqual(new Failure('refused', 'motivo'));
    vi.stubGlobal('fetch', answer({ error: 'outro' }));
    await expect(post('talks')).rejects.toMatchObject({ code: 'internal' });
  });
});
