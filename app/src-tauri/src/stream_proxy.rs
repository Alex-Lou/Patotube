// Custom URI scheme `patostream://` that proxies YouTube CDN
// playback so the in-app preview <video> tag never talks to
// googlevideo.com directly. Two problems this solves:
//
//   1. User-Agent matching. The CDN signs URLs against the client
//      profile that resolved them (ANDROID_VR, IOS, …). A WebView2
//      UA hitting an ANDROID_VR URL gets 403. The proxy replays
//      the original UA.
//
//   2. CORS. The WebView treats `https://googlevideo.com` as a
//      cross-origin resource. A custom URI scheme served by Tauri
//      is same-origin from the frontend's point of view.
//
// Frontend builds URLs as `patostream://localhost/<video_id>`
// (Linux/macOS) or `https://patostream.localhost/<video_id>`
// (Windows). `convertFileSrc` in @tauri-apps/api/core handles the
// platform branch automatically.
//
// `<video_id>` alone serves the combined MP4. `<video_id>.video` and
// `<video_id>.audio` serve the picture and the sound of the split
// streams (VISIONOS), which the preview plays side by side: since
// December 2026 the CDN refuses the combined MP4 of the other clients.

use std::time::{Duration, Instant};

use dashmap::DashMap;
use once_cell::sync::Lazy;
use tauri::http::{header, Method, Request, Response, StatusCode};

use crate::youtube_kernel::stream_url::{
    resolve, resolve_adaptive, ResolvedAdaptive, ResolvedStream,
};

// CDN URLs are valid for ~6h. We keep them well below to avoid
// serving a stale signature on the edge of expiry.
const CACHE_TTL: Duration = Duration::from_secs(60 * 60 * 4);

/// Maximum number of bytes returned per Range response. Without a cap
/// the Android WebView issues `Range: bytes=0-` (open-ended), googlevideo
/// streams the entire file, and `resp.bytes().await` buffers it ALL in
/// RAM → `java.lang.OutOfMemoryError: Failed to allocate a 286715944
/// byte allocation` (caught on a real device).
///
/// The cap MUST exceed the MP4 `moov` atom (the index the player needs
/// before it can start), or the WebView receives a truncated index and
/// stalls. A 3 h 360p video (Kaamelott Livre II, 382 MB) carries a
/// 4.78 MB moov — bigger than the old 4 MiB cap, which is exactly why
/// long videos failed to start while short ones (small moov) played.
/// 24 MiB swallows the moov of even an ~8 h video in a single chunk yet
/// stays ~12× below the OOM threshold.
const MAX_CHUNK_BYTES: u64 = 24 * 1024 * 1024;

/// Cap for the split picture / sound streams. Their index is tiny (no
/// big `moov`), and googlevideo throttles adaptive streams to about
/// real-time speed when a request asks for more than ~10 MB (yt-dlp
/// fetches them in 10 MiB chunks for that reason). Each response is
/// buffered whole before the WebView gets a byte, so a small chunk is
/// also what makes playback start fast.
pub(crate) const ADAPTIVE_CHUNK_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone)]
struct CacheEntry {
    stream: ResolvedStream,
    inserted: Instant,
}

static CACHE: Lazy<DashMap<String, CacheEntry>> = Lazy::new(DashMap::new);

#[derive(Clone)]
struct AdaptiveEntry {
    stream: ResolvedAdaptive,
    inserted: Instant,
}

/// Split picture + sound, one entry per video: the <video> and the
/// <audio> of one preview share a single player-API call.
/// Diagnostics: numbers each proxied request in the logcat lines.
static REQ_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

static ADAPTIVE_CACHE: Lazy<DashMap<String, AdaptiveEntry>> = Lazy::new(DashMap::new);

/// Which stream of a video a patostream request wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamKind {
    Combined,
    Video,
    Audio,
}

// Shared HTTP client — connection pooling + DNS cache survive
// across the chatty Range requests a <video> tag fires.
pub(crate) static HTTP_CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .pool_idle_timeout(Duration::from_secs(30))
        .pool_max_idle_per_host(8)
        // Idle timeout, not a total one: a 24 MiB chunk takes longer
        // than 20 s below ~1.2 MB/s, which is a slow link, not a
        // dead one. A stalled read still fails after 20 s.
        .read_timeout(Duration::from_secs(20))
        .connect_timeout(Duration::from_secs(8))
        .build()
        .expect("http client")
});

