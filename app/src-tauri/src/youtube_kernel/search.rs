// YouTube search via the public youtubei/v1/search endpoint. Same
// transport as player_api.rs, just a different payload + response
// shape. Always compiled — works on desktop and Android.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::clients::find_client;

const KEYED_BASE: &str = "https://youtubei.googleapis.com/youtubei/v1";
const UNKEYED_BASE: &str = "https://www.youtube.com/youtubei/v1";

// EgIQAQ%3D%3D = base64-encoded protobuf filter "videos only" (no
// channels / playlists / mixes in the results). Same constant
// yt-dlp uses for `ytsearch:`.
const FILTER_VIDEOS_ONLY: &str = "EgIQAQ%3D%3D";
// EgIQAw%3D%3D = the "playlists only" filter.
const FILTER_PLAYLISTS_ONLY: &str = "EgIQAw%3D%3D";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub video_id: String,
    pub title: String,
    pub channel: String,
    pub duration_seconds: Option<u32>,
    pub thumbnail_url: String,
    pub view_count: Option<u64>,
    pub published: Option<String>,
}

pub async fn search(query: &str, limit: usize) -> Result<Vec<SearchResult>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let json = post_innertube("search", |ctx| {
        json!({
            "context": ctx,
            "query": q,
            "params": FILTER_VIDEOS_ONLY,
        })
    })
    .await?;
    Ok(parse_results(&json, limit))
}

/// One page of results plus the token that asks YouTube for the next
/// one (None once YouTube has nothing more).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchPage {
    pub results: Vec<SearchResult>,
    pub continuation: Option<String>,
}

// A real token is a few hundred URL-safe base64 chars; anything else
// is refused before it reaches the network.
const MAX_CONTINUATION_LEN: usize = 4096;

pub(super) fn valid_continuation(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= MAX_CONTINUATION_LEN
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'=' | b'%'))
}

/// First page (continuation None) or a following page of a search.
pub async fn search_page(query: &str, continuation: Option<&str>) -> Result<SearchPage, String> {
    let json = match continuation {
        Some(token) => {
            if !valid_continuation(token) {
                return Err("invalid continuation token".to_string());
            }
            post_innertube("search", |ctx| json!({ "context": ctx, "continuation": token })).await?
        }
        None => {
            let q = query.trim();
            if q.is_empty() {
                return Ok(SearchPage { results: Vec::new(), continuation: None });
            }
            post_innertube("search", |ctx| {
                json!({
                    "context": ctx,
                    "query": q,
                    "params": FILTER_VIDEOS_ONLY,
                })
            })
            .await?
        }
    };
    Ok(parse_page(&json))
}

// Sends one request to youtubei/v1/<endpoint> (search, browse) with the
// WEB client. `make_body` receives the client context and returns the
// full JSON body.
pub(super) async fn post_innertube(
    endpoint: &str,
    make_body: impl FnOnce(Value) -> Value,
) -> Result<Value, String> {
    // WEB client returns the richest renderer (channel + views +
    // publishedTimeText). Search doesn't go through signature
    // cipher so the WEB-specific drawbacks don't apply.
    let client = find_client("WEB").ok_or_else(|| "WEB client missing".to_string())?;

    let http = reqwest::Client::builder()
        .user_agent(client.user_agent)
        .build()
        .map_err(|e| format!("could not build http client: {e}"))?;

    let body = make_body(json!({
        "client": {
            "clientName": client.name,
            "clientVersion": client.version,
            "hl": "en",
            "gl": "US",
            "userAgent": client.user_agent,
        }
    }));

    let url = if client.api_key.is_empty() {
        format!("{UNKEYED_BASE}/{endpoint}")
    } else {
        format!("{KEYED_BASE}/{endpoint}?key={}", client.api_key)
    };

    let resp = http
        .post(&url)
        .header("X-YouTube-Client-Name", client.client_id)
        .header("X-YouTube-Client-Version", client.version)
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("network error contacting youtube: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("youtube returned status {}", resp.status()));
    }

    resp.json()
        .await
        .map_err(|e| format!("could not parse youtube {endpoint} response: {e}"))
}

