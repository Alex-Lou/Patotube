// @vitest-environment jsdom

import { act, renderHook } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { mergeByKey, usePagedList, type Page } from './use-paged-list';

interface Item {
  id: string;
}
const keyOf = (i: Item) => i.id;
const items = (...ids: string[]): Item[] => ids.map((id) => ({ id }));
const ids = (list: Item[]) => list.map((i) => i.id);

/** A fetchPage whose answers the test releases one by one. */
function controlledFetch() {
  const calls: { query: string; token: string | null; resolve: (p: Page<Item>) => void }[] = [];
  const fetchPage = vi.fn(
    (query: string, token: string | null) =>
      new Promise<Page<Item>>((resolve) => calls.push({ query, token, resolve })),
  );
  const call = (i: number) => {
    const c = calls[i];
    if (!c) throw new Error(`no call #${i}`);
    return c;
  };
  return { fetchPage, call };
}

describe('mergeByKey', () => {
  it('dedupes by the given key and keeps the cap', () => {
    expect(ids(mergeByKey(items('a'), items('a', 'b', 'b', 'c'), keyOf, 2))).toEqual(['a', 'b']);
  });
});

describe('usePagedList', () => {
  it('loads the first page, then the next with the same query and the token', async () => {
    const { fetchPage, call } = controlledFetch();
    const { result } = renderHook(() => usePagedList(fetchPage, keyOf));

    act(() => void result.current.run('PL1'));
    expect(result.current.searching).toBe(true);
    await act(async () => call(0).resolve({ results: items('a', 'b'), continuation: 't1' }));
    expect(ids(result.current.results)).toEqual(['a', 'b']);
    expect(result.current.hasMore).toBe(true);

    act(() => void result.current.loadMore());
    expect(call(1).query).toBe('PL1');
    expect(call(1).token).toBe('t1');
    await act(async () => call(1).resolve({ results: items('b', 'c'), continuation: null }));
    expect(ids(result.current.results)).toEqual(['a', 'b', 'c']);
    expect(result.current.hasMore).toBe(false);
  });

  it('drops the answer of an older run', async () => {
    const { fetchPage, call } = controlledFetch();
    const { result } = renderHook(() => usePagedList(fetchPage, keyOf));

    act(() => void result.current.run('old'));
    act(() => void result.current.run('new'));
    await act(async () => call(1).resolve({ results: items('n'), continuation: null }));
    await act(async () => call(0).resolve({ results: items('o'), continuation: null }));
    expect(ids(result.current.results)).toEqual(['n']);
  });

  it('drops a page that arrives after cancel', async () => {
    const { fetchPage, call } = controlledFetch();
    const { result } = renderHook(() => usePagedList(fetchPage, keyOf));

    act(() => void result.current.run('q'));
    act(() => result.current.cancel());
    await act(async () => call(0).resolve({ results: items('a'), continuation: 't' }));
    expect(result.current.results).toEqual([]);
    expect(result.current.searching).toBe(false);
  });

  it('asks for one next page at a time, and stops when a page adds nothing', async () => {
    const { fetchPage, call } = controlledFetch();
    const { result } = renderHook(() => usePagedList(fetchPage, keyOf));

    act(() => void result.current.run('q'));
    await act(async () => call(0).resolve({ results: items('a'), continuation: 't1' }));
    act(() => void result.current.loadMore());
    act(() => void result.current.loadMore());
    expect(fetchPage).toHaveBeenCalledTimes(2);
    await act(async () => call(1).resolve({ results: items('a'), continuation: 't2' }));
    expect(result.current.hasMore).toBe(false);
  });

  it('keeps the list and flags the error when a next page fails', async () => {
    const fetchPage = vi
      .fn<(q: string, t: string | null) => Promise<Page<Item>>>()
      .mockResolvedValueOnce({ results: items('a'), continuation: 't1' })
      .mockRejectedValueOnce(new Error('offline'));
    const { result } = renderHook(() => usePagedList(fetchPage, keyOf));

    await act(async () => result.current.run('q'));
    await act(async () => result.current.loadMore());
    expect(ids(result.current.results)).toEqual(['a']);
    expect(result.current.moreError).toBe(true);
    expect(result.current.hasMore).toBe(true);
  });
});
