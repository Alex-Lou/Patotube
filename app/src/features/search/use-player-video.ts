// The one <video> of the playing track, shared by the dialog, the
// floating player and the picture-in-picture window: stream
// resolution, resume position, remount after a screen lock, native
// keep-alive, view switches and the hand-off to the native background
// player. The components only own their markup.

import { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { toast } from 'sonner';
import { getTauri, isTauri, type SearchResult, type TauriApi } from '@/lib/tauri/bindings';
import { bindMediaPlaybackNative, hasBackgroundAudio, isAndroid, logNative } from '@/lib/android/bridge';
import { handoffToBackground } from './player-handoff';
import { usePip } from './use-pip';
import { usePlayback, type VisibleMode } from './use-playback';

export type StreamState =
  | { kind: 'loading' }
  /** `audioSrc`: separate sound stream, played in sync with the <video>. */
  | { kind: 'ready'; src: string; audioSrc?: string }
  | { kind: 'error'; message: string };

/** Positions at or below this are treated as "from the start". */
const MIN_RESUME_SEC = 0.25;
const SLOW_LOADING_MS = 5000;
/** Sound further than this from the picture is snapped back (seconds). */
const MAX_AUDIO_DRIFT_SEC = 1;
/** A smaller drift past this is closed gently: the sound runs a little
 *  faster or slower until it catches up, without a seek (each seek made
 *  the sound stop and restart, an audible hiccup). */
const SOFT_AUDIO_DRIFT_SEC = 0.1;
const AUDIO_NUDGE = 0.05;

const MEDIA_ERRORS: Record<number, string> = {
  1: 'MEDIA_ERR_ABORTED',
  2: 'MEDIA_ERR_NETWORK',
  3: 'MEDIA_ERR_DECODE',
  4: 'MEDIA_ERR_SRC_NOT_SUPPORTED',
};

// In Tauri the <video> goes through the patostream:// scheme so Rust
// can replay the client User-Agent the CDN signed the URL for. Since
// December 2026 YouTube only serves picture and sound apart (VISIONOS):
// `<id>.video` feeds the <video>, `<id>.audio` a hidden <audio> kept in
// sync. In the browser preview the mock URL is already playable.
// On Android both go through the local HTTP relay instead: the WebView
// re-applies Range to custom-scheme responses, which breaks every read
// past patostream's first 2 MiB chunk.
async function buildVideoSrc(
  api: TauriApi,
  videoId: string,
  mockUrl: string,
): Promise<{ src: string; audioSrc?: string }> {
  if (!isTauri()) return { src: mockUrl };
  if (isAndroid()) {
    const { videoUrl, audioUrl } = await api.getYoutubeRelayStreams(videoId);
    return { src: videoUrl, audioSrc: audioUrl };
  }
  const { convertFileSrc } = await import('@tauri-apps/api/core');
  return {
    src: convertFileSrc(`${videoId}.video`, 'patostream'),
    audioSrc: convertFileSrc(`${videoId}.audio`, 'patostream'),
  };
}

/** Makes `audio` follow `video` (play, pause, seek, speed, volume) and
 *  re-aligns it when it drifts. Returns the teardown. */
export function followVideo(video: HTMLVideoElement, audio: HTMLAudioElement): () => void {
  const align = () => {
    const drift = audio.currentTime - video.currentTime;
    if (Math.abs(drift) > MAX_AUDIO_DRIFT_SEC) {
      audio.currentTime = video.currentTime;
      audio.playbackRate = video.playbackRate;
      return;
    }
    const nudge = Math.abs(drift) > SOFT_AUDIO_DRIFT_SEC ? (drift > 0 ? 1 - AUDIO_NUDGE : 1 + AUDIO_NUDGE) : 1;
    audio.playbackRate = video.playbackRate * nudge;
  };
  const play = () => {
    align();
    void audio.play().catch(() => { /* refused: the picture keeps going */ });
  };
  const handlers: Array<[keyof HTMLMediaElementEventMap, () => void]> = [
    ['playing', play],
    ['pause', () => audio.pause()],
    // Picture stalls for data: hold the sound so it does not run ahead.
    ['waiting', () => audio.pause()],
    ['ended', () => audio.pause()],
    ['seeked', () => {
      audio.currentTime = video.currentTime;
      if (!video.paused) play();
    }],
    ['timeupdate', () => {
      if (!video.paused && !audio.paused) align();
    }],
    ['ratechange', () => {
      audio.playbackRate = video.playbackRate;
    }],
    ['volumechange', () => {
      audio.volume = video.volume;
      audio.muted = video.muted;
    }],
  ];
  audio.volume = video.volume;
  audio.muted = video.muted;
  audio.playbackRate = video.playbackRate;
  for (const [name, fn] of handlers) video.addEventListener(name, fn);
  if (!video.paused) play();
  return () => {
    for (const [name, fn] of handlers) video.removeEventListener(name, fn);
    audio.pause();
  };
}

let mediaSeq = 0;

/** A URL of its own for each media element. The stream proxy reads
 *  only the path, so the query just keeps Chromium from tying a new
 *  element to the pipeline of a released one on the same URL. */
function elementUrl(src: string): string {
  if (!isTauri()) return src;
  mediaSeq += 1;
  return `${src}${src.includes('?') ? '&' : '?'}p=${mediaSeq}`;
}

const TRACED_EVENTS = [
  'loadstart', 'loadedmetadata', 'canplay', 'play', 'playing', 'waiting', 'stalled',
  'seeking', 'seeked', 'pause', 'ended', 'error', 'abort', 'emptied',
] as const;

/** Diagnostics: logs the element's lifecycle to logcat (PatoWeb),
 *  with the time since it was traced. Returns the teardown. */
function traceMedia(el: HTMLMediaElement, label: string): () => void {
  const t0 = performance.now();
  const ranges = (r: TimeRanges) =>
    Array.from({ length: r.length }, (_, i) => `${r.start(i).toFixed(1)}-${r.end(i).toFixed(1)}`).join(',');
  const log = (what: string) =>
    logNative(
      `${label} +${Math.round(performance.now() - t0)}ms ${what} t=${el.currentTime.toFixed(1)}` +
        ` rs=${el.readyState} ns=${el.networkState} buf=[${ranges(el.buffered)}]` +
        (el.error ? ` err=${el.error.code}:${el.error.message}` : ''),
    );
  const onEvent = (e: Event) => log(e.type);
  for (const name of TRACED_EVENTS) el.addEventListener(name, onEvent);
  log('traced');
  return () => {
    log('released');
    for (const name of TRACED_EVENTS) el.removeEventListener(name, onEvent);
  };
}

/** Stops an element's download for good. A paused element keeps
 *  buffering, so the players of earlier tracks would otherwise compete
 *  with the current one for the connection. */
function releaseMedia(el: HTMLMediaElement) {
  try {
    el.pause();
    el.removeAttribute('src');
    el.load();
  } catch {
    /* already detached */
  }
}

/** The <video> only reports a generic code: ask the stream proxy for
 *  two bytes so the error shows its real answer (status + reason). */
export async function probeProxy(src: string): Promise<string | null> {
  try {
    const res = await fetch(src, { headers: { Range: 'bytes=0-1' } });
    if (res.ok) return `proxy ${res.status} ${res.headers.get('content-type') ?? '?'}`;
    return `proxy ${res.status}: ${(await res.text()).slice(0, 200)}`;
  } catch (err) {
    return `proxy unreachable: ${errorMessage(err)}`;
  }
}

function errorMessage(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

/** The visible mode the track is shown in right now (hand-off target). */
function currentVisibleMode(): VisibleMode {
  return usePlayback.getState().mode === 'floating' ? 'floating' : 'dialog';
}

/**
 * Everything about one track's playback, shared by every view of it.
 * The <video> is created here, once per track (and per screen-lock
 * epoch), outside React's tree: the dialog, the bubble and the
 * picture-in-picture window only lend it a place on screen
 * (PlayerSurface), so switching views neither reloads nor pauses it.
 */
export function usePlayerVideo(track: SearchResult, startAt: number) {
  const { t } = useTranslation();
  const [stream, setStream] = useState<StreamState>({ kind: 'loading' });
  const [video, setVideo] = useState<HTMLVideoElement | null>(null);
  const [playing, setPlaying] = useState(false);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  // Last position reported by `timeupdate`. Survives the window right
  // after a remount where `currentTime` still reads 0.
  const lastTimeRef = useRef(startAt);
  // Pending seek/play applied once the (re)created <video> has metadata.
  const resumeRef = useRef<{ time: number; playing: boolean } | null>(
    startAt > MIN_RESUME_SEC ? { time: startAt, playing: true } : null,
  );
  // Bumped to force a fresh <video> after a screen lock: Chromium's
  // pipeline gets stuck when the WebView is suspended mid-stream
  // ("MEDIA_ERR_NETWORK pipeline error read" on the next play).
  const [epoch, setEpoch] = useState(0);

  const readPosition = (): number =>
    Math.max(videoRef.current?.currentTime ?? 0, lastTimeRef.current);

  // Never removeAttribute('src') + load(): that leaves the pipeline in
  // a zombie state that breaks the next <video> on the same URL.
  const pauseVideo = () => {
    try {
      videoRef.current?.pause();
    } catch {
      /* element already detached */
    }
  };

  // Resolve first so the Rust proxy cache is warm and a clean error
  // (age-gated, unavailable…) shows before the <video> exists.
  useEffect(() => {
    let cancelled = false;
    setStream({ kind: 'loading' });
    const t0 = performance.now();
    logNative(`resolve ${track.videoId} start`);
    (async () => {
      try {
        const api = await getTauri();
        const mockUrl = await api.getYoutubeStreamUrl(track.videoId);
        const srcs = await buildVideoSrc(api, track.videoId, mockUrl);
        logNative(`resolve ${track.videoId} ok +${Math.round(performance.now() - t0)}ms`);
        if (!cancelled) setStream({ kind: 'ready', ...srcs });
      } catch (err) {
        logNative(`resolve ${track.videoId} failed +${Math.round(performance.now() - t0)}ms: ${errorMessage(err)}`);
        if (!cancelled) setStream({ kind: 'error', message: errorMessage(err) });
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [track.videoId]);

  useEffect(() => {
    if (stream.kind !== 'loading') return;
    const id = setTimeout(() => toast.message(t('search.slowLoading')), SLOW_LOADING_MS);
    return () => clearTimeout(id);
  }, [stream.kind, t]);

  // The <video> itself: one per stream and epoch.
  const src = stream.kind === 'ready' ? stream.src : undefined;
  useEffect(() => {
    if (!src) return;
    const v = document.createElement('video');
    v.controls = true;
    v.playsInline = true;
    v.preload = 'metadata';
    v.poster = track.thumbnailUrl;
    v.setAttribute('controlsList', 'nodownload noplaybackrate');
    // With a pending resume, play() is issued after the seek instead,
    // otherwise playback races the seek and restarts at 0.
    v.autoplay = resumeRef.current === null;

    const applyResume = (final: boolean) => {
      const r = resumeRef.current;
      if (!r) return;
      try {
        if (r.time > MIN_RESUME_SEC && Math.abs(v.currentTime - r.time) > 0.5) {
          v.currentTime = r.time;
        }
        if (r.playing) void v.play().catch(() => { /* autoplay refused: controls stay usable */ });
      } catch {
        /* seek can race a half-attached element */
      } finally {
        // Some patostream:// responses only become seekable after they
        // buffer past the metadata box, so `canplay` retries the seek.
        if (final) resumeRef.current = null;
      }
    };
    const onError = () => {
      const err = v.error;
      const label = err ? (MEDIA_ERRORS[err.code] ?? `code ${err.code}`) : 'unknown';
      const message = err?.message ? `${label}: ${err.message}` : label;
      setStream({ kind: 'error', message });
      if (v.currentSrc) {
        void probeProxy(v.currentSrc).then((detail) => {
          if (detail) setStream({ kind: 'error', message: `${message} — ${detail}` });
        });
      }
    };
    const handlers: Array<[keyof HTMLMediaElementEventMap, () => void]> = [
      ['loadedmetadata', () => applyResume(false)],
      ['canplay', () => applyResume(true)],
      ['timeupdate', () => {
        lastTimeRef.current = v.currentTime;
      }],
      ['play', () => setPlaying(true)],
      ['playing', () => setPlaying(true)],
      ['pause', () => setPlaying(false)],
      ['ended', () => setPlaying(false)],
      ['error', onError],
    ];
    for (const [name, fn] of handlers) v.addEventListener(name, fn);
    const untrace = traceMedia(v, `video ${track.videoId}`);
    logNative(`video ${track.videoId} created resume=${JSON.stringify(resumeRef.current)}`);
    v.setAttribute('src', elementUrl(src));
    videoRef.current = v;
    setVideo(v);
    return () => {
      for (const [name, fn] of handlers) v.removeEventListener(name, fn);
      untrace();
      releaseMedia(v);
      v.remove();
      if (videoRef.current === v) videoRef.current = null;
      setVideo(null);
      setPlaying(false);
    };
    // The poster is fixed for the life of this player (PlayerHost keys it by track).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [src, epoch]);

  // Keeps the WebView alive while playing (foreground service + wake lock).
  useEffect(() => bindMediaPlaybackNative(video), [video]);

  // Split streams: a hidden <audio> plays the sound, slaved to the
  // <video>. Recreated with the <video> (new epoch → fresh element).
  const audioSrc = stream.kind === 'ready' ? stream.audioSrc : undefined;
  useEffect(() => {
    if (!audioSrc || !video) return;
    const audio = new Audio();
    audio.preload = 'auto';
    const untrace = traceMedia(audio, `audio ${track.videoId}`);
    audio.src = elementUrl(audioSrc);
    const stopFollowing = followVideo(video, audio);
    return () => {
      untrace();
      stopFollowing();
      releaseMedia(audio);
    };
  }, [audioSrc, video, track.videoId]);

  // Android: fresh <video> when the app comes back (screen-lock cure)
  // — only for a stopped one: a playing <video> (kept alive, or shown
  // in picture-in-picture) is not stuck, and a remount would cut it.
  useEffect(() => {
    if (!isAndroid()) return;
    const onVisible = () => {
      if (document.visibilityState !== 'visible' || usePip.getState().inPip) return;
      const v = videoRef.current;
      if (!v || !v.paused) return;
      if (v.readyState > 0) resumeRef.current = { time: v.currentTime, playing: false };
      setEpoch((e) => e + 1);
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => document.removeEventListener('visibilitychange', onVisible);
  }, []);

  // Android: app backgrounded while playing → native player takes over,
  // and PlayerHost brings this mode back when the app returns. The
  // WebView keeps playing (MainActivity keep-alive) until the native
  // stream is resolved; coming back before that abandons the hand-off.
  useEffect(() => {
    if (!hasBackgroundAudio()) return;
    let attempt = 0;
    // Hand-off failure, shown once the user is back (a toast raised
    // while the app is hidden would expire unseen).
    let failure: string | null = null;
    const onVisibility = () => {
      if (document.visibilityState !== 'hidden') {
        attempt++;
        if (failure) {
          toast.error(t('search.backgroundAudioFailed'), { description: failure });
          failure = null;
        }
        return;
      }
      const v = videoRef.current;
      if (!v || v.paused) return;
      const mine = ++attempt;
      // In picture-in-picture the <video> keeps playing on screen.
      const stillWanted = () =>
        mine === attempt && document.visibilityState === 'hidden' && !usePip.getState().inPip;
      const handoff = () => handoffToBackground(track, readPosition, stillWanted);
      // One retry: a fast back-and-forth can make the first resolve fail.
      handoff()
        .catch(() => (stillWanted() ? handoff() : false))
        .then((started) => {
          if (!started) return;
          pauseVideo();
          usePlayback.getState().toBackground(currentVisibleMode());
        })
        .catch((err) => {
          // The WebView keeps playing on its own (keep-alive), but
          // without the native controls: tell the user why.
          if (stillWanted()) failure = errorMessage(err);
        });
    };
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      attempt++;
      document.removeEventListener('visibilitychange', onVisibility);
    };
    // track is fixed for the life of this player (PlayerHost keys it).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  /** Explicit "Listen in background" button. */
  const goBackground = async () => {
    try {
      const started = await handoffToBackground(track, readPosition);
      if (!started) return;
      pauseVideo();
      usePlayback.getState().toBackground(null);
    } catch (err) {
      toast.error(t('search.backgroundAudioFailed'), { description: errorMessage(err) });
    }
  };

  /** Show the track in the other visible player: same <video>, no cut. */
  const switchTo = (target: VisibleMode) => usePlayback.getState().show(target);

  const togglePlay = useCallback(() => {
    const v = videoRef.current;
    if (!v) return;
    if (v.paused) void v.play().catch(() => { /* refused: controls stay usable */ });
    else v.pause();
  }, []);

  return { stream, video, playing, goBackground, switchTo, togglePlay };
}

export type PlayerVideo = ReturnType<typeof usePlayerVideo>;