// The first page keeps its sections under twoColumnSearchResultsRenderer;
// a following page under onResponseReceivedCommands[].appendContinuationItemsAction.
// Both hold the same kind of list: itemSectionRenderer blocks of videos
// and, last, a continuationItemRenderer with the next token.
fn search_sections(json: &Value) -> Vec<&Value> {
    let mut sections: Vec<&Value> = Vec::new();
    if let Some(arr) = json
        .pointer("/contents/twoColumnSearchResultsRenderer/primaryContents/sectionListRenderer/contents")
        .and_then(Value::as_array)
    {
        sections.extend(arr);
    }
    if let Some(cmds) = json.get("onResponseReceivedCommands").and_then(Value::as_array) {
        for cmd in cmds {
            if let Some(arr) = cmd
                .pointer("/appendContinuationItemsAction/continuationItems")
                .and_then(Value::as_array)
            {
                sections.extend(arr);
            }
        }
    }
    sections
}

fn parse_page(json: &Value) -> SearchPage {
    let mut results = Vec::new();
    let mut continuation = None;
    for section in search_sections(json) {
        if let Some(items) = section.pointer("/itemSectionRenderer/contents").and_then(Value::as_array) {
            results.extend(
                items
                    .iter()
                    .filter_map(|item| item.get("videoRenderer"))
                    .filter_map(parse_video_renderer),
            );
        } else if let Some(token) = section
            .pointer("/continuationItemRenderer/continuationEndpoint/continuationCommand/token")
            .and_then(Value::as_str)
        {
            if valid_continuation(token) {
                continuation = Some(token.to_string());
            }
        }
    }
    SearchPage { results, continuation }
}

/// A playlist found by the search.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistResult {
    pub playlist_id: String,
    pub title: String,
    pub channel: String,
    pub video_count: Option<u32>,
    pub thumbnail_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistSearchPage {
    pub results: Vec<PlaylistResult>,
    pub continuation: Option<String>,
}

/// First page (continuation None) or a following page of a playlist search.
pub async fn search_playlists_page(
    query: &str,
    continuation: Option<&str>,
) -> Result<PlaylistSearchPage, String> {
    let json = match continuation {
        Some(token) => {
            if !valid_continuation(token) {
                return Err("invalid continuation token".to_string());
            }
            post_innertube("search", |ctx| json!({ "context": ctx, "continuation": token })).await?
        }
        None => {
            let q = query.trim();
            if q.is_empty() {
                return Ok(PlaylistSearchPage { results: Vec::new(), continuation: None });
            }
            post_innertube("search", |ctx| {
                json!({
                    "context": ctx,
                    "query": q,
                    "params": FILTER_PLAYLISTS_ONLY,
                })
            })
            .await?
        }
    };
    Ok(parse_playlist_search_page(&json))
}

// Same sections as a video search; playlists come as lockupViewModel
// items (contentType LOCKUP_CONTENT_TYPE_PLAYLIST). Shows, courses and
// anything else are skipped.
fn parse_playlist_search_page(json: &Value) -> PlaylistSearchPage {
    let mut results = Vec::new();
    let mut continuation = None;
    for section in search_sections(json) {
        if let Some(items) = section.pointer("/itemSectionRenderer/contents").and_then(Value::as_array) {
            results.extend(
                items
                    .iter()
                    .filter_map(|item| item.get("lockupViewModel"))
                    .filter_map(parse_playlist_lockup),
            );
        } else if let Some(token) = section
            .pointer("/continuationItemRenderer/continuationEndpoint/continuationCommand/token")
            .and_then(Value::as_str)
        {
            if valid_continuation(token) {
                continuation = Some(token.to_string());
            }
        }
    }
    PlaylistSearchPage { results, continuation }
}

