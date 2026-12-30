# Environment variables

Every variable the code and scripts read. Source of truth: `crates/vesper-server/src/config.rs` (`Config::from_env`). The server
reads them once at start; changing one needs a restart. A bad value (for example an address that does not parse) stops the server with
`vesper-server: <VAR>=<value>: <error>`.

Fixed, not configurable: the room size cap (12, `max_room_size`) and the WebSocket ping period (25 s, `ping_interval`).

With Docker, only the variables listed under `environment:` in `compose.yaml` reach the server; a line in `.env` alone does nothing.
`deploy/compose.yaml` lists `VESPER_ORIGIN`, `VESPER_PUBLIC_HOST`, `VESPER_TV_TOKEN_SHA256`, `VESPER_GAME_TOKEN_SHA256`, `VESPER_SHARE_H264` and `VESPER_YOUTUBE_API_KEY`, each filled from `.env`.
For any other, add a line. `docker compose config` prints the values, secrets too: use it with `-q`.

## Server (`vesper-server`)

| Variable | Meaning | Default | Read in |
|---|---|---|---|
| `VESPER_HTTP_BIND` | HTTP listen address: the web app, `/health`, the `/ws` signaling WebSocket. | `0.0.0.0:8080` | `config.rs` |
| `VESPER_UDP_BIND` | UDP address for all media. | `0.0.0.0:40000` | `config.rs` |
| `VESPER_PUBLIC_HOST` | Hostname or IP clients are told to send media to. Resolved at start, then every 60 s (`public_addr.rs`). Unset: the server advertises its bound address and logs a warning if that is `0.0.0.0`. Empty counts as unset. | unset | `config.rs`, `public_addr.rs`, `lib.rs` |
| `VESPER_UDP_PORT_PUBLIC` | UDP port clients reach from outside. Set it only if the router maps a different external port. | the `VESPER_UDP_BIND` port | `config.rs` |
| `VESPER_UDP_RECV_BUFFER_KB` | Receive buffer (`SO_RCVBUF`) of the media socket, in KiB. Heavy video arrives in bursts; a small buffer drops packets, voice with them. The kernel caps it at `net.core.rmem_max`, so raise that on the host too ([deploy.md](deploy.md#network)). The server logs what the kernel granted (Linux reports twice the value set) and warns when it got less than asked. 0 keeps the system default. 0 to 1048576. Empty counts as unset. | `4096` | `config.rs`, `vesper-sfu` `socket.rs` |
| `VESPER_WEB_DIR` | Directory with the built web app, served at `/`. Empty counts as unset. The server warns at start if `index.html` is missing. Serving rules (SPA fallback, cache headers, dotfiles hidden): `lib.rs` `guard`. | `web/dist` | `config.rs`, `lib.rs` |
| `VESPER_MAX_SOCKETS` | Concurrent WebSockets. More get HTTP 503. A value above tokio's semaphore limit (2^61 - 1) stops the server at start with an error. | `256` | `config.rs`, `ws.rs` |
| `VESPER_DATA_DIR` | Directory for the database (`vesper.db`, with its WAL files) and uploads (`uploads/<first 2 of id>/<id>`, plus `uploads/tmp/` for uploads in progress, emptied at start). Created if missing (new dirs 0700, `vesper.db` and upload files 0600). Empty counts as unset. | `data` | `config.rs`, `cli.rs`, `lib.rs`, `uploads.rs` |
| `VESPER_ORIGIN` | The address people open in the browser: `http://` or `https://`, a host and an optional port, no path. Stored lowercase with no trailing slash and no default port, so it matches the browser's `Origin` header byte for byte. It is the base of every printed invite link. `https` turns on `Secure` cookies with the `__Host-` name. With Vite dev set it to `http://localhost:5173`. Passkeys (WebAuthn) use its host as the rp id and the whole value as the only allowed origin, so the host must be a domain name or `localhost`; an IP address turns passkeys off. Changing the host makes existing passkeys stop working. | `http://localhost:8080` | `config.rs`, `cli.rs`, `lib.rs`, `ws.rs` |
| `VESPER_UPLOAD_QUOTA_MB` | Total size of all uploads, in MiB. An upload that would pass it gets 507 `quota_full`. Empty counts as unset. | `10240` | `config.rs`, `uploads.rs` |
| `VESPER_UPLOAD_MAX_MB` | Largest single upload, in MiB. A larger one gets 413 `too_large`; the speed test body has the same cap. `/api/me` and `hello` send it as `upload_max` (bytes), so the web app refuses a larger file before sending it. Every upload must finish in 10 minutes, so a big cap needs a fast uplink: 100 MiB is about 175 KB/s. 1 to 8796093022207 (the largest that fits an i64 in bytes); 0 or a larger value stops the server. Empty counts as unset. | `100` | `config.rs`, `uploads.rs`, `speedtest.rs` |
| `VESPER_PUSH_SUBJECT` | The contact sent to push services in every VAPID token (RFC 8292): `mailto:<address>` or `https://<host>`. Unset: `VESPER_ORIGIN` when it is https, else Web Push is off (Settings says so). Empty counts as unset. A value of another form stops the server. | `VESPER_ORIGIN` if https | `config.rs`, `push.rs` |
| `VESPER_BUILD_ID` | At run time: the build id the server reports in `hello`, `/api/me` and `/health`, in place of the one compiled in. 1 to 40 letters, digits, `.`, `-` or `_`. Leave it unset; the e2e test sets it to act as a new release. At build time (the Dockerfile's build arg): the id compiled in. Unset at build time, it is the git commit (`build.rs`), from `build-id.txt` in a `git archive` copy, else the version. The Docker build context has no `.git`, so a `git pull` checkout built without the arg gets the version. A tab compares it with the one it started with and asks for a reload when it changed. Empty counts as unset. | the compiled id | `config.rs`, `build.rs` |
| `VESPER_BACKUP_KEEP` | Automatic backups kept in `<data dir>/backups`, per kind (`pre-schema-*` before a migration, `auto-*` scheduled). Older ones of that kind are deleted after each new one, except the newest `pre-schema-*` of each schema number. Manual `vesper-*` backups and other names are never deleted. At least 1. Empty counts as unset. | `5` | `config.rs`, `cli.rs` |
| `VESPER_BACKUP_EVERY` | A scheduled backup every this many hours (0 to 8760), into `<data dir>/backups/auto-<UTC time>.db`, the first one that long after start. A failure is logged, the server keeps running. `0` is off. Empty counts as unset. | `0` | `config.rs`, `lib.rs` |
| `VESPER_BACKUP_UPLOADS` | `1`: automatic backups also copy `uploads/` (as `<name>-uploads/`). Off by default because uploads can be large (up to `VESPER_UPLOAD_QUOTA_MB`); the database, with profile pictures, is always copied. Each copy is a full copy, so a crash loop after a failed upgrade can use about the uploads size times (`VESPER_BACKUP_KEEP` plus the number of schema numbers kept) of disk; when the copy would leave less free disk than twice the uploads size, the server copies the database only and logs why. `0` or unset: off. | `0` | `config.rs`, `cli.rs` |
| `VESPER_EMOJI_ADD` | Who may add custom emoji: `members` (anyone signed in) or `moderators` (moderators and the owner). Moderators and the owner can always delete one, and so can the person who added it. Empty counts as unset. | `members` | `config.rs`, `api_emoji.rs` |
| `VESPER_METRICS_BIND` | Address for `/metrics` (Prometheus text) on a listener of its own, for example `127.0.0.1:9464`. Unset is off. It has no auth: never put it behind Caddy or on a public address. The server warns at start when it is `0.0.0.0` or `[::]`. Series and scraping: [architecture.md](architecture.md#metrics), [deploy.md](deploy.md#metrics). Empty counts as unset. | unset | `config.rs`, `lib.rs`, `metrics.rs` |
| `VESPER_SOUNDS_ADD` | Who may add soundboard clips: `members` (everyone) or `moderators` (moderators and the owner). Moderators and the owner rename and remove clips either way. Another value stops the server. Empty counts as unset. | `members` | `config.rs`, `api_sounds.rs` |
| `VESPER_DEV_AUTOLOGIN` | **Staging only.** A username: every visitor without a session (`GET /api/me`, and `POST /api/login` with any name and password) gets a new session for that account, with no password. The server refuses to start with it unless `VESPER_ENV=staging`, and logs a warning at start and at each sign in. Until the account exists nobody is signed in. Never set it on a real server. See [deploy.md](deploy.md#staging). Empty counts as unset. | unset | `config.rs`, `api_accounts.rs` |
| `VESPER_ENV` | Only `staging` means something: it allows `VESPER_DEV_AUTOLOGIN`. | unset | `config.rs` |
| `VESPER_TV_TOKEN_SHA256` | Turns on the TV's browser ([tv.md](tv.md)): the SHA-256, as 64 hex characters, of the token its machine signs in to `/ws/tv` with. `vesper-server tv-token` makes a token and prints this line. Unset: there is no such endpoint, and a call's TV has no websites or video files. Another value stops the server. Empty counts as unset. | unset (off) | `config.rs` |
| `VESPER_GAME_TOKEN_SHA256` | Turns on game night ([game-night.md](game-night.md)): the SHA-256, as 64 hex characters, of the token the game's machine signs in to `/ws/game` with. `vesper-server game-token` makes a token and prints this line. Unset: there is no such endpoint, the relay takes no gamepad and no H.264 of a game, and no client hears of games. Another value stops the server. Empty counts as unset. | unset (off) | `config.rs` |
| `VESPER_SHARE_H264` | `1`: screen shares may be H.264 while everyone who watches can show it ([ADR 0027](decisions/0027-h264-shares.md)). It helps viewers with a decoder in hardware, and needs a sharer with such an encoder. `0` or unset: every share is VP8, and the relay drops a person's H.264. Another value stops the server. Empty counts as unset. | `0` | `config.rs` |
| `VESPER_YOUTUBE_API_KEY` | A secret. Turns YouTube on for a call's TV ([ADR 0022](decisions/0022-vesper-tv.md)): a key for the YouTube Data API v3, with which the server asks YouTube about each suggested video. It goes to `www.googleapis.com` in a header only, never to a log or a client. Restrict it to that API and to the server's address. Unset or empty: the TV refuses YouTube links and says so. | unset (off) | `config.rs`, `youtube.rs` |
| `VESPER_YOUTUBE_API_STUB` | **Tests only.** `ip:port` on loopback, asked over plain http in place of YouTube. Another address stops the server. | unset | `config.rs`, `youtube.rs` |
| `RUST_LOG` | Logs go to stderr. Log filter in `tracing_subscriber` `EnvFilter` syntax, for example `info,vesper_sfu=debug`. | `info` | `main.rs` |

The Origin check applies to `/api` requests that change something (not GET or HEAD) and to the `/ws` upgrade; a missing or
other `Origin` gets 403 (`require_origin` in `lib.rs`, `upgrade` in `ws.rs`). Browsers leave `Origin` out of same-origin GET
requests, so other GETs are not checked. Clients that are not browsers, such as `curl` and `vesper-loadtest`, must send
`Origin: <VESPER_ORIGIN>` themselves.

## The TV's machine (`vesper-tv`)

Set by `tv/nix/module.nix`; [tv.md](tv.md) says what the machine is. The first six are the agent's.

| Variable | Meaning | Default | Read in |
|---|---|---|---|
| `VESPER_TV_SERVER` | The server's address for the machine: `wss://<host>/ws/tv`. | required | `tv/src/agent.rs` |
| `VESPER_TV_TOKEN_FILE` | A file with the token. | required | `tv/src/agent.rs` |
| `VESPER_TV_KBPS` | Bitrate of the picture, in kbit/s. The server may ask for less. | `5000` | `tv/src/agent.rs` |
| `VESPER_TV_MEDIA` | `ip:port` to send the picture and sound to, in place of the address the server gives everyone. For a machine beside the server. | what the server says | `tv/src/agent.rs` |
| `VESPER_TV_STATS` | Set: a line about the picture every 10 s on stderr. | unset | `tv/src/agent.rs` |
| `VESPER_TV_DIR` | The folder the agent and the stage share: their socket, the sound server's, and the screen's memory. | `/run/vesper-tv` | `tv/src/main.rs` |
| `VESPER_TV_VIDEOS` | The folder of video files. Both read it. | `/videos` | `tv/src/main.rs` |
| `VESPER_TV_CHROMIUM` | The browser to run (page). | `chromium` | `tv/src/stage.rs` |
| `VESPER_TV_PROFILE` | A folder that each page's new profile is a copy of (page). The machine has the ad blocker in it. Unset: an empty profile, and no ad blocker. | unset | `tv/src/stage.rs` |
| `VESPER_TV_PAGES` | The socket where systemd starts `vesper-tv page`, a service for each page (stage). Unset: the stage starts it itself, for tests. | unset | `tv/src/stage.rs` |

## Build and tooling

| Variable | Meaning | Default | Read in |
|---|---|---|---|
| `TS_RS_EXPORT_DIR` | Where `ts-rs` writes the generated TypeScript types. Set for every cargo command, made absolute from the repo root. | `web/src/lib/gen` | `.cargo/config.toml` |
| `VESPER_UPDATES` | Desktop app, read when it is compiled. `notify`: the app never replaces itself and only says a new version is out. For packages that a package manager updates. | unset (replaces itself where it can) | `desktop/src/update.rs` |
| `VESPER_VP8_DECODER` | Desktop app, read when a share is watched. `rust`: decode shares with the pure Rust VP8 decoder instead of libvpx ([ADR 0019](decisions/0019-libvpx-decodes-shares.md)). A fallback for 3.0 only; it goes in the release after. | unset (libvpx) | `desktop/vp8/src/lib.rs` |
| `VESPER_JITTER` | Desktop app, read when the first voice is heard. `fixed`: hold each remote voice for a fixed 60 ms, as in 2.x, instead of a delay that follows the network ([ADR 0020](decisions/0020-adaptive-jitter-buffer.md)). A fallback for 3.0 only; it goes in the release after. | unset (adaptive) | `desktop/src/voice/jitter.rs` |
| `RUSTFLAGS` | `scripts/build-dsp.sh` sets `-C target-feature=+simd128` for the wasm build only. Do not export it globally. | set by the script | `scripts/build-dsp.sh` |

## Deploy

| Variable | Meaning | Where |
|---|---|---|
| `VESPER_ORIGIN`, `VESPER_PUBLIC_HOST` | Put them in a `.env` next to `deploy/compose.yaml`. Compose refuses to start without either one. | `deploy/compose.yaml` |
| `VESPER_DATA_DIR` | Compose sets `/data`, a bind mount of `./data` next to `compose.yaml` (owned by uid 10001, mode 0700). The systemd unit sets `/var/lib/vesper` (`StateDirectory`). | `deploy/compose.yaml`, `deploy/vesper.service` |
| `VESPER_TAG` | Image tag compose starts (default `latest`). Set it to roll back. | `deploy/compose.yaml` |
| `VESPER_BUILD_ID` | Optional build arg, set on the command line at each build: `VESPER_BUILD_ID=$(git rev-parse --short HEAD) docker compose -f deploy/compose.yaml up -d --build`. Do not put a fixed value in `.env`: every build would then carry the same id and open tabs would never see an update. Unset, a `git archive` copy still gets its commit from `build-id.txt`; a `git pull` checkout gets the version, because the build context leaves `.git` out. | `deploy/compose.yaml`, `deploy/Dockerfile` |
| `VESPER_WEB_DIR` | The image sets it to `/srv/vesper/web`. The systemd unit sets `/opt/vesper/web`. | `deploy/Dockerfile`, `deploy/vesper.service` |
| `VESPER_ORIGIN`, `VESPER_PUBLIC_HOST` (systemd) | Read from `/etc/vesper/vesper.env` (mode 600). The unit also sets `VESPER_HTTP_BIND=127.0.0.1:8080` and `VESPER_UDP_BIND=0.0.0.0:40000`. | `deploy/vesper.service` |

## Dev machine only

| Variable | Meaning | Default | Read in |
|---|---|---|---|
| `VESPER_NO_CAP` | `1` runs builds and checks without the memory cap. CI sets it. | unset | `scripts/capped.sh` |
| `VESPER_CAP_MIB` | Memory cap for capped commands, in MiB. | `8192` | `scripts/capped.sh` |
| `VESPER_SERVER_BIN` | Server binary the e2e tests start. Relative paths start from `web/`. `push.mjs` needs a debug build with the `test-push` feature and defaults to `../target/debug/vesper-server`. | `../target/release/vesper-server` | `web/e2e/lib.mjs`, `web/e2e/push.mjs` |
| `E2E_CHROMIUM` | Path to a Chromium the e2e tests launch instead of the one Playwright downloaded. Local use only. | unset | `web/e2e/lib.mjs` |
| `VESPER_DESKTOP_BIN` | Desktop app the parity harness starts. It must be a debug build (the `VESPER_DEV_*` hooks). | `../desktop/target/debug/vesper-desktop` | `web/e2e/parity.mjs` |
| `VESPER_DEV_SERVER`, `VESPER_DEV_USER`, `VESPER_DEV_PASSWORD` | Debug builds of the desktop app sign in with these once the sign in screen shows. The parity harness sets them; never put a real password here. | unset | `desktop/src/ui/dev.rs` |
| `VESPER_DEV_SCENE` | Debug builds of the desktop app: `sign-in`, `room:<name>` or `settings`, then `VESPER_DEV_READY` on stderr. | unset | `desktop/src/ui/dev.rs` |

## Not environment variables

`vesper-server` subcommands (`create-owner`, `invite`, `loadtest-accounts`, `help`) take flags, not variables. They read the
same variables as the server. See [dev.md](dev.md#accounts) and `crates/vesper-server/src/cli.rs`.

`vesper-loadtest` takes flags: `--url ws://127.0.0.1:PORT/ws --origin http://127.0.0.1:PORT --tokens FILE --room-id N --speakers N --seconds S [--sharers N] [--share-mbps M] [--layers 1] [--squeeze-kbps K] [--packet-ms MS] [--reconnects N] [--network-changes N] [--trigger network|lost] [--recovery restart|rejoin] [--pid PID] [--json FILE]`
(`crates/vesper-loadtest/src/main.rs`; see `docs/testing/latency.md`).

## Keeping this file true

Change a variable in `config.rs`, change this table in the same commit. Check by hand: the variable names in `config.rs`
(`grep -o 'VESPER_[A-Z_]*' crates/vesper-server/src/config.rs | sort -u`) must all appear here.
