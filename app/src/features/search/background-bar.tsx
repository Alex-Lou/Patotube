// In-app mini bar while the native background player plays and the
// user is inside the app: title, play/pause, back to the video, stop.

import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Pause, Play, Maximize2, X } from 'lucide-react';
import type { SearchResult } from '@/lib/tauri/bindings';
import {
  backgroundPositionMsNative,
  endBackgroundAudioNative,
  isBackgroundPlayingNative,
  logNative,
  stopBackgroundAudioNative,
  toggleBackgroundAudioNative,
} from '@/lib/android/bridge';
import { usePlayback } from './use-playback';

const POLL_MS = 1000;

interface NativeState {
  positionMs: number | null;
  playing: boolean;
}

function readNative(): NativeState {
  return { positionMs: backgroundPositionMsNative(), playing: isBackgroundPlayingNative() };
}

export function BackgroundBar({ track }: { track: SearchResult }) {
  const { t } = useTranslation();
  const [state, setState] = useState(readNative);

  // The native player has no push channel to the page: poll it.
  useEffect(() => {
    const id = setInterval(() => setState(readNative()), POLL_MS);
    return () => clearInterval(id);
  }, []);

  // Session not started yet, or already ended (notification Stop, end of track).
  if (state.positionMs === null) return null;

  const toggle = () => {
    toggleBackgroundAudioNative();
    setState((s) => ({ ...s, playing: !s.playing }));
  };
  const backToVideo = () => {
    const positionMs = backgroundPositionMsNative() ?? state.positionMs ?? 0;
    const { returnTo, switchTo } = usePlayback.getState();
    logNative(`backToVideo ${returnTo ?? 'dialog'} at ${positionMs}ms`);
    stopBackgroundAudioNative();
    switchTo(returnTo ?? 'dialog', positionMs / 1000);
  };
  const stop = () => {
    endBackgroundAudioNative();
    usePlayback.getState().close();
  };

  const button = 'grid place-items-center size-9 shrink-0 rounded-full hover:bg-white/15';
  return (
    <div className="fixed inset-x-2 bottom-[max(env(safe-area-inset-bottom),0.5rem)] z-[100] flex items-center gap-1 rounded-xl border border-border/60 bg-black/90 py-1 pl-3 pr-1 text-white shadow-2xl">
      <div className="min-w-0 flex-1">
        <p className="truncate text-sm leading-tight">{track.title}</p>
        <p className="text-[11px] leading-tight text-white/60">{t('search.backgroundPlaying')}</p>
      </div>
      <button
        type="button"
        onClick={toggle}
        aria-label={state.playing ? t('search.pause') : t('search.play')}
        title={state.playing ? t('search.pause') : t('search.play')}
        className={button}
      >
        {state.playing ? <Pause className="size-4" /> : <Play className="size-4" />}
      </button>
      <button
        type="button"
        onClick={backToVideo}
        aria-label={t('search.backToVideo')}
        title={t('search.backToVideo')}
        className={button}
      >
        <Maximize2 className="size-4" />
      </button>
      <button
        type="button"
        onClick={stop}
        aria-label={t('search.stopPlayback')}
        title={t('search.stopPlayback')}
        className={button}
      >
        <X className="size-4" />
      </button>
    </div>
  );
}
