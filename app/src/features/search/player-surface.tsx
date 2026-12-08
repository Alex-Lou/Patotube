// Lends the shared <video> (usePlayerVideo) a place on screen. Moving
// it between surfaces in one commit neither reloads nor pauses it: a
// media element only pauses if it is still out of the document after
// the current task.

import { useLayoutEffect, useRef } from 'react';

interface PlayerSurfaceProps {
  video: HTMLVideoElement | null;
  /** Box the video sits in. */
  className?: string;
  /** Applied to the <video> itself. */
  videoClassName: string;
}

export function PlayerSurface({ video, className, videoClassName }: PlayerSurfaceProps) {
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const host = ref.current;
    if (!host || !video) return;
    video.className = videoClassName;
    host.appendChild(video);
    // No removal on unmount: the next surface takes it over, or the
    // hook removes it when the track ends.
  }, [video, videoClassName]);
  return <div ref={ref} className={className} />;
}
