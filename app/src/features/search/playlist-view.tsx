import { useLayoutEffect } from 'react';
import { ArrowLeft } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/button';
import type { PlaylistResult, SearchResult } from '@/lib/tauri/bindings';
import { SearchResults } from './search-results';
import { usePlaylistVideoPages } from './use-search-pages';

interface PlaylistViewProps {
  playlist: PlaylistResult;
  /** Back to the playlist search results. */
  onBack: () => void;
  onPick: (r: SearchResult) => void;
  onPlay: (r: SearchResult) => void;
}

/** The videos of one playlist, in the same grid as a video search. */
export function PlaylistView({ playlist, onBack, onPick, onPlay }: PlaylistViewProps) {
  const { t } = useTranslation();
  const videos = usePlaylistVideoPages();
  const { run, cancel } = videos;

  // Layout effect: the spinner is set before the first paint, so the
  // "empty playlist" line never flashes.
  useLayoutEffect(() => {
    void run(playlist.playlistId);
    // Leaving drops any page still on its way.
    return () => cancel();
  }, [playlist.playlistId, run, cancel]);

  const empty =
    !videos.searching && videos.error === null && videos.results.length === 0;

  return (
    <div className="flex min-h-0 flex-col gap-2">
      <div className="flex min-w-0 items-center gap-1">
        <Button
          type="button"
          variant="ghost"
          size="icon"
          onClick={onBack}
          aria-label={t('playlist.back')}
          title={t('playlist.back')}
          className="size-10 shrink-0"
        >
          <ArrowLeft className="size-5" />
        </Button>
        <div className="min-w-0">
          <div className="truncate text-sm font-medium">{playlist.title}</div>
          <div className="truncate text-xs text-muted-foreground">
            {[
              playlist.channel,
              playlist.videoCount != null
                ? t('playlist.videoCount', { count: playlist.videoCount })
                : null,
            ]
              .filter(Boolean)
              .join(' · ')}
          </div>
        </div>
      </div>

      {empty ? (
        <div className="py-3 text-sm text-muted-foreground">{t('playlist.empty')}</div>
      ) : (
        <SearchResults
          results={videos.results}
          loading={videos.searching}
          error={videos.error === null ? null : videos.error || t('playlist.failed')}
          onPick={onPick}
          onPlay={onPlay}
          hasMore={videos.hasMore}
          loadingMore={videos.loadingMore}
          moreError={videos.moreError}
          onLoadMore={videos.loadMore}
        />
      )}
    </div>
  );
}
