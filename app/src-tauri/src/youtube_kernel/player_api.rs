// has_metadata / has_combined_video / has_audio_only are used by
// the Android-gated downloader path; on desktop only call_player_api
// is reached (via stream_url.rs).
#![allow(dead_code)]

use std::sync::Mutex;

use serde_json::{json, Value};

use super::clients::ClientProfile;
use super::types::PlayerResponse;

const KEYED_PLAYER_ENDPOINT: &str =
    "https://youtubei.googleapis.com/youtubei/v1/player";

// ANDROID_VR uses the un-keyed endpoint; auth via X-YouTube-Client-* headers.
const UNKEYED_PLAYER_ENDPOINT: &str =
    "https://www.youtube.com/youtubei/v1/player";

pub fn http_client(user_agent: &str) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(user_agent)
        // Also used for the media download: no total timeout, but a
        // stalled connection must fail instead of hanging forever.
        .connect_timeout(std::time::Duration::from_secs(15))
        .read_timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| format!("could not build http client: {e}"))
}

// Anonymous visitor id shared by every player call. Without one,
// YouTube answers most videos with LOGIN_REQUIRED "Sign in to confirm
// you're not a bot"; replaying the visitorData it hands back (even in
// that refusal) unlocks them. Any valid id works, so a race between
// concurrent writers is harmless.
static VISITOR_DATA: Mutex<Option<String>> = Mutex::new(None);

fn cached_visitor_data() -> Option<String> {
    VISITOR_DATA.lock().ok().and_then(|v| v.clone())
}

fn store_visitor_data(value: &str) {
    if let Ok(mut v) = VISITOR_DATA.lock() {
        *v = Some(value.to_string());
    }
}

fn response_visitor_data(resp: &PlayerResponse) -> Option<&str> {
    resp.response_context
        .as_ref()
        .and_then(|c| c.visitor_data.as_deref())
        .filter(|v| !v.is_empty())
}

fn is_login_required(resp: &PlayerResponse) -> bool {
    resp.playability_status
        .as_ref()
        .and_then(|s| s.status.as_deref())
        == Some("LOGIN_REQUIRED")
}

/// The visitorData to retry with, if the refusal handed back one we
/// have not tried yet. At most one retry per call.
fn visitor_data_for_retry(resp: &PlayerResponse, sent: Option<&str>) -> Option<String> {
    if !is_login_required(resp) {
        return None;
    }
    response_visitor_data(resp)
        .filter(|fresh| Some(*fresh) != sent)
        .map(String::from)
}

pub async fn call_player_api(
    client: &ClientProfile,
    video_id: &str,
) -> Result<PlayerResponse, String> {
    let sent = cached_visitor_data();
    let resp = call_player_api_once(client, video_id, sent.as_deref()).await?;
    if let Some(fresh) = visitor_data_for_retry(&resp, sent.as_deref()) {
        store_visitor_data(&fresh);
        return call_player_api_once(client, video_id, Some(&fresh)).await;
    }
    if sent.is_none() {
        if let Some(v) = response_visitor_data(&resp) {
            store_visitor_data(v);
        }
    }
    Ok(resp)
}

