//! Local HTTP relay for Android's native MediaPlayer (background audio).
//!
//! MediaPlayer asks googlevideo for one open-ended range, which the CDN
//! throttles to about real time: slow start, then stalls. The relay
//! answers MediaPlayer's ranges itself and fetches upstream in small
//! chunks, which the CDN serves at full speed (same cure as the
//! patostream:// preview, see `stream_proxy`).
//!
//! Listens on 127.0.0.1 only; each stream sits behind a random
//! 128-bit path, so other apps on the phone cannot use it.

use std::collections::VecDeque;
use std::sync::Mutex;

use once_cell::sync::Lazy;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::OnceCell;

use crate::stream_proxy::{ADAPTIVE_CHUNK_BYTES, HTTP_CLIENT};

/// Streams kept registered: the current ones plus a few recent ones
/// (MediaPlayer may still be reading the previous track). Each preview
/// registers two (picture + sound), background audio one more.
const MAX_STREAMS: usize = 8;
/// Longest request head accepted (MediaPlayer sends a few hundred bytes).
const MAX_HEAD_BYTES: usize = 8 * 1024;

struct Upstream {
    token: String,
    url: String,
    user_agent: String,
}

static STREAMS: Lazy<Mutex<VecDeque<Upstream>>> = Lazy::new(|| Mutex::new(VecDeque::new()));
static PORT: OnceCell<u16> = OnceCell::const_new();

/// Registers a signed CDN URL and returns the local URL that serves it.
pub async fn register(url: String, user_agent: String) -> Result<String, String> {
    let port = *PORT.get_or_try_init(start).await?;
    let token = random_token()?;
    let mut streams = STREAMS.lock().map_err(|_| "relay state poisoned".to_string())?;
    if streams.len() >= MAX_STREAMS {
        streams.pop_front();
    }
    streams.push_back(Upstream { token: token.clone(), url, user_agent });
    Ok(format!("http://127.0.0.1:{port}/{token}"))
}

async fn start() -> Result<u16, String> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| format!("relay bind: {e}"))?;
    let port = listener.local_addr().map_err(|e| format!("relay addr: {e}"))?.port();
    tauri::async_runtime::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((sock, _)) => {
                    tauri::async_runtime::spawn(serve(sock));
                }
                // e.g. out of file descriptors: back off instead of spinning.
                Err(_) => tokio::time::sleep(std::time::Duration::from_millis(200)).await,
            }
        }
    });
    Ok(port)
}

fn random_token() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).map_err(|e| format!("relay token: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn lookup(token: &str) -> Option<(String, String)> {
    let streams = STREAMS.lock().ok()?;
    streams
        .iter()
        .find(|s| s.token == token)
        .map(|s| (s.url.clone(), s.user_agent.clone()))
}

/// One request per connection; any failure just drops the connection
/// (MediaPlayer retries with a new range).
async fn serve(mut sock: TcpStream) {
    if let Err(Some(status)) = serve_request(&mut sock).await {
        let _ = sock.write_all(error_head(status).as_bytes()).await;
    }
    let _ = sock.shutdown().await;
}

/// `Err(Some(status))`: answer with that status. `Err(None)`: the
/// response already started (or the client left): just close.
async fn serve_request(sock: &mut TcpStream) -> Result<(), Option<&'static str>> {
    let head = read_head(sock).await.ok_or(Some("400 Bad Request"))?;
    let req = parse_request(&head)?;
    let (url, user_agent) = lookup(&req.token).ok_or(Some("404 Not Found"))?;

    let start = req.start;
    let mut resp = fetch(&url, &user_agent, start, chunk_end(start, req.end)).await?;
    let total = resp
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(content_range_total)
        .ok_or(Some("502 Bad Gateway"))?;
    let end = req.end.map_or(total - 1, |e| e.min(total - 1));
    if start > end {
        return Err(Some("416 Range Not Satisfiable"));
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();

    let status = if req.has_range { "206 Partial Content" } else { "200 OK" };
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n",
        end - start + 1
    );
    if req.has_range {
        head.push_str(&format!("Content-Range: bytes {start}-{end}/{total}\r\n"));
    }
    head.push_str("\r\n");
    sock.write_all(head.as_bytes()).await.map_err(|_| None)?;
    if req.head_only {
        return Ok(());
    }

    let mut pos = start;
    loop {
        while let Some(bytes) = resp.chunk().await.map_err(|_| None)? {
            let room = (end + 1 - pos) as usize;
            let part = &bytes[..bytes.len().min(room)];
            sock.write_all(part).await.map_err(|_| None)?;
            pos += part.len() as u64;
            if pos > end {
                return Ok(());
            }
        }
        if pos > end {
            return Ok(());
        }
        resp = fetch(&url, &user_agent, pos, chunk_end(pos, Some(end))).await.map_err(|_| None)?;
    }
}

