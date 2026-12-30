//! HTTP and the WebSocket, on one tokio thread. The UI sends `Cmd`s and gets `Event`s back; it owns all state.
//!
//! Like a browser on the server's own page: the session cookie lives in a cookie jar, and every request and the
//! socket upgrade send `Origin` equal to the server's origin, which the server checks (ADR 0007).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use reqwest::cookie::{CookieStore, Jar};
use reqwest::header::{CONTENT_LENGTH, COOKIE, HeaderMap, HeaderValue, ORIGIN};
use reqwest::{Method, RequestBuilder, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::{self, Message as WsMsg, client::IntoClientRequest};
use url::Url;
use vesper_protocol::{
    ApiError, ApiErrorCode, Attachment, CLOSE_DISCONNECTED, CLOSE_SESSION_ENDED, CLOSE_UNSUPPORTED,
    ClientMsg, EditMessage, LoginReq, Me, Message, MessagePage, PinReq, ReactionReq, ReadReq,
    Secret, SendMessage, ServerMsg, UploadDone,
};

use crate::files::{self, IMAGE_MAX, Picture};
use crate::media::{self, Media};
use crate::settings::Denoise;
use crate::store::{Saved, SessionStore};
use crate::voice::check::Check;
use crate::voice::denoise::{self, MODEL_MAX, MODEL_URL};
use crate::voice::{AudioDevices, Call, Setup, VoiceCmd, VoiceEvent};

/// From the UI to the network thread.
#[derive(Debug)]
pub enum Cmd {
    /// Sign in with the session kept in the store, if there is one.
    Restore,
    Login {
        server: String,
        username: String,
        password: Secret,
    },
    /// `POST /api/signup` with an invite (a `vesper://invite` link), then signed in like `Login`.
    Signup {
        server: String,
        invite: Secret,
        username: String,
        display_name: String,
        password: Secret,
    },
    /// `POST /api/logout`, then forget the stored session.
    Logout,
    /// The server ended the session: close the socket and forget it.
    Forget,
    /// A room's newest page. `socket` is `Model::socket` when it was asked for; the answer carries it back.
    LoadLatest(i64, u32),
    LoadOlder {
        room: i64,
        before: i64,
        socket: u32,
    },
    /// The newest message id of each DM, to sort them, when an older server's `hello` does not say.
    SeedActivity(Vec<i64>),
    /// `attachments` are (tray key, upload id); the keys come back with `Sent`.
    Send {
        room: i64,
        body: String,
        reply_to: Option<i64>,
        attachments: Vec<(u64, String)>,
    },
    Edit {
        id: i64,
        body: String,
    },
    /// `PUT /api/messages/{id}/vote` (feature `polls`): an option's index, or `None` to take my vote back. The answer
    /// is `Event::Changed`.
    Vote {
        id: i64,
        option: Option<u8>,
    },
    /// `POST /api/rooms/{room}/messages` with a poll and no body: `Event::Sent`, or `Event::PollFailed`.
    SendPoll {
        room: i64,
        poll: vesper_protocol::NewPoll,
    },
    Delete(i64),
    React {
        id: i64,
        emoji: String,
        on: bool,
    },
    Pin {
        id: i64,
        on: bool,
    },
    LoadPins(i64),
    /// Sends the file at `path` as the raw body of `POST /api/rooms/{room}/uploads`.
    Upload {
        key: u64,
        room: i64,
        path: PathBuf,
    },
    CancelUpload(u64),
    /// An image attachment, decoded small for the timeline.
    FetchImage(String),
    /// An image attachment for the viewer, decoded up to `files::FULL`.
    FetchFull(String),
    /// `GET /api/users/{user_id}/avatar?v={version}`: a profile picture.
    FetchAvatar {
        user_id: String,
        version: String,
    },
    /// `GET /api/emoji/{name}?v={version}`: a custom emoji's picture (feature `custom_emoji`).
    FetchEmoji {
        name: String,
        version: String,
    },
    /// `PUT /api/emoji/{name}` with this picture (`admin::emoji_picture`); the answer is `Event::Http` with
    /// `admin:emoji-add`.
    PutEmoji {
        name: String,
        picture: Png,
    },
    /// `GET /api/search`; the answer comes back with `seq`.
    Search {
        seq: u64,
        q: vesper_protocol::SearchQuery,
    },
    /// An attachment written to `to`; `open` hands it to the system's app after.
    Download {
        id: String,
        to: PathBuf,
        open: bool,
    },
    MarkRead {
        room: i64,
        id: i64,
    },
    /// To the call engine. `Start` starts a call, ending the one before.
    Voice(VoiceCmd),
    /// The mic test outside a call: start one with these devices and filter (ending the one before), or stop.
    MicTest(Option<Setup>),
    /// `PUT /api/me/avatar` with this picture (`account::square_picture`); the answer is `Event::Http` with
    /// `account:picture`.
    PutAvatar(Png),
    /// A message on the socket. Dropped while it is down.
    Signal(ClientMsg),
    /// `POST /api/users/{user_id}/{action}`: `force-mute` (with `mute`), `stop-share`, `kick` or `disconnect`.
    Moderate {
        user_id: String,
        action: &'static str,
        mute: Option<vesper_protocol::ForceMute>,
    },
    /// `POST /api/dms`: the DM with this person, made the first time.
    OpenDm(String),
    /// Offline: try the socket now, not at the end of the wait.
    RetryNow,
    /// Fetch the signed manifest of the latest release (`update.rs`): `Event::UpdateChecked`.
    CheckUpdate,
    /// Download and check the offer's build into the update folder: `Event::UpdateDownloaded`.
    DownloadUpdate(crate::update::Offer),
    /// Check the waiting build again and swap it in: `Event::UpdateInstalled` or `Event::UpdateFailed`.
    InstallUpdate(crate::update::Staged),
    /// `GET /api/sounds`: `Event::SoundList`.
    LoadSounds,
    /// A clip's file (`sounds::url`), at most the server's 256 KiB: `Event::ClipFile`.
    FetchClip(String),
    /// `POST /api/sounds?name=` with the file at `path` as the body: `Event::SoundAdded`.
    AddSound {
        name: String,
        path: PathBuf,
    },
    /// Any other JSON route (the Settings and admin pages). The answer comes back as `Event::Http` with `tag`.
    Http {
        tag: String,
        method: Method,
        path: String,
        body: Option<Json>,
    },
}

/// A picture to send. `Debug` prints its size only.
#[derive(Clone, PartialEq, Eq)]
pub struct Png(pub Vec<u8>);

impl std::fmt::Debug for Png {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} bytes", self.0.len())
    }
}

/// A JSON body or answer that may hold a password, an invite or a reset link: `Debug` never prints it.
#[derive(Clone, PartialEq, Eq)]
pub struct Json(pub Value);

impl std::fmt::Debug for Json {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

/// From the network thread to the UI.
#[derive(Debug)]
pub enum Event {
    SignedIn {
        me: Box<Me>,
        server: String,
    },
    /// Not signed in (at start, or after sign out). `server` fills the address field; `notice` says why.
    SignedOut {
        server: Option<String>,
        notice: String,
    },
    SignInFailed(String),
    /// No keyring: signed in, but not remembered. Sent at most once per run.
    NotRemembered,
    Server(Box<ServerMsg>),
    /// The socket dropped; the next try starts after `retry_in`.
    Offline {
        retry_in: Duration,
    },
    /// A 401, or the socket closed with 4001.
    SessionEnded,
    /// A moderator disconnected you (4003). No reconnect.
    Disconnected,
    Latest {
        room: i64,
        page: MessagePage,
        socket: u32,
    },
    Older {
        room: i64,
        page: MessagePage,
        before: i64,
        socket: u32,
    },
    LoadFailed {
        room: i64,
        error: String,
        socket: u32,
    },
    Activity(Vec<(i64, i64)>),
    Sent {
        message: Box<Message>,
        keys: Vec<u64>,
    },
    SendFailed {
        room: i64,
        body: String,
        error: String,
        /// The tray keys the send attached, given back.
        keys: Vec<u64>,
    },
    ReadFailed {
        room: i64,
    },
    /// The new copy after a reaction or pin.
    Changed(Box<Message>),
    Edited(Box<Message>),
    /// A delete, reaction or pin failed.
    ChangeFailed(String),
    /// An edit failed: the edit box says why.
    EditFailed(String),
    /// A `hello` this build cannot read: the server runs a newer Vesper.
    Incompatible,
    /// The soundboard's list (ADR 0018).
    SoundList(Result<vesper_protocol::SoundList, String>),
    ClipFile {
        url: String,
        file: Result<Vec<u8>, String>,
    },
    /// An Add clip: the clip, or the server's reason in plain words.
    SoundAdded(Result<vesper_protocol::Sound, String>),
    Pins {
        room: i64,
        pins: Result<Vec<Message>, String>,
    },
    UploadProgress {
        key: u64,
        progress: f32,
    },
    Uploaded {
        key: u64,
        attachment: Attachment,
    },
    /// `fail` is `None` when the file could not be read.
    UploadFailed {
        key: u64,
        fail: Option<Fail>,
    },
    /// `None` when it did not load or decode.
    Image {
        id: String,
        picture: Option<Picture>,
    },
    /// The viewer's picture; `None` when it did not load or decode.
    Full {
        id: String,
        picture: Option<Picture>,
    },
    /// `None` when it did not load or decode.
    EmojiPicture {
        name: String,
        version: String,
        picture: Option<Picture>,
    },
    Avatar {
        user_id: String,
        version: String,
        picture: Option<Picture>,
    },
    Searched {
        seq: u64,
        page: Result<vesper_protocol::SearchPage, Fail>,
    },
    Downloaded {
        path: PathBuf,
        open: bool,
    },
    DownloadFailed(String),
    /// A new poll was not posted: why, in words.
    PollFailed(String),
    /// A moderator action's answer: the error in words when it failed.
    Moderated(Result<(), String>),
    DmOpened(Box<vesper_protocol::RoomInfo>),
    /// The answer to `Cmd::Http` with the same `tag`.
    Http {
        tag: String,
        result: Result<Json, Fail>,
    },
    /// From the mic test started with `Cmd::MicTest`: `Level` or `Failed`.
    MicTest(VoiceEvent),
    /// A newer release, `None` when there is none, or why the check failed.
    UpdateChecked(Result<Option<crate::update::Offer>, String>),
    UpdateDownloaded(Result<crate::update::Staged, String>),
    /// The new build is in place: start the watcher, which starts it, and quit.
    UpdateInstalled {
        target: PathBuf,
        version: String,
    },
    UpdateFailed(String),
    /// From the call started with `VoiceCmd::Start { call, .. }`.
    Voice {
        call: u64,
        ev: VoiceEvent,
    },
}

/// Why a request failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fail {
    Api {
        status: u16,
        code: ApiErrorCode,
    },
    /// No answer: wrong address, server down, no network.
    Network,
    /// An answer that is not from a Vesper server.
    NotVesper,
}