async fn call_player_api_once(
    client: &ClientProfile,
    video_id: &str,
    visitor_data: Option<&str>,
) -> Result<PlayerResponse, String> {
    let http = http_client(client.user_agent)?;
    let mut client_ctx = json!({
        "clientName": client.name,
        "clientVersion": client.version,
        "hl": "en",
        "gl": "US",
        "userAgent": client.user_agent,
        "osName": client.os_name,
        "osVersion": client.os_version,
    });
    if let Some(extra) = client.extra_context {
        if let Ok(extra_value) = serde_json::from_str::<Value>(extra) {
            if let (Some(obj), Some(extra_obj)) =
                (client_ctx.as_object_mut(), extra_value.as_object())
            {
                for (k, v) in extra_obj {
                    obj.insert(k.clone(), v.clone());
                }
            }
        }
    }
    if let (Some(v), Some(obj)) = (visitor_data, client_ctx.as_object_mut()) {
        obj.insert("visitorData".into(), Value::String(v.to_string()));
    }
    let body = json!({
        "context": { "client": client_ctx },
        "videoId": video_id,
        "playbackContext": {
            "contentPlaybackContext": { "html5Preference": "HTML5_PREF_WANTS" }
        },
        "contentCheckOk": true,
        "racyCheckOk": true,
    });

    let endpoint = if client.api_key.is_empty() {
        UNKEYED_PLAYER_ENDPOINT.to_string()
    } else {
        format!("{KEYED_PLAYER_ENDPOINT}?key={}", client.api_key)
    };

    let response = http
        .post(&endpoint)
        .header("X-YouTube-Client-Name", client.client_id)
        .header("X-YouTube-Client-Version", client.version)
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("network error contacting youtube: {e}"))?;

    let status = response.status();
    if !status.is_success() {
        return Err(format!("youtube returned status {status}"));
    }

    response
        .json::<PlayerResponse>()
        .await
        .map_err(|e| format!("could not parse youtube response: {e}"))
}

pub async fn resolve_player_with(
    clients: &[&'static ClientProfile],
    video_id: &str,
    accept: impl Fn(&PlayerResponse) -> bool,
) -> Result<(PlayerResponse, &'static ClientProfile), String> {
    let mut last_error: Option<String> = None;
    for client in clients.iter().copied() {
        match call_player_api(client, video_id).await {
            Ok(resp) => {
                let playable = resp
                    .playability_status
                    .as_ref()
                    .and_then(|s| s.status.as_deref())
                    .map(|s| s == "OK")
                    .unwrap_or(true);

                if playable && accept(&resp) {
                    return Ok((resp, client));
                }
                let reason = resp
                    .playability_status
                    .as_ref()
                    .and_then(|s| s.reason.clone())
                    .or_else(|| {
                        resp.playability_status
                            .as_ref()
                            .and_then(|s| s.status.clone())
                    })
                    .unwrap_or_else(|| "no usable streams".into());
                last_error = Some(format!("{}: {reason}", client.name));
            }
            Err(e) => {
                last_error = Some(format!("{}: {e}", client.name));
            }
        }
    }
    Err(last_error.unwrap_or_else(|| "All YouTube clients refused.".into()))
}

// --- acceptance predicates --------------------------------------

pub fn has_metadata(resp: &PlayerResponse) -> bool {
    resp.video_details.is_some()
}

pub fn has_combined_video(resp: &PlayerResponse) -> bool {
    resp.streaming_data
        .as_ref()
        .map(|s| s.formats.iter().any(|f| f.url.is_some()))
        .unwrap_or(false)
}

pub fn has_audio_only(resp: &PlayerResponse) -> bool {
    resp.streaming_data
        .as_ref()
        .map(|s| {
            s.adaptive_formats.iter().any(|f| {
                f.url.is_some()
                    && f.mime_type
                        .as_deref()
                        .is_some_and(|m| m.starts_with("audio/"))
            })
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(status: &str, visitor: Option<&str>) -> PlayerResponse {
        serde_json::from_value(json!({
            "playabilityStatus": { "status": status },
            "responseContext": { "visitorData": visitor },
        }))
        .unwrap()
    }

    #[test]
    fn retries_bot_check_with_returned_visitor_data() {
        let r = resp("LOGIN_REQUIRED", Some("abc"));
        assert_eq!(visitor_data_for_retry(&r, None).as_deref(), Some("abc"));
        assert_eq!(visitor_data_for_retry(&r, Some("old")).as_deref(), Some("abc"));
    }

    #[test]
    fn no_retry_when_ok_or_same_visitor_or_none_returned() {
        assert!(visitor_data_for_retry(&resp("OK", Some("abc")), None).is_none());
        assert!(visitor_data_for_retry(&resp("LOGIN_REQUIRED", Some("abc")), Some("abc")).is_none());
        assert!(visitor_data_for_retry(&resp("LOGIN_REQUIRED", None), None).is_none());
        assert!(visitor_data_for_retry(&resp("LOGIN_REQUIRED", Some("")), None).is_none());
    }
}
