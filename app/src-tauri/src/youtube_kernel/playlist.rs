// The videos of a YouTube playlist, page by page, through the public
// youtubei/v1/browse endpoint (browseId "VL<playlist id>"). Same
// transport as search.rs.
//
// YouTube serves two shapes (seen in December 2026, it picks one per
// request): the older playlistVideoListRenderer holding
// playlistVideoRenderer items, and the newer lockupViewModel items
// (contentType LOCKUP_CONTENT_TYPE_VIDEO). Both end their list with a
// continuation item whose token asks for the next page. A second token
// outside the list (next to it) leads nowhere: only tokens inside the
// list are used.

use serde_json::{json, Value};

use super::search::{
    extract_runs, parse_duration, post_innertube, valid_continuation, valid_playlist_id,
    SearchPage, SearchResult,
};

/// First page (continuation None) or a following page of a playlist.
pub async fn playlist_page(
    playlist_id: &str,
    continuation: Option<&str>,
) -> Result<SearchPage, String> {
    let json = match continuation {
        Some(token) => {
            if !valid_continuation(token) {
                return Err("invalid continuation token".to_string());
            }
            post_innertube(
                "browse",
                |ctx| json!({ "context": ctx, "continuation": token }),
            )
            .await?
        }
        None => {
            if !valid_playlist_id(playlist_id) {
                return Err("invalid playlist id".to_string());
            }
            let browse_id = format!("VL{playlist_id}");
            post_innertube(
                "browse",
                |ctx| json!({ "context": ctx, "browseId": browse_id }),
            )
            .await?
        }
    };
    Ok(parse_playlist_page(&json))
}

/// Every list of items in the answer: the first page's (either shape)
/// and a following page's.
fn item_lists(json: &Value) -> Vec<&Vec<Value>> {
    let mut lists = Vec::new();
    let sections = json
        .pointer("/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
        .and_then(Value::as_array);
    for section in sections.into_iter().flatten() {
        let Some(contents) = section
            .pointer("/itemSectionRenderer/contents")
            .and_then(Value::as_array)
        else {
            continue;
        };
        // Older shape: the items sit one level down.
        let mut nested = false;
        for c in contents {
            if let Some(items) = c
                .pointer("/playlistVideoListRenderer/contents")
                .and_then(Value::as_array)
            {
                lists.push(items);
                nested = true;
            }
        }
        if !nested {
            lists.push(contents);
        }
    }
    let actions = json
        .get("onResponseReceivedActions")
        .and_then(Value::as_array);
    for action in actions.into_iter().flatten() {
        if let Some(items) = action
            .pointer("/appendContinuationItemsAction/continuationItems")
            .and_then(Value::as_array)
        {
            lists.push(items);
        }
    }
    lists
}

fn parse_playlist_page(json: &Value) -> SearchPage {
    let mut results = Vec::new();
    let mut continuation = None;
    for item in item_lists(json).into_iter().flatten() {
        if let Some(v) = item.get("playlistVideoRenderer") {
            results.extend(parse_playlist_video_renderer(v));
        } else if let Some(l) = item.get("lockupViewModel") {
            results.extend(parse_video_lockup(l));
        } else if let Some(token) = item
            .pointer("/continuationItemRenderer/continuationEndpoint/continuationCommand/token")
            .or_else(|| {
                item.pointer("/continuationItemViewModel/continuationCommand/innertubeCommand/continuationCommand/token")
            })
            .and_then(Value::as_str)
        {
            if valid_continuation(token) {
                continuation = Some(token.to_string());
            }
        }
    }
    SearchPage {
        results,
        continuation,
    }
}

fn thumbnail_of(video_id: &str) -> String {
    format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg")
}

fn parse_playlist_video_renderer(v: &Value) -> Option<SearchResult> {
    // Deleted / private videos stay in the list but cannot be played.
    if v.get("isPlayable").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let video_id = v.get("videoId")?.as_str()?.to_string();
    let title = extract_runs(v.pointer("/title/runs")).or_else(|| {
        v.pointer("/title/simpleText")
            .and_then(Value::as_str)
            .map(String::from)
    })?;
    let channel = extract_runs(v.pointer("/shortBylineText/runs")).unwrap_or_default();
    let duration_seconds = v
        .get("lengthSeconds")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok());
    Some(SearchResult {
        thumbnail_url: thumbnail_of(&video_id),
        video_id,
        title,
        channel,
        duration_seconds,
        view_count: None,
        published: None,
    })
}