pub async fn handle(request: Request<Vec<u8>>) -> Response<Vec<u8>> {
    if request.method() == Method::OPTIONS {
        return cors_preflight();
    }

    let (video_id, kind) = match extract_target(&request) {
        Some(t) => t,
        None => return error(StatusCode::BAD_REQUEST, "missing video id"),
    };

    let range_header: Option<String> = request
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(String::from);

    // Clamp the upstream Range so each response stays ≤ MAX_CHUNK_BYTES
    // — see the const docs for the OOM rationale.
    let cap = match kind {
        StreamKind::Combined => MAX_CHUNK_BYTES,
        StreamKind::Video | StreamKind::Audio => ADAPTIVE_CHUNK_BYTES,
    };
    let clamped_range = clamp_range(range_header.as_deref(), cap);
    let req_id = REQ_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let started = Instant::now();
    crate::diag::log(&format!(
        "#{req_id} {video_id} {kind:?} in={} out={clamped_range}",
        range_header.as_deref().unwrap_or("-")
    ));

    // Try up to twice: first with whatever's cached, then force a
    // fresh resolve if the upstream fails (transient drop, expired
    // signed URL, googlevideo rotated the host, etc.). This is what
    // a <video> tag bouncing in and out of PiP / background trips
    // most often — keeps the pipeline error message off the screen.
    let mut last_error: String = String::from("unreached");
    for attempt in 0..2 {
        if attempt == 1 {
            // Drop the cache so get_or_resolve goes back to the
            // YouTube player API for a fresh signed URL.
            match kind {
                StreamKind::Combined => {
                    CACHE.remove(&video_id);
                }
                StreamKind::Video | StreamKind::Audio => {
                    ADAPTIVE_CACHE.remove(&video_id);
                }
            }
        }

        let (url, user_agent) = match upstream_for(&video_id, kind).await {
            Ok(u) => u,
            Err(e) => {
                last_error = format!("resolve: {e}");
                crate::diag::log(&format!("#{req_id} attempt {attempt} {last_error}"));
                continue;
            }
        };

        let req = HTTP_CLIENT
            .get(&url)
            .header(header::USER_AGENT, &user_agent)
            .header(header::RANGE, &clamped_range);

        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                last_error = format!("upstream: {e}");
                crate::diag::log(&format!(
                    "#{req_id} attempt {attempt} {last_error} +{}ms",
                    started.elapsed().as_millis()
                ));
                continue;
            }
        };

        let status = resp.status();
        crate::diag::log(&format!(
            "#{req_id} attempt {attempt} status {status} +{}ms",
            started.elapsed().as_millis()
        ));
        // 403 / 410 / 5xx from googlevideo typically mean the URL
        // expired or the CDN node rotated. Re-resolve and retry.
        if status == StatusCode::FORBIDDEN
            || status == StatusCode::GONE
            || status.is_server_error()
        {
            last_error = format!("upstream status {status}");
            continue;
        }

        let mut builder = Response::builder().status(status.as_u16());
        for (k, v) in resp.headers() {
            let name = k.as_str().to_ascii_lowercase();
            if matches!(
                name.as_str(),
                "content-type"
                    | "content-length"
                    | "content-range"
                    | "accept-ranges"
                    | "last-modified"
                    | "etag"
                    | "cache-control"
            ) {
                builder = builder.header(k.clone(), v.clone());
            }
        }
        builder = builder.header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*");
        builder = builder.header(header::ACCESS_CONTROL_ALLOW_HEADERS, "Range");

        let body = match resp.bytes().await {
            Ok(b) => b.to_vec(),
            Err(e) => {
                last_error = format!("body: {e}");
                crate::diag::log(&format!(
                    "#{req_id} attempt {attempt} {last_error} +{}ms",
                    started.elapsed().as_millis()
                ));
                continue;
            }
        };
        crate::diag::log(&format!(
            "#{req_id} done {} bytes +{}ms",
            body.len(),
            started.elapsed().as_millis()
        ));

        return builder
            .body(body)
            .unwrap_or_else(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "build response"));
    }

    crate::diag::log(&format!("#{req_id} failed: {last_error}"));
    error(StatusCode::BAD_GATEWAY, &last_error)
}

