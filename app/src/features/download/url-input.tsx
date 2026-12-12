import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Loader2, ClipboardPaste, X, Download, Search } from 'lucide-react';
import { motion, AnimatePresence } from 'framer-motion';
import { toast } from 'sonner';
import { Input } from '@/components/ui/input';
import { Button } from '@/components/ui/button';
import { detectPlatform } from '@/lib/core/platform';
import { extractFirstUrl, validateUrl } from '@/lib/core/url';
import { getTauri, type PlaylistResult, type SearchResult } from '@/lib/tauri/bindings';
import type { MediaInfo } from '@/lib/core/types';
import { PlatformBadge } from './platform-badge';
import { SearchResults } from '@/features/search/search-results';
import { usePlayback } from '@/features/search/use-playback';
import { useSearchPages, usePlaylistSearchPages } from '@/features/search/use-search-pages';
import { PlaylistResults } from '@/features/search/playlist-results';
import { PlaylistView } from '@/features/search/playlist-view';
import { PlayerDownloadDialog } from '@/features/search/player-download-dialog';

const SEARCH_DEBOUNCE_MS = 400;
const SEARCH_MIN_LENGTH = 3;
// Survives across app restart + Android background→foreground (which
// kills the WebView under memory pressure). User picks up exactly
// where they left off, e.g. after a YouTube detour from the kebab.
const VALUE_STORAGE_KEY = 'patotube.url-input.value';

function readStoredValue(): string {
  try {
    return localStorage.getItem(VALUE_STORAGE_KEY) ?? '';
  } catch {
    return '';
  }
}

function persistValue(v: string): void {
  try {
    if (v) localStorage.setItem(VALUE_STORAGE_KEY, v);
    else localStorage.removeItem(VALUE_STORAGE_KEY);
  } catch {
    /* private mode etc — silent */
  }
}

type SearchKind = 'videos' | 'playlists';

interface UrlInputProps {
  onResolved: (info: MediaInfo) => void;
}

