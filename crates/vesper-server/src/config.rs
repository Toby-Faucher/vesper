use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

// Constants, not variables: the proxy in front has its own, and nobody has needed to tune these.
// Tests set the `Config` fields to short values.
pub const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
pub const BODY_IDLE: Duration = Duration::from_secs(15);
pub const BODY_TOTAL: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub struct Config {
    pub http_bind: SocketAddr,
    pub udp_bind: SocketAddr,
    /// Hostname resolved (and re-resolved) to the addresses the SFU advertises. Unset: the SFU
    /// advertises its own bound address, which needs a concrete `udp_bind` IP (not 0.0.0.0).
    pub public_host: Option<String>,
    /// UDP port clients reach the SFU on through the router forward.
    pub udp_port_public: u16,
    /// `SO_RCVBUF` asked for on the media socket, in bytes; 0 keeps the system default
    /// (`VESPER_UDP_RECV_BUFFER_KB`, default 4096).
    pub udp_recv_buffer: usize,
    pub max_room_size: usize,
    /// How long a DM ring lasts when nobody answers.
    pub ring_timeout: Duration,
    /// Server ping period; a socket silent for two periods is dropped.
    pub ping_interval: Duration,
    /// Concurrent WebSockets; upgrades beyond this get 503.
    pub max_sockets: usize,
    /// Built web app served at `/` (with SPA fallback to `index.html`).
    pub web_dir: PathBuf,
    /// Holds `vesper.db` (and uploads later).
    pub data_dir: PathBuf,
    /// Scheme, host and port the browser sees, normalised to match an `Origin` header byte for byte.
    pub origin: String,
    /// True when `origin` is https: cookies get `Secure` and the `__Host-` name.
    pub secure_cookies: bool,
    pub upload_quota_bytes: u64,
    /// Largest single upload in bytes (`VESPER_UPLOAD_MAX_MB`, default 100).
    pub upload_max_bytes: u64,
    /// VAPID contact (`mailto:` or `https:`) sent to push services. None turns Web Push off.
    pub push_subject: Option<String>,
    /// The build id in `hello` and `/health`: `VESPER_BUILD_ID`, else the one compiled in.
    pub build: String,
    /// Automatic backups of each kind kept in `<data>/backups` (`VESPER_BACKUP_KEEP`).
    pub backup_keep: usize,
    /// Scheduled backups every this many hours; 0 is off (`VESPER_BACKUP_EVERY`).
    pub backup_every_hours: u64,
    /// Automatic backups copy `uploads/` too (`VESPER_BACKUP_UPLOADS=1`).
    pub backup_uploads: bool,
    /// Who may add custom emoji (`VESPER_EMOJI_ADD`): `members` (the default) or `moderators`.
    pub emoji_adders: vesper_protocol::EmojiAdders,
    /// A request head must arrive within this. hyper runs the same timer while a kept-alive
    /// HTTP/1 connection waits for its next request, so it is also the idle limit.
    pub header_timeout: Duration,
    /// A JSON `/api` request body that sends nothing for `body_idle`, or is not done after
    /// `body_total`, is cut. Uploads and profile pictures have their own, longer limits.
    pub body_idle: Duration,
    pub body_total: Duration,
    /// Where `/metrics` (Prometheus text) listens, on a listener of its own (`VESPER_METRICS_BIND`). None is off.
    pub metrics_bind: Option<SocketAddr>,
    /// Who may add soundboard clips (`VESPER_SOUNDS_ADD`). Moderators and the owner rename and remove them.
    pub sounds_add: vesper_protocol::Role,
    /// Staging only: a visitor with no session is signed in as this account (`VESPER_DEV_AUTOLOGIN`, a username).
    /// Refused unless `VESPER_ENV=staging`, and logged as a warning at start. None is off.
    pub dev_autologin: Option<String>,
    /// SHA-256 of the token the TV's own machine signs in with (`VESPER_TV_TOKEN_SHA256`). None: this server has no such
    /// machine, and `/ws/tv` is 404.
    pub tv_token_sha256: Option<[u8; 32]>,
    /// SHA-256 of the token a game's machine signs in with (`VESPER_GAME_TOKEN_SHA256`, ADR 0026). None: no games, and
    /// nothing in a call knows of them.
    pub game_token_sha256: Option<[u8; 32]>,
    /// Screen shares may be H.264 while everyone who watches shows it (`VESPER_SHARE_H264`, ADR 0027). Off: every share is VP8,
    /// and no client hears of anything else.
    pub share_h264: bool,
    /// The key for YouTube's Data API (`VESPER_YOUTUBE_API_KEY`), a secret. None: the TV plays no YouTube videos.
    pub youtube_key: Option<crate::youtube::Key>,
    /// Tests only: ask this address on the server's own machine in place of YouTube (`VESPER_YOUTUBE_API_STUB`).
    pub youtube_stub: Option<SocketAddr>,
}