/// Parse `Range: bytes=START-END?` and rewrite the upper bound so the
/// upstream returns at most `cap` bytes. Always emits a closed range so
/// googlevideo replies with `206 Partial Content` instead of streaming
/// everything.
fn clamp_range(incoming: Option<&str>, cap: u64) -> String {
    let default_chunk = format!("bytes=0-{}", cap - 1);
    let Some(raw) = incoming else { return default_chunk };
    let Some(spec) = raw.strip_prefix("bytes=") else { return default_chunk };
    // Only the first range is honoured (multi-range responses are
    // exotic and the WebView never asks for them).
    let first = spec.split(',').next().unwrap_or("");
    let mut parts = first.splitn(2, '-');
    let start: u64 = parts.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let max_end = start.saturating_add(cap).saturating_sub(1);
    let requested_end: Option<u64> = parts
        .next()
        .and_then(|s| {
            let t = s.trim();
            if t.is_empty() { None } else { t.parse().ok() }
        });
    let end = match requested_end {
        Some(e) => std::cmp::min(e, max_end),
        None => max_end,
    };
    format!("bytes={start}-{end}")
}

fn extract_target(request: &Request<Vec<u8>>) -> Option<(String, StreamKind)> {
    let last = request.uri().path().trim_matches('/').split('/').last()?;
    parse_target(last)
}

/// `<id>` → combined, `<id>.video` → picture, `<id>.audio` → sound.
fn parse_target(segment: &str) -> Option<(String, StreamKind)> {
    let (id, kind) = match segment.split_once('.') {
        None => (segment, StreamKind::Combined),
        Some((id, "video")) => (id, StreamKind::Video),
        Some((id, "audio")) => (id, StreamKind::Audio),
        Some(_) => return None,
    };
    is_valid_video_id(id).then(|| (id.to_string(), kind))
}

/// Signed CDN URL + the User-Agent to replay for it.
async fn upstream_for(video_id: &str, kind: StreamKind) -> Result<(String, String), String> {
    match kind {
        StreamKind::Combined => {
            let s = get_or_resolve(video_id).await?;
            Ok((s.url, s.user_agent))
        }
        StreamKind::Video => {
            let s = get_or_resolve_adaptive(video_id).await?;
            Ok((s.video_url, s.user_agent))
        }
        StreamKind::Audio => {
            let s = get_or_resolve_adaptive(video_id).await?;
            Ok((s.audio_url, s.user_agent))
        }
    }
}

/// Resolves (and caches) the preview's split streams before the
/// <video> mounts, so a clean error shows first and the proxy requests
/// that follow reuse this player-API call. Returns the picture URL.
pub async fn warm_adaptive(video_id: &str) -> Result<String, String> {
    Ok(get_or_resolve_adaptive(video_id).await?.video_url)
}

/// Android preview: local relay URLs for the picture and the sound.
/// The WebView applies a request's Range to whatever stream a custom
/// scheme returns, so patostream's 206 slices get cut a second time and
/// everything past the first chunk reads as empty. The relay is real
/// HTTP and answers ranges like a server.
pub async fn relay_adaptive(video_id: &str) -> Result<(String, String), String> {
    if !is_valid_video_id(video_id) {
        return Err("invalid video id".into());
    }
    let s = get_or_resolve_adaptive(video_id).await?;
    let video = crate::local_relay::register(s.video_url, s.user_agent.clone()).await?;
    let audio = crate::local_relay::register(s.audio_url, s.user_agent).await?;
    Ok((video, audio))
}