impl Fail {
    pub fn unauthorized(self) -> bool {
        matches!(self, Fail::Api { status: 401, .. })
    }

    /// Trying again may help: no answer, or the server failed (5xx). Not a full disk (507), too large or a limit.
    pub fn worth_retrying(self) -> bool {
        match self {
            Fail::Network => true,
            Fail::Api { status, .. } => status >= 500 && status != 507,
            Fail::NotVesper => false,
        }
    }

    /// Plain words for the error, the same texts as `web/src/lib/api.ts`.
    pub fn text(self) -> &'static str {
        let code = match self {
            Fail::Network => {
                return "Could not reach the server. Check the address and your connection.";
            }
            Fail::NotVesper => return "That address does not answer like a Vesper server.",
            Fail::Api { code, .. } => code,
        };
        match code {
            ApiErrorCode::BadRequest => "The server did not accept that. Check what you typed.",
            ApiErrorCode::Unauthorized => "You are signed out. Sign in again.",
            ApiErrorCode::Forbidden => "You are not allowed to do that.",
            ApiErrorCode::NotFound => "That was not found.",
            ApiErrorCode::Conflict => "That name is already taken.",
            ApiErrorCode::RateLimited => "Too many tries. Wait a minute and try again.",
            ApiErrorCode::TooLarge => "That is too large.",
            ApiErrorCode::QuotaFull => "The server is out of space for uploads.",
            ApiErrorCode::InviteInvalid | ApiErrorCode::ResetInvalid => "That link does not work.",
            ApiErrorCode::Internal => "Something went wrong on the server. Try again.",
        }
    }

    /// The text for a failed signup: the web's for a link that does not work.
    pub fn signup_text(self) -> &'static str {
        match self {
            Fail::Api {
                code: ApiErrorCode::InviteInvalid,
                ..
            } => "This invite link does not work. Ask the person who sent it for a new one.",
            f => f.login_text(),
        }
    }

    /// The text for a failed sign in.
    pub fn login_text(self) -> &'static str {
        match self {
            Fail::Api { status: 401, .. } => "Wrong username or password.",
            // The Origin check: the address typed is not the one the server is set up with.
            Fail::Api { status: 403, .. } => {
                "The server refused this address. Use the address you open Vesper at in a browser."
            }
            f => f.text(),
        }
    }
}

/// The origin of what the user typed: `vesper.example.com` becomes `https://vesper.example.com`. Lowercase host,
/// no default port, no path, so it matches the server's `VESPER_ORIGIN` byte for byte. `None` if it is not one.
pub fn origin_of(input: &str) -> Option<Url> {
    let s = input.trim();
    let s = if s.contains("://") {
        s.to_string()
    } else {
        format!("https://{s}")
    };
    let u = Url::parse(&s).ok()?;
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none_or(str::is_empty) {
        return None;
    }
    Url::parse(&u.origin().ascii_serialization()).ok()
}

