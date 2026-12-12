import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { motion } from 'framer-motion';
import { ListVideo, Loader2, RotateCw } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/button';
import type { PlaylistResult } from '@/lib/tauri/bindings';

interface PlaylistResultsProps {
  results: PlaylistResult[];
  loading: boolean;
  error: string | null;
  /** Opens the playlist's own list of videos. */
  onOpen: (p: PlaylistResult) => void;
  hasMore: boolean;
  loadingMore: boolean;
  moreError: boolean;
  onLoadMore: () => void;
  /** Hidden while a playlist is open; the scroll position is kept. */
  hidden?: boolean;
}

// Same paging as the video grid (search-results.tsx).
const PREFETCH_MARGIN_PX = 600;

/** Playlist search results: the same grid as the videos, one card per playlist. */
export function PlaylistResults({
  results,
  loading,
  error,
  onOpen,
  hasMore,
  loadingMore,
  moreError,
  onLoadMore,
  hidden = false,
}: PlaylistResultsProps) {
  const { t } = useTranslation();
  const listRef = useRef<HTMLUListElement>(null);
  const endRef = useRef<HTMLLIElement>(null);
  // A hidden (display: none) list loses its scroll position: put it
  // back before the list shows again.
  const scrollTop = useRef(0);
  useLayoutEffect(() => {
    if (!hidden && listRef.current) listRef.current.scrollTop = scrollTop.current;
  }, [hidden]);

  useEffect(() => {
    const root = listRef.current;
    const end = endRef.current;
    if (!root || !end || !hasMore || loadingMore || moreError) return;
    if (typeof IntersectionObserver === 'undefined') return;
    const io = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) onLoadMore();
      },
      { root, rootMargin: `0px 0px ${PREFETCH_MARGIN_PX}px 0px` },
    );
    io.observe(end);
    return () => io.disconnect();
  }, [hasMore, loadingMore, moreError, onLoadMore, loading, results.length, hidden]);

  if (loading) {
    return (
      <div className="flex items-center gap-2 py-4 text-sm text-muted-foreground">
        <Loader2 className="size-4 animate-spin" />
        {t('search.searching')}
      </div>
    );
  }

  if (error) {
    return <div className="py-3 text-sm text-destructive">{error}</div>;
  }

  if (results.length === 0) return null;

  return (
    <motion.ul
      initial={{ opacity: 0, y: -4 }}
      animate={{ opacity: 1, y: 0 }}
      ref={listRef}
      onScroll={(e) => {
        if (!hidden) scrollTop.current = e.currentTarget.scrollTop;
      }}
      // pt leaves room for the stacked edge above the first row.
      className={
        (hidden ? 'hidden' : 'grid') +
        ' min-h-0 grid-cols-2 sm:grid-cols-3 content-start gap-x-2.5 gap-y-4 pt-1.5 pb-2 overflow-y-auto overscroll-contain'
      }
      aria-label={t('playlist.resultsLabel')}
    >
      {results.map((p) => (
        <li key={p.playlistId} className="min-w-0">
          <button
            type="button"
            onClick={() => onOpen(p)}
            aria-label={t('playlist.open', { title: p.title })}
            className="flex w-full min-w-0 flex-col gap-1.5 rounded-lg text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            <span className="relative block aspect-video w-full">
              {/* Edge of a second card behind: reads as "several videos". */}
              <span
                aria-hidden
                className="absolute inset-x-1.5 -top-1.5 h-3 rounded-t-lg bg-muted-foreground/40"
              />
              <span className="absolute inset-0 overflow-hidden rounded-lg bg-muted">
                <PlaylistThumbnail src={p.thumbnailUrl} />
              </span>
              <span className="absolute bottom-1 right-1 flex items-center gap-1 rounded bg-black/75 px-1 py-0.5 text-[10px] font-medium tabular-nums text-white">
                <ListVideo className="size-3" />
                {p.videoCount != null
                  ? t('playlist.videoCount', { count: p.videoCount })
                  : t('playlist.label')}
              </span>
            </span>
            <span className="line-clamp-2 text-sm font-medium leading-snug">{p.title}</span>
            {p.channel && <span className="truncate text-xs text-muted-foreground">{p.channel}</span>}
          </button>
        </li>
      ))}
      <li
        ref={endRef}
        className="col-span-full flex min-h-12 items-center justify-center text-xs text-muted-foreground"
      >
        {loadingMore ? (
          <span className="flex items-center gap-2">
            <Loader2 className="size-4 animate-spin" />
            {t('search.loadingMore')}
          </span>
        ) : moreError ? (
          <span className="flex items-center gap-2">
            {t('search.loadMoreFailed')}
            <Button type="button" variant="ghost" size="sm" onClick={onLoadMore}>
              <RotateCw className="size-4" />
              {t('search.retry')}
            </Button>
          </span>
        ) : hasMore ? null : (
          <span>{t('search.end')}</span>
        )}
      </li>
    </motion.ul>
  );
}

function PlaylistThumbnail({ src }: { src: string }) {
  const [failed, setFailed] = useState(false);
  if (!src || failed) {
    return (
      <span className="flex size-full items-center justify-center text-muted-foreground">
        <ListVideo className="size-6" />
      </span>
    );
  }
  return (
    <img
      src={src}
      alt=""
      loading="lazy"
      decoding="async"
      onError={() => setFailed(true)}
      className="size-full object-cover"
    />
  );
}