async fn get_or_resolve_adaptive(video_id: &str) -> Result<ResolvedAdaptive, String> {
    if let Some(entry) = ADAPTIVE_CACHE.get(video_id) {
        if entry.inserted.elapsed() < CACHE_TTL {
            return Ok(entry.stream.clone());
        }
    }
    let stream = resolve_adaptive(video_id).await?;
    ADAPTIVE_CACHE.insert(
        video_id.to_string(),
        AdaptiveEntry {
            stream: stream.clone(),
            inserted: Instant::now(),
        },
    );
    Ok(stream)
}

/// YouTube ids are exactly 11 chars of `[A-Za-z0-9_-]`. Anything else
/// is refused before it reaches the resolver or the cache.
fn is_valid_video_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

async fn get_or_resolve(video_id: &str) -> Result<ResolvedStream, String> {
    if let Some(entry) = CACHE.get(video_id) {
        if entry.inserted.elapsed() < CACHE_TTL {
            return Ok(entry.stream.clone());
        }
    }
    let stream = resolve(video_id).await?;
    CACHE.insert(
        video_id.to_string(),
        CacheEntry {
            stream: stream.clone(),
            inserted: Instant::now(),
        },
    );
    Ok(stream)
}

fn error(status: StatusCode, msg: &str) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(msg.as_bytes().to_vec())
        .expect("build error response")
}

fn cors_preflight() -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::NO_CONTENT)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, HEAD, OPTIONS")
        .header(header::ACCESS_CONTROL_ALLOW_HEADERS, "Range")
        .body(Vec::new())
        .expect("build preflight")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_id_validation() {
        assert!(is_valid_video_id("dQw4w9WgXcQ"));
        assert!(is_valid_video_id("a-b_c123456"));
        assert!(!is_valid_video_id(""));
        assert!(!is_valid_video_id("short"));
        assert!(!is_valid_video_id("dQw4w9WgXcQx"));
        assert!(!is_valid_video_id("../../etc/p"));
    }

    #[test]
    fn parse_target_reads_stream_kind() {
        assert_eq!(
            parse_target("dQw4w9WgXcQ"),
            Some(("dQw4w9WgXcQ".into(), StreamKind::Combined))
        );
        assert_eq!(
            parse_target("dQw4w9WgXcQ.video"),
            Some(("dQw4w9WgXcQ".into(), StreamKind::Video))
        );
        assert_eq!(
            parse_target("dQw4w9WgXcQ.audio"),
            Some(("dQw4w9WgXcQ".into(), StreamKind::Audio))
        );
        assert_eq!(parse_target("dQw4w9WgXcQ.mp3"), None);
        assert_eq!(parse_target("short.video"), None);
        assert_eq!(parse_target("../../etc/p"), None);
    }

    #[test]
    fn clamp_range_defaults_to_first_chunk() {
        let expected = format!("bytes=0-{}", MAX_CHUNK_BYTES - 1);
        assert_eq!(clamp_range(None, MAX_CHUNK_BYTES), expected);
        assert_eq!(clamp_range(Some("garbage"), MAX_CHUNK_BYTES), expected);
    }

    #[test]
    fn clamp_range_caps_open_and_oversized_ranges() {
        let end = 100 + MAX_CHUNK_BYTES - 1;
        assert_eq!(clamp_range(Some("bytes=100-"), MAX_CHUNK_BYTES), format!("bytes=100-{end}"));
        assert_eq!(
            clamp_range(Some(&format!("bytes=100-{}", end + 999)), MAX_CHUNK_BYTES),
            format!("bytes=100-{end}")
        );
    }

    #[test]
    fn adaptive_streams_get_small_chunks() {
        let end = ADAPTIVE_CHUNK_BYTES - 1;
        assert_eq!(clamp_range(Some("bytes=0-"), ADAPTIVE_CHUNK_BYTES), format!("bytes=0-{end}"));
        assert!(ADAPTIVE_CHUNK_BYTES < 10 * 1024 * 1024, "stay under the throttle threshold");
    }

    #[test]
    fn clamp_range_keeps_small_ranges_and_first_of_multi() {
        assert_eq!(clamp_range(Some("bytes=10-20"), MAX_CHUNK_BYTES), "bytes=10-20");
        assert_eq!(clamp_range(Some("bytes=10-20,30-40"), MAX_CHUNK_BYTES), "bytes=10-20");
    }
}
