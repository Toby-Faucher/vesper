//! Looks a YouTube video up before it can be suggested (ADR 0022). YouTube's developer policies (III.E.4.j) say an app that
//! embeds a video must know whether it is "made for kids", and the answer also tells us what the player would refuse. One
//! request to one fixed host, with the server's own key, which goes nowhere else: not to clients, not to the log.

use std::fmt;
use std::net::SocketAddr;
use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderValue, Request, StatusCode, header};
use http_body_util::{BodyExt, Limited};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tracing::warn;

const HOST: &str = "www.googleapis.com";
/// Under the 3 s in which the page ties an error to what the person just did (`web/src/lib/sound-claim.ts`).
const TIMEOUT: Duration = Duration::from_millis(2500);
/// The answer about one video is a few kB; a long description makes it larger.
const ANSWER_MAX: usize = 256 * 1024;

const NO_ANSWER: &str = "YouTube did not answer. Try again in a moment.";
const NO_VIDEO: &str = "YouTube has no such video, or it is private.";
const NOT_EMBEDDABLE: &str = "The owner of that video lets it play on YouTube only.";
const AGE: &str = "That video has an age limit, so it plays on YouTube only.";
const LIVE: &str = "Live videos do not work here: they have no shared position.";

/// The API key. `Debug` never prints it.
#[derive(Clone, PartialEq, Eq)]
pub struct Key(HeaderValue);

impl Key {
    /// None when `s` cannot be a key: empty, or with a space or another character no key has.
    pub fn new(s: &str) -> Option<Key> {
        let ok = !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic());
        let mut v = HeaderValue::from_str(s).ok().filter(|_| ok)?;
        v.set_sensitive(true);
        Some(Key(v))
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

/// What the server knows about a video that can play here.
#[derive(Debug, PartialEq, Eq)]
pub struct Video {
    pub title: String,
    /// "Made for kids", so nobody may be tracked on it. Vesper tracks nobody on any video, so nothing else depends on it.
    pub made_for_kids: bool,
}

pub struct YouTube {
    key: Key,
    tls: tokio_rustls::TlsConnector,
    /// A stand-in for the API on this machine (tests).
    stub: Option<SocketAddr>,
}

impl YouTube {
    pub fn new(key: Key, stub: Option<SocketAddr>) -> Result<YouTube, String> {
        if let Some(addr) = stub {
            warn!("YouTube lookups go to {addr}, not to YouTube (tests only)");
        }
        Ok(YouTube {
            key,
            tls: crate::push::tls_client()?,
            stub,
        })
    }

    /// The video `id` (already checked by `youtube_id`), or the words for the person who suggested it.
    pub async fn look_up(&self, id: &str) -> Result<Video, &'static str> {
        let answer = tokio::time::timeout(TIMEOUT, self.ask(id))
            .await
            .unwrap_or_else(|_| Err("timed out".into()));
        match answer {
            Ok(body) => read(&body, id),
            Err(e) => {
                warn!("YouTube lookup: {e}");
                Err(NO_ANSWER)
            }
        }
    }

    async fn ask(&self, id: &str) -> Result<Vec<u8>, String> {
        let req = Request::get(format!(
            "/youtube/v3/videos?part=snippet,status,contentDetails&id={id}"
        ))
        .header(header::HOST, HOST)
        // In a header, not in the address: an address ends up in logs and error texts.
        .header("x-goog-api-key", self.key.0.clone())
        .body(Body::empty())
        .map_err(|e| e.to_string())?;
        let io = |e: std::io::Error| e.to_string();
        if let Some(addr) = self.stub {
            return exchange(TcpStream::connect(addr).await.map_err(io)?, req).await;
        }
        let tcp = TcpStream::connect((HOST, 443)).await.map_err(io)?;
        let name = rustls::pki_types::ServerName::try_from(HOST).map_err(|e| e.to_string())?;
        exchange(self.tls.connect(name, tcp).await.map_err(io)?, req).await
    }
}

