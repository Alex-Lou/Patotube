import { describe, expect, it } from 'vitest';
import type { SearchResult } from '@/lib/tauri/bindings';
import { mergeResults } from './use-search-pages';

const r = (id: string): SearchResult => ({
  videoId: id,
  title: id,
  channel: '',
  durationSeconds: null,
  thumbnailUrl: '',
  viewCount: null,
  published: null,
});
const ids = (list: SearchResult[]) => list.map((x) => x.videoId);

describe('mergeResults', () => {
  it('appends the next page in order', () => {
    expect(ids(mergeResults([r('a'), r('b')], [r('c'), r('d')]))).toEqual(['a', 'b', 'c', 'd']);
  });

  it('skips videos already listed, including repeats inside the page', () => {
    expect(ids(mergeResults([r('a'), r('b')], [r('b'), r('c'), r('c')]))).toEqual(['a', 'b', 'c']);
  });

  it('never goes past the cap', () => {
    expect(ids(mergeResults([r('a'), r('b')], [r('c'), r('d')], 3))).toEqual(['a', 'b', 'c']);
    expect(ids(mergeResults([r('a'), r('b'), r('c')], [r('d')], 2))).toEqual(['a', 'b']);
  });

  it('does not change the list it is given', () => {
    const current = [r('a')];
    mergeResults(current, [r('b')]);
    expect(ids(current)).toEqual(['a']);
  });
});
