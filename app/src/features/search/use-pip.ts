// Whether the app currently shows as an Android picture-in-picture
// window. Set by MainActivity through window.__patotubeOnPip (wired in
// App.tsx); read by the floating player (full-window video) and the
// background hand-off (no hand-off while the PiP window plays).

import { create } from 'zustand';

export const usePip = create<{ inPip: boolean }>(() => ({ inPip: false }));