/// Sends `req` and returns the body of a 200. Google's error text is not passed on: it can name the key's project.
async fn exchange<S>(s: S, req: Request<Body>) -> Result<Vec<u8>, String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut to, conn) = hyper::client::conn::http1::handshake(TokioIo::new(s))
        .await
        .map_err(|e| e.to_string())?;
    let talk = async {
        let res = to.send_request(req).await.map_err(|e| e.to_string())?;
        if res.status() != StatusCode::OK {
            let hint = match res.status().as_u16() {
                400 | 403 => ": is VESPER_YOUTUBE_API_KEY right, and is its daily quota left?",
                _ => "",
            };
            return Err(format!("answered {}{hint}", res.status().as_u16()));
        }
        let body = Limited::new(res.into_body(), ANSWER_MAX).collect().await;
        Ok(body.map_err(|e| e.to_string())?.to_bytes().to_vec())
    };
    // The connection's half runs beside it and ends with it: nothing is left behind.
    tokio::pin!(talk);
    tokio::select! {
        r = &mut talk => r,
        r = conn => match r {
            Err(e) => Err(e.to_string()),
            // Closed after the answer: what is left of it is already here.
            Ok(()) => talk.await,
        },
    }
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    items: Vec<Item>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    id: String,
    snippet: Snippet,
    status: Status,
    content_details: Details,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snippet {
    title: String,
    /// `none`, `live` or `upcoming`.
    live_broadcast_content: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    embeddable: bool,
    /// Without it the video is not played: the rule is to know.
    made_for_kids: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Details {
    #[serde(default)]
    content_rating: Rating,
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Rating {
    yt_rating: Option<String>,
}

fn read(body: &[u8], id: &str) -> Result<Video, &'static str> {
    let answer: Answer = serde_json::from_slice(body).map_err(|e| {
        warn!("YouTube lookup: an answer we cannot read: {e}");
        NO_ANSWER
    })?;
    // Ids that do not exist are left out of the list.
    let v = answer
        .items
        .into_iter()
        .find(|i| i.id == id)
        .ok_or(NO_VIDEO)?;
    if !v.status.embeddable {
        return Err(NOT_EMBEDDABLE);
    }
    if v.content_details.content_rating.yt_rating.as_deref() == Some("ytAgeRestricted") {
        return Err(AGE);
    }
    if v.snippet.live_broadcast_content != "none" {
        return Err(LIVE);
    }
    Ok(Video {
        title: v.snippet.title,
        made_for_kids: v.status.made_for_kids,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const ID: &str = "aqz-KE-bpKQ";

    fn video() -> Value {
        json!({"items": [{
            "id": ID,
            "snippet": {"title": "Big Buck Bunny", "liveBroadcastContent": "none"},
            "status": {"embeddable": true, "madeForKids": false, "privacyStatus": "public"},
            "contentDetails": {"contentRating": {}, "duration": "PT10M35S"},
        }]})
    }

    fn with(path: &str, v: Value) -> Result<Video, &'static str> {
        let mut a = video();
        *a.pointer_mut(&format!("/items/0{path}")).unwrap() = v;
        read(a.to_string().as_bytes(), ID)
    }

    #[test]
    fn a_video_plays_only_when_youtube_says_what_it_is() {
        let ok = |kids| {
            Ok(Video {
                title: "Big Buck Bunny".into(),
                made_for_kids: kids,
            })
        };
        assert_eq!(with("/status/madeForKids", json!(false)), ok(false));
        assert_eq!(with("/status/madeForKids", json!(true)), ok(true));
        assert_eq!(with("/status/madeForKids", Value::Null), Err(NO_ANSWER));
        assert_eq!(with("/status", json!({"embeddable": true})), Err(NO_ANSWER));
        assert_eq!(
            with("/status/embeddable", json!(false)),
            Err(NOT_EMBEDDABLE)
        );
        assert_eq!(
            with(
                "/contentDetails/contentRating",
                json!({"ytRating": "ytAgeRestricted"})
            ),
            Err(AGE)
        );
        assert_eq!(
            with("/snippet/liveBroadcastContent", json!("live")),
            Err(LIVE)
        );
        assert_eq!(with("/id", json!("another-one")), Err(NO_VIDEO));
        assert_eq!(read(br#"{"items":[]}"#, ID), Err(NO_VIDEO));
        assert_eq!(read(b"<html>", ID), Err(NO_ANSWER));
    }

    #[test]
    fn the_key_is_never_printed() {
        let key = Key::new("test-key-1").unwrap();
        assert_eq!(format!("{key:?} {:?}", Some(&key)), "*** Some(***)");
        for bad in ["", "a b", "a\nb", "\u{e9}"] {
            assert!(Key::new(bad).is_none(), "{bad:?}");
        }
    }

    /// Answers one request with `answer` and returns what was asked.
    async fn stub(answer: String) -> (SocketAddr, tokio::task::JoinHandle<String>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let asked = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut got = Vec::new();
            while !got.ends_with(b"\r\n\r\n") {
                got.push(s.read_u8().await.unwrap());
            }
            if answer.is_empty() {
                std::future::pending::<()>().await;
            }
            s.write_all(answer.as_bytes()).await.unwrap();
            String::from_utf8(got).unwrap()
        });
        (addr, asked)
    }

    fn client(addr: SocketAddr) -> YouTube {
        YouTube::new(Key::new("test-key-1").unwrap(), Some(addr)).unwrap()
    }

    #[tokio::test]
    async fn the_key_goes_in_a_header() {
        // In chunks, as Google answers.
        let body = video().to_string();
        let (addr, asked) = stub(format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
            body.len()
        ))
        .await;
        assert_eq!(
            client(addr).look_up(ID).await.unwrap().title,
            "Big Buck Bunny"
        );
        let asked = asked.await.unwrap().to_ascii_lowercase();
        let (line, headers) = asked.split_once("\r\n").unwrap();
        assert!(
            line.contains(&format!("&id={}", ID.to_ascii_lowercase())),
            "{line}"
        );
        assert!(!line.contains("test-key-1"), "{line}");
        assert!(headers.contains("x-goog-api-key: test-key-1"));
    }

    #[tokio::test]
    async fn a_refused_key_or_a_huge_answer_is_no_answer() {
        let (addr, _s) = stub("HTTP/1.1 403 Forbidden\r\nContent-Length: 2\r\n\r\n{}".into()).await;
        assert_eq!(client(addr).look_up(ID).await, Err(NO_ANSWER));
        let huge = "x".repeat(ANSWER_MAX + 1);
        let (addr, _s) = stub(format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{huge}",
            huge.len()
        ))
        .await;
        assert_eq!(client(addr).look_up(ID).await, Err(NO_ANSWER));
    }

    #[tokio::test]
    async fn silence_is_no_answer_in_time() {
        let (addr, _s) = stub(String::new()).await;
        let t = std::time::Instant::now();
        assert_eq!(client(addr).look_up(ID).await, Err(NO_ANSWER));
        assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    }
}
