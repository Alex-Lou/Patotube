// App-level mount point of the YouTube player. Renders the one visible
// player the playback mode asks for, and brings an automatically
// backgrounded track back into view when the app returns.

import { useEffect } from 'react';
import type { SearchResult } from '@/lib/tauri/bindings';
import {
  backgroundPositionMsNative,
  hasBackgroundAudio,
  setPipStateNative,
  stopBackgroundAudioNative,
} from '@/lib/android/bridge';
import { useSettings } from '@/lib/core/settings';
import { BackgroundBar } from './background-bar';
import { FloatingPlayer } from './floating-player';
import { PlayerSurface } from './player-surface';
import { SearchPlayerDialog } from './search-player-dialog';
import { usePip } from './use-pip';
import { usePlayback, type VisibleMode } from './use-playback';
import { usePlayerVideo } from './use-player-video';

/** Registered before App's intent drain (child effects run first), so
 *  a notification "App" / "Floating" tap that arrives on the same
 *  visibilitychange still wins: its `open()` supersedes this switch. */
function useReturnFromBackground(): void {
  useEffect(() => {
    if (!hasBackgroundAudio()) return;
    const onVisible = () => {
      if (document.visibilityState !== 'visible') return;
      const { mode, returnTo, switchTo } = usePlayback.getState();
      if (mode !== 'background' || !returnTo) return;
      const positionMs = backgroundPositionMsNative();
      // Native session already over (Stop, end of track, notification action).
      if (positionMs === null) return;
      stopBackgroundAudioNative();
      switchTo(returnTo, positionMs / 1000);
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => document.removeEventListener('visibilitychange', onVisible);
  }, []);
}

interface TrackPlayerProps {
  track: SearchResult;
  startAt: number;
  mode: VisibleMode;
}

/** One track's playback. Owns the single <video> and hands it to the
 *  view the mode asks for: full player, bubble, or the whole
 *  picture-in-picture window. */
function TrackPlayer({ track, startAt, mode }: TrackPlayerProps) {
  const player = usePlayerVideo(track, startAt);
  const { video, playing, togglePlay } = player;
  const inPip = usePip((s) => s.inPip);
  const floatingOverApps = useSettings((s) => s.floatingOverApps);

  // A video playing (full player or bubble) + option on: Home / Recents
  // opens picture-in-picture instead of cutting the video.
  useEffect(() => {
    setPipStateNative(floatingOverApps && playing, playing);
  }, [floatingOverApps, playing]);
  useEffect(() => () => setPipStateNative(false, false), []);

  // Play/pause button of the PiP window.
  useEffect(() => {
    window.__patotubePipToggle = togglePlay;
    return () => {
      if (window.__patotubePipToggle === togglePlay) delete window.__patotubePipToggle;
    };
  }, [togglePlay]);

  // The picture-in-picture window's close button ends the playback
  // (otherwise the sound would go on with nothing on screen).
  const close = usePlayback((s) => s.close);
  useEffect(() => {
    window.__patotubeOnPipClosed = close;
    return () => {
      if (window.__patotubeOnPipClosed === close) delete window.__patotubeOnPipClosed;
    };
  }, [close]);

  // Entering PiP never pauses: the window opens on a playing video.
  useEffect(() => {
    if (inPip && video?.paused) void video.play().catch(() => { /* refused: PiP button stays usable */ });
  }, [inPip, video]);

  if (inPip) {
    return (
      <PlayerSurface
        video={video}
        className="fixed inset-0 z-[1000] bg-black"
        videoClassName="block size-full bg-black object-contain"
      />
    );
  }
  if (mode === 'dialog') return <SearchPlayerDialog track={track} player={player} />;
  return <FloatingPlayer track={track} player={player} />;
}

export function PlayerHost() {
  const mode = usePlayback((s) => s.mode);
  const track = usePlayback((s) => s.track);
  const startAt = usePlayback((s) => s.startAt);
  useReturnFromBackground();

  if (!track) return null;
  if (mode === 'background') return <BackgroundBar track={track} />;
  if (mode === 'idle') return null;
  // A new track or position means a fresh player (clean <video> + seek).
  // Dialog ↔ bubble keeps the same one: no reload, no pause.
  const key = `${track.videoId}@${startAt}`;
  return <TrackPlayer key={key} track={track} startAt={startAt} mode={mode} />;
}
