// Streaming GET against YouTube CDN with multi-UA retry.
// Different CDN nodes happen to 403 on different UAs even within a
// single video, so we cycle through every known UA before giving up.

use std::path::PathBuf;
use std::time::Instant;

use futures_util::StreamExt;
use tauri::AppHandle;
use tokio::fs::File;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

use super::clients::ALL_CLIENTS;
use super::player_api::http_client;
use crate::events::{emit_progress, ProgressPayload};

const PROGRESS_THROTTLE_MS: u128 = 200;

pub async fn download_stream(
    app: &AppHandle,
    job_id: &str,
    url: &str,
    candidates: &[PathBuf],
    declared_total: Option<u64>,
    primary_user_agent: &str,
) -> Result<PathBuf, String> {
    let mut uas: Vec<&str> = vec![primary_user_agent];
    for c in ALL_CLIENTS {
        if c.user_agent != primary_user_agent {
            uas.push(c.user_agent);
        }
    }

    let mut last_err: Option<String> = None;
    for (i, ua) in uas.iter().enumerate() {
        match try_download_once(app, job_id, url, candidates, declared_total, ua).await {
            Ok(path) => return Ok(path),
            Err(e) => {
                let recoverable = e.contains("403") || e.contains("CDN");
                if i + 1 < uas.len() && recoverable {
                    last_err = Some(e);
                    continue;
                }
                return Err(e);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| "All download attempts failed.".into()))
}

/// How many times we'll re-open the byte range and keep going after the
/// CDN drops the connection mid-transfer. googlevideo routinely throttles
/// and severs long downloads (a 3-4 h video is hundreds of MB), which
/// surfaced to the user as "stream interrupted: error decoding response
/// body". Each resume continues from the exact byte we'd written, so the
/// file is never corrupted and no bytes are duplicated.
const MAX_RESUMES: u32 = 12;

/// Bytes asked per request. googlevideo throttles adaptive (split
/// picture / sound) streams to about real-time speed when one request
/// covers more than ~10 MB; yt-dlp downloads them in 10 MiB chunks.
const CHUNK_BYTES: u64 = 10 * 1024 * 1024;

/// Closed range for the next chunk: `bytes=START-END`, END inclusive.
fn chunk_range(start: u64) -> (String, u64) {
    let end = start + CHUNK_BYTES - 1;
    (format!("bytes={start}-{end}"), end)
}

async fn try_download_once(
    app: &AppHandle,
    job_id: &str,
    url: &str,
    candidates: &[PathBuf],
    declared_total: Option<u64>,
    user_agent: &str,
) -> Result<PathBuf, String> {
    let http = http_client(user_agent)?;
    let (mut file, out_path) = open_first_writable(candidates).await?;

    let mut bytes_done: u64 = 0;
    let mut bytes_total: Option<u64> = declared_total;
    let mut resumes: u32 = 0;
    let mut last_emit = Instant::now();
    let started = Instant::now();

    loop {
        // Next chunk, from exactly where we stopped (also after a drop).
        let (range, chunk_end) = chunk_range(bytes_done);
        let response = http
            .get(url)
            .header("Range", &range)
            .header("Accept", "*/*")
            .header("Accept-Language", "en-US,en;q=0.9")
            .header("Origin", "https://www.youtube.com")
            .header("Referer", "https://www.youtube.com/")
            .send()
            .await
            .map_err(|e| format!("CDN connection error: {e}"))?;

        let status = response.status();
        // Unknown total and the file ended exactly on a chunk boundary.
        if status.as_u16() == 416 && bytes_done > 0 && bytes_total.is_none() {
            break;
        }
        if !(status.is_success() || status.as_u16() == 206) {
            return Err(format!("CDN returned status {status}"));
        }
        // A resume answered with the whole file (200, Range ignored)
        // must not be appended after the bytes already written: start
        // the file over instead of corrupting it.
        if restarts_from_scratch(bytes_done, status.as_u16()) {
            file.set_len(0).await.map_err(|e| format!("disk truncate error: {e}"))?;
            file.seek(std::io::SeekFrom::Start(0))
                .await
                .map_err(|e| format!("disk seek error: {e}"))?;
            bytes_done = 0;
        }

        // Establish the true total once, from Content-Range (`bytes a-b/TOTAL`)
        // which is authoritative even on a partial response; fall back to the
        // first response's Content-Length, then to the caller's declared total.
        if bytes_total.is_none() || bytes_done == 0 {
            bytes_total = total_from_response(&response).or(bytes_total);
        }

        let mut stream = response.bytes_stream();
        let mut interrupted = false;

        loop {
            match stream.next().await {
                Some(Ok(chunk)) => {
                    file.write_all(&chunk)
                        .await
                        .map_err(|e| format!("disk write error: {e}"))?;
                    bytes_done += chunk.len() as u64;

                    if last_emit.elapsed().as_millis() >= PROGRESS_THROTTLE_MS {
                        let elapsed = started.elapsed().as_secs_f64().max(0.001);
                        let speed = bytes_done as f64 / elapsed;
                        let eta = bytes_total
                            .filter(|&t| t > bytes_done && speed > 0.0)
                            .map(|t| (t - bytes_done) as f64 / speed);
                        emit_progress(
                            app,
                            ProgressPayload {
                                job_id: job_id.to_string(),
                                bytes_done,
                                bytes_total,
                                speed_bps: Some(speed),
                                eta_sec: eta,
                            },
                        );
                        last_emit = Instant::now();
                    }
                }
                Some(Err(e)) => {
                    // Connection severed mid-stream — resume below.
                    if resumes >= MAX_RESUMES {
                        return Err(format!(
                            "stream interrupted after {resumes} resumes: {e}"
                        ));
                    }
                    interrupted = true;
                    break;
                }
                None => break, // clean end of this response body
            }
        }

        if interrupted {
            resumes += 1;
            continue;
        }

        // Clean close. A whole chunk received → ask for the next one.
        // Short of it while the total is not reached → the CDN closed
        // early: resume (counted). Otherwise we're done.
        match bytes_total {
            Some(total) if bytes_done >= total => break,
            // Full chunk: more may follow (also when the total is unknown).
            _ if bytes_done == chunk_end + 1 => continue,
            Some(total) => {
                if resumes >= MAX_RESUMES {
                    return Err(format!(
                        "download ended early at {bytes_done}/{total} bytes after {resumes} resumes"
                    ));
                }
                resumes += 1;
                continue;
            }
            _ => break,
        }
    }

    file.flush()
        .await
        .map_err(|e| format!("disk flush error: {e}"))?;
    Ok(out_path)
}

/// Pull the authoritative total size from a (possibly partial) CDN
/// response: `Content-Range: bytes 0-1023/1234567` → 1234567. Falls back
/// to Content-Length, which only equals the total on a non-range/`bytes=0-`
/// first response.
fn total_from_response(resp: &reqwest::Response) -> Option<u64> {
    if let Some(cr) = resp
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
    {
        if let Some(total) = cr.rsplit('/').next().and_then(|s| s.trim().parse::<u64>().ok()) {
            return Some(total);
        }
    }
    // On a 206 the length is the chunk's, not the file's.
    if resp.status().as_u16() == 206 {
        return None;
    }
    resp.content_length()
}

/// True when a resume request (`bytes_done > 0`) got the full file
/// back (200) instead of the requested range (206).
fn restarts_from_scratch(bytes_done: u64, status: u16) -> bool {
    bytes_done > 0 && status != 206
}

async fn open_first_writable(candidates: &[PathBuf]) -> Result<(File, PathBuf), String> {
    let mut last_err: Option<String> = None;
    for candidate in candidates {
        match File::create(candidate).await {
            Ok(f) => return Ok((f, candidate.clone())),
            Err(e) => {
                eprintln!(
                    "[patotube] yt download: File::create failed at {}: {e}",
                    candidate.display()
                );
                last_err = Some(format!("{}: {e}", candidate.display()));
            }
        }
    }
    Err(format!(
        "could not write to download folder: every candidate refused. Last error: {}",
        last_err.unwrap_or_else(|| "(unknown)".into())
    ))
}

#[cfg(test)]
mod tests {
    use super::{chunk_range, restarts_from_scratch, CHUNK_BYTES};

    #[test]
    fn chunks_stay_under_the_throttle_threshold_and_are_contiguous() {
        let (r0, e0) = chunk_range(0);
        assert_eq!(r0, format!("bytes=0-{}", CHUNK_BYTES - 1));
        let (r1, _) = chunk_range(e0 + 1);
        assert_eq!(r1, format!("bytes={}-{}", CHUNK_BYTES, 2 * CHUNK_BYTES - 1));
        assert!(CHUNK_BYTES <= 10 * 1024 * 1024);
    }

    #[test]
    fn resume_ignored_by_cdn_restarts_the_file() {
        assert!(restarts_from_scratch(1024, 200));
        assert!(!restarts_from_scratch(1024, 206));
        assert!(!restarts_from_scratch(0, 200));
        assert!(!restarts_from_scratch(0, 206));
    }
}
