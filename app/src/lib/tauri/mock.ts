import type {
  DownloadProgressEvent,
  DownloadStatusEvent,
  TauriApi,
  Unlisten,
} from './bindings';
import type { MediaInfo } from '@/lib/core/types';
import { detectPlatform } from '@/lib/core/platform';

const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));

export function mockTauri(): TauriApi {
  const progressHandlers = new Set<(e: DownloadProgressEvent) => void>();
  const statusHandlers = new Set<(e: DownloadStatusEvent) => void>();

  return {
    async fetchMediaInfo(url: string): Promise<MediaInfo> {
      await sleep(600);
      const p = detectPlatform(url);
      return {
        url,
        title: 'Sample title — running in browser preview',
        uploader: 'Demo channel',
        durationSec: 213,
        thumbnail: 'https://picsum.photos/seed/patotube/640/360',
        platform: p.id,
      };
    },
    async startDownload({ jobId }) {
      statusHandlers.forEach((h) => h({ jobId, status: 'downloading' }));
      for (let i = 0; i <= 100; i += 5) {
        await sleep(120);
        progressHandlers.forEach((h) =>
          h({
            jobId,
            bytesDone: i * 100_000,
            bytesTotal: 10_000_000,
            speedBps: 800_000,
            etaSec: Math.max(0, ((100 - i) * 120) / 1000),
          }),
        );
      }
      statusHandlers.forEach((h) =>
        h({ jobId, status: 'done', filePath: '/mock/downloads/sample.mp4' }),
      );
    },
    async cancelDownload() {},
    async pickFolder() {
      return '/mock/downloads';
    },
    async defaultDownloadDir() {
      return '/mock/downloads';
    },
    async openPath() {},
    async showInFolder() {},
    async listDownloads() {
      return [
        {
          name: 'Demo song.mp3',
          path: '/mock/downloads/Demo song.mp3',
          size: 4_750_941,
          mtime: Math.floor(Date.now() / 1000) - 60,
          mimeKind: 'audio',
        },
        {
          name: 'Demo clip.mp4',
          path: '/mock/downloads/Demo clip.mp4',
          size: 19_978_604,
          mtime: Math.floor(Date.now() / 1000) - 3600,
          mimeKind: 'video',
        },
      ];
    },
    async deleteDownload() {},
    async getYoutubeStreamUrl(videoId: string): Promise<string> {
      await sleep(400);
      // Public Big Buck Bunny mp4 — browser-preview placeholder so the
      // <video> tag has something playable when we're not in Tauri.
      void videoId;
      return 'https://commondatastorage.googleapis.com/gtv-videos-bucket/sample/BigBuckBunny.mp4';
    },
    async getYoutubeNativeStream(videoId: string) {
      void videoId;
      return {
        url: 'https://commondatastorage.googleapis.com/gtv-videos-bucket/sample/BigBuckBunny.mp4',
        userAgent: 'Mozilla/5.0',
      };
    },
    async getYoutubeRelayStreams(videoId: string) {
      void videoId;
      const url = 'https://commondatastorage.googleapis.com/gtv-videos-bucket/sample/BigBuckBunny.mp4';
      return { videoUrl: url, audioUrl: url };
    },
    async searchYoutube(query: string, limit: number) {
      await sleep(350);
      const q = query.trim();
      if (!q) return [];
      return Array.from({ length: Math.min(limit, 8) }, (_, i) => ({
        videoId: `mock${i.toString().padStart(2, '0')}`,
        title: `${q} — mock result #${i + 1}`,
        channel: `Mock channel ${i + 1}`,
        durationSeconds: 60 + i * 47,
        thumbnailUrl: `https://picsum.photos/seed/${q}-${i}/320/180`,
        viewCount: Math.floor(1000 * Math.pow(10, i % 5)),
        published: `${i + 1} day${i === 0 ? '' : 's'} ago`,
      }));
    },
    async searchYoutubePage(query: string, continuation: string | null) {
      await sleep(350);
      // A next page comes with its token only, like the real one.
      const q = continuation ? 'mock' : query.trim();
      if (!q) return { results: [], continuation: null };
      // Six pages of 20, token = next page number.
      const page = continuation ? Number(continuation) : 0;
      const results = Array.from({ length: 20 }, (_, i) => {
        const n = page * 20 + i;
        return {
          videoId: `mock${n.toString().padStart(3, '0')}`,
          title: `${q} — mock result #${n + 1}`,
          channel: `Mock channel ${(n % 7) + 1}`,
          durationSeconds: 60 + n * 47,
          thumbnailUrl: `https://picsum.photos/seed/${q}-${n}/320/180`,
          viewCount: Math.floor(1000 * Math.pow(10, n % 5)),
          published: `${n + 1} days ago`,
        };
      });
      return { results, continuation: page < 5 ? String(page + 1) : null };
    },
    async searchYoutubePlaylistsPage(query: string, continuation: string | null) {
      await sleep(350);
      const q = continuation ? 'mock' : query.trim();
      if (!q) return { results: [], continuation: null };
      // Three pages of 10, token = next page number.
      const page = continuation ? Number(continuation) : 0;
      const results = Array.from({ length: 10 }, (_, i) => {
        const n = page * 10 + i;
        return {
          playlistId: `PLmock${n.toString().padStart(3, '0')}`,
          title: `${q} — mock playlist #${n + 1}`,
          channel: `Mock channel ${(n % 5) + 1}`,
          videoCount: n % 6 === 5 ? null : 5 + n * 9,
          thumbnailUrl: `https://picsum.photos/seed/pl-${q}-${n}/320/180`,
        };
      });
      return { results, continuation: page < 2 ? String(page + 1) : null };
    },
    async getYoutubePlaylistPage(playlistId: string, continuation: string | null) {
      await sleep(350);
      // Two pages of 20, token = next page number.
      const page = continuation ? Number(continuation) : 0;
      const results = Array.from({ length: 20 }, (_, i) => {
        const n = page * 20 + i;
        return {
          videoId: `${playlistId}-v${n.toString().padStart(3, '0')}`,
          title: `Mock playlist video #${n + 1}`,
          channel: 'Mock channel',
          durationSeconds: 120 + n * 31,
          thumbnailUrl: `https://picsum.photos/seed/${playlistId}-${n}/320/180`,
          viewCount: null,
          published: `${n + 1} years ago`,
        };
      });
      return { results, continuation: page < 1 ? String(page + 1) : null };
    },
    async onProgress(handler) {
      progressHandlers.add(handler);
      const unlisten: Unlisten = () => progressHandlers.delete(handler) as unknown as void;
      return unlisten;
    },
    async onStatus(handler) {
      statusHandlers.add(handler);
      const unlisten: Unlisten = () => statusHandlers.delete(handler) as unknown as void;
      return unlisten;
    },
  };
}
