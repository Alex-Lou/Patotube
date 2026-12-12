import {
  getTauri,
  type PlaylistResult,
  type SearchResult,
} from '@/lib/tauri/bindings';
import { MAX_LIST_ITEMS, mergeByKey, usePagedList, type FetchPage } from './use-paged-list';

/** Hard ceiling on results kept in memory for one search. */
export const MAX_SEARCH_RESULTS = MAX_LIST_ITEMS;

const videoKey = (r: SearchResult) => r.videoId;
const playlistKey = (p: PlaylistResult) => p.playlistId;

/**
 * Appends `incoming` to `current`, skipping videos already listed and
 * never going past `cap`.
 */
export function mergeResults(
  current: SearchResult[],
  incoming: SearchResult[],
  cap: number = MAX_SEARCH_RESULTS,
): SearchResult[] {
  return mergeByKey(current, incoming, videoKey, cap);
}

const fetchVideos: FetchPage<SearchResult> = async (query, token) =>
  (await getTauri()).searchYoutubePage(query, token);

const fetchPlaylists: FetchPage<PlaylistResult> = async (query, token) =>
  (await getTauri()).searchYoutubePlaylistsPage(query, token);

const fetchPlaylistVideos: FetchPage<SearchResult> = async (playlistId, token) =>
  (await getTauri()).getYoutubePlaylistPage(playlistId, token);

/** A YouTube video search fetched page by page. */
export function useSearchPages() {
  return usePagedList(fetchVideos, videoKey);
}

/** A YouTube playlist search fetched page by page. */
export function usePlaylistSearchPages() {
  return usePagedList(fetchPlaylists, playlistKey);
}

/** The videos of one playlist, page by page: `run(playlistId)`. */
export function usePlaylistVideoPages() {
  return usePagedList(fetchPlaylistVideos, videoKey);
}
