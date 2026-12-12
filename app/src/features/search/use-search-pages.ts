import { useCallback, useRef, useState } from 'react';
import { getTauri, type SearchResult } from '@/lib/tauri/bindings';

/** Hard ceiling on results kept in memory for one search. */
export const MAX_SEARCH_RESULTS = 200;

/**
 * Appends `incoming` to `current`, skipping videos already listed
 * (YouTube can repeat one across pages, and a repeated id would break
 * React keys), and never going past `cap`.
 */
export function mergeResults(
  current: SearchResult[],
  incoming: SearchResult[],
  cap: number = MAX_SEARCH_RESULTS,
): SearchResult[] {
  const seen = new Set(current.map((r) => r.videoId));
  const out = current.slice(0, cap);
  for (const r of incoming) {
    if (out.length >= cap) break;
    if (seen.has(r.videoId)) continue;
    seen.add(r.videoId);
    out.push(r);
  }
  return out;
}

interface State {
  results: SearchResult[];
  continuation: string | null;
  /** First page in flight (or waiting on the debounce). */
  searching: boolean;
  /** First page failed. '' when the error had no text. */
  error: string | null;
  loadingMore: boolean;
  /** A following page failed; what is listed stays listed. */
  moreError: boolean;
}

const EMPTY: State = {
  results: [],
  continuation: null,
  searching: false,
  error: null,
  loadingMore: false,
  moreError: false,
};

const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));

/**
 * A YouTube search fetched page by page. Every new search or cancel
 * bumps `seq`; any answer that comes back for an older `seq` is
 * dropped, so a slow page can never land in the wrong list. At most
 * one following page is in flight at a time.
 */
export function useSearchPages() {
  const [state, setState] = useState<State>(EMPTY);
  const seq = useRef(0);
  const moreInFlight = useRef(false);
  // Mirror of the state for loadMore, so the callbacks stay stable.
  const latest = useRef(state);
  latest.current = state;

  /** Drops any search and empties the list. */
  const cancel = useCallback(() => {
    seq.current++;
    moreInFlight.current = false;
    setState(EMPTY);
  }, []);

  /** A search is about to start (debounce running): show the spinner, drop stale answers. */
  const pending = useCallback(() => {
    seq.current++;
    moreInFlight.current = false;
    setState((s) => ({ ...s, searching: true, error: null, moreError: false }));
  }, []);

  /** Fetches the first page of `query`, replacing the list. */
  const run = useCallback(async (query: string) => {
    const mine = ++seq.current;
    moreInFlight.current = false;
    setState((s) => ({ ...s, searching: true, error: null, moreError: false }));
    try {
      const api = await getTauri();
      const page = await api.searchYoutubePage(query, null);
      if (mine !== seq.current) return;
      setState({
        ...EMPTY,
        results: mergeResults([], page.results),
        continuation: page.continuation,
      });
    } catch (err) {
      if (mine !== seq.current) return;
      setState({ ...EMPTY, error: errorText(err) });
    }
  }, []);

  /** Fetches the next page, if there is one and none is in flight. */
  const loadMore = useCallback(async () => {
    const s = latest.current;
    if (moreInFlight.current || s.searching || s.continuation === null) return;
    if (s.results.length >= MAX_SEARCH_RESULTS) return;
    const mine = seq.current;
    const token = s.continuation;
    moreInFlight.current = true;
    setState((p) => ({ ...p, loadingMore: true, moreError: false }));
    try {
      const api = await getTauri();
      const page = await api.searchYoutubePage('', token);
      if (mine !== seq.current) return;
      setState((p) => {
        const results = mergeResults(p.results, page.results);
        // A page that adds nothing would keep the bottom of the list in
        // view and ask again forever: stop there.
        const added = results.length > p.results.length;
        return {
          ...p,
          results,
          continuation: added ? page.continuation : null,
          loadingMore: false,
        };
      });
    } catch {
      if (mine !== seq.current) return;
      setState((p) => ({ ...p, loadingMore: false, moreError: true }));
    } finally {
      if (mine === seq.current) moreInFlight.current = false;
    }
  }, []);

  const hasMore = state.continuation !== null && state.results.length < MAX_SEARCH_RESULTS;

  return { ...state, hasMore, cancel, pending, run, loadMore };
}