/// Last byte of the upstream chunk that starts at `start`.
fn chunk_end(start: u64, end: Option<u64>) -> u64 {
    let cap = start + ADAPTIVE_CHUNK_BYTES - 1;
    end.map_or(cap, |e| e.min(cap))
}

async fn fetch(
    url: &str,
    user_agent: &str,
    start: u64,
    end: u64,
) -> Result<reqwest::Response, Option<&'static str>> {
    let resp = HTTP_CLIENT
        .get(url)
        .header(reqwest::header::USER_AGENT, user_agent)
        .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
        .send()
        .await
        .map_err(|_| Some("502 Bad Gateway"))?;
    match resp.status().as_u16() {
        206 => Ok(resp),
        416 => Err(Some("416 Range Not Satisfiable")),
        _ => Err(Some("502 Bad Gateway")),
    }
}

async fn read_head(sock: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        if buf.len() >= MAX_HEAD_BYTES {
            return None;
        }
        let n = sock.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    String::from_utf8(buf).ok()
}

fn error_head(status: &str) -> String {
    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
}

#[derive(Debug, PartialEq)]
struct RelayRequest {
    token: String,
    head_only: bool,
    has_range: bool,
    start: u64,
    end: Option<u64>,
}

fn parse_request(head: &str) -> Result<RelayRequest, Option<&'static str>> {
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let head_only = match first.next() {
        Some("GET") => false,
        Some("HEAD") => true,
        _ => return Err(Some("405 Method Not Allowed")),
    };
    // The WebView adds `?p=N` to keep each <video> on its own URL.
    let path = first.next().unwrap_or("");
    let token = path.split('?').next().unwrap_or("").trim_start_matches('/').to_string();
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Some("404 Not Found"));
    }
    let range = lines.find_map(|l| {
        let (name, value) = l.split_once(':')?;
        name.trim().eq_ignore_ascii_case("range").then(|| value.trim().to_string())
    });
    let (has_range, start, end) = match range {
        None => (false, 0, None),
        Some(r) => {
            let (start, end) = parse_range(&r).ok_or(Some("416 Range Not Satisfiable"))?;
            (true, start, end)
        }
    };
    Ok(RelayRequest { token, head_only, has_range, start, end })
}

/// `bytes=START-` or `bytes=START-END` (single range only).
fn parse_range(value: &str) -> Option<(u64, Option<u64>)> {
    let spec = value.strip_prefix("bytes=")?;
    let (start, end) = spec.split_once('-')?;
    let start: u64 = start.trim().parse().ok()?;
    let end = match end.trim() {
        "" => None,
        e => Some(e.parse::<u64>().ok()?),
    };
    match end {
        Some(e) if e < start => None,
        _ => Some((start, end)),
    }
}

