// Resolves a YouTube video_id to a directly playable HTTPS URL.
// Used by the in-app preview player — NOT for downloading (the
// downloader path picks higher-quality adaptive streams). We
// deliberately target the legacy `formats[]` (combined audio+video
// in a single MP4 H.264/AAC stream) because every WebView on every
// platform plays it without DASH/HLS plumbing.
//
// Client preference is ANDROID_VR → IOS → ANDROID: these return
// `url` directly (no signatureCipher), so no sigcipher round-trip
// and the URL works against the CDN with whatever User-Agent the
// WebView ships.

use super::clients::{audio_clients, default_clients};
use super::player_api::{call_player_api, has_audio_only, resolve_player_with};
use super::stream_pick::{pick_audio, pick_audio_m4a, pick_video_only};
use super::types::PlayerResponse;
use super::types::Format;

#[derive(Debug, Clone)]
pub struct ResolvedStream {
    pub url: String,
    /// User-Agent of the client that produced this URL. The CDN
    /// validates UA on signed URLs, so the proxy MUST replay this
    /// when fetching upstream — not the WebView's UA.
    pub user_agent: String,
}

/// Audio-only stream for background listening (the native Android
/// MediaPlayer plays an m4a URL as well as a combined MP4). Goes
/// through `audio_clients()`, led by VISIONOS: since December 2026 its
/// URLs are the only ones the CDN still serves without a PoToken, and
/// it has no combined format, so `resolve()` cannot use it.
pub async fn resolve_audio(video_id: &str) -> Result<ResolvedStream, String> {
    if video_id.is_empty() {
        return Err("empty video id".into());
    }
    let (resp, client) =
        resolve_player_with(&audio_clients(), video_id, has_audio_only).await?;
    let streaming = resp
        .streaming_data
        .ok_or_else(|| format!("{}: no streaming data", client.name))?;
    let url = pick_audio(&streaming)?
        .direct_url
        .ok_or_else(|| format!("{}: audio stream needs a signature unlock", client.name))?;
    Ok(ResolvedStream {
        url,
        user_agent: client.user_agent.to_string(),
    })
}

/// Picture and sound as two separate streams, for the in-app preview
/// (a <video> for the picture, an <audio> kept in sync for the sound).
#[derive(Debug, Clone)]
pub struct ResolvedAdaptive {
    pub video_url: String,
    pub audio_url: String,
    /// Same rule as `ResolvedStream::user_agent`: replay it upstream.
    pub user_agent: String,
}

/// Preview picture is capped at 480p: light on data, and the proxy
/// serves it in bounded chunks like the old 360p combined MP4.
const PREVIEW_QUALITY: &str = "low";

fn has_preview_streams(resp: &PlayerResponse) -> bool {
    resp.streaming_data.as_ref().is_some_and(|s| {
        pick_video_only(s, PREVIEW_QUALITY).is_some() && pick_audio_m4a(s).is_some()
    })
}

/// Resolves the split picture + sound for the preview. VISIONOS leads
/// (`audio_clients()`): it never offers a combined MP4, and since
/// December 2026 it is the client whose URLs the CDN still serves.
pub async fn resolve_adaptive(video_id: &str) -> Result<ResolvedAdaptive, String> {
    if video_id.is_empty() {
        return Err("empty video id".into());
    }
    let (resp, client) =
        resolve_player_with(&audio_clients(), video_id, has_preview_streams).await?;
    let streaming = resp
        .streaming_data
        .ok_or_else(|| format!("{}: no streaming data", client.name))?;
    let video = pick_video_only(&streaming, PREVIEW_QUALITY)
        .and_then(|p| p.direct_url)
        .ok_or_else(|| format!("{}: no H.264 picture stream", client.name))?;
    let audio = pick_audio_m4a(&streaming)
        .and_then(|p| p.direct_url)
        .ok_or_else(|| format!("{}: no m4a sound stream", client.name))?;
    Ok(ResolvedAdaptive {
        video_url: video,
        audio_url: audio,
        user_agent: client.user_agent.to_string(),
    })
}

pub async fn fetch_combined_stream(video_id: &str) -> Result<String, String> {
    Ok(resolve(video_id).await?.url)
}

pub async fn resolve(video_id: &str) -> Result<ResolvedStream, String> {
    if video_id.is_empty() {
        return Err("empty video id".into());
    }
    // Every client's failure is kept: the last one alone hid the real cause.
    let mut errors: Vec<String> = Vec::new();
    for client in default_clients() {
        match call_player_api(client, video_id).await {
            Ok(resp) => {
                let playable = resp
                    .playability_status
                    .as_ref()
                    .and_then(|s| s.status.as_deref())
                    .map(|s| s == "OK")
                    .unwrap_or(true);
                if !playable {
                    let reason = resp
                        .playability_status
                        .as_ref()
                        .and_then(|s| s.reason.clone())
                        .unwrap_or_else(|| "unplayable".into());
                    errors.push(format!("{}: {reason}", client.name));
                    continue;
                }
                let Some(streaming) = resp.streaming_data else {
                    errors.push(format!("{}: no streaming data", client.name));
                    continue;
                };
                if let Some(url) = pick_best_combined(&streaming.formats) {
                    return Ok(ResolvedStream {
                        url,
                        user_agent: client.user_agent.to_string(),
                    });
                }
                errors.push(format!("{}: no combined format", client.name));
            }
            Err(e) => {
                errors.push(format!("{}: {e}", client.name));
            }
        }
    }
    Err(join_errors(&errors))
}

fn join_errors(errors: &[String]) -> String {
    if errors.is_empty() {
        "all clients failed".into()
    } else {
        errors.join(" | ")
    }
}

fn pick_best_combined(formats: &[Format]) -> Option<String> {
    formats
        .iter()
        .filter(|f| f.url.is_some())
        .filter(|f| {
            f.mime_type
                .as_deref()
                .is_some_and(|m| m.starts_with("video/mp4"))
        })
        .max_by_key(|f| f.height)
        .and_then(|f| f.url.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(url: Option<&str>, mime: Option<&str>, h: u32) -> Format {
        Format {
            url: url.map(String::from),
            signature_cipher: None,
            mime_type: mime.map(String::from),
            height: h,
            content_length: None,
            average_bitrate: None,
            audio_quality: None,
        }
    }

    #[test]
    fn picks_highest_mp4_with_direct_url() {
        let v = vec![
            fmt(Some("https://a"), Some("video/mp4; codecs=\"avc1\""), 360),
            fmt(Some("https://b"), Some("video/mp4; codecs=\"avc1\""), 720),
            fmt(Some("https://c"), Some("video/webm; codecs=\"vp9\""), 1080),
        ];
        assert_eq!(pick_best_combined(&v).as_deref(), Some("https://b"));
    }

    #[test]
    fn skips_signature_cipher_only_formats() {
        let v = vec![fmt(None, Some("video/mp4"), 720)];
        assert!(pick_best_combined(&v).is_none());
    }

    #[test]
    fn join_errors_keeps_every_client() {
        let e = vec!["ANDROID_VR: bot".to_string(), "IOS: no combined format".to_string()];
        assert_eq!(join_errors(&e), "ANDROID_VR: bot | IOS: no combined format");
        assert_eq!(join_errors(&[]), "all clients failed");
    }

    #[test]
    fn empty_formats_returns_none() {
        assert!(pick_best_combined(&[]).is_none());
    }
}