export function UrlInput({ onResolved }: UrlInputProps) {
  const { t } = useTranslation();
  const [value, setValueState] = useState(readStoredValue);
  const setValue = (v: string) => {
    setValueState(v);
    persistValue(v);
  };
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const search = useSearchPages();
  const playlists = usePlaylistSearchPages();
  const { cancel: cancelVideoSearch, pending: videoPending, run: runVideoSearch } = search;
  const { cancel: cancelPlaylistSearch, pending: playlistPending, run: runPlaylistSearch } = playlists;
  // « Vidéos » by default: the search as it always was.
  const [kind, setKind] = useState<SearchKind>('videos');
  const [openPlaylist, setOpenPlaylist] = useState<PlaylistResult | null>(null);
  const cancelSearch = () => {
    cancelVideoSearch();
    cancelPlaylistSearch();
    setOpenPlaylist(null);
  };
  const [downloadFromPlayer, setDownloadFromPlayer] = useState<SearchResult | null>(null);

  // Strict URL detection: the whole trimmed value must parse as an
  // http(s) URL. We deliberately DON'T use validateUrl() here — it
  // calls extractFirstUrl() which fishes a URL out of surrounding
  // prose, and that wrecks the search/URL switch: typing "metal"
  // in front of a pasted URL would still register as URL mode and
  // skip the keyword search. The paste handler already strips the
  // prose for us, so by the time `value` holds an URL it's already
  // clean.
  const trimmed = value.trim();
  const looksLikeUrl = (() => {
    if (!trimmed) return false;
    try {
      const u = new URL(trimmed);
      return u.protocol === 'http:' || u.protocol === 'https:';
    } catch {
      return false;
    }
  })();
  const platform = trimmed && looksLikeUrl ? detectPlatform(trimmed) : null;
  const isSearchMode = trimmed.length >= SEARCH_MIN_LENGTH && !looksLikeUrl;

  // Every keystroke marks a new search (older answers are dropped by
  // usePagedList); the request itself waits for the debounce. Only the
  // chosen kind is fetched; the other list is emptied (memory).
  useEffect(() => {
    setOpenPlaylist(null);
    if (!isSearchMode) {
      cancelVideoSearch();
      cancelPlaylistSearch();
      return;
    }
    const q = value.trim();
    const [pending, run, cancelOther] =
      kind === 'videos'
        ? [videoPending, runVideoSearch, cancelPlaylistSearch]
        : [playlistPending, runPlaylistSearch, cancelVideoSearch];
    cancelOther();
    pending();
    const handle = setTimeout(() => void run(q), SEARCH_DEBOUNCE_MS);
    return () => clearTimeout(handle);
  }, [
    value,
    isSearchMode,
    kind,
    cancelVideoSearch,
    cancelPlaylistSearch,
    videoPending,
    playlistPending,
    runVideoSearch,
    runPlaylistSearch,
  ]);

  const handlePaste = async () => {
    // Browser API first, fallback to Tauri (WebView restrictions on Android).
    try {
      const text = await navigator.clipboard.readText();
      if (text) {
        setValue(extractFirstUrl(text));
        return;
      }
    } catch {
      /* fall through */
    }
    try {
      const { readText } = await import('@tauri-apps/plugin-clipboard-manager');
      const text = await readText();
      if (text) setValue(extractFirstUrl(text));
    } catch (err) {
      // eslint-disable-next-line no-console
      console.warn('[patotube] clipboard read failed:', err);
    }
  };

  /** Strip share-sheet prose on Ctrl+V / long-press paste. */
  const handleNativePaste = (e: React.ClipboardEvent<HTMLInputElement>) => {
    const text = e.clipboardData.getData('text');
    if (!text) return;
    const cleaned = extractFirstUrl(text);
    if (cleaned !== text.trim()) {
      e.preventDefault();
      setValue(cleaned);
      if (error) setError(null);
    }
  };

  const resolveUrl = async (rawUrl: string) => {
    setError(null);
    const v = validateUrl(rawUrl);
    if (!v.ok) {
      setError(t(v.reason === 'empty' ? 'errors.empty' : 'errors.invalid'));
      return;
    }
    const p = detectPlatform(v.url);
    if (p.status === 'comingSoon') {
      setError(t('errors.comingSoon', { platform: t(`platform.${p.id}`) }));
      return;
    }
    setBusy(true);
    try {
      const api = await getTauri();
      const info = await api.fetchMediaInfo(v.url);
      onResolved(info);
      setValue('');
      cancelSearch();
    } catch (err) {
      const raw = err instanceof Error ? err.message : String(err);
      const lines = raw.split('\n').filter((l) => l.trim().length > 0);
      const headline = lines[0] ?? t('errors.fetchFailed');
      setError(headline);
      toast.error(t('errors.fetchFailed'), {
        description: raw.length > 0 ? raw : undefined,
        duration: 8000,
      });
      // eslint-disable-next-line no-console
      console.error('[patotube] fetchMediaInfo failed:', raw);
    } finally {
      setBusy(false);
    }
  };

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    // Defensive: always clear stale errors at submit start. Avoids
    // "URL invalide" lingering after a URL DL when the user pivots
    // back to keyword search.
    setError(null);

    const trimmed = value.trim();
    if (!trimmed) {
      setError(t('errors.empty'));
      return;
    }
    // URL path: hand off to the resolve+preview flow.
    if (validateUrl(value).ok) {
      void resolveUrl(value);
      return;
    }
    // Keyword path: too-short query is a no-op, not an error.
    if (trimmed.length < SEARCH_MIN_LENGTH) return;
    setOpenPlaylist(null);
    void (kind === 'videos' ? runVideoSearch(trimmed) : runPlaylistSearch(trimmed));
  };

  // Search row → "Télécharger" (click on title or kebab menu). We
  // already have title / channel / duration / thumbnail from the
  // search renderer — no extra fetchMediaInfo round-trip needed.
  // Goes straight to the small format-picker modal.
  const handlePick = (r: SearchResult) => setDownloadFromPlayer(r);
  const handlePlay = (r: SearchResult) =>
    usePlayback.getState().open(r, { onDownload: handleDownloadFromPlayer });
  // Player → "Télécharger" : the player stays open behind a small
  // format-picker modal. Both dismiss together on confirm.
  const handleDownloadFromPlayer = (r: SearchResult) => setDownloadFromPlayer(r);

  const SubmitIcon = busy ? Loader2 : isSearchMode ? Search : Download;
  const submitLabel = isSearchMode ? t('url.search') : t('url.fetch');

  return (
    <form onSubmit={handleSubmit} className="flex min-h-0 flex-col space-y-2">
      <div className="flex items-center gap-2">
        <div className="relative flex-1">
          <Input
            autoFocus
            value={value}
            onChange={(e) => {
              setValue(e.target.value);
              if (error) setError(null);
            }}
            onPaste={handleNativePaste}
            placeholder={t('url.placeholder')}
            aria-label={t('url.label')}
            className="h-12 pl-4 pr-10 text-base"
            spellCheck={false}
            autoComplete="off"
          />
          {value && (
            <Button
              type="button"
              variant="ghost"
              size="icon"
              onClick={() => setValue('')}
              aria-label={t('url.clear')}
              className="absolute inset-y-0 right-1 my-auto size-8"
            >
              <X className="size-4" />
            </Button>
          )}
        </div>
        <Button
          type="button"
          variant="ghost"
          size="icon"
          onClick={handlePaste}
          aria-label={t('url.paste')}
          title={t('url.paste')}
          className="size-10 shrink-0"
        >
          <ClipboardPaste className="size-4" />
        </Button>
        <Button
          type="submit"
          variant="duck"
          size="icon"
          disabled={busy || !value.trim()}
          className="size-10 shrink-0"
          aria-label={submitLabel}
          title={submitLabel}
        >
          <SubmitIcon className={busy ? 'size-4 animate-spin' : 'size-4'} />
        </Button>
      </div>

      <div className="flex min-h-6 items-center justify-between gap-2 px-1">
        <AnimatePresence mode="wait">
          {error ? (
            <motion.p
              key="error"
              initial={{ opacity: 0, y: -4 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0 }}
              className="text-destructive text-xs"
            >
              {error}
            </motion.p>
          ) : platform ? (
            <motion.div
              key={`platform-${platform.id}`}
              initial={{ opacity: 0, x: -4 }}
              animate={{ opacity: 1, x: 0 }}
              exit={{ opacity: 0 }}
            >
              <PlatformBadge platform={platform.id} />
            </motion.div>
          ) : isSearchMode ? (
            <motion.span
              key="hint-search"
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0 }}
              className="text-muted-foreground text-xs"
            >
              {t('search.hint')}
            </motion.span>
          ) : (
            <span className="text-muted-foreground text-xs">{t('app.tagline')}</span>
          )}
        </AnimatePresence>
      </div>

      {isSearchMode && !openPlaylist && (
        <div role="radiogroup" aria-label={t('search.kindLabel')} className="flex gap-2 px-1">
          {(['videos', 'playlists'] as const).map((k) => (
            <button
              key={k}
              type="button"
              role="radio"
              aria-checked={kind === k}
              onClick={() => setKind(k)}
              className={
                'h-8 rounded-full px-3.5 text-[13px] font-semibold transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring ' +
                (kind === k
                  ? 'bg-duck text-black'
                  : 'border border-border bg-muted text-foreground hover:bg-muted/70')
              }
            >
              {t(k === 'videos' ? 'search.kindVideos' : 'search.kindPlaylists')}
            </button>
          ))}
        </div>
      )}

      {isSearchMode && kind === 'videos' && (
        <SearchResults
          results={search.results}
          loading={search.searching}
          error={search.error === null ? null : search.error || t('search.failed')}
          onPick={handlePick}
          onPlay={handlePlay}
          hasMore={search.hasMore}
          loadingMore={search.loadingMore}
          moreError={search.moreError}
          onLoadMore={search.loadMore}
        />
      )}

      {isSearchMode && kind === 'playlists' && (
        <>
          {/* Kept mounted while a playlist is open, so "back" finds the
              list as it was left (no new request). */}
          <PlaylistResults
            results={playlists.results}
            loading={playlists.searching}
            error={playlists.error === null ? null : playlists.error || t('search.failed')}
            onOpen={setOpenPlaylist}
            hasMore={playlists.hasMore}
            loadingMore={playlists.loadingMore}
            moreError={playlists.moreError}
            onLoadMore={playlists.loadMore}
            hidden={openPlaylist !== null}
          />
          {openPlaylist && (
            <PlaylistView
              playlist={openPlaylist}
              onBack={() => setOpenPlaylist(null)}
              onPick={handlePick}
              onPlay={handlePlay}
            />
          )}
        </>
      )}

      <PlayerDownloadDialog
        result={downloadFromPlayer}
        onClose={() => setDownloadFromPlayer(null)}
        onConfirmed={() => {
          setDownloadFromPlayer(null);
          usePlayback.getState().close();
          setValue('');
          cancelSearch();
        }}
      />
    </form>
  );
}