/// Plain `http` to a host that is not this computer or a home network: the password and the session cross the
/// network in clear. The sign in says so; it does not refuse, so a LAN or a dev server still works.
pub fn insecure(input: &str) -> bool {
    use url::Host;
    let Some(u) = origin_of(input) else {
        return false;
    };
    let local = match u.host() {
        Some(Host::Domain(d)) => {
            d == "localhost"
                || [".localhost", ".local", ".lan", ".home.arpa"]
                    .iter()
                    .any(|s| d.ends_with(s))
        }
        Some(Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Some(Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.is_unicast_link_local() || (ip.segments()[0] & 0xfe00) == 0xfc00
        }
        None => true,
    };
    u.scheme() == "http" && !local
}

/// One server, one cookie jar.
#[derive(Clone)]
pub struct Api {
    http: reqwest::Client,
    jar: Arc<Jar>,
    base: Url,
    /// `base` without the trailing slash: the `Origin` header.
    pub origin: String,
    /// The server's largest upload, once signed in: no download is larger.
    pub upload_max: u64,
    /// This server's pictures kept on disk, if any.
    pub media: Option<Media>,
}

impl Api {
    /// `cookie` is the `name=value` pairs of a stored session.
    pub fn new(base: Url, cookie: Option<&str>) -> Api {
        // Two TLS providers are in the tree (GPUI brings ring); name one for reqwest and the socket.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let origin = base.origin().ascii_serialization();
        let jar = Arc::new(Jar::default());
        // A restored cookie gets back the flags a browser would hold: `Secure` on https, so it never goes out over
        // plain http, as the server's `__Host-` cookie requires.
        let secure = if base.scheme() == "https" {
            "; Secure"
        } else {
            ""
        };
        for pair in cookie.into_iter().flat_map(|c| c.split("; ")) {
            jar.add_cookie_str(&format!("{pair}; Path=/; HttpOnly{secure}"), &base);
        }
        let mut headers = HeaderMap::new();
        headers.insert(
            ORIGIN,
            HeaderValue::from_str(&origin).expect("an origin is ASCII"),
        );
        // So a later server can answer `/api` in shapes this build reads (ADR 0017).
        headers.insert(
            PROTOCOL_HEADER,
            HeaderValue::from(vesper_protocol::PROTOCOL),
        );
        let http = reqwest::Client::builder()
            .cookie_provider(jar.clone())
            .default_headers(headers)
            .user_agent(concat!("vesper-desktop/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()
            .expect("the HTTP client builds");
        Api {
            http,
            jar,
            base,
            origin,
            upload_max: u64::MAX,
            media: None,
        }
    }

    /// The session cookie as `name=value`, as it would be sent to the server.
    pub fn cookie(&self) -> Option<String> {
        self.jar
            .cookies(&self.base)
            .and_then(|v| v.to_str().ok().map(String::from))
    }

    async fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<T, Fail> {
        let url = self.base.join(path).map_err(|_| Fail::NotVesper)?;
        let mut req = self.http.request(method, url);
        if let Some(b) = body {
            req = req.json(&b);
        }
        Self::answer(req).await
    }

    async fn answer<T: DeserializeOwned>(req: RequestBuilder) -> Result<T, Fail> {
        let res = req.send().await.map_err(|_| Fail::Network)?;
        let status = res.status();
        if !status.is_success() {
            let body = res.bytes().await.unwrap_or_default();
            let code = match serde_json::from_slice::<ApiError>(&body) {
                Ok(e) => e.code,
                // A newer server's error code, or a 401 with a body this build cannot read: still a lost session.
                Err(_) if status == StatusCode::UNAUTHORIZED => ApiErrorCode::Unauthorized,
                Err(_)
                    if serde_json::from_slice::<Value>(&body)
                        .is_ok_and(|v| v["code"].is_string()) =>
                {
                    ApiErrorCode::Internal
                }
                Err(_) => return Err(Fail::NotVesper),
            };
            return Err(Fail::Api {
                status: status.as_u16(),
                code,
            });
        }
        if status == StatusCode::NO_CONTENT {
            return serde_json::from_value(Value::Null).map_err(|_| Fail::NotVesper);
        }
        res.json().await.map_err(|_| Fail::NotVesper)
    }

    pub async fn login(&self, username: String, password: Secret) -> Result<Me, Fail> {
        let body = serde_json::to_value(LoginReq { username, password }).expect("json");
        self.call(Method::POST, "/api/login", Some(body)).await
    }

    pub async fn signup(&self, req: vesper_protocol::SignupReq) -> Result<Me, Fail> {
        let body = serde_json::to_value(req).expect("json");
        self.call(Method::POST, "/api/signup", Some(body)).await
    }

    pub async fn me(&self) -> Result<Me, Fail> {
        self.call(Method::GET, "/api/me", None).await
    }

    pub async fn logout(&self) -> Result<(), Fail> {
        self.call(Method::POST, "/api/logout", None).await
    }

    /// `query` is empty for the newest page, or `&before=<id>`.
    pub async fn messages(&self, room: i64, limit: u32, query: &str) -> Result<MessagePage, Fail> {
        self.call(
            Method::GET,
            &format!("/api/rooms/{room}/messages?limit={limit}{query}"),
            None,
        )
        .await
    }

    pub async fn send(&self, room: i64, msg: SendMessage) -> Result<Message, Fail> {
        let b = serde_json::to_value(msg).expect("json");
        self.call(
            Method::POST,
            &format!("/api/rooms/{room}/messages"),
            Some(b),
        )
        .await
    }

    /// `PATCH`, `DELETE` or `PUT` on `/api/messages/{id}{path}`.
    pub async fn change<T: DeserializeOwned>(
        &self,
        method: Method,
        id: i64,
        path: &str,
        body: Option<Value>,
    ) -> Result<T, Fail> {
        self.call(method, &format!("/api/messages/{id}{path}"), body)
            .await
    }

    pub async fn pins(&self, room: i64) -> Result<Vec<Message>, Fail> {
        self.call(Method::GET, &format!("/api/rooms/{room}/pins"), None)
            .await
    }

    /// Streams the file at `path` up, calling `progress` with the share sent so far. `Err(None)`: unreadable.
    pub async fn upload(
        &self,
        room: i64,
        path: &std::path::Path,
        progress: impl Fn(f32) + Send + Sync + 'static,
    ) -> Result<Attachment, Option<Fail>> {
        use tokio::io::AsyncReadExt;
        let file = tokio::fs::File::open(path).await.map_err(|_| None)?;
        let size = file.metadata().await.map_err(|_| None)?.len();
        let name = path
            .file_name()
            .map_or("file".into(), |n| n.to_string_lossy().into_owned());
        let mut url = self
            .base
            .join(&format!("/api/rooms/{room}/uploads"))
            .map_err(|_| Some(Fail::NotVesper))?;
        url.query_pairs_mut().append_pair("name", &name);
        let progress = Arc::new(progress);
        let stream = futures_util::stream::unfold((file, 0u64), move |(mut f, sent)| {
            let progress = progress.clone();
            async move {
                let mut buf = vec![0; 64 * 1024];
                match f.read(&mut buf).await {
                    Ok(0) => None,
                    Ok(n) => {
                        buf.truncate(n);
                        let sent = sent + n as u64;
                        progress(sent as f32 / size.max(1) as f32);
                        Some((Ok::<_, std::io::Error>(buf), (f, sent)))
                    }
                    Err(e) => Some((Err(e), (f, sent))),
                }
            }
        });
        let req = self
            .http
            .post(url)
            .header(CONTENT_LENGTH, size)
            .body(reqwest::Body::wrap_stream(stream))
            // The server cuts off a slow upload itself; this only ends one that hangs.
            .timeout(Duration::from_secs(3600));
        Self::answer::<UploadDone>(req)
            .await
            .map(|d| d.attachment)
            .map_err(Some)
    }

    /// An uploaded file, at most `max` bytes. The id must be the server's 32 hex.
    pub async fn download(&self, id: &str, max: u64) -> Result<Vec<u8>, Fail> {
        let mut res = self.get_upload(id).await?;
        let mut bytes = vec![];
        while let Some(chunk) = res.chunk().await.map_err(|_| Fail::Network)? {
            if (bytes.len() + chunk.len()) as u64 > max {
                return Err(TOO_LARGE);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    /// An inline picture, decoded: from the disk when kept there, else downloaded (at most `IMAGE_MAX`), decoded and
    /// kept at its decoded size.
    pub async fn picture(&self, id: &str) -> (Result<(), Fail>, Option<Picture>) {
        let Some(m) = self.media.clone() else {
            return decoded(self.download(id, IMAGE_MAX).await, None).await;
        };
        let (m2, key) = (m.clone(), id.to_string());
        let kept = tokio::task::spawn_blocking(move || {
            m2.upload(&key, IMAGE_MAX)
                .and_then(|b| files::decode_picture(&b))
        })
        .await;
        if let Ok(Some(p)) = kept {
            return (Ok(()), Some(p));
        }
        let bytes = match self.download(id, IMAGE_MAX).await {
            Ok(b) => b,
            Err(f) => return (Err(f), None),
        };
        // Kept before it is sent on: a first load waits for the encode too (a few ms beside the download), and the
        // next run finds it.
        let key = id.to_string();
        let picture = tokio::task::spawn_blocking(move || {
            let p = files::decode_picture(&bytes)?;
            match files::kept_form(&p) {
                Some(small) => m.put_upload(&key, &small),
                None => m.put_upload(&key, &bytes), // animated: as it came
            }
            Some(p)
        })
        .await
        .ok()
        .flatten();
        (Ok(()), picture)
    }

    /// [`Api::avatar`] through the disk, as [`Api::picture`].
    pub async fn cached_avatar(&self, user_id: &str, version: &str) -> Result<Vec<u8>, Fail> {
        let Some(m) = self.media.clone() else {
            return self.avatar(user_id, version).await;
        };
        let (m2, u, v) = (m.clone(), user_id.to_string(), version.to_string());
        let kept = tokio::task::spawn_blocking(move || m2.avatar(&u, &v)).await;
        if let Ok(Some(bytes)) = kept {
            return Ok(bytes);
        }
        let bytes = self.avatar(user_id, version).await?;
        let (keep, u, v) = (bytes.clone(), user_id.to_string(), version.to_string());
        let _ = tokio::task::spawn_blocking(move || m.put_avatar(&u, &v, &keep)).await;
        Ok(bytes)
    }

    /// An uploaded file written to `to` as it comes, at most `upload_max` bytes. It goes to `<to>.part` first and is
    /// renamed when whole, so a broken download leaves nothing. `Err(None)`: the file could not be written.
    pub async fn download_to(&self, id: &str, to: &Path) -> Result<(), Option<Fail>> {
        use tokio::io::AsyncWriteExt;
        let mut res = self.get_upload(id).await.map_err(Some)?;
        if let Some(dir) = to.parent() {
            tokio::fs::create_dir_all(dir).await.map_err(|_| None)?;
        }
        let mut part = to.as_os_str().to_owned();
        part.push(".part");
        let mut f = tokio::fs::File::create(&part).await.map_err(|_| None)?;
        let wrote = async {
            let mut n = 0u64;
            while let Some(chunk) = res.chunk().await.map_err(|_| Some(Fail::Network))? {
                n += chunk.len() as u64;
                if n > self.upload_max {
                    return Err(Some(TOO_LARGE));
                }
                f.write_all(&chunk).await.map_err(|_| None)?;
            }
            f.flush().await.map_err(|_| None)
        }
        .await;
        drop(f);
        let done = match wrote {
            Ok(()) => tokio::fs::rename(&part, to).await.map_err(|_| None),
            Err(e) => Err(e),
        };
        if done.is_err() {
            let _ = tokio::fs::remove_file(&part).await;
        }
        done
    }

    /// `GET /api/uploads/{id}`, answered with success. The id must be the server's 32 hex.
    async fn get_upload(&self, id: &str) -> Result<reqwest::Response, Fail> {
        if !files::valid_id(id) {
            return Err(Fail::NotVesper);
        }
        self.get_ok(&format!("/api/uploads/{id}"), &[]).await
    }

    /// A GET answered with success, with the query pairs `query` encoded.
    async fn get_ok(&self, path: &str, query: &[(&str, &str)]) -> Result<reqwest::Response, Fail> {
        let mut url = self.base.join(path).map_err(|_| Fail::NotVesper)?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let res = self
            .http
            .get(url)
            .timeout(Duration::from_secs(600))
            .send()
            .await
            .map_err(|_| Fail::Network)?;
        if !res.status().is_success() {
            let status = res.status().as_u16();
            let code = res
                .json::<ApiError>()
                .await
                .map_or(ApiErrorCode::Internal, |e| e.code);
            return Err(Fail::Api { status, code });
        }
        Ok(res)
    }

    pub async fn sounds(&self) -> Result<vesper_protocol::SoundList, Fail> {
        self.call(Method::GET, "/api/sounds", None).await
    }

    /// A soundboard clip's file. Only the server's own clip path; at most 256 KiB (the database's limit).
    pub async fn clip(&self, url: &str) -> Result<Vec<u8>, Fail> {
        let (path, v) = url.split_once("?v=").ok_or(Fail::NotVesper)?;
        let ok = path
            .strip_prefix("/api/sounds/")
            .and_then(|p| p.strip_suffix("/audio"))
            .is_some_and(|id| id.parse::<i64>().is_ok());
        if !ok
            || !v
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b.is_ascii_alphanumeric())
        {
            return Err(Fail::NotVesper);
        }
        let mut res = self.get_ok(path, &[("v", v)]).await?;
        let mut bytes = vec![];
        while let Some(chunk) = res.chunk().await.map_err(|_| Fail::Network)? {
            if bytes.len() + chunk.len() > 256 * 1024 {
                return Err(TOO_LARGE);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    /// `POST /api/sounds?name=`: the file as the raw body. A refusal comes back in the server's words when it gave
    /// a reason (a 400: not audio, silent, too long), else in the usual ones.
    pub async fn add_sound(
        &self,
        name: &str,
        path: &Path,
    ) -> Result<vesper_protocol::Sound, String> {
        let body = tokio::fs::read(path)
            .await
            .map_err(|_| "That file could not be read.".to_string())?;
        if body.len() > vesper_protocol::SOUND_MAX_BYTES as usize {
            return Err(crate::sounds::TOO_BIG.into());
        }
        let mut url = self
            .base
            .join("/api/sounds")
            .map_err(|_| Fail::NotVesper.text().to_string())?;
        url.query_pairs_mut().append_pair("name", name);
        let res = self
            .http
            .post(url)
            .body(body)
            .send()
            .await
            .map_err(|_| Fail::Network.text().to_string())?;
        let status = res.status().as_u16();
        if res.status().is_success() {
            return res.json().await.map_err(|_| Fail::NotVesper.text().into());
        }
        let e = res.json::<ApiError>().await.ok();
        Err(crate::sounds::refusal(
            status,
            e.as_ref().map_or("", |e| e.message.as_str()),
        ))
    }

    /// `PUT /api/me/avatar`: the raw picture; the answer is my `UserInfo`.
    pub async fn put_avatar(&self, picture: Vec<u8>) -> Result<Value, Fail> {
        let url = self
            .base
            .join("/api/me/avatar")
            .map_err(|_| Fail::NotVesper)?;
        Self::answer(self.http.put(url).body(picture)).await
    }

    /// `PUT /api/emoji/{name}`: the raw picture; the answer is the new `CustomEmoji`.
    pub async fn put_emoji(&self, name: &str, picture: Vec<u8>) -> Result<Value, Fail> {
        if !vesper_protocol::valid_emoji_name(name) {
            return Err(Fail::NotVesper);
        }
        let url = self
            .base
            .join(&format!("/api/emoji/{name}"))
            .map_err(|_| Fail::NotVesper)?;
        Self::answer(self.http.put(url).body(picture)).await
    }

    /// A custom emoji's picture, at most the server's 256 KiB. The name must be a valid one.
    pub async fn emoji(&self, name: &str, version: &str) -> Result<Vec<u8>, Fail> {
        if !vesper_protocol::valid_emoji_name(name) {
            return Err(Fail::NotVesper);
        }
        let mut res = self
            .get_ok(&format!("/api/emoji/{name}"), &[("v", version)])
            .await?;
        let mut bytes = vec![];
        while let Some(chunk) = res.chunk().await.map_err(|_| Fail::Network)? {
            if bytes.len() + chunk.len() > vesper_protocol::EMOJI_MAX_BYTES {
                return Err(TOO_LARGE);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    /// A profile picture, at most the server's 512 KiB. The id must be the server's 32 hex.
    pub async fn avatar(&self, user_id: &str, version: &str) -> Result<Vec<u8>, Fail> {
        if !files::valid_id(user_id) {
            return Err(Fail::NotVesper);
        }
        let mut res = self
            .get_ok(&format!("/api/users/{user_id}/avatar"), &[("v", version)])
            .await?;
        let mut bytes = vec![];
        while let Some(chunk) = res.chunk().await.map_err(|_| Fail::Network)? {
            if bytes.len() + chunk.len() > 512 * 1024 {
                return Err(TOO_LARGE);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    /// `GET /api/search`: the fields that are set, as query pairs.
    pub async fn search(
        &self,
        q: &vesper_protocol::SearchQuery,
    ) -> Result<vesper_protocol::SearchPage, Fail> {
        let num = |v: Option<i64>| v.map(|n| n.to_string());
        let (room, from, to, before) = (num(q.room_id), num(q.from), num(q.to), num(q.before));
        let mut pairs = vec![("q", q.q.as_str())];
        for (k, v) in [
            ("room_id", &room),
            ("from", &from),
            ("to", &to),
            ("before", &before),
        ] {
            if let Some(v) = v {
                pairs.push((k, v));
            }
        }
        if let Some(a) = &q.author_id {
            pairs.push(("author_id", a));
        }
        let res = self.get_ok("/api/search", &pairs).await?;
        res.json().await.map_err(|_| Fail::NotVesper)
    }

    pub async fn mark_read(&self, room: i64, id: i64) -> Result<(), Fail> {
        let b = serde_json::to_value(ReadReq { last_read_id: id }).expect("json");
        self.call(Method::PUT, &format!("/api/rooms/{room}/read"), Some(b))
            .await
    }

    /// The DeepFilterNet model the web app loads, from `/dsp/`. It is checked by the caller. The error says why in a
    /// few words, for "DeepFilterNet is not available (...)".
    pub async fn model(&self) -> Result<Vec<u8>, String> {
        let url = self.base.join(MODEL_URL).map_err(|e| e.to_string())?;
        let mut res = self
            .http
            .get(url)
            .timeout(Duration::from_secs(300)) // 8 MB on a slow link
            .send()
            .await
            .map_err(|_| "the server did not answer".to_string())?;
        if !res.status().is_success() {
            return Err(format!("the server has no model: {}", res.status()));
        }
        let mut bytes = vec![];
        while let Some(chunk) = res
            .chunk()
            .await
            .map_err(|_| "the download broke off".to_string())?
        {
            if bytes.len() + chunk.len() > MODEL_MAX {
                return Err("the server sent something too large".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    /// Opens `/ws` with the cookie and the `Origin` header.
    pub async fn connect(
        &self,
    ) -> Result<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        Fail,
    > {
        let url = ws_url(&self.origin);
        let mut req = url.into_client_request().map_err(|_| Fail::NotVesper)?;
        let h = req.headers_mut();
        h.insert(
            ORIGIN,
            HeaderValue::from_str(&self.origin).expect("an origin is ASCII"),
        );
        if let Some(c) = self.jar.cookies(&self.base) {
            h.insert(COOKIE, c);
        }
        // A handshake that hangs would leave no Offline banner and nothing for Try now to cut short.
        // TCP_NODELAY (the `true`): signaling is small frames, and Nagle would hold a second one
        // back until the server's delayed ACK, about 40 ms on Linux.
        let connect = tokio_tungstenite::connect_async_with_config(req, None, true);
        let Ok(r) = tokio::time::timeout(CONNECT_TIMEOUT, connect).await else {
            return Err(Fail::Network);
        };
        match r {
            Ok((ws, _)) => Ok(ws),
            Err(tungstenite::Error::Http(r)) => Err(Fail::Api {
                status: r.status().as_u16(),
                code: ApiErrorCode::Unauthorized,
            }),
            Err(_) => Err(Fail::Network),
        }
    }
}

/// Messages per history page, as in the web app.
pub const PAGE: u32 = 50;
/// The retry count starts over only after a socket stayed up this long.
const STABLE: Duration = Duration::from_secs(10);
/// The app sends `ping` this often and the server answers `pong`, so a working socket is never quiet for long.
const PING_EVERY: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 10_000 });
/// Nothing at all from the server for this long: the socket is dead (laptop sleep, a NAT timeout, a stalled tunnel), as
/// on the web (`SILENT_MS`). The server keeps a call for a resume meanwhile.
const READ_TIMEOUT: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 25_000 });
const CONNECT_TIMEOUT: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 15_000 });

/// Retry `n` waits a random 50 to 100% of min(30 s, 2 s * 2^n), like the web app.
pub fn backoff(n: u32) -> Duration {
    use std::hash::{BuildHasher, Hasher};
    let base = 2000u64.saturating_mul(1 << n.min(5)).min(30_000);
    let r = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
        % 1000;
    Duration::from_millis(base / 2 + base * r / 2000)
}

/// Starts the network thread. It stops when every `Cmd` sender is dropped. Calls open their audio from `devices`.
pub fn start(
    store: Arc<dyn SessionStore>,
    devices: Arc<dyn AudioDevices>,
) -> (UnboundedSender<Cmd>, UnboundedReceiver<Event>) {
    start_with_media(store, devices, None)
}

/// [`start`], keeping pictures under `media` between runs (`media.rs`); the app passes `<cache dir>/Vesper/media`.
pub fn start_with_media(
    store: Arc<dyn SessionStore>,
    devices: Arc<dyn AudioDevices>,
    media: Option<PathBuf>,
) -> (UnboundedSender<Cmd>, UnboundedReceiver<Event>) {
    let (cmd_tx, cmd_rx) = unbounded_channel();
    let (tx, ev_rx) = unbounded_channel();
    std::thread::Builder::new()
        .name("vesper-net".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            rt.block_on(
                Net {
                    store,
                    devices,
                    tx,
                    conn: None,
                    call: None,
                    check: None,
                    uploads: HashMap::new(),
                    warned: false,
                    media,
                }
                .run(cmd_rx),
            );
        })
        .expect("the network thread starts");
    (cmd_tx, ev_rx)
}

struct Conn {
    api: Api,
    socket: JoinHandle<()>,
    /// Cuts the socket's wait before its next try.
    retry: Arc<tokio::sync::Notify>,
    /// Messages for the socket.
    out: UnboundedSender<ClientMsg>,
    /// REST requests in flight: aborted with the session, so a late answer (a 401, another server's messages) never
    /// reaches the next one.
    requests: Vec<JoinHandle<()>>,
}

struct Net {
    store: Arc<dyn SessionStore>,
    devices: Arc<dyn AudioDevices>,
    tx: UnboundedSender<Event>,
    conn: Option<Conn>,
    call: Option<Call>,
    check: Option<Check>,
    /// Running uploads by tray key, so Cancel can stop them.
    uploads: HashMap<u64, JoinHandle<()>>,
    /// NotRemembered was sent.
    warned: bool,
    /// Where pictures are kept between runs, if anywhere.
    media: Option<PathBuf>,
}

const SESSION_ENDED: &str = "Your session ended. Sign in again.";

impl Net {
    async fn run(mut self, mut rx: UnboundedReceiver<Cmd>) {
        if let Some(root) = self.media.clone() {
            tokio::task::spawn_blocking(move || media::prune(&root, media::CAP));
        }
        while let Some(cmd) = rx.recv().await {
            self.handle(cmd).await;
        }
        self.drop_conn();
    }

    /// DeepFilterNet's model for a call or a mic test: it starts with the noise gate, and the model joins once loaded.
    fn denoiser(&self, mode: Denoise) -> std::sync::mpsc::Receiver<denoise::Loaded> {
        let (loaded, denoiser) = std::sync::mpsc::channel();
        if mode == Denoise::DeepFilter {
            let api = self.conn.as_ref().map(|c| c.api.clone());
            tokio::spawn(async move {
                let fetch = async {
                    match api {
                        Some(api) => api.model().await,
                        None => Err("not signed in".into()),
                    }
                };
                let _ = loaded.send(denoise::load(denoise::cache_path(), fetch).await);
            });
        }
        denoiser
    }

    fn emit(&self, ev: Event) {
        let _ = self.tx.send(ev);
    }

    /// Ends the socket and any call.
    fn drop_conn(&mut self) -> Option<Api> {
        (self.call, self.check) = (None, None);
        for (_, u) in self.uploads.drain() {
            u.abort();
        }
        let c = self.conn.take()?;
        c.socket.abort();
        for r in &c.requests {
            r.abort();
        }
        Some(c.api)
    }

    /// Runs a store call off the runtime thread: the keyring may block on D-Bus.
    async fn store<T: Send + 'static>(
        &mut self,
        f: impl FnOnce(&dyn SessionStore) -> Result<T, String> + Send + 'static,
    ) -> Option<T> {
        let store = self.store.clone();
        match tokio::task::spawn_blocking(move || f(&*store)).await {
            Ok(Ok(v)) => Some(v),
            _ => {
                if !std::mem::replace(&mut self.warned, true) {
                    self.emit(Event::NotRemembered);
                }
                None
            }
        }
    }

    fn signed_in(&mut self, mut api: Api, me: Me) {
        self.drop_conn();
        api.upload_max = me.upload_max.try_into().unwrap_or(0);
        api.media = self.media_of(&api.origin);
        let (out, out_rx) = unbounded_channel();
        let retry = Arc::new(tokio::sync::Notify::new());
        let socket = tokio::spawn(socket(api.clone(), self.tx.clone(), out_rx, retry.clone()));
        let server = api.origin.clone();
        self.conn = Some(Conn {
            api,
            socket,
            retry,
            out,
            requests: vec![],
        });
        self.emit(Event::SignedIn {
            me: Box::new(me),
            server,
        });
    }

    /// A client for the address typed, or `SignInFailed` when it is not one.
    fn api_for(&self, server: &str) -> Option<Api> {
        let Some(base) = origin_of(server) else {
            let e = "Enter the server address, like https://vesper.example.com.";
            self.emit(Event::SignInFailed(e.into()));
            return None;
        };
        Some(Api::new(base, None))
    }

    /// Keeps the new session and connects, or says why the sign in failed.
    async fn after_sign_in(&mut self, api: Api, me: Result<Me, &'static str>) {
        match me {
            Ok(me) => {
                if let Some(cookie) = api.cookie() {
                    let saved = Saved {
                        server: api.origin.clone(),
                        cookie: cookie.into(),
                    };
                    self.store(move |s| s.save(&saved)).await;
                }
                self.signed_in(api, me);
            }
            Err(e) => self.emit(Event::SignInFailed(e.into())),
        }
    }

    async fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Restore => self.restore().await,
            Cmd::Login {
                server,
                username,
                password,
            } => {
                let Some(api) = self.api_for(&server) else {
                    return;
                };
                let me = api.login(username, password).await;
                self.after_sign_in(api, me.map_err(Fail::login_text)).await;
            }
            Cmd::Signup {
                server,
                invite,
                username,
                display_name,
                password,
            } => {
                let Some(api) = self.api_for(&server) else {
                    return;
                };
                let req = vesper_protocol::SignupReq {
                    invite,
                    username,
                    password,
                    display_name,
                };
                let me = api.signup(req).await;
                self.after_sign_in(api, me.map_err(Fail::signup_text)).await;
            }
            Cmd::Logout => {
                // The socket first, so the server's 4001 for this logout is not read as a session ended elsewhere.
                let api = self.drop_conn();
                if let Some(api) = &api {
                    let _ = api.logout().await; // signed out here either way
                    if let Some(m) = api.media.clone() {
                        let _ = tokio::task::spawn_blocking(move || m.clear()).await;
                    }
                }
                self.store(|s| s.clear()).await;
                self.emit(Event::SignedOut {
                    server: api.map(|a| a.origin),
                    notice: String::new(),
                });
            }
            Cmd::Forget => {
                self.drop_conn();
                self.store(|s| s.clear()).await;
            }
            Cmd::Signal(m) => {
                if let Some(c) = &self.conn {
                    let _ = c.out.send(m);
                }
            }
            Cmd::CheckUpdate => {
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    use crate::update as u;
                    let target = u::target();
                    let replace = u::can_replace(target.as_deref(), |k| std::env::var_os(k));
                    let platform = u::platform(std::env::var_os("APPIMAGE").is_some());
                    let bad = u::bad_versions(&u::dir());
                    let r = u::check(
                        &u::Source::release(),
                        vesper_protocol::VERSION,
                        platform,
                        replace,
                        &bad,
                    )
                    .await
                    .map_err(|e| e.to_string());
                    if let Err(e) = &r {
                        log::warn!("update check: {e}");
                    }
                    let _ = tx.send(Event::UpdateChecked(r));
                });
            }
            Cmd::DownloadUpdate(o) => {
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    use crate::update as u;
                    let r = u::download(&u::Source::release(), o, &u::dir())
                        .await
                        .map_err(|e| e.to_string());
                    if let Err(e) = &r {
                        log::warn!("update download: {e}");
                    }
                    let _ = tx.send(Event::UpdateDownloaded(r));
                });
            }
            Cmd::InstallUpdate(s) => {
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let done = tokio::task::spawn_blocking(move || {
                        let target =
                            crate::update::target().ok_or("Vesper could not find its own file.")?;
                        crate::update::install(&s, &target, crate::update::KEYS)?;
                        Ok::<_, String>(Event::UpdateInstalled {
                            target,
                            version: s.offer.version,
                        })
                    })
                    .await;
                    let ev = match done {
                        Ok(Ok(ev)) => ev,
                        Ok(Err(e)) => Event::UpdateFailed(e),
                        Err(_) => Event::UpdateFailed("The update could not be installed.".into()),
                    };
                    if let Event::UpdateFailed(e) = &ev {
                        log::warn!("update install: {e}");
                    }
                    let _ = tx.send(ev);
                });
            }
            Cmd::RetryNow => {
                if let Some(c) = &self.conn {
                    c.retry.notify_one();
                }
            }
            Cmd::Voice(VoiceCmd::Start { call, setup }) => {
                (self.call, self.check) = (None, None); // the old call's thread ends first, and a mic test
                let denoiser = self.denoiser(setup.denoise);
                let tx = self.tx.clone();
                let emit = move |ev| drop(tx.send(Event::Voice { call, ev }));
                self.call = Some(Call::start(self.devices.clone(), setup, denoiser, emit));
            }
            Cmd::MicTest(setup) => {
                self.check = None;
                if let Some(setup) = setup {
                    let denoiser = self.denoiser(setup.denoise);
                    let tx = self.tx.clone();
                    let emit = move |ev| drop(tx.send(Event::MicTest(ev)));
                    self.check = Some(Check::start(self.devices.clone(), setup, denoiser, emit));
                }
            }
            Cmd::Upload { key, room, path } => {
                let Some(c) = &self.conn else { return };
                let (api, tx) = (c.api.clone(), self.tx.clone());
                self.uploads.retain(|_, h| !h.is_finished());
                self.uploads.insert(
                    key,
                    tokio::spawn(async move {
                        let shown = std::sync::atomic::AtomicU32::new(0);
                        let ptx = tx.clone();
                        // At most one event per percent.
                        let progress = move |p: f32| {
                            let pct = (p * 100.0) as u32;
                            if shown.swap(pct, std::sync::atomic::Ordering::Relaxed) != pct {
                                let _ = ptx.send(Event::UploadProgress { key, progress: p });
                            }
                        };
                        let progress = Arc::new(progress);
                        let mut tries = 0;
                        let r = loop {
                            let p = progress.clone();
                            let r = api.upload(room, &path, move |x| p(x)).await;
                            match r {
                                Err(Some(f)) if f.worth_retrying() && tries < UPLOAD_RETRIES => {
                                    tries += 1;
                                    tokio::time::sleep(retry_wait(tries)).await;
                                    progress(0.0);
                                }
                                r => break r,
                            }
                        };
                        let ev = match r {
                            Ok(attachment) => {
                                // A pasted picture was ours to make; it is on the server now.
                                if path.starts_with(files::cache_dir("paste")) {
                                    let _ = tokio::fs::remove_file(&path).await;
                                }
                                Event::Uploaded { key, attachment }
                            }
                            Err(Some(f)) if f.unauthorized() => Event::SessionEnded,
                            Err(fail) => Event::UploadFailed { key, fail },
                        };
                        let _ = tx.send(ev);
                    }),
                );
            }
            // Dropping the request ends it; the server deletes the partial file.
            Cmd::CancelUpload(key) => {
                if let Some(h) = self.uploads.remove(&key) {
                    h.abort();
                }
            }
            Cmd::Voice(VoiceCmd::Stop) => self.call = None,
            Cmd::Voice(c) => {
                if let Some(call) = &self.call {
                    call.send(c);
                }
            }
            cmd => {
                if let Some(c) = &mut self.conn {
                    c.requests.retain(|h| !h.is_finished());
                    let h = tokio::spawn(request(c.api.clone(), self.tx.clone(), cmd));
                    c.requests.push(h);
                }
            }
        }
    }

    fn media_of(&self, origin: &str) -> Option<Media> {
        self.media.as_deref().map(|root| Media::new(root, origin))
    }

    async fn restore(&mut self) {
        let signed_out = |server: Option<String>, notice: &str| Event::SignedOut {
            server,
            notice: notice.into(),
        };
        let Some(Some(saved)) = self.store(|s| s.load()).await else {
            return self.emit(signed_out(None, ""));
        };
        let Some(base) = origin_of(&saved.server) else {
            self.store(|s| s.clear()).await;
            return self.emit(signed_out(None, ""));
        };
        let api = Api::new(base, Some(&saved.cookie));
        // The kept profile pictures are read while the session is checked, and come before it (up to
        // `PRELOAD_WAIT`), so the first frame with the users has their pictures.
        let preload = self
            .media_of(&api.origin)
            .map(|m| tokio::spawn(preload_avatars(m, self.tx.clone())));
        let me = api.me().await;
        if let Some(p) = preload {
            let _ = tokio::time::timeout(PRELOAD_WAIT, p).await;
        }
        match me {
            Ok(me) => self.signed_in(api, me),
            Err(f) if f.unauthorized() => {
                self.store(|s| s.clear()).await;
                self.emit(signed_out(Some(saved.server), SESSION_ENDED));
            }
            // Kept: the server may be back later. Signing in again replaces it.
            Err(f) => self.emit(signed_out(Some(saved.server), f.text())),
        }
    }
}

const TOO_LARGE: Fail = Fail::Api {
    status: 413,
    code: ApiErrorCode::TooLarge,
};

/// A failed upload is tried again this many times on its own, then waits for Retry.
const UPLOAD_RETRIES: u32 = 3;

/// The wait before the `n`th try again: 1, 2, then 4 s.
fn retry_wait(n: u32) -> Duration {
    Duration::from_secs(1 << (n.max(1) - 1).min(4))
}

pub const ATTACH_FAILED: &str = "That file could not be attached. Upload it again.";
pub const PINS_FULL: &str = "This room has 50 pins, the most it can hold. Unpin one first.";
pub const SAVE_FAILED: &str = "The file could not be saved there.";

/// The answer to an edit, reaction or pin.
fn changed(
    r: Result<Message, Fail>,
    ok: impl FnOnce(Message) -> Event,
) -> (Result<(), Fail>, Event) {
    match r {
        Ok(m) => (Ok(()), ok(m)),
        Err(f) => (Err(f), Event::ChangeFailed(f.text().into())),
    }
}

/// Downloaded bytes decoded off the UI thread (to fit `max`, else the timeline's size): the request's outcome and
/// the picture, `None` when it did not load or decode.
/// The longest a restored session waits for the kept profile pictures before it shows; the rest still come after.
const PRELOAD_WAIT: Duration = Duration::from_millis(200);

/// Every profile picture kept for this server, read and decoded side by side off the UI thread, each sent as an
/// `Event::Avatar`.
async fn preload_avatars(m: Media, tx: UnboundedSender<Event>) {
    let kept = tokio::task::spawn_blocking(move || m.avatars())
        .await
        .unwrap_or_default();
    let each = kept.into_iter().map(|(user_id, version, path)| {
        let tx = tx.clone();
        tokio::task::spawn_blocking(move || {
            let picture = Media::read_avatar(&path).and_then(|b| files::decode_picture(&b));
            if picture.is_some() {
                let _ = tx.send(Event::Avatar {
                    user_id,
                    version,
                    picture,
                });
            }
        })
    });
    futures_util::future::join_all(each).await;
}

async fn decoded(
    r: Result<Vec<u8>, Fail>,
    max: Option<(u32, u32)>,
) -> (Result<(), Fail>, Option<Picture>) {
    let res = r.as_ref().map(|_| ()).map_err(|f| *f);
    let picture = match r {
        Ok(bytes) => tokio::task::spawn_blocking(move || match max {
            Some(m) => files::decode_within(&bytes, m),
            None => files::decode_picture(&bytes),
        })
        .await
        .ok()
        .flatten(),
        Err(_) => None,
    };
    (res, picture)
}

/// One REST call; a 401 ends the session.
async fn request(api: Api, tx: UnboundedSender<Event>, cmd: Cmd) {
    let (res, ev) = match cmd {
        Cmd::LoadLatest(room, socket) => match api.messages(room, PAGE, "").await {
            Ok(page) => (Ok(()), Event::Latest { room, page, socket }),
            Err(f) => (
                Err(f),
                Event::LoadFailed {
                    room,
                    error: f.text().into(),
                    socket,
                },
            ),
        },
        Cmd::LoadOlder {
            room,
            before,
            socket,
        } => match api.messages(room, PAGE, &format!("&before={before}")).await {
            Ok(page) => (
                Ok(()),
                Event::Older {
                    room,
                    page,
                    before,
                    socket,
                },
            ),
            Err(f) => (
                Err(f),
                Event::LoadFailed {
                    room,
                    error: f.text().into(),
                    socket,
                },
            ),
        },
        Cmd::SeedActivity(rooms) => {
            let mut got = Vec::new();
            // A failed fetch leaves that DM unranked.
            for room in rooms {
                if let Ok(p) = api.messages(room, 1, "").await {
                    got.push((room, p.messages.last().map_or(0, |m| m.id)));
                }
            }
            (Ok(()), Event::Activity(got))
        }
        Cmd::Send {
            room,
            body,
            reply_to,
            attachments,
        } => {
            let (keys, ids): (Vec<u64>, Vec<String>) = attachments.into_iter().unzip();
            let msg = SendMessage {
                body: body.clone(),
                reply_to,
                attachments: ids,
                poll: None,
            };
            match api.send(room, msg).await {
                Ok(m) => (
                    Ok(()),
                    Event::Sent {
                        message: Box::new(m),
                        keys,
                    },
                ),
                Err(f) => {
                    let error = match f {
                        Fail::Api { status: 409, .. } => ATTACH_FAILED,
                        f => f.text(),
                    };
                    let error = error.into();
                    let ev = Event::SendFailed {
                        room,
                        body,
                        error,
                        keys,
                    };
                    (Err(f), ev)
                }
            }
        }
        Cmd::Vote { id, option } => {
            let b = serde_json::to_value(vesper_protocol::PollVote { option }).expect("json");
            let r = api.change(Method::PUT, id, "/vote", Some(b)).await;
            changed(r, |m| Event::Changed(Box::new(m)))
        }
        Cmd::SendPoll { room, poll } => {
            let msg = SendMessage {
                body: String::new(),
                reply_to: None,
                attachments: vec![],
                poll: Some(poll),
            };
            match api.send(room, msg).await {
                Ok(m) => (
                    Ok(()),
                    Event::Sent {
                        message: Box::new(m),
                        keys: vec![],
                    },
                ),
                Err(f) => (Err(f), Event::PollFailed(f.text().into())),
            }
        }
        Cmd::Edit { id, body } => {
            let b = serde_json::to_value(EditMessage { body }).expect("json");
            match api.change(Method::PATCH, id, "", Some(b)).await {
                Ok(m) => (Ok(()), Event::Edited(Box::new(m))),
                Err(f) => (Err(f), Event::EditFailed(f.text().into())),
            }
        }
        Cmd::Delete(id) => match api.change::<()>(Method::DELETE, id, "", None).await {
            // The server pushes the deleted copy.
            Ok(()) => return,
            Err(f) => (Err(f), Event::ChangeFailed(f.text().into())),
        },
        Cmd::React { id, emoji, on } => {
            let b = serde_json::to_value(ReactionReq { emoji, on }).expect("json");
            let r = api.change(Method::PUT, id, "/reaction", Some(b)).await;
            changed(r, |m| Event::Changed(Box::new(m)))
        }
        Cmd::Pin { id, on } => {
            let b = serde_json::to_value(PinReq { on }).expect("json");
            match api.change(Method::PUT, id, "/pin", Some(b)).await {
                Ok(m) => (Ok(()), Event::Changed(Box::new(m))),
                Err(f @ Fail::Api { status: 409, .. }) => {
                    (Err(f), Event::ChangeFailed(PINS_FULL.into()))
                }
                Err(f) => (Err(f), Event::ChangeFailed(f.text().into())),
            }
        }
        Cmd::LoadSounds => {
            let r = api.sounds().await;
            (
                r.as_ref().map(|_| ()).map_err(|f| *f),
                Event::SoundList(r.map_err(|f| f.text().into())),
            )
        }
        Cmd::FetchClip(url) => {
            let r = api.clip(&url).await;
            (
                r.as_ref().map(|_| ()).map_err(|f| *f),
                Event::ClipFile {
                    url,
                    file: r.map_err(|f| f.text().into()),
                },
            )
        }
        Cmd::AddSound { name, path } => {
            (Ok(()), Event::SoundAdded(api.add_sound(&name, &path).await))
        }
        Cmd::LoadPins(room) => {
            let r = api.pins(room).await;
            let res = r.as_ref().map(|_| ()).map_err(|f| *f);
            (
                res,
                Event::Pins {
                    room,
                    pins: r.map_err(|f| f.text().into()),
                },
            )
        }
        Cmd::FetchImage(id) => {
            let (res, picture) = api.picture(&id).await;
            (res, Event::Image { id, picture })
        }
        Cmd::FetchFull(id) => {
            let r = api.download(&id, IMAGE_MAX).await;
            let (res, picture) = decoded(r, Some(files::FULL)).await;
            (res, Event::Full { id, picture })
        }
        Cmd::FetchEmoji { name, version } => {
            let r = api.emoji(&name, &version).await;
            let (res, picture) = decoded(r, None).await;
            let ev = Event::EmojiPicture {
                name,
                version,
                picture,
            };
            (res, ev)
        }
        Cmd::PutEmoji { name, picture } => {
            let r = api.put_emoji(&name, picture.0).await;
            let res = r.as_ref().map(|_| ()).map_err(|f| *f);
            let tag = "admin:emoji-add".into();
            (
                res,
                Event::Http {
                    tag,
                    result: r.map(Json),
                },
            )
        }
        Cmd::FetchAvatar { user_id, version } => {
            let r = api.cached_avatar(&user_id, &version).await;
            let (res, picture) = decoded(r, None).await;
            let ev = Event::Avatar {
                user_id,
                version,
                picture,
            };
            (res, ev)
        }
        Cmd::Search { seq, q } => {
            let page = api.search(&q).await;
            (
                page.as_ref().map(|_| ()).map_err(|f| *f),
                Event::Searched { seq, page },
            )
        }
        Cmd::Download { id, to, open } => match api.download_to(&id, &to).await {
            Ok(()) => (Ok(()), Event::Downloaded { path: to, open }),
            Err(None) => (Ok(()), Event::DownloadFailed(SAVE_FAILED.into())),
            Err(Some(f)) => (Err(f), Event::DownloadFailed(f.text().into())),
        },
        Cmd::Moderate {
            user_id,
            action,
            mute,
        } => {
            let body = mute.map(|m| serde_json::to_value(m).expect("json"));
            let r = api
                .call::<()>(
                    Method::POST,
                    &format!("/api/users/{user_id}/{action}"),
                    body,
                )
                .await;
            (r, Event::Moderated(r.map_err(|f| f.text().into())))
        }
        Cmd::OpenDm(user_id) => {
            let body = serde_json::json!({ "user_id": user_id });
            match api.call(Method::POST, "/api/dms", Some(body)).await {
                Ok(room) => (Ok(()), Event::DmOpened(Box::new(room))),
                Err(f) => (Err(f), Event::Moderated(Err(f.text().into()))),
            }
        }
        Cmd::Http {
            tag,
            method,
            path,
            body,
        } => {
            let r = api.call::<Value>(method, &path, body.map(|b| b.0)).await;
            let res = r.as_ref().map(|_| ()).map_err(|f| *f);
            (
                res,
                Event::Http {
                    tag,
                    result: r.map(Json),
                },
            )
        }
        Cmd::PutAvatar(png) => {
            let r = api.put_avatar(png.0).await;
            let res = r.as_ref().map(|_| ()).map_err(|f| *f);
            let tag = "account:picture".into();
            (
                res,
                Event::Http {
                    tag,
                    result: r.map(Json),
                },
            )
        }
        Cmd::MarkRead { room, id } => match api.mark_read(room, id).await {
            Ok(()) => return,
            Err(f) => (Err(f), Event::ReadFailed { room }),
        },
        _ => return,
    };
    let ev = if res.is_err_and(Fail::unauthorized) {
        Event::SessionEnded
    } else {
        ev
    };
    let _ = tx.send(ev);
}

/// The header that says this build's protocol on every `/api` request.
const PROTOCOL_HEADER: &str = "vesper-protocol";

/// The socket's address: `/ws` with this build's protocol and every feature it has, so the server sends only what it
/// reads (ADR 0017). Not `share_h264`: this app decodes and sends VP8 only, so shares it watches must be that (ADR 0027).
fn ws_url(origin: &str) -> String {
    format!(
        "ws{}/ws?protocol={}&features={}",
        origin.strip_prefix("http").unwrap_or(origin),
        vesper_protocol::PROTOCOL,
        vesper_protocol::compat::Features::all()
            .without(vesper_protocol::Feature::ShareH264)
            .query()
    )
}

/// What one text frame means to the app: a message, a server that does not serve this build, or nothing (a kind this
/// build does not know is skipped).
fn read_frame(t: &str) -> Option<Event> {
    match serde_json::from_str::<ServerMsg>(t) {
        Ok(ServerMsg::Unsupported { .. }) => Some(Event::Incompatible),
        Ok(m) => Some(Event::Server(Box::new(m))),
        // A hello it cannot read means a newer server: the app would wait for it forever, so it says so instead.
        Err(_) => serde_json::from_str::<Value>(t)
            .is_ok_and(|v| v["type"] == "hello")
            .then_some(Event::Incompatible),
    }
}

/// Keeps one socket open while signed in, reconnecting with backoff, like `session.svelte.ts`. Sends what comes on `out`.
async fn socket(
    api: Api,
    tx: UnboundedSender<Event>,
    mut out: UnboundedReceiver<ClientMsg>,
    retry: Arc<tokio::sync::Notify>,
) {
    let mut tries = 0;
    loop {
        let up = Instant::now();
        let code = match api.connect().await {
            Ok(mut ws) => {
                // What was asked while the socket was down belonged to the old one's call.
                while out.try_recv().is_ok() {}
                let mut code = None;
                let idle = tokio::time::sleep(READ_TIMEOUT);
                tokio::pin!(idle);
                let mut ping =
                    tokio::time::interval_at(tokio::time::Instant::now() + PING_EVERY, PING_EVERY);
                loop {
                    let frame = tokio::select! {
                        f = ws.next() => {
                            idle.as_mut().reset(tokio::time::Instant::now() + READ_TIMEOUT);
                            f
                        }
                        () = &mut idle => break,
                        _ = ping.tick() => {
                            let text = serde_json::to_string(&ClientMsg::Ping).expect("json");
                            if ws.send(WsMsg::text(text)).await.is_err() {
                                break;
                            }
                            continue;
                        }
                        Some(m) = out.recv() => {
                            let text = serde_json::to_string(&m).expect("json");
                            if ws.send(WsMsg::text(text)).await.is_err() {
                                break;
                            }
                            continue;
                        }
                    };
                    let Some(frame) = frame else { break };
                    match frame {
                        Ok(WsMsg::Text(t)) => {
                            if let Some(ev) = read_frame(&t)
                                && tx.send(ev).is_err()
                            {
                                return;
                            }
                        }
                        Ok(WsMsg::Close(f)) => {
                            code = f.map(|f| u16::from(f.code));
                            break;
                        }
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
                code
            }
            Err(f) if f.unauthorized() => Some(CLOSE_SESSION_ENDED),
            Err(_) => None,
        };
        match code {
            Some(CLOSE_SESSION_ENDED) => return drop(tx.send(Event::SessionEnded)),
            Some(CLOSE_DISCONNECTED) => return drop(tx.send(Event::Disconnected)),
            // Trying again would get the same answer until the app is updated.
            Some(CLOSE_UNSUPPORTED) => return drop(tx.send(Event::Incompatible)),
            _ => {}
        }
        if up.elapsed() >= STABLE {
            tries = 0;
        }
        let wait = backoff(tries);
        tries += 1;
        if tx.send(Event::Offline { retry_in: wait }).is_err() {
            return;
        }
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = retry.notified() => {}
        }
        // A refused upgrade looks like a network drop, so ask /api/me first.
        if api.me().await.is_err_and(Fail::unauthorized) {
            return drop(tx.send(Event::SessionEnded));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::assert_matches;

    #[test]
    fn uploads_try_again_only_when_it_can_help() {
        let api = |status| Fail::Api {
            status,
            code: ApiErrorCode::Internal,
        };
        assert!(Fail::Network.worth_retrying());
        assert!(api(500).worth_retrying() && api(503).worth_retrying());
        for s in [400, 401, 403, 413, 429, 507] {
            assert!(!api(s).worth_retrying(), "{s}");
        }
        assert!(!Fail::NotVesper.worth_retrying());
        let waits: Vec<_> = (1..=UPLOAD_RETRIES).map(retry_wait).collect();
        assert_eq!(waits, [1, 2, 4].map(Duration::from_secs));
    }

    /// All but `share_h264`: this app decodes VP8 only.
    #[test]
    fn the_socket_says_this_builds_protocol_and_features() {
        assert_eq!(
            ws_url("https://vesper.example.com"),
            "wss://vesper.example.com/ws?protocol=3&features=custom_emoji,polls,soundboard,share_sound,tv,tv_tabs,game"
        );
        assert_eq!(
            ws_url("http://10.0.0.5:8080"),
            "ws://10.0.0.5:8080/ws?protocol=3&features=custom_emoji,polls,soundboard,share_sound,tv,tv_tabs,game"
        );
    }

    #[test]
    fn a_server_that_does_not_serve_this_build_is_named() {
        let build = vesper_protocol::ServerBuild {
            version: "4.0.0".into(),
            build: "b".into(),
            protocol: 4,
            min_protocol: 4,
        };
        let told = vesper_protocol::compat::TooOld { asked: Some(3) }.frame(build.clone());
        assert_matches!(read_frame(&told), Some(Event::Incompatible));
        // What a build from before 3.0 gets from a 4.0 server reads the same here.
        let legacy = vesper_protocol::compat::TooOld { asked: None }.frame(build);
        assert_matches!(read_frame(&legacy), Some(Event::Incompatible));
        assert!(
            read_frame(r#"{"type":"poll_new"}"#).is_none(),
            "an unknown kind is skipped"
        );
        assert_matches!(
            read_frame(r#"{"type":"pong"}"#),
            Some(Event::Server(m)) if *m == ServerMsg::Pong
        );
    }

    #[test]
    fn origin_of_normalises_like_the_server() {
        let o = |s| origin_of(s).map(|u| u.origin().ascii_serialization());
        assert_eq!(
            o("vesper.example.com").as_deref(),
            Some("https://vesper.example.com")
        );
        assert_eq!(
            o(" HTTPS://Vesper.Example.com:443/r/3 ").as_deref(),
            Some("https://vesper.example.com")
        );
        assert_eq!(
            o("http://127.0.0.1:8080/").as_deref(),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(o("ftp://x.example"), None);
        assert_eq!(o(""), None);
    }

    #[test]
    fn plain_http_is_insecure_off_this_computer_and_the_home_network() {
        for s in [
            "http://vesper.example.com",
            "http://8.8.8.8:8080",
            "http://[2001:db8::1]",
        ] {
            assert!(insecure(s), "{s}");
        }
        for s in [
            "vesper.example.com",
            "https://vesper.example.com",
            "http://localhost:8080",
            "http://127.0.0.1:9",
            "http://192.168.1.20",
            "http://10.0.0.5",
            "http://nas.local",
            "http://[::1]:8080",
            "http://[fd00::5]",
            "",
        ] {
            assert!(!insecure(s), "{s}");
        }
    }

    #[test]
    fn a_restored_cookie_is_secure_on_https() {
        let https = Api::new(
            origin_of("https://v.example").unwrap(),
            Some("__Host-vesper_session=abc"),
        );
        assert_eq!(https.cookie().as_deref(), Some("__Host-vesper_session=abc"));
        // The jar holds it as Secure: it is never sent to the same host over plain http.
        assert!(
            https
                .jar
                .cookies(&"http://v.example/".parse().unwrap())
                .is_none()
        );
        let http = Api::new(
            origin_of("http://127.0.0.1:9").unwrap(),
            Some("vesper_session=abc"),
        );
        assert_eq!(http.cookie().as_deref(), Some("vesper_session=abc"));
    }

    #[test]
    fn errors_in_plain_words() {
        let api = |status, code| Fail::Api { status, code };
        assert_eq!(
            api(401, ApiErrorCode::Unauthorized).login_text(),
            "Wrong username or password."
        );
        assert_eq!(
            api(429, ApiErrorCode::RateLimited).login_text(),
            "Too many tries. Wait a minute and try again."
        );
        assert!(
            Fail::Network
                .login_text()
                .starts_with("Could not reach the server")
        );
        assert!(
            api(403, ApiErrorCode::Forbidden)
                .login_text()
                .contains("refused this address")
        );
        assert!(api(401, ApiErrorCode::Unauthorized).unauthorized());
    }

    /// A loopback "server" that does `serve` with each connection and then goes silent.
    async fn silent<F: Future<Output = ()> + Send + 'static>(
        serve: fn(tokio::net::TcpStream) -> F,
    ) -> Api {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                tokio::spawn(serve(s));
            }
        });
        Api::new(origin_of(&format!("http://{addr}")).unwrap(), None)
    }

    async fn first_event(api: Api) -> Event {
        let (tx, mut rx) = unbounded_channel();
        let (_out, out_rx) = unbounded_channel();
        let h = tokio::spawn(socket(
            api,
            tx,
            out_rx,
            Arc::new(tokio::sync::Notify::new()),
        ));
        let ev = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("the dead socket is noticed")
            .unwrap();
        h.abort();
        ev
    }

    #[tokio::test]
    async fn a_silent_socket_and_a_hung_handshake_go_offline() {
        let upgraded = silent(|s| async move {
            let _ws = tokio_tungstenite::accept_async(s).await.unwrap();
            std::future::pending::<()>().await;
        })
        .await;
        assert_matches!(first_event(upgraded).await, Event::Offline { .. });
        let hung = silent(|s| async move {
            let _s = s;
            std::future::pending::<()>().await;
        })
        .await;
        assert_matches!(first_event(hung).await, Event::Offline { .. });
    }

    /// The app pings, and a server that answers each ping keeps the socket up well past the read timeout; a server
    /// that stops answering (`a_silent_socket...`) does not.
    #[tokio::test]
    async fn pings_keep_an_answering_socket_up() {
        static PINGS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let api = silent(|s| async move {
            let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
            while let Some(Ok(WsMsg::Text(t))) = ws.next().await {
                if serde_json::from_str::<ClientMsg>(&t).is_ok_and(|m| m == ClientMsg::Ping) {
                    PINGS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let pong = serde_json::to_string(&ServerMsg::Pong).unwrap();
                    ws.send(WsMsg::text(pong)).await.unwrap();
                }
            }
        })
        .await;
        let (tx, mut rx) = unbounded_channel();
        let (_out, out_rx) = unbounded_channel();
        let h = tokio::spawn(socket(
            api,
            tx,
            out_rx,
            Arc::new(tokio::sync::Notify::new()),
        ));
        // Four read timeouts: only pongs come, never Offline.
        let until = tokio::time::Instant::now() + READ_TIMEOUT * 4;
        while let Ok(ev) = tokio::time::timeout_at(until, rx.recv()).await {
            let ev = ev.unwrap();
            assert_matches!(
                &ev, Event::Server(m) if **m == ServerMsg::Pong,
                "{ev:?}"
            );
        }
        h.abort();
        assert!(PINGS.load(std::sync::atomic::Ordering::Relaxed) >= 8);
    }

    /// A loopback "server" that answers one request with `status` and `body`.
    async fn serve_once(status: &str, body: &'static str) -> Api {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let head = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = [0; 4096];
            let _ = s.read(&mut buf).await;
            s.write_all(head.as_bytes()).await.unwrap();
            s.write_all(body.as_bytes()).await.unwrap();
        });
        Api::new(origin_of(&format!("http://{addr}")).unwrap(), None)
    }

    #[tokio::test]
    async fn downloads_go_to_disk_whole_or_not_at_all() {
        let id = "0123456789abcdef0123456789abcdef";
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("sub").join("f.bin");
        let mut api = serve_once("200 OK", "0123456789").await;
        api.upload_max = 10;
        api.download_to(id, &to).await.unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"0123456789");

        let to = dir.path().join("big.bin");
        let mut api = serve_once("200 OK", "0123456789!").await;
        api.upload_max = 10;
        assert_eq!(api.download_to(id, &to).await, Err(Some(TOO_LARGE)));
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left, ["sub"], "no file and no .part");
    }

    #[tokio::test]
    async fn a_newer_servers_errors_still_read_right() {
        async fn answer(status: &str, body: &'static str) -> Fail {
            serve_once(status, body).await.me().await.unwrap_err()
        }
        let new_code = r#"{"code":"brand_new","message":"x"}"#;
        assert!(answer("401 Unauthorized", new_code).await.unauthorized());
        assert!(answer("401 Unauthorized", "<html>").await.unauthorized());
        assert_eq!(
            answer("500 Internal Server Error", new_code).await,
            Fail::Api {
                status: 500,
                code: ApiErrorCode::Internal
            }
        );
        assert_eq!(answer("404 Not Found", "<html>").await, Fail::NotVesper);
    }

    #[test]
    fn backoff_doubles_to_a_cap_with_jitter() {
        for (n, base) in [(0, 2000), (1, 4000), (3, 16000), (4, 30000), (40, 30000)] {
            let ms = backoff(n).as_millis() as u64;
            assert!((base / 2..=base).contains(&ms), "{n}: {ms}");
        }
    }
}