/// Playlist ids are short URL-safe strings (PL…, OL…, UU…).
pub(super) fn valid_playlist_id(id: &str) -> bool {
    (2..=64).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn parse_playlist_lockup(l: &Value) -> Option<PlaylistResult> {
    if l.get("contentType")?.as_str()? != "LOCKUP_CONTENT_TYPE_PLAYLIST" {
        return None;
    }
    let playlist_id = l.get("contentId")?.as_str()?.to_string();
    if !valid_playlist_id(&playlist_id) {
        return None;
    }
    let meta = l.pointer("/metadata/lockupMetadataViewModel")?;
    let title = meta.pointer("/title/content")?.as_str()?.to_string();
    let channel = meta
        .pointer("/metadata/contentMetadataViewModel/metadataRows/0/metadataParts/0/text/content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let thumb = l.pointer("/contentImage/collectionThumbnailViewModel/primaryThumbnail/thumbnailViewModel");
    // "46 videos" in the badge over the picture.
    let video_count = thumb
        .and_then(|t| t.get("overlays"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|o| o.pointer("/thumbnailOverlayBadgeViewModel/thumbnailBadges").and_then(Value::as_array))
        .flatten()
        .filter_map(|b| b.pointer("/thumbnailBadgeViewModel/text").and_then(Value::as_str))
        .find_map(|t| {
            let digits: String = t.chars().filter(|c| c.is_ascii_digit()).collect();
            digits.parse().ok()
        });
    let thumbnail_url = thumb
        .and_then(|t| t.pointer("/image/sources"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    Some(PlaylistResult { playlist_id, title, channel, video_count, thumbnail_url })
}

fn parse_results(json: &Value, limit: usize) -> Vec<SearchResult> {
    let Some(sections) = json
        .pointer("/contents/twoColumnSearchResultsRenderer/primaryContents/sectionListRenderer/contents")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(limit);
    for section in sections {
        let Some(items) = section
            .pointer("/itemSectionRenderer/contents")
            .and_then(Value::as_array)
        else {
            continue;
        };
        for item in items {
            if let Some(v) = item.get("videoRenderer") {
                if let Some(r) = parse_video_renderer(v) {
                    out.push(r);
                    if out.len() >= limit {
                        return out;
                    }
                }
            }
        }
    }
    out
}

fn parse_video_renderer(v: &Value) -> Option<SearchResult> {
    let video_id = v.get("videoId")?.as_str()?.to_string();

    let title = extract_runs(v.pointer("/title/runs"))
        .or_else(|| v.pointer("/title/simpleText").and_then(|s| s.as_str()).map(String::from))?;

    let channel = extract_runs(v.pointer("/ownerText/runs"))
        .or_else(|| extract_runs(v.pointer("/longBylineText/runs")))
        .unwrap_or_default();

    let duration_seconds = v
        .pointer("/lengthText/simpleText")
        .and_then(Value::as_str)
        .and_then(parse_duration);

    let thumbnail_url = v
        .pointer("/thumbnail/thumbnails")
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(String::from)
        .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"));

    let view_count = v
        .pointer("/viewCountText/simpleText")
        .and_then(Value::as_str)
        .and_then(parse_view_count);

    let published = v
        .pointer("/publishedTimeText/simpleText")
        .and_then(Value::as_str)
        .map(String::from);

    Some(SearchResult {
        video_id,
        title,
        channel,
        duration_seconds,
        thumbnail_url,
        view_count,
        published,
    })
}

pub(super) fn extract_runs(runs: Option<&Value>) -> Option<String> {
    let arr = runs?.as_array()?;
    let mut s = String::new();
    for r in arr {
        if let Some(t) = r.get("text").and_then(Value::as_str) {
            s.push_str(t);
        }
    }
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

// "3:45" or "1:23:45" → seconds. None on parse failure / empty.
pub(super) fn parse_duration(s: &str) -> Option<u32> {
    if s.is_empty() {
        return None;
    }
    let mut total: u32 = 0;
    for part in s.split(':') {
        let n: u32 = part.parse().ok()?;
        total = total.checked_mul(60)?.checked_add(n)?;
    }
    Some(total)
}

// "1,234,567 views" → 1234567. Returns None for non-numeric strings
// like "No views" or shortened forms like "12K views" (acceptable —
// we just won't render the count for those).
fn parse_view_count(s: &str) -> Option<u64> {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_duration_handles_hms() {
        assert_eq!(parse_duration("45"), Some(45));
        assert_eq!(parse_duration("3:45"), Some(225));
        assert_eq!(parse_duration("1:23:45"), Some(5025));
    }

    #[test]
    fn parse_duration_rejects_garbage() {
        assert_eq!(parse_duration(""), None);
        assert_eq!(parse_duration("foo"), None);
        assert_eq!(parse_duration("3:foo"), None);
    }

    #[test]
    fn parse_view_count_strips_commas_and_suffix() {
        assert_eq!(parse_view_count("1,234,567 views"), Some(1234567));
        assert_eq!(parse_view_count("42 views"), Some(42));
        assert_eq!(parse_view_count("No views"), None);
    }

    #[test]
    fn parse_results_returns_empty_on_unexpected_shape() {
        let v: Value = serde_json::from_str(r#"{"foo":"bar"}"#).unwrap();
        assert!(parse_results(&v, 10).is_empty());
    }

    #[test]
    fn parse_video_renderer_extracts_core_fields() {
        let v: Value = serde_json::from_str(
            r#"{
                "videoId": "abc123",
                "title": { "runs": [{ "text": "Hello " }, { "text": "World" }] },
                "ownerText": { "runs": [{ "text": "Some Channel" }] },
                "lengthText": { "simpleText": "3:14" },
                "viewCountText": { "simpleText": "1,000 views" },
                "publishedTimeText": { "simpleText": "2 days ago" },
                "thumbnail": { "thumbnails": [
                    { "url": "https://i.ytimg.com/vi/abc123/default.jpg" },
                    { "url": "https://i.ytimg.com/vi/abc123/hqdefault.jpg" }
                ] }
            }"#,
        )
        .unwrap();
        let r = parse_video_renderer(&v).expect("should parse");
        assert_eq!(r.video_id, "abc123");
        assert_eq!(r.title, "Hello World");
        assert_eq!(r.channel, "Some Channel");
        assert_eq!(r.duration_seconds, Some(194));
        assert_eq!(r.view_count, Some(1000));
        assert_eq!(r.published.as_deref(), Some("2 days ago"));
        assert!(r.thumbnail_url.ends_with("hqdefault.jpg"));
    }

    #[test]
    fn parse_page_reads_first_page_and_token() {
        let v: Value = serde_json::from_str(
            r#"{"contents":{"twoColumnSearchResultsRenderer":{"primaryContents":{"sectionListRenderer":{"contents":[
                {"itemSectionRenderer":{"contents":[
                    {"videoRenderer":{"videoId":"a1","title":{"simpleText":"A"}}},
                    {"shelfRenderer":{}},
                    {"videoRenderer":{"videoId":"a2","title":{"simpleText":"B"}}}
                ]}},
                {"continuationItemRenderer":{"continuationEndpoint":{"continuationCommand":{"token":"next-page_token%3D"}}}}
            ]}}}}}"#,
        )
        .unwrap();
        let p = parse_page(&v);
        let ids: Vec<_> = p.results.iter().map(|r| r.video_id.as_str()).collect();
        assert_eq!(ids, ["a1", "a2"]);
        assert_eq!(p.continuation.as_deref(), Some("next-page_token%3D"));
    }

    #[test]
    fn parse_page_reads_following_page() {
        let v: Value = serde_json::from_str(
            r#"{"onResponseReceivedCommands":[{"appendContinuationItemsAction":{"continuationItems":[
                {"itemSectionRenderer":{"contents":[{"videoRenderer":{"videoId":"b1","title":{"simpleText":"C"}}}]}}
            ]}}]}"#,
        )
        .unwrap();
        let p = parse_page(&v);
        assert_eq!(p.results.len(), 1);
        assert_eq!(p.results[0].video_id, "b1");
        assert!(p.continuation.is_none());
    }

    #[test]
    fn parse_page_is_empty_on_unexpected_shape() {
        let v: Value = serde_json::from_str(r#"{"foo":"bar"}"#).unwrap();
        let p = parse_page(&v);
        assert!(p.results.is_empty());
        assert!(p.continuation.is_none());
    }

    #[test]
    fn parse_playlist_search_page_keeps_playlists_only() {
        let v: Value = serde_json::from_str(
            r#"{"contents":{"twoColumnSearchResultsRenderer":{"primaryContents":{"sectionListRenderer":{"contents":[
                {"itemSectionRenderer":{"contents":[
                    {"lockupViewModel":{"contentType":"LOCKUP_CONTENT_TYPE_PLAYLIST","contentId":"PLabc_-1",
                        "contentImage":{"collectionThumbnailViewModel":{"primaryThumbnail":{"thumbnailViewModel":{
                            "image":{"sources":[{"url":"https://i.ytimg.com/vi/x/hq720.jpg"}]},
                            "overlays":[{"thumbnailOverlayBadgeViewModel":{"thumbnailBadges":[{"thumbnailBadgeViewModel":{"text":"46 videos"}}]}}]}}}},
                        "metadata":{"lockupMetadataViewModel":{"title":{"content":"H saison 1"},
                            "metadata":{"contentMetadataViewModel":{"metadataRows":[{"metadataParts":[{"text":{"content":"Some channel"}},{"text":{"content":"Playlist"}}]}]}}}}}},
                    {"lockupViewModel":{"contentType":"LOCKUP_CONTENT_TYPE_SHOW","contentId":"PLshow"}},
                    {"lockupViewModel":{"contentType":"LOCKUP_CONTENT_TYPE_PLAYLIST","contentId":"bad id"}}
                ]}},
                {"continuationItemRenderer":{"continuationEndpoint":{"continuationCommand":{"token":"next-page_token%3D"}}}}
            ]}}}}}"#,
        )
        .unwrap();
        let p = parse_playlist_search_page(&v);
        assert_eq!(p.results.len(), 1);
        let r = &p.results[0];
        assert_eq!(r.playlist_id, "PLabc_-1");
        assert_eq!(r.title, "H saison 1");
        assert_eq!(r.channel, "Some channel");
        assert_eq!(r.video_count, Some(46));
        assert_eq!(r.thumbnail_url, "https://i.ytimg.com/vi/x/hq720.jpg");
        assert_eq!(p.continuation.as_deref(), Some("next-page_token%3D"));
    }

    #[test]
    fn playlist_ids_are_checked() {
        assert!(valid_playlist_id("PLL4wpar2uDeggthhyMNaoLjvBbHwxeERx"));
        assert!(!valid_playlist_id("P"));
        assert!(!valid_playlist_id("PL/../x"));
        assert!(!valid_playlist_id(&"a".repeat(65)));
    }

    #[test]
    fn continuation_tokens_are_checked() {
        assert!(valid_continuation("next-page_token%3D"));
        assert!(!valid_continuation(""));
        assert!(!valid_continuation("abc def"));
        assert!(!valid_continuation("a/b"));
        assert!(!valid_continuation(&"a".repeat(MAX_CONTINUATION_LEN + 1)));
    }

    #[test]
    fn parse_video_renderer_falls_back_to_constructed_thumbnail() {
        let v: Value = serde_json::from_str(
            r#"{
                "videoId": "xyz",
                "title": { "simpleText": "T" }
            }"#,
        )
        .unwrap();
        let r = parse_video_renderer(&v).expect("should parse");
        assert_eq!(r.thumbnail_url, "https://i.ytimg.com/vi/xyz/hqdefault.jpg");
    }
}