fn parse_video_lockup(l: &Value) -> Option<SearchResult> {
    if l.get("contentType")?.as_str()? != "LOCKUP_CONTENT_TYPE_VIDEO" {
        return None;
    }
    let video_id = l.get("contentId")?.as_str()?.to_string();
    let meta = l.pointer("/metadata/lockupMetadataViewModel")?;
    let title = meta.pointer("/title/content")?.as_str()?.to_string();
    let rows = meta.pointer("/metadata/contentMetadataViewModel/metadataRows");
    let part = |row: usize, i: usize| {
        rows.and_then(|r| r.pointer(&format!("/{row}/metadataParts/{i}/text/content")))
            .and_then(Value::as_str)
            .map(String::from)
    };
    // The duration ("10:03") is a badge at the bottom of the picture.
    let duration_seconds = l
        .pointer("/contentImage/thumbnailViewModel/overlays")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|o| {
            o.pointer("/thumbnailBottomOverlayViewModel/badges")
                .and_then(Value::as_array)
        })
        .flatten()
        .filter_map(|b| {
            b.pointer("/thumbnailBadgeViewModel/text")
                .and_then(Value::as_str)
        })
        .find_map(parse_duration);
    Some(SearchResult {
        thumbnail_url: thumbnail_of(&video_id),
        video_id,
        title,
        channel: part(0, 0).unwrap_or_default(),
        duration_seconds,
        view_count: None,
        // Second part of the second row: "14 years ago".
        published: part(1, 1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(p: &SearchPage) -> Vec<&str> {
        p.results.iter().map(|r| r.video_id.as_str()).collect()
    }

    #[test]
    fn reads_the_older_shape() {
        let v: Value = serde_json::from_str(
            r#"{"contents":{"twoColumnBrowseResultsRenderer":{"tabs":[{"tabRenderer":{"content":{"sectionListRenderer":{"contents":[
                {"itemSectionRenderer":{"contents":[{"playlistVideoListRenderer":{"contents":[
                    {"playlistVideoRenderer":{"videoId":"a1","title":{"runs":[{"text":"Ep 1"}]},"shortBylineText":{"runs":[{"text":"Chan"}]},"lengthSeconds":"1443","isPlayable":true}},
                    {"playlistVideoRenderer":{"videoId":"gone","title":{"runs":[{"text":"[Deleted video]"}]},"isPlayable":false}},
                    {"continuationItemRenderer":{"continuationEndpoint":{"continuationCommand":{"token":"next-page_token"}}}}
                ]}}]}}
            ]}}}}]}}}"#,
        )
        .unwrap();
        let p = parse_playlist_page(&v);
        assert_eq!(ids(&p), ["a1"]);
        assert_eq!(p.results[0].title, "Ep 1");
        assert_eq!(p.results[0].channel, "Chan");
        assert_eq!(p.results[0].duration_seconds, Some(1443));
        assert_eq!(p.continuation.as_deref(), Some("next-page_token"));
    }

    #[test]
    fn reads_the_newer_shape_and_ignores_the_token_outside_the_list() {
        let v: Value = serde_json::from_str(
            r#"{"contents":{"twoColumnBrowseResultsRenderer":{"tabs":[{"tabRenderer":{"content":{"sectionListRenderer":{"contents":[
                {"itemSectionRenderer":{"contents":[
                    {"lockupViewModel":{"contentType":"LOCKUP_CONTENT_TYPE_VIDEO","contentId":"b1",
                        "contentImage":{"thumbnailViewModel":{"overlays":[{"thumbnailBottomOverlayViewModel":{"badges":[{"thumbnailBadgeViewModel":{"text":"10:03"}}]}}]}},
                        "metadata":{"lockupMetadataViewModel":{"title":{"content":"Ep 6"},
                            "metadata":{"contentMetadataViewModel":{"metadataRows":[
                                {"metadataParts":[{"text":{"content":"Streaming71"}}]},
                                {"metadataParts":[{"text":{"content":"351K views"}},{"text":{"content":"14 years ago"}}]}]}}}}}},
                    {"continuationItemViewModel":{"continuationCommand":{"innertubeCommand":{"continuationCommand":{"token":"in-list_token"}}}}}
                ]}},
                {"continuationItemViewModel":{"continuationCommand":{"innertubeCommand":{"continuationCommand":{"token":"outside_token"}}}}}
            ]}}}}]}}}"#,
        )
        .unwrap();
        let p = parse_playlist_page(&v);
        assert_eq!(ids(&p), ["b1"]);
        let r = &p.results[0];
        assert_eq!(r.title, "Ep 6");
        assert_eq!(r.channel, "Streaming71");
        assert_eq!(r.duration_seconds, Some(603));
        assert_eq!(r.published.as_deref(), Some("14 years ago"));
        assert_eq!(r.thumbnail_url, "https://i.ytimg.com/vi/b1/hqdefault.jpg");
        assert_eq!(p.continuation.as_deref(), Some("in-list_token"));
    }

    #[test]
    fn reads_a_following_page() {
        let v: Value = serde_json::from_str(
            r#"{"onResponseReceivedActions":[{"appendContinuationItemsAction":{"continuationItems":[
                {"lockupViewModel":{"contentType":"LOCKUP_CONTENT_TYPE_VIDEO","contentId":"c1",
                    "metadata":{"lockupMetadataViewModel":{"title":{"content":"Ep 101"}}}}}
            ]}}]}"#,
        )
        .unwrap();
        let p = parse_playlist_page(&v);
        assert_eq!(ids(&p), ["c1"]);
        assert!(p.continuation.is_none());
    }

    #[test]
    fn is_empty_on_unexpected_shape() {
        let v: Value = serde_json::from_str(r#"{"foo":"bar"}"#).unwrap();
        let p = parse_playlist_page(&v);
        assert!(p.results.is_empty());
        assert!(p.continuation.is_none());
    }
}
