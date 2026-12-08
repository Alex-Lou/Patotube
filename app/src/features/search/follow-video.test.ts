import { describe, expect, it, vi } from 'vitest';
import { followVideo } from './use-player-video';

// Minimal stand-ins: EventTarget + the media fields followVideo touches.
function fakeMedia(init: Partial<HTMLMediaElement> = {}) {
  const el = Object.assign(new EventTarget(), {
    currentTime: 0,
    paused: true,
    volume: 1,
    muted: false,
    playbackRate: 1,
    play: vi.fn(async () => {
      el.paused = false;
    }),
    pause: vi.fn(() => {
      el.paused = true;
    }),
    ...init,
  });
  return el;
}

const asVideo = (m: ReturnType<typeof fakeMedia>) => m as unknown as HTMLVideoElement;
const asAudio = (m: ReturnType<typeof fakeMedia>) => m as unknown as HTMLAudioElement;

describe('followVideo', () => {
  it('starts the sound at the picture position when the picture plays', () => {
    const video = fakeMedia();
    const audio = fakeMedia();
    followVideo(asVideo(video), asAudio(audio));
    video.currentTime = 42;
    video.paused = false;
    video.dispatchEvent(new Event('playing'));
    expect(audio.currentTime).toBe(42);
    expect(audio.play).toHaveBeenCalled();
  });

  it('pauses the sound with the picture and while the picture buffers', () => {
    const video = fakeMedia();
    const audio = fakeMedia();
    followVideo(asVideo(video), asAudio(audio));
    video.dispatchEvent(new Event('pause'));
    video.dispatchEvent(new Event('waiting'));
    expect(audio.pause).toHaveBeenCalledTimes(2);
  });

  it('re-aligns the sound after a seek and when it drifts', () => {
    const video = fakeMedia({ paused: false });
    const audio = fakeMedia({ paused: false });
    followVideo(asVideo(video), asAudio(audio));
    video.currentTime = 100;
    video.dispatchEvent(new Event('seeked'));
    expect(audio.currentTime).toBe(100);

    audio.currentTime = 100.1; // small drift: left alone
    video.currentTime = 100;
    video.dispatchEvent(new Event('timeupdate'));
    expect(audio.currentTime).toBe(100.1);

    expect(audio.playbackRate).toBe(1);

    audio.currentTime = 100.5; // medium drift: slowed down, no seek
    video.dispatchEvent(new Event('timeupdate'));
    expect(audio.currentTime).toBe(100.5);
    expect(audio.playbackRate).toBeCloseTo(0.95);

    audio.currentTime = 99.6; // behind: sped up
    video.dispatchEvent(new Event('timeupdate'));
    expect(audio.playbackRate).toBeCloseTo(1.05);

    audio.currentTime = 101.5; // past the threshold: snapped back
    video.dispatchEvent(new Event('timeupdate'));
    expect(audio.currentTime).toBe(100);
    expect(audio.playbackRate).toBe(1);
  });

  it('mirrors volume and speed, and stops following on teardown', () => {
    const video = fakeMedia();
    const audio = fakeMedia();
    const stop = followVideo(asVideo(video), asAudio(audio));
    video.volume = 0.5;
    video.muted = true;
    video.dispatchEvent(new Event('volumechange'));
    video.playbackRate = 1.5;
    video.dispatchEvent(new Event('ratechange'));
    expect(audio.volume).toBe(0.5);
    expect(audio.muted).toBe(true);
    expect(audio.playbackRate).toBe(1.5);

    stop();
    expect(audio.pause).toHaveBeenCalled();
    video.currentTime = 7;
    video.dispatchEvent(new Event('seeked'));
    expect(audio.currentTime).not.toBe(7);
  });
});