/// 64 hex characters as 32 bytes.
fn sha256_hex(s: &str) -> Option<[u8; 32]> {
    let mut out = [0; 32];
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// The hash of a machine's token in `var`, which `vesper-server <command>` prints.
fn token_sha256(
    get: impl Fn(&str) -> Option<String>,
    var: &str,
    command: &str,
) -> Result<Option<[u8; 32]>, String> {
    let Some(v) = get(var).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    // The value is not repeated: someone may have put the token itself here.
    sha256_hex(&v).map(Some).ok_or(format!(
        "{var}: must be the 64 hex characters `vesper-server {command}` prints"
    ))
}

/// A setting that is `1` for on, and `0`, empty or not there for off.
fn on_off(get: &impl Fn(&str) -> Option<String>, var: &str) -> Result<bool, String> {
    match get(var).as_deref() {
        None | Some("" | "0") => Ok(false),
        Some("1") => Ok(true),
        Some(v) => Err(format!("{var}={v}: must be 0 or 1")),
    }
}

impl Config {
    /// `VESPER_HTTP_BIND` (default `0.0.0.0:8080`), `VESPER_UDP_BIND` (default `0.0.0.0:40000`),
    /// `VESPER_PUBLIC_HOST` (optional), `VESPER_UDP_PORT_PUBLIC` (default: the `VESPER_UDP_BIND`
    /// port), `VESPER_MAX_SOCKETS` (default 256), `VESPER_WEB_DIR` (default `web/dist`),
    /// `VESPER_DATA_DIR` (default `data`), `VESPER_ORIGIN` (default `http://localhost:8080`) and
    /// `VESPER_UPLOAD_QUOTA_MB` (default 10240), `VESPER_UPLOAD_MAX_MB` (default 100), `VESPER_UDP_RECV_BUFFER_KB` (default 4096) and `VESPER_PUSH_SUBJECT` (default: the origin
    /// when it is https, else unset, which turns push off).
    pub fn from_env() -> Result<Config, String> {
        Config::from_lookup(|k| std::env::var(k).ok())
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Config, String> {
        let addr = |k: &str, default: &str| {
            let v = get(k).unwrap_or_else(|| default.into());
            v.parse::<SocketAddr>().map_err(|e| format!("{k}={v}: {e}"))
        };
        let udp_bind = addr("VESPER_UDP_BIND", "0.0.0.0:40000")?;
        let num = |k: &str, default: u64| match get(k).filter(|v| !v.is_empty()) {
            Some(v) => v.parse::<u64>().map_err(|e| format!("{k}={v}: {e}")),
            None => Ok(default),
        };
        let udp_port_public = u16::try_from(num("VESPER_UDP_PORT_PUBLIC", udp_bind.port().into())?)
            .map_err(|e| format!("VESPER_UDP_PORT_PUBLIC: {e}"))?;
        // 1 GiB at most: the kernel takes an int and doubles it.
        let udp_recv_buffer = Some(num("VESPER_UDP_RECV_BUFFER_KB", 4096)?)
            .filter(|&kb| kb <= 1024 * 1024)
            .and_then(|kb| usize::try_from(kb * 1024).ok())
            .ok_or("VESPER_UDP_RECV_BUFFER_KB must be 0 to 1048576")?;
        let origin = get("VESPER_ORIGIN").unwrap_or_else(|| "http://localhost:8080".into());
        let origin =
            normalise_origin(&origin).map_err(|e| format!("VESPER_ORIGIN={origin}: {e}"))?;
        let quota_mb = num("VESPER_UPLOAD_QUOTA_MB", 10240)?;
        // A bigger count makes `Semaphore::new` panic at start.
        let max_sockets = num("VESPER_MAX_SOCKETS", 256)?;
        let max_sockets = usize::try_from(max_sockets)
            .ok()
            .filter(|&n| n <= tokio::sync::Semaphore::MAX_PERMITS)
            .ok_or_else(|| {
                let max = tokio::sync::Semaphore::MAX_PERMITS;
                format!("VESPER_MAX_SOCKETS={max_sockets}: must be at most {max}")
            })?;
        let push_subject = match get("VESPER_PUSH_SUBJECT").filter(|s| !s.is_empty()) {
            Some(s) if valid_push_subject(&s) => Some(s),
            Some(s) => {
                return Err(format!(
                    "VESPER_PUSH_SUBJECT={s}: must be mailto:<address> or https://<host>"
                ));
            }
            None => origin.starts_with("https://").then(|| origin.clone()),
        };
        Ok(Config {
            http_bind: addr("VESPER_HTTP_BIND", "0.0.0.0:8080")?,
            udp_bind,
            public_host: get("VESPER_PUBLIC_HOST").filter(|h| !h.is_empty()),
            udp_port_public,
            udp_recv_buffer,
            max_room_size: 12,
            ring_timeout: Duration::from_secs(30),
            ping_interval: Duration::from_secs(25),
            max_sockets,
            web_dir: get("VESPER_WEB_DIR")
                .filter(|d| !d.is_empty())
                .map_or_else(|| "web/dist".into(), PathBuf::from),
            data_dir: get("VESPER_DATA_DIR")
                .filter(|d| !d.is_empty())
                .map_or_else(|| "data".into(), PathBuf::from),
            secure_cookies: origin.starts_with("https://"),
            origin,
            upload_quota_bytes: quota_mb
                .checked_mul(1024 * 1024)
                .ok_or("VESPER_UPLOAD_QUOTA_MB is too large")?,
            // At most i64::MAX bytes: `Me.upload_max` is an i64.
            upload_max_bytes: Some(num("VESPER_UPLOAD_MAX_MB", 100)?)
                .filter(|&mb| mb >= 1)
                .and_then(|mb| mb.checked_mul(1024 * 1024))
                .filter(|&b| i64::try_from(b).is_ok())
                .ok_or("VESPER_UPLOAD_MAX_MB must be 1 to 8796093022207")?,
            push_subject,
            build: match get("VESPER_BUILD_ID").filter(|s| !s.is_empty()) {
                Some(b) if valid_build(&b) => b,
                Some(b) => {
                    return Err(format!(
                        "VESPER_BUILD_ID={b}: must be 1 to 40 letters, digits, '.', '-' or '_'"
                    ));
                }
                None => crate::BUILD.into(),
            },
            backup_keep: usize::try_from(num("VESPER_BACKUP_KEEP", 5)?)
                .ok()
                .filter(|&n| n >= 1)
                .ok_or("VESPER_BACKUP_KEEP must be at least 1")?,
            backup_every_hours: Some(num("VESPER_BACKUP_EVERY", 0)?)
                .filter(|&h| h <= 8760)
                .ok_or("VESPER_BACKUP_EVERY must be 0 to 8760 hours")?,
            backup_uploads: on_off(&get, "VESPER_BACKUP_UPLOADS")?,
            emoji_adders: match get("VESPER_EMOJI_ADD").as_deref() {
                None | Some("" | "members") => vesper_protocol::EmojiAdders::Members,
                Some("moderators") => vesper_protocol::EmojiAdders::Moderators,
                Some(v) => {
                    return Err(format!(
                        "VESPER_EMOJI_ADD={v}: must be members or moderators"
                    ));
                }
            },
            header_timeout: HEADER_TIMEOUT,
            body_idle: BODY_IDLE,
            body_total: BODY_TOTAL,
            metrics_bind: match get("VESPER_METRICS_BIND").filter(|v| !v.is_empty()) {
                Some(v) => Some(
                    v.parse::<SocketAddr>()
                        .map_err(|e| format!("VESPER_METRICS_BIND={v}: {e}"))?,
                ),
                None => None,
            },
            sounds_add: match get("VESPER_SOUNDS_ADD").as_deref() {
                None | Some("" | "members") => vesper_protocol::Role::Member,
                Some("moderators") => vesper_protocol::Role::Moderator,
                Some(v) => {
                    return Err(format!(
                        "VESPER_SOUNDS_ADD={v}: must be members or moderators"
                    ));
                }
            },
            dev_autologin: dev_autologin(&get)?,
            tv_token_sha256: token_sha256(&get, "VESPER_TV_TOKEN_SHA256", "tv-token")?,
            game_token_sha256: token_sha256(&get, "VESPER_GAME_TOKEN_SHA256", "game-token")?,
            share_h264: on_off(&get, "VESPER_SHARE_H264")?,
            youtube_key: match get("VESPER_YOUTUBE_API_KEY").as_deref() {
                None | Some("") => None,
                // The value is not repeated: it is a secret.
                Some(v) => Some(
                    crate::youtube::Key::new(v)
                        .ok_or("VESPER_YOUTUBE_API_KEY: has a character that no key has")?,
                ),
            },
            youtube_stub: match get("VESPER_YOUTUBE_API_STUB").as_deref() {
                None | Some("") => None,
                Some(v) => Some(
                    v.parse()
                        .ok()
                        .filter(|a: &SocketAddr| a.ip().is_loopback())
                        .ok_or(format!(
                            "VESPER_YOUTUBE_API_STUB={v}: must be an address on this machine, such as 127.0.0.1:9000"
                        ))?,
                ),
            },
        })
    }

    /// What `Me` and `/health` say about this server.
    pub fn server_build(&self) -> vesper_protocol::ServerBuild {
        vesper_protocol::ServerBuild {
            version: crate::VERSION.into(),
            build: self.build.clone(),
            protocol: vesper_protocol::PROTOCOL,
            min_protocol: vesper_protocol::MIN_PROTOCOL,
        }
    }
}

/// `VESPER_DEV_AUTOLOGIN`, only with `VESPER_ENV=staging`: it signs every visitor in, so a server without that
/// second variable refuses to start with it.
fn dev_autologin(get: impl Fn(&str) -> Option<String>) -> Result<Option<String>, String> {
    let Some(name) = get("VESPER_DEV_AUTOLOGIN").filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    if get("VESPER_ENV").as_deref() != Some("staging") {
        return Err(
            "VESPER_DEV_AUTOLOGIN signs every visitor in: it needs VESPER_ENV=staging".into(),
        );
    }
    crate::auth::valid_username(&name)
        .map(Some)
        .ok_or_else(|| format!("VESPER_DEV_AUTOLOGIN={name}: not a username"))
}

fn valid_build(s: &str) -> bool {
    s.len() <= 40
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// RFC 8292 contact: `mailto:` or `https://`, printable ASCII without spaces or quotes, short.
fn valid_push_subject(s: &str) -> bool {
    (s.starts_with("mailto:") || s.starts_with("https://"))
        && s.len() <= 200
        && s.bytes()
            .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
}

/// `http(s)://host[:port]` with no path, query or user part, in the form browsers send as
/// `Origin`: lowercase, no trailing slash, no default port.
pub(crate) fn normalise_origin(s: &str) -> Result<String, &'static str> {
    let lower = s.to_ascii_lowercase();
    let (scheme, rest, default_port) = if let Some(r) = lower.strip_prefix("https://") {
        ("https", r, "443")
    } else if let Some(r) = lower.strip_prefix("http://") {
        ("http", r, "80")
    } else {
        return Err("must start with http:// or https://");
    };
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.is_empty()
        || rest.contains(['/', '?', '#', '@', '\\'])
        || rest.contains(char::is_whitespace)
    {
        return Err("must be scheme, host and optional port, with no path");
    }
    // The port is after the last ':' that is not inside an IPv6 literal's brackets.
    let (host, port) = match rest.rfind(':').filter(|&i| !rest[i..].contains(']')) {
        Some(i) => (&rest[..i], Some(&rest[i + 1..])),
        None => (rest, None),
    };
    if !valid_host(host) {
        return Err("host must be letters, digits, '.' and '-', or an [IPv6] literal");
    }
    match port {
        Some(p)
            if p.starts_with('0')
                || !p.bytes().all(|b| b.is_ascii_digit())
                || p.parse::<u16>().is_err() =>
        {
            Err("port is not a number from 1 to 65535")
        }
        Some(p) if p == default_port => Ok(format!("{scheme}://{host}")),
        _ => Ok(format!("{scheme}://{rest}")),
    }
}

/// A lowercase host name of `[a-z0-9.-]`, or a bracketed IPv6 literal of hex digits, `:` and `.`.
/// The origin goes into the CSP, so no `;`, quote, comma or space may get through.
fn valid_host(host: &str) -> bool {
    let ipv6 = |h: &str| {
        !h.is_empty()
            && h.bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
    };
    match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(inner) => ipv6(inner),
        None => {
            !host.is_empty()
                && host
                    .bytes()
                    .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-'))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(vars: &[(&str, &str)]) -> Result<Config, String> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Config::from_lookup(|k| vars.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()))
    }

    #[test]
    fn defaults_need_no_variables() {
        let c = lookup(&[]).unwrap();
        assert_eq!(c.udp_port_public, 40000);
        assert_eq!(c.max_room_size, 12);
        assert!(c.public_host.is_none());
        assert_eq!(c.max_sockets, 256);
        assert_eq!(c.web_dir, PathBuf::from("web/dist"));
    }

    #[test]
    fn max_sockets_too_big_is_an_error_not_a_panic() {
        let with = |n: &str| lookup(&[("VESPER_MAX_SOCKETS", n)]);
        assert_eq!(with("10").unwrap().max_sockets, 10);
        assert!(with("18446744073709551615").is_err());
        assert!(with(&tokio::sync::Semaphore::MAX_PERMITS.to_string()).is_ok());
        assert!(with(&(tokio::sync::Semaphore::MAX_PERMITS as u64 + 1).to_string()).is_err());
    }

    #[test]
    fn origin_must_be_scheme_host_port() {
        let with = |o: &str| lookup(&[("VESPER_ORIGIN", o)]);
        let c = with("https://vesper.tfaucher.com").unwrap();
        assert_eq!(c.origin, "https://vesper.tfaucher.com");
        assert!(c.secure_cookies);
        for bad in [
            "ftp://x",
            "https://x/path",
            "x",
            "https://",
            "https://u@x",
            "http://x:port",
            "http://x?a",
        ] {
            assert!(with(bad).is_err(), "{bad}");
        }
        let c = lookup(&[]).unwrap();
        assert_eq!(c.origin, "http://localhost:8080");
        assert!(!c.secure_cookies);
        assert_eq!(c.data_dir, PathBuf::from("data"));
        assert_eq!(c.upload_quota_bytes, 10240 * 1024 * 1024);
    }

    #[test]
    fn origin_is_normalised_like_the_browser_header() {
        let o = |s: &str| normalise_origin(s).unwrap();
        assert_eq!(
            o("HTTPS://Vesper.TFaucher.com/"),
            "https://vesper.tfaucher.com"
        );
        assert_eq!(o("https://x:443"), "https://x");
        assert_eq!(o("http://x:80/"), "http://x");
        assert_eq!(o("http://x:443"), "http://x:443");
        assert_eq!(o("http://localhost:5173"), "http://localhost:5173");
        assert_eq!(o("http://[::1]:8080"), "http://[::1]:8080");
        assert_eq!(o("http://[::1]"), "http://[::1]");
        for bad in [
            "http://x:+80",
            "http://x:080",
            "http://x:0",
            "http://x:99999",
            // Anything that could add a CSP directive or source, or is not a bare origin.
            "https://a;img-src",
            "https://a;b",
            "https://a'b",
            "https://a,b",
            "https://a\"b",
            "https://a b",
            "https://a\tb",
            "https://a%62",
            "https://a*b",
            "https://*.example",
            "https://a\\b",
            "https://a\u{0}b",
            "https://é.example",
            "https://user@a",
            "https://user:pw@a",
            "https://a/path",
            "https://a?q=1",
            "https://a#frag",
            "https://",
            "https://:8080",
            "https://[]",
            "https://[::1;]",
            "https://[::1",
            "ftp://a",
            "ws://a",
        ] {
            assert!(normalise_origin(bad).is_err(), "{bad}");
        }
        let q = lookup(&[("VESPER_UPLOAD_QUOTA_MB", "")]).unwrap();
        assert_eq!(q.upload_quota_bytes, 10240 * 1024 * 1024);
    }

    #[test]
    fn push_subject_defaults_to_an_https_origin() {
        assert_eq!(lookup(&[]).unwrap().push_subject, None);
        let https = lookup(&[("VESPER_ORIGIN", "https://v.example")]).unwrap();
        assert_eq!(https.push_subject.as_deref(), Some("https://v.example"));
        let set = |v: &str| lookup(&[("VESPER_PUSH_SUBJECT", v)]);
        assert_eq!(
            set("mailto:ops@v.example").unwrap().push_subject.as_deref(),
            Some("mailto:ops@v.example")
        );
        for bad in [
            "http://v.example",
            "ops@v.example",
            "mailto:a b",
            "mailto:\"x\"",
        ] {
            assert!(set(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_machines_token_hash_is_64_hex_characters() {
        let game = [("VESPER_GAME_TOKEN_SHA256", &*"0f".repeat(32))];
        let game = lookup(&game).unwrap();
        assert_eq!(game.game_token_sha256, Some([15; 32]));
        assert_eq!(game.tv_token_sha256, None);
        assert_eq!(lookup(&[]).unwrap().game_token_sha256, None);
    }

    #[test]
    fn shares_are_vp8_unless_turned_on() {
        let with = |v| lookup(&[("VESPER_SHARE_H264", v)]).map(|c| c.share_h264);
        assert_eq!(lookup(&[]).unwrap().share_h264, false);
        assert_eq!(
            [with(""), with("0"), with("1")],
            [Ok(false), Ok(false), Ok(true)]
        );
        assert_eq!(
            with("on").unwrap_err(),
            "VESPER_SHARE_H264=on: must be 0 or 1"
        );
        let with = |v: &str| lookup(&[("VESPER_TV_TOKEN_SHA256", v)]);
        assert_eq!(lookup(&[]).unwrap().tv_token_sha256, None);
        assert_eq!(with("").unwrap().tv_token_sha256, None);
        assert_eq!(
            with(&"0f".repeat(32)).unwrap().tv_token_sha256,
            Some([15; 32])
        );
        for bad in [
            "test-password-1".to_string(),
            "0f".repeat(31),
            "zz".repeat(32),
        ] {
            assert!(
                !with(&bad).unwrap_err().contains(&bad),
                "the value is in the error"
            );
        }
    }

    #[test]
    fn the_youtube_key_is_never_shown() {
        let with = |v: &str| lookup(&[("VESPER_YOUTUBE_API_KEY", v)]);
        assert!(lookup(&[]).unwrap().youtube_key.is_none());
        assert!(with("").unwrap().youtube_key.is_none());
        let shown = format!("{:?}", with("test-key-1").unwrap());
        assert!(shown.contains("youtube_key: Some(***)"), "{shown}");
        assert!(!shown.contains("test-key-1"));
        assert!(!with("test key 1").unwrap_err().contains("test key 1"));
        let stub = |v: &str| lookup(&[("VESPER_YOUTUBE_API_STUB", v)]);
        assert!(stub("127.0.0.1:9000").unwrap().youtube_stub.is_some());
        for bad in ["10.0.0.1:9000", "example.com:80"] {
            let why = stub(bad).unwrap_err();
            assert!(why.contains("must be an address on this machine"), "{why}");
        }
    }

    #[test]
    fn sounds_add_is_members_or_moderators() {
        use vesper_protocol::Role;
        let with = |v: &str| lookup(&[("VESPER_SOUNDS_ADD", v)]);
        assert_eq!(lookup(&[]).unwrap().sounds_add, Role::Member);
        assert_eq!(with("").unwrap().sounds_add, Role::Member);
        assert_eq!(with("moderators").unwrap().sounds_add, Role::Moderator);
        assert_eq!(
            with("owner").unwrap_err(),
            "VESPER_SOUNDS_ADD=owner: must be members or moderators"
        );
    }

    #[test]
    fn upload_max_is_checked() {
        let with = |v: &str| lookup(&[("VESPER_UPLOAD_MAX_MB", v)]);
        assert_eq!(lookup(&[]).unwrap().upload_max_bytes, 100 * 1024 * 1024);
        assert_eq!(with("").unwrap().upload_max_bytes, 100 * 1024 * 1024);
        assert_eq!(with("1").unwrap().upload_max_bytes, 1024 * 1024);
        assert_eq!(
            with("8796093022207").unwrap().upload_max_bytes,
            8796093022207 * 1024 * 1024
        );
        for bad in [
            "0",
            "-1",
            "x",
            "8796093022208",
            "18446744073709551615",
            "99999999999999999999",
        ] {
            assert!(with(bad).is_err(), "{bad}");
        }
        assert_eq!(
            with("0").unwrap_err(),
            "VESPER_UPLOAD_MAX_MB must be 1 to 8796093022207"
        );
    }

    #[test]
    fn metrics_are_off_unless_a_bind_is_set() {
        assert_eq!(lookup(&[]).unwrap().metrics_bind, None);
        assert_eq!(
            lookup(&[("VESPER_METRICS_BIND", "")]).unwrap().metrics_bind,
            None
        );
        let c = lookup(&[("VESPER_METRICS_BIND", "127.0.0.1:9464")]).unwrap();
        assert_eq!(c.metrics_bind, Some("127.0.0.1:9464".parse().unwrap()));
        let e = lookup(&[("VESPER_METRICS_BIND", "9464")]).unwrap_err();
        assert!(e.starts_with("VESPER_METRICS_BIND=9464: "), "{e}");
    }

    #[test]
    fn udp_recv_buffer_is_in_kib() {
        assert_eq!(lookup(&[]).unwrap().udp_recv_buffer, 4 * 1024 * 1024);
        let with = |v: &str| lookup(&[("VESPER_UDP_RECV_BUFFER_KB", v)]);
        assert_eq!(with("0").unwrap().udp_recv_buffer, 0);
        assert_eq!(with("").unwrap().udp_recv_buffer, 4 * 1024 * 1024);
        assert_eq!(with("1048576").unwrap().udp_recv_buffer, 1 << 30);
        assert_eq!(
            with("1048577").unwrap_err(),
            "VESPER_UDP_RECV_BUFFER_KB must be 0 to 1048576"
        );
        assert!(
            with("-1")
                .unwrap_err()
                .starts_with("VESPER_UDP_RECV_BUFFER_KB=-1: ")
        );
    }

    #[test]
    fn dev_autologin_needs_staging() {
        assert_eq!(lookup(&[]).unwrap().dev_autologin, None);
        assert_eq!(
            lookup(&[("VESPER_DEV_AUTOLOGIN", "")])
                .unwrap()
                .dev_autologin,
            None
        );
        let need = "VESPER_DEV_AUTOLOGIN signs every visitor in: it needs VESPER_ENV=staging";
        for env in [None, Some(""), Some("production"), Some("Staging")] {
            let mut vars = vec![("VESPER_DEV_AUTOLOGIN", "toby")];
            vars.extend(env.map(|e| ("VESPER_ENV", e)));
            assert_eq!(lookup(&vars).unwrap_err(), need, "{env:?}");
        }
        let on = |u: &str| lookup(&[("VESPER_DEV_AUTOLOGIN", u), ("VESPER_ENV", "staging")]);
        assert_eq!(on("Toby").unwrap().dev_autologin.as_deref(), Some("toby"));
        assert_eq!(
            on("no one").unwrap_err(),
            "VESPER_DEV_AUTOLOGIN=no one: not a username"
        );
    }

    #[test]
    fn bad_address_is_an_error() {
        assert!(lookup(&[("VESPER_HTTP_BIND", "nope")]).is_err());
    }

    #[test]
    fn build_and_backup_variables() {
        let c = lookup(&[]).unwrap();
        assert_eq!(c.build, crate::BUILD);
        assert_eq!(
            (c.backup_keep, c.backup_every_hours, c.backup_uploads),
            (5, 0, false)
        );
        let c = lookup(&[
            ("VESPER_BUILD_ID", "test-2"),
            ("VESPER_BACKUP_KEEP", "2"),
            ("VESPER_BACKUP_EVERY", "24"),
            ("VESPER_BACKUP_UPLOADS", "1"),
        ])
        .unwrap();
        assert_eq!(c.server_build().build, "test-2");
        assert_eq!(
            (c.backup_keep, c.backup_every_hours, c.backup_uploads),
            (2, 24, true)
        );
        for bad in [
            ("VESPER_BUILD_ID", "a b"),
            ("VESPER_BUILD_ID", "\"<x>\""),
            ("VESPER_BACKUP_KEEP", "0"),
            ("VESPER_BACKUP_EVERY", "9000"),
            ("VESPER_BACKUP_UPLOADS", "yes"),
            ("VESPER_EMOJI_ADD", "admins"),
        ] {
            assert!(lookup(&[bad]).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn emoji_adders() {
        use vesper_protocol::EmojiAdders;
        assert_eq!(lookup(&[]).unwrap().emoji_adders, EmojiAdders::Members);
        assert_eq!(
            lookup(&[("VESPER_EMOJI_ADD", "moderators")])
                .unwrap()
                .emoji_adders,
            EmojiAdders::Moderators
        );
    }
}