/// Total size from `Content-Range: bytes 0-99/12345`.
fn content_range_total(value: &str) -> Option<u64> {
    value.rsplit_once('/')?.1.trim().parse().ok().filter(|t| *t > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_open_and_closed_ranges() {
        assert_eq!(parse_range("bytes=0-"), Some((0, None)));
        assert_eq!(parse_range("bytes=100-199"), Some((100, Some(199))));
        assert_eq!(parse_range("bytes=200-100"), None);
        assert_eq!(parse_range("bytes=-500"), None);
        assert_eq!(parse_range("items=0-1"), None);
    }

    #[test]
    fn parses_mediaplayer_requests() {
        let req = parse_request(
            "GET /0a1b2c HTTP/1.1\r\nUser-Agent: stagefright\r\nrange: bytes=1000-\r\n\r\n",
        )
        .unwrap();
        assert_eq!(
            req,
            RelayRequest { token: "0a1b2c".into(), head_only: false, has_range: true, start: 1000, end: None }
        );
        let req = parse_request("HEAD /ff HTTP/1.1\r\n\r\n").unwrap();
        assert!(req.head_only && !req.has_range && req.start == 0);
        let req = parse_request("GET /0a1b2c?p=7 HTTP/1.1\r\nRange: bytes=0-\r\n\r\n").unwrap();
        assert_eq!(req.token, "0a1b2c");
    }

    #[test]
    fn refuses_odd_requests() {
        assert_eq!(parse_request("POST /ff HTTP/1.1\r\n\r\n"), Err(Some("405 Method Not Allowed")));
        assert_eq!(parse_request("GET /../etc HTTP/1.1\r\n\r\n"), Err(Some("404 Not Found")));
        assert_eq!(parse_request("GET / HTTP/1.1\r\n\r\n"), Err(Some("404 Not Found")));
    }

    #[test]
    fn reads_total_size() {
        assert_eq!(content_range_total("bytes 0-99/12345"), Some(12345));
        assert_eq!(content_range_total("bytes 0-99/*"), None);
    }

    #[test]
    fn chunks_stay_small() {
        assert_eq!(chunk_end(0, None), ADAPTIVE_CHUNK_BYTES - 1);
        assert_eq!(chunk_end(10, Some(20)), 20);
        assert_eq!(chunk_end(5, Some(u64::MAX)), 5 + ADAPTIVE_CHUNK_BYTES - 1);
    }

    /// Fake CDN: serves closed ranges of `data` with 206, like googlevideo.
    async fn fake_cdn(data: Vec<u8>) -> String {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let data = data.clone();
                tokio::spawn(async move {
                    let head = read_head(&mut sock).await.unwrap();
                    let req = parse_request(&head.replace("GET /x", "GET /ab")).unwrap();
                    let end = req.end.unwrap().min(data.len() as u64 - 1);
                    let body = &data[req.start as usize..=end as usize];
                    let h = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Type: audio/mp4\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\n\r\n",
                        body.len(), req.start, end, data.len()
                    );
                    sock.write_all(h.as_bytes()).await.unwrap();
                    sock.write_all(body).await.unwrap();
                });
            }
        });
        format!("http://127.0.0.1:{port}/x")
    }

    async fn get(url: &str, range: Option<&str>) -> reqwest::Response {
        let mut req = reqwest::Client::new().get(url);
        if let Some(r) = range {
            req = req.header(reqwest::header::RANGE, r);
        }
        req.send().await.unwrap()
    }

    #[tokio::test]
    async fn relays_whole_file_across_chunks() {
        let data: Vec<u8> = (0..5 * 1024 * 1024 + 123).map(|i| (i % 251) as u8).collect();
        let local = register(fake_cdn(data.clone()).await, "ua".into()).await.unwrap();

        let resp = get(&local, None).await;
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.bytes().await.unwrap().as_ref(), &data[..]);

        let resp = get(&local, Some("bytes=3000000-")).await;
        assert_eq!(resp.status(), 206);
        let expected = format!("bytes 3000000-{}/{}", data.len() - 1, data.len());
        assert_eq!(resp.headers()["content-range"], expected.as_str());
        assert_eq!(resp.bytes().await.unwrap().as_ref(), &data[3_000_000..]);

        let resp = get(&local, Some("bytes=10-19")).await;
        assert_eq!(resp.bytes().await.unwrap().as_ref(), &data[10..20]);

        assert_eq!(get(&local, Some(&format!("bytes={}-", data.len()))).await.status(), 416);
        let unknown = format!("{}/deadbeef", local.rsplit_once('/').unwrap().0);
        assert_eq!(get(&unknown, None).await.status(), 404);
    }

    #[test]
    fn tokens_are_random_hex() {
        let a = random_token().unwrap();
        let b = random_token().unwrap();
        assert_eq!(a.len(), 32);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
