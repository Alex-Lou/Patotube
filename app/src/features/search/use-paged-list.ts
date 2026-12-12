import { useCallback, useRef, useState } from 'react';

/** Hard ceiling on items kept in memory for one list. */
export const MAX_LIST_ITEMS = 200;

export interface Page<T> {
  results: T[];
  /** Asks for the next page; null at the end. */
  continuation: string | null;
}

/**
 * Fetches a first page (`token` null) or a following page. `query` is
 * what `run` was given (search words, a playlist id).
 */
export type FetchPage<T> = (query: string, token: string | null) => Promise<Page<T>>;

/**
 * Appends `incoming` to `current`, skipping items already listed
 * (YouTube can repeat one across pages, and a repeated key would break
 * React keys), and never going past `cap`.
 */
export function mergeByKey<T>(
  current: T[],
  incoming: T[],
  keyOf: (item: T) => string,
  cap: number = MAX_LIST_ITEMS,
): T[] {
  const seen = new Set(current.map(keyOf));
  const out = current.slice(0, cap);
  for (const item of incoming) {
    if (out.length >= cap) break;
    const key = keyOf(item);
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(item);
  }
  return out;
}

interface State<T> {
  results: T[];
  continuation: string | null;
  /** First page in flight (or waiting on the debounce). */
  searching: boolean;
  /** First page failed. '' when the error had no text. */
  error: string | null;
  loadingMore: boolean;
  /** A following page failed; what is listed stays listed. */
  moreError: boolean;
}

const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));

/**
 * A list fetched page by page. Every new `run` or `cancel` bumps
 * `seq`; any answer that comes back for an older `seq` is dropped, so a
 * slow page can never land in the wrong list. At most one following
 * page is in flight at a time.
 *
 * `fetchPage` and `keyOf` must be stable (defined outside components).
 */
export function usePagedList<T>(fetchPage: FetchPage<T>, keyOf: (item: T) => string) {
  const [state, setState] = useState<State<T>>(emptyState);
  const seq = useRef(0);
  const moreInFlight = useRef(false);
  const query = useRef('');
  // Mirror of the state for loadMore, so the callbacks stay stable.
  const latest = useRef(state);
  latest.current = state;

  /** Drops any request and empties the list. */
  const cancel = useCallback(() => {
    seq.current++;
    moreInFlight.current = false;
    setState(emptyState());
  }, []);

  /** A request is about to start (debounce running): show the spinner, drop stale answers. */
  const pending = useCallback(() => {
    seq.current++;
    moreInFlight.current = false;
    setState((s) => ({ ...s, searching: true, error: null, moreError: false }));
  }, []);

  /** Fetches the first page for `q`, replacing the list. */
  const run = useCallback(
    async (q: string) => {
      const mine = ++seq.current;
      moreInFlight.current = false;
      query.current = q;
      setState((s) => ({ ...s, searching: true, error: null, moreError: false }));
      try {
        const page = await fetchPage(q, null);
        if (mine !== seq.current) return;
        setState({
          ...emptyState<T>(),
          results: mergeByKey([], page.results, keyOf),
          continuation: page.continuation,
        });
      } catch (err) {
        if (mine !== seq.current) return;
        setState({ ...emptyState<T>(), error: errorText(err) });
      }
    },
    [fetchPage, keyOf],
  );

  /** Fetches the next page, if there is one and none is in flight. */
  const loadMore = useCallback(async () => {
    const s = latest.current;
    if (moreInFlight.current || s.searching || s.continuation === null) return;
    if (s.results.length >= MAX_LIST_ITEMS) return;
    const mine = seq.current;
    const token = s.continuation;
    moreInFlight.current = true;
    setState((p) => ({ ...p, loadingMore: true, moreError: false }));
    try {
      const page = await fetchPage(query.current, token);
      if (mine !== seq.current) return;
      setState((p) => {
        const results = mergeByKey(p.results, page.results, keyOf);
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
  }, [fetchPage, keyOf]);

  const hasMore = state.continuation !== null && state.results.length < MAX_LIST_ITEMS;

  return { ...state, hasMore, cancel, pending, run, loadMore };
}

function emptyState<T>(): State<T> {
  return {
    results: [],
    continuation: null,
    searching: false,
    error: null,
    loadingMore: false,
    moreError: false,
  };
}
