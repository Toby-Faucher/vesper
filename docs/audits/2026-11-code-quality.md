# Code quality audit, November 2026

Date: 2026-11-29. Base: `main` at `3715151` (v2.5.0 plus emoji 1/4 and 2/4). Scope: server, store, protocol, SFU, DSP, loadtest,
desktop (`desktop/src`, not `desktop/vendor`) and web. Screen-share video is out of scope here (another audit covers it).

Short version: the code is in good shape. No `unsafe` anywhere, no bare `unwrap()` in server code, no TODOs, cargo-deny is
clean, and the newer Rust idioms (let chains, `is_none_or`, `inspect_err`, `OnceLock`) are already in use. The findings are one
latent SFU bug, one web bug class, a few hot-path costs that grow with room and member count, and size and coupling in a few
modules.

## How this was checked

| Check | How | Result |
|---|---|---|
| Rust release facts | `RELEASES.md` in rust-lang/rust, the clippy CHANGELOG and the release blog posts, fetched 2026-11-29. Each new API was compiled with both toolchains (`rustup run 1.99.1` and `1.100.1`). | Section 1 |
| Clippy on 1.100.1 | `cargo +1.100.1 clippy --locked --workspace --all-targets --all-features -- -D warnings` in a separate target dir | Clean, exit 0. Desktop workspace **not verified**. |
| Dependencies | `cargo tree -d`, `cargo deny check` (nixpkgs cargo-deny 0.19.6) for the root and `desktop/` lockfiles | All four checks ok. 23 duplicate crates in the root lockfile, 93 in desktop. |
| Build time | `cargo build --release --timings -p vesper-server -p vesper-loadtest`, cold, under `scripts/capped.sh`, load average 43 to 67 | 4 min 27 s wall. Absolute numbers are inflated by the load; the ranking is what counts. |
| Allocations | heaptrack 1.5 on `vesper-server` (release) during `vesper-loadtest`, 12 speakers, 30 s | Section 4 |
| Code reading | grep and reading every file:line cited below. The web findings were not profiled and no web build or test ran. | |

Everything else below is from reading code, and says so where a cost is estimated rather than measured.

## Top 10, ranked by payoff over effort

| # | Finding | Where | Size | Status |
|---|---|---|---|---|
| 1 | Two re-joins in one SFU command drain leave two live sessions for one user | `crates/vesper-sfu/src/room.rs:225` | S | Fixed in #253 (test fails 5/5 before, passes 10/10 after) |
| 2 | One throwing WebSocket handler in the web client stops every later handler from seeing that message (an SFU `offer` can be lost) | `web/src/lib/signaling.ts:46` | S | Fixed in #255 (merged) |
| 3 | A panic while the hub or voice lock is held poisons it: every later join, broadcast and push panics, and `/health` still says 200 | `crates/vesper-server/src/hub.rs:112`, `voice.rs:243,249,469`, `push.rs:505,513,590,622,691` | S | Fixed: `/health` says 503 with the reason, push recovers (Toby, 2026-11-29) |
| 4 | Each broadcast deep-clones the `ServerMsg` per socket under the hub lock, then each socket serializes it again | `crates/vesper-server/src/hub.rs:155-180`, `ws.rs:461` | M | Proposed |
| 5 | The desktop audio callbacks lock a `Mutex<VecDeque>` that the 20 ms engine thread also locks, and can reallocate inside the callback | `desktop/src/voice/device.rs:176,199,219,242` | M | Proposed |
| 6 | The desktop crate does not have the workspace clippy lints (`redundant_clone`, `format_collect`, `ignore_without_reason` and 5 more) | `desktop/Cargo.toml:80` vs `Cargo.toml:73-83` | S | Fixed in #258 (129 hits) |
| 7 | The SFU feeds `Input::Timeout` to every client after every receive, and sends one `send_to` per datagram while receiving with `recvmmsg` | `crates/vesper-sfu/src/room.rs:83-86,122-125`, `client.rs:294` | M | Sends batched in #270; timeouts only when due in #273. The double parse in `route` is left |
| 8 | Every voice join in every room waits on one global `join_lock`, held across a wait of up to 2 s for an old session to close | `crates/vesper-server/src/voice.rs:268,281,290` | S-M | Proposed |
| 9 | `svelte-check` runs without `--fail-on-warnings`, and there is no `noUnusedLocals`/`noUnusedParameters`; no ESLint | `web/package.json` (`check`), `web/tsconfig.json` | S | Proposed |
| 10 | `assert!(matches!(..))` in 136 places: on failure it prints `false`, not the value. `assert_matches!` (stable since 1.96, so on our 1.99.1) prints the value | tests across `crates/` and `desktop/` | S, mechanical | Proposed, after the deflake work lands |
| 11 | Two PRs can each add the same migration number; each is green alone and `main` breaks after the second merge. CI does not re-run a PR when `main` moves | branch protection on `main` (`strict: false`), `crates/vesper-store/migrations/` | S | Proposed, **[Toby]** (added after the first draft, from the emoji and polls worker) |

Details for each, and the rest of the findings, follow.

### 1. SFU: a re-join supersedes only the first matching session (fixed in #253)

`handle_command` ended the old session with `clients.iter_mut().find(|c| c.user == user)`. Commands are drained in a batch
before dead clients are removed, so with joins J1, J2, J3 for one user in one drain, J3 finds A1 (already ended by J2) and A2
stays alive next to A3. `live()` then routes `Answer`, `Leave` and `Hold` to whichever comes first.

Reachability: the server serializes joins with `join_lock` and waits for the old session to close, so the server path makes
this rare. A rejoin that hits the 2 s `REPLACE_TIMEOUT` and any direct `SfuHandle` user can still reach it. The fix ends every
session of the user (`filter` instead of `find`). Test: `crates/vesper-sfu/tests/supersede.rs`.

### 2. Web: one handler's exception hides a message from the others (fixed in #255)

`this.msgCbs.forEach((cb) => cb(m))` has no try. The session handler registers first (`session.svelte.ts:123`) and does the most
work (notify, chime, badge, `seedActivity`). If it throws, the call's handlers from `join.ts:88` and `join.ts:120` never see
that message. A bad frame is also dropped with no trace (`signaling.ts:43`). The fix runs each handler in its own try and logs
both cases.

### 3. Server: a poisoned lock is permanent (fixed)

Nine `.expect("... poisoned")` calls in `hub.rs`, `voice.rs` and `push.rs`. The workspace unwinds on panic, so one panic in a
socket task while it holds the hub or voice lock makes every later call panic in its own task. Voice is then dead until a
restart, and `/health` still answers 200. `limits.rs:105,113,119` and `api_passkeys.rs:75,91` already recover with
`unwrap_or_else(PoisonError::into_inner)`.

What I would do: recover with `into_inner` for push's dedupe maps (losing a dedupe entry is harmless). For the hub and voice,
treat a poisoned lock like a dead SFU: mark health down and exit 1, as `watch_sfu` does, so systemd or Docker restarts the
server. **[Toby]**: pick recover or restart for hub and voice.

Done: a poisoned hub or voice lock makes `/health` answer 503 with `"hub lock poisoned"` or `"voice lock poisoned"` and logs an error; calls still panic rather than use the state. The process does not exit; an operator restarts it. Push and the call-grace setting recover with `into_inner`. Test: `poisoned_hub_or_voice_lock_fails_health` in `tests/signaling.rs`.

### 4. Server: encode broadcasts once

`send_user`, `broadcast` and `broadcast_room_except` call `msg.clone()` per connection while holding the global hub mutex, then
each socket task calls `serde_json::to_string` (`ws.rs:461`), and `Outbox::send` runs `wire.adapt` per connection
(`hub.rs:62`). A `MessageNew` in a room with N sockets is N deep copies (body, reactions with user lists, attachments, reply
excerpt) and N encodings of the same JSON. `update_user` (`hub.rs:215-222`) clones the user twice per connection.

What I would do: make the socket queue carry encoded text (`Utf8Bytes` or `Arc<str>`), encode once per distinct `Wire` in each
broadcast (there are only a few), and clone the pointer per socket. The hub tests read `ServerMsg` from the inbox and need a
decode helper. Not measured: the voice loadtest sends no chat, and there is no chat load test (see section 4).

### 5. Desktop: no lock on the audio callback

`voice/device.rs:176` (mic callback) and `:199` (speaker callback) lock the queue that the engine thread locks at `:219` and
`:242`. The audio thread can wait on the engine thread, `push_back` can allocate inside the callback, and
`.expect("audio queue")` panics the callback if the lock is ever poisoned. What I would do: one lock-free single-producer ring
per direction (`rtrb` or similar), sized to today's 1 s and 200 ms caps.

### 6. Desktop: the workspace lints (fixed in #258)

The root `Cargo.toml` warns on `dbg_macro`, `todo`, `unimplemented`, `ignore_without_reason`, `redundant_clone`,
`format_collect`, `derive_partial_eq_without_eq` and `semicolon_if_nothing_returned`; `desktop/Cargo.toml` only forbids
`unsafe_code`. The PR copies the table and fixes the 129 hits: 93 missing semicolons, 18 redundant clones, 15 `Eq` derives,
3 hex encoders built with `format!` and `collect`, and 2 `#[ignore]` without a reason. gpui's `actions!` derives `PartialEq`
without `Eq`, so those actions sit in their own module with an `#[expect]`.

### 7. SFU: per-wakeup work grows with the room (for the share CPU work)

- `room.rs:122-125` feeds `Input::Timeout(now)` to every client after every receive, whether or not it is due, and
  `room.rs:83-86` polls every client each pass. Wakeups grow with total packets per second, so the work grows with N squared.
  Keep each client's `next_timeout` (already returned by `poll_until_timeout`) and only time out and poll the clients that are
  due or got input.
- `client.rs:294` sends each datagram with its own `send_to`; one audio packet in a room of N is N-1 system calls, while
  receive is batched with `recvmmsg` (`recv.rs`). `sendmmsg` through `nix` needs no `unsafe`.
- `route` parses each datagram twice and reads the clock twice (`room.rs:174,188`), and `set_read_timeout` is one more system
  call per pass (`room.rs:103-105`).

These are in the SFU loop that the share CPU work is changing, so they are left to that plan. Measure with
`vesper-loadtest --pid` and `perf stat -e cpu_core/instructions/u` before and after.

### 8. Server: one join lock for every room

`voice.rs:268` takes a global `tokio::Mutex` and holds it across the wait for an old session to close (`REPLACE_TIMEOUT`, 2 s)
and across `sfu.join(..).await`. One slow rejoin stalls joins in every room. The room-size check only needs to be serialized
within one room. What I would do: do the close wait before taking the lock, then use a per-room lock
(`HashMap<i64, Arc<Mutex<()>>>`). The soundboard branch edits `voice.rs`, so after that lands.

### 9. Web: the lint gate

No ESLint, `svelte-check` passes warnings (a11y, unused CSS, `state_referenced_locally`), and `tsconfig.json` relies on
`@tsconfig/svelte`'s `strict` alone. What I would do: add `--fail-on-warnings`, `noUnusedLocals`, `noUnusedParameters` and
`noFallthroughCasesInSwitch` first; try `noUncheckedIndexedAccess` on a branch to see how many `Record<id, ..>` lookups it
flags.

### 10. Tests: `assert_matches!`

136 `assert!(matches!(..))` in tests. `std::assert_matches::assert_matches!` (stable in 1.96, compiled and checked on 1.99.1)
prints the actual value on failure, which matters most for the flaky tests where the failing value is the clue. Mechanical;
best done after the deflake work lands, since most of these are in its test files.

### 11. Process: a PR is not re-checked when `main` moves

Reported by the emoji and polls worker on 2026-11-29: soundboard #248 merged `0017_sounds.sql` while polls #252 (open) also
had `0017_polls.sql`. Git saw no conflict, since the file names differ. The master caught it by hand and polls moved to 0018.

- What catches it today: only a test run on the merged tree. With both files in place, any store test that opens a fresh
  database fails with `UNIQUE constraint failed: _sqlx_migrations.version` (the worker checked with
  `cargo test -p vesper-store --test rooms fresh_db_has_general`). Each PR alone is green.
- Why CI misses it: the branch protection on `main` requires the 9 checks but has `strict: false`, so a PR whose base moved
  is not re-tested before merge. Checked with `gh api repos/Toby-Faucher/vesper/branches/main/protection`; the one ruleset
  ("protect main") only blocks deletion and force pushes.
- The same gap covers any two PRs that pass alone and fail together: two `ServerMsg` variants with the same tag, two routes
  on one path, generated `gen/` files.
- A unit test for unique, contiguous migration numbers adds nothing beyond the fresh-database tests above.

What I would do: turn on "require branches to be up to date before merging" (cheapest; it costs a rebase and a CI run when
`main` moved), or a merge queue (no manual rebases, but more CI minutes). Until then, rebase and re-run CI right before
merging any PR that adds a migration. **[Toby]**: a repository setting, so your call.

## Section 1: newer Rust

### What we are on

`rust-toolchain.toml` pins 1.99.1 (2026-10-15), edition 2024, for both workspaces. There is no `rust-version` (MSRV) field;
the pin is the MSRV. The newest stable is 1.100.1 (2026-11-27).

### Already adopted

Let chains (31 uses), `is_none_or`/`is_some_and` (26 in the server alone), `inspect_err`, `OnceLock`/`LazyLock` (no
`once_cell` or `lazy_static` anywhere), no `async_trait`, no `BoxFuture`. Edition 2024 is in use. Most of what this audit was
asked to look for is already done.

### Stable on 1.99.1 and worth using

| Feature (stable since) | Where in vesper | What it removes |
|---|---|---|
| `assert_matches!` (1.96) | 136 `assert!(matches!(..))` in tests | Failures that print `false` instead of the value |
| `#[expect(lint)]` (1.81) and `clippy::allow_attributes` | 20 `#[allow]`, 0 `#[expect]`: e.g. `crates/vesper-sfu/src/client.rs:85`, `room.rs:192`, `crates/vesper-dsp/src/wasm.rs:42`, `crates/vesper-server/src/voice.rs:486`, `desktop/src/ui/theme.rs:582`, 4 `too_many_arguments` in `desktop/src/ui/` | Stale allows that outlive the code they excused. Keep `#[allow]` where the lint depends on the target OS (`desktop/src/voice/capture.rs`, `duck/mod.rs:625`), since `#[expect]` fails on the other platforms |
| `Vec::extract_if` (1.87) | `crates/vesper-sfu/src/room.rs:49-55`, a `retain_mut` whose closure calls `close()` | A side effect hidden in a predicate |
| `<[T; N]>::each_mut` (1.77) | `crates/vesper-sfu/src/recv.rs:59-65` | The `expect("Reader::new makes BATCH buffers")` |
| `if let` guards on match arms (1.95) | Nested `if let` inside match arms, e.g. `crates/vesper-store/src/lib.rs:383-391` | One nesting level |
| `Option::map_or_default` (1.98) | `desktop/src/duck/mod.rs:455` | `.map(f).unwrap_or_default()`; clippy 1.100 will suggest it anyway |
| `build.warnings` in Cargo config (1.97) | CI and `scripts/check.sh` pass `-D warnings` to clippy | Not worth changing: `-D warnings` on clippy does the same job here |

### What 1.100 would add

From `RELEASES.md` and the 1.100.0 post, each one compiled: fails with E0658 on 1.99.1, compiles on 1.100.1.

| Feature | Where in vesper |
|---|---|
| `core::mem::DropGuard` (`new`, `dismiss`) | `crates/vesper-server/src/uploads.rs:202-216` (`Cleanup`: a hand-written guard with a `keep()`) |
| `str::trim_prefix`/`trim_suffix` | The 6 `strip_prefix`/`strip_suffix(..).unwrap_or(..)` calls (of 48 strip calls) |
| `!` as a type, `Infallible = !` | Nothing today |
| `Vec::from_fn`, `bool::toggle`, `Box::map`/`Arc::map` | Minor |
| Cargo `[lints.cargo] unused_dependencies` (warn by default) | Would check both workspaces for unused dependencies; not verified whether `-D warnings` on clippy makes it fail the build |

### Proposal: move to 1.100.1 (**[Toby]** decides)

Payoff: small (`DropGuard`, the unused-dependency lint). Risk: low on what I could check.

Verified: the root workspace passes `cargo +1.100.1 clippy --locked --workspace --all-targets --all-features -- -D warnings`
with no warnings. Not verified: the desktop workspace, tests on 1.100.1, the wasm build, `tract`/`deep_filter`.

Steps, in a commit of their own:

1. Set `channel = "1.100.1"` in `rust-toolchain.toml` (both workspaces read it).
2. `scripts/check.sh` (full run), then `scripts/check.sh dsp` (denoiser, audiolab, wasm) and `scripts/check-desktop.sh` in the
   desktop nix shell.
3. Check that the `wasm-bindgen` CLI still matches `Cargo.lock` (`scripts/build-dsp.sh` checks it). No crate changes needed.
4. Nothing else pins the version: CI (`rustup toolchain install`) and `deploy/Dockerfile` both read `rust-toolchain.toml`.
   Changing that file also busts the CI `dsp-wasm` cache key, as it should.

Risks from the release notes: the two new warn-by-default clippy lints (`option_zip_none`, `needless_nonzero_get`) and wider
`map_unwrap_or`, `redundant_clone` and `unnecessary_map_or` (none fired on the root workspace); closures in `if let` capture
more precisely; some `Box` impls are now generic over the allocator, which can cause new inference errors. The edition stays
2024; there is no newer edition.

## Section 2: maintainability

### Module size and coupling

| Module | Size | What would split cleanly | Size of the job |
|---|---|---|---|
| `desktop/src/model.rs` | 3,892 lines (2,110 code); `Model` has about 40 public fields and 71 `pub fn`; `apply` is 214 lines (`:580`) | `model/call.rs` (`Call`, `Phase`, `MicCheck`, join through `set_volume`), `model/compose.rs` (`:1833-2110`), `model/update.rs`, tests to their own file. `c.room.expect("a call has a room")` 4 times (`:859,1016,1149,1169`) becomes a type if `Phase::Joined` carries the room | M-L |
| `desktop/src/ui/mod.rs` `Vesper` | 72 fields (`:379-505`), `impl Vesper` across 19 files, `ui/chat.rs:249` alone is about 2,500 lines | Group fields: sign-in, mention picker, image cache (`images`, `image_order`, `image_sizes`), settings page, drafts | L |
| Desktop render functions | `render_call` 549 lines (`ui/call.rs:146`), `render_account` 444, `search_body` 372, `person_body` 355, `render_sidebar` 319 | `RenderOnce` components, as `Tool` already is (`ui/chat.rs:211`) | M each |
| `crates/vesper-server/src/push.rs` | about 840 lines without tests | `push/{endpoint,crypto,fanout,http}.rs` | M |
| Server API helpers | `ApiError`, `Authed`, `body`, `limit` live in `api_accounts.rs`; `bad`, `path`, `require` in `api_admin.rs:47-53` (`bad` again at `api_accounts.rs:102`); `hub.rs:15`, `voice.rs` and `push.rs` import `can_see`/`listed` from `api_rooms` | `api/error.rs`, `api/extract.rs`, `access.rs`: route modules depend on core modules, not on each other | M |
| `crates/vesper-server/tests/signaling.rs` | 3,263 lines, 82 tests | Split by area: join and resume, share, force-mute, ring | M |
| `crates/vesper-loadtest/src/main.rs` | 1,193 lines in one file | args, stats, signaling, phases, report | M |
| `crates/vesper-sfu/src/room.rs` | 479 lines, 0 unit tests; `run`, `handle_command` (8 arguments, `#[allow]` at `:192`) and `propagate` share 7 values as loose arguments | `struct Sfu` with methods; the routing in `propagate` becomes a pure function with unit tests | M |
| `web/src/lib/voice.svelte.ts` | 708 lines, 25 exports | share code (`:601-708`) to `share/`, `pollStats` to the call chunk. The soundboard work will touch it | M |

Import cycles in the web app: `session.svelte.ts` → `ui/notify.ts` → `session.svelte.ts`, and `notify.ts` → `voice.svelte.ts`
→ `session.svelte.ts`. They work because every use is lazy. Inverting them (session exposes hooks that `notify` registers, as
`onLogout` does at `session.svelte.ts:62`) is M.

### Duplicated logic

- Desktop copies of web logic, kept in step by hand: `markdown.rs`, `searchq.rs`, `highlight.rs`, `timeline.rs`, `switcher.rs`,
  `voice/mix.rs`, `ui/motion.rs`, `ui/share.rs` (at least 20 files say "keep in step"). A shared Rust crate is not possible for
  TypeScript; shared JSON test cases read by vitest and by Rust through `include_str!` are, and `ui/theme.rs:803-808` already
  does it with `tokens.css`. M per module. **[Toby]**: it changes how the web tests are laid out.
- About 55 `/api/...` path strings in `desktop/src/net.rs` (`:522-571` and on), repeated in the server routes and
  `web/src/lib/api.ts`. An endpoint table in `vesper-protocol` would fix that. L.
- `desktop/src/net.rs`: 10 copies of `serde_json::to_value(x).expect("json")` (`:521,526,549,807,1470,1482,1487,1543,1656,1663`)
  because `Api::call` takes a `serde_json::Value`. Taking `Option<&impl Serialize>` removes them. S.
- Server `ws.rs`: the same `internal` closure at `:737` and `:783`; "load user, `visible_room`, map NotFound" three times
  (`:731`, `:775`, `:810`); `struct Resume` (`:721`) is taken apart into 8 arguments for `Voice::resume`, hence the allow at
  `voice.rs:486`. S, after the soundboard and deflake branches land.
- Store: `private_dir` 3 times (`uploads.rs:192`, `cli.rs:601`, `vesper-store/src/lib.rs:186-190`); the JSON id list for
  `json_each` 4 times (`messages.rs:89,94`, `uploads.rs:80,92`, `store/push.rs:169`). S.
- Server push: `mentioned`, `direct_message` and `voice_started` (`push.rs:547,580,612`) repeat the same six steps. S.
- SFU: the same `bad` closure at `room.rs:312` and `:336`; the bool-to-`MediaKind` match twice (`room.rs:429-433,448-452`)
  where `track.kind` already has it. S.
- Web: the `localStorage` try wrapper 10 times; rooms sorted by position 6 times; date formatters with the same options in
  `Invites.svelte:59`, `Login.svelte:24`, `Members.svelte:144`; three user-list merges with different precedence
  (`users.ts:15` keeps the old entry, `Members.svelte:35` and `Rooms.svelte:156` keep the fresh one, and the comment at
  `Rooms.svelte:155` is out of date since `user_created` exists). S each.

### Error handling

| Area | Panics outside tests | Notes |
|---|---|---|
| Server, store, protocol | 0 bare `unwrap`, 37 `expect` | 12 are "serialises", 9 are lock poison (finding 3), 8 in `auth.rs` (argon2, semaphore, re-raising a `spawn_blocking` panic), 2 "checked above" at `voice.rs:631,720` that a single `get_mut` with let-else removes |
| SFU | 4 `expect` | `room.rs:38` (pass in the address `lib.rs:91` already has), `recv.rs:63` (`each_mut`), `client.rs:414` (use the index from `position`), `room.rs:105` (justified) |
| Loadtest | 6 `unwrap` | `main.rs:295,351,543,577,711,736`; `main.rs:587` calls `process::exit(2)` inside a task |
| Desktop | about 63 `unwrap`/`expect`/`panic` | Mostly `expect` on documented invariants; bare `unwrap` only in `voice/share.rs` and `store.rs:73-94` |
| Web | 0 `as any`, 0 `ts-ignore`, about 87 non-null `!` | 44 `.catch(() => {})`, nearly all with a comment |

String errors: 21 `Result<_, String>` in the server, all CLI, config and push setup (fine at startup); 66 in desktop, shown to
users on purpose. Not worth converting.

Dropped errors worth fixing:

- `desktop/src/net.rs:1119` drops the `logout()` result, and `store()` (`:1018-1031`) reports a failed keyring clear as
  `Event::NotRemembered`, once. Offline plus a keyring failure leaves the token valid on the server and in the keyring with no
  message. S.
- `crates/vesper-server/src/api_passkeys.rs:55-61` turns `WebauthnBuilder` errors into a generic warning; log the error. S.
- `crates/vesper-sfu/src/testing.rs:417` has an `Err(_) => None` arm that hides socket errors in the test client. S.

### Dead code and leftover flags

- No `dead_code` allows, no TODOs, no stale `cfg(feature)` in any Rust crate. The desktop marks known gaps with `shortcut:`
  comments (16). One contradicts `CLAUDE.md`: `desktop/src/voice/engine.rs:891` says the desktop has no input gain yet, and the
  fixed capture order includes gain.
- SFU: `Propagated::Noop` and `Timeout` never reach the queue but are matched in `propagate` (`room.rs:406,456`). S.
- DSP: `Pipeline::latency_samples()` always returns 0 and `PreConfig`/`PostConfig` are empty (`pipeline.rs:47-67,126-128`),
  documented as hooks for experiments. Keep or drop.
- Store: `Store::pool()` (`vesper-store/src/lib.rs:334`) is `#[doc(hidden)] pub` and hands out the raw `SqlitePool`, which
  weakens ADR 0005 ("only vesper-store imports sqlx"). `hold_adds`, `set_call_grace` and `with_limits` are test hooks in
  production code too. A `test-support` feature, as `vesper-sfu` has, would gate them. S.
- Web: `ui/icons.ts:48` `bell` is unused; `passkey.ts:13` `passkeysSupported` is only used in tests while `Login.svelte:77` and
  `settings/Passkeys.svelte:12` repeat the check inline; `protocol.ts:7` asks for the `polls` feature, which has no client code
  yet (the polls work may be about to add it).

### Test gaps

- Rust modules with no unit tests, covered only by integration tests: `crates/vesper-sfu/src/room.rs` (routing in `propagate`,
  `parse_offer` is pure), `crates/vesper-server/src/public_addr.rs` (no test at all; `spawn_refresh` keeping the old addresses
  on a failed lookup is about 10 lines with paused tokio time), and store `emoji.rs` (`emoji_exists` is never called by name in
  a test). Desktop `ui/admin.rs` (1,734 lines) and `ui/settings.rs` (1,780) have only the GPUI view tests in
  `ui/view_tests.rs`; admin's member, room and invite forms have only the role test.
- Web: no component tests; `Timeline.svelte`'s `place()` and `afterChange()` (`:130-188`, scroll, read and trim) are only
  covered by e2e. Moving them into `ui/timeline.ts` makes them unit-testable. `force-mute.ts`, `share/state.svelte.ts` and
  `ui/sidebar.svelte.ts` have no tests.
- No load test covers chat or signaling; the loadtest is voice only. Findings 4 and the push items below are unmeasured
  because of that.

Flaky patterns (for the deflake work; listed, not changed):

- `crates/vesper-server/tests/push.rs:254` sleeps 100 ms, then asserts `last_ok_at` is set. A race on a busy machine.
- `crates/vesper-server/tests/chat.rs:1030` (`changes_are_rate_limited_per_user`): 20 changes must fit before the per-user bucket refills. Failed once on bawn at load average 80 during this audit, then passed 10 of 10.
- `crates/vesper-server/tests/cli.rs:622-629` asserts the backup took over 30 ms and the runtime gap was under a third of it.
- `crates/vesper-sfu/tests/forwarding.rs`: 9 fixed sleeps to show nothing happened (`:385,389,393,609,620,746,749,774,777`),
  wall-clock asserts at `:919-922,931,1103-1123`. The fake client busy-loops with a 1 to 5 ms timeout (`testing.rs:410`) and
  the link pump sleeps 200 µs per pass (`link.rs:197`); `received_video()` clones every frame to count them
  (`testing.rs:323-325`), and the loadtest's `heard_since` clones whole histories every 5 ms under the fake client's mutex
  (`main.rs:399-412`, `testing.rs:292-305`). That CPU load likely feeds the known ICE-restart flake.
- `desktop/tests/voice.rs:128-130` sleeps 100 and 200 ms of real time, then asserts nothing more played.
- Web e2e: 52 sleeps in the CI scripts, mostly commented absence waits; the 100-200 ms layout-settle sleeps in
  `two-browser.mjs:569-607` are the likely flakes.

### Unsafe

None. `unsafe_code = "forbid"` is set for both workspaces and `#![forbid(unsafe_code)]` in the loadtest; grep finds no `unsafe`
block in `crates/` or `desktop/src`, only CSP strings and comments. `desktop/vendor` (5 crates, about 147k lines) is third-party
code with `unsafe` of its own; each crate has a `PATCHED.txt` and marked patches. Nothing checks that a vendored copy still equals
upstream plus the marked patches; a script that diffs each against its crates.io source is S-M.

### Dependencies

- `cargo deny check` advisories, bans, licenses, sources: ok for both lockfiles. The 4 ignored advisories each have a reason
  and a removal TODO (`deny.toml:12-33`). `RUSTSEC-2026-0543` (chrono, unmaintained) is desktop-only, so the root run warns
  "advisory not encountered"; that is expected. `NCSA` in the license allow list is unused in the root lockfile.
- Duplicates: 23 crates in the root lockfile, all from dependencies, none fixable from our side today. The heavy ones:
  `rand` 0.8/0.9/0.10 (tract, tungstenite, webauthn), the RustCrypto 0.10/0.11 split (`sha2`, `digest`, `argon2`: sqlx and
  `crypto-glue` are on the old one), `syn` 1/2/3 (`derive-new`, `prost-derive` via tract), `thiserror` 1/2 (deep_filter,
  webauthn). Most go away when tract moves past the `=0.21.4` pin and sqlx moves to the 0.11 hash crates.
- Desktop: 93 duplicates, mostly the `windows-*` family (not built on Linux).
- Unmaintained: chrono (desktop, already tracked). `RUSTSEC-2023-0071` (rsa via webauthn) has no fix upstream.

### Build time

Cold release build of `vesper-server` and `vesper-loadtest`: 4 min 27 s wall on bawn at load average 43 to 67. Longest units:

| Unit | Time | Note |
|---|---|---|
| `libsqlite3-sys` build script | 170 s, and 47 s a second time | The bundled SQLite C source. Built twice because `sqlx-macros` (a host proc-macro, used for `FromRow` and `migrate!`) pulls `sqlx-sqlite` too. Dropping it means hand-written row mapping and a runtime migrator; not worth it |
| `aws-lc-sys` build script | 114 s | DTLS in str0m (`dimpl`); no lighter backend in str0m 0.26 |
| `str0m` | 101 s | |
| `sctp-proto`, `tokio`, `crypto-bigint`, `num-bigint` | 44 to 60 s each | |
| `vesper-protocol` | 41 s | Large for 1,952 lines. Likely the `ts-rs` derives on 71 types, compiled into every build though only the tests export them. Not measured. Gating them as `#[cfg_attr(test, derive(TS))]` would test that; the emoji and soundboard work is editing this crate now |
| `vesper-server` | 41 s | |

The dev profile already builds tract, argon2, blake2, str0m and the audio lab at opt-level 3 (`Cargo.toml:30-85`), which keeps
tests fast at some cost to cold debug builds.

## Section 3: performance (voice, signaling, chat, DB)

### Allocation profile under the voice loadtest

heaptrack on the release server, 12 speakers for 30 s (about 180,000 forwarded packets; loss 0%; p50 latency 5.75 ms with
heaptrack attached on a loaded machine):

| Source | Allocations | Share |
|---|---|---|
| str0m sending a forwarded sample: `do_handle_timeout` → `push_sample` → `packetize` (2), `send` (1) | about 243,000 | 49% |
| str0m `poll_output` → `poll_datagram` (SRTP protect) | 88,700 | 17% |
| SDP parse of answers during the 12 joins (`handle_answer`) | 75,800 | 15% |
| str0m `poll_sample`, RTCP | about 40,000 | 8% |
| SQLite | 11,700 | 2% |
| All of `vesper-server` (WebSocket, serde, routes) | under 5,000 | under 1% |

So: about 4 allocations per forwarded packet, all inside str0m's sample API (depacketize, packetize, SRTP), none in vesper's
own forwarding code. 26,000 allocations per second at 12 speakers is cheap; server CPU at 12 speakers is about 7% of a core
(`docs/benchmarks/v2.5.0.md`). The bigger lever is the call count in finding 7. Forwarding raw RTP with str0m's RTP mode would
skip the depacketize and packetize; that is an L change with simulcast and keyframe consequences, and not worth it at this
room size.

The v2.5.0 benchmark shows peak RSS up 4.7 to 4.9 MiB in every case against v2.4.0. It is flat, not per participant, so it is
not a per-packet leak. The cause is **unknown**: `recv.rs`'s batch buffers are 32 x 2 KB. Comparing `/proc/<pid>/smaps` of the
two builds would settle it.

### Server: signaling, chat, DB

- Finding 4 (clone and encode per socket).
- `api_messages.rs:124-126`: a message with a mention reads the whole accounts table; `push.rs:551,584,616` read it again for
  every DM message, every voice start and every mention push. `hub.online(id)` (`hub.rs:147-152`) takes the hub lock and scans
  every connection, once per user. For DMs only the other member matters, and it is in `room.members`. An `online_set()` that
  returns a set in one lock fixes the scans. S each; small at today's member counts.
- `ws.rs:812-829`: a `typing` message runs 2 queries (user and room) before the rate limit check, and builds a `format!` key
  that `limits.rs:128` copies again. Check the limit first. S.
- `ws.rs:339-340`: `hello` runs `users()` and `rooms()` one after the other; `tokio::try_join!` as `api_rooms.rs:73` does. This
  matters in the reconnect burst after a deploy. S.
- `push.rs:678` copies the encrypted body per target; `Arc<[u8]>` or `Bytes`. S.
- Not a problem: sqlx with a pool of 4 in WAL mode is async; argon2 runs in `spawn_blocking` behind a semaphore; std mutex
  guards are never held across `.await`; history loads reactions, mentions and attachments in 3 batched queries.

### SFU (audio path)

- Finding 7. Also per audio packet: `muted.contains(&sender.user)` hashes a 32-character id (`room.rs:426`); routing scans all
  clients in all rooms with a `String` compare (`room.rs:439-442`); `kind_of_pt` scans the codec list twice per datagram
  (`client.rs:226-234`); `Instant::now()` per `poll_output` (`client.rs:259`). A `muted: bool` on `Client`, clients grouped
  by room and a 128-entry payload-type table remove these. S each, low payoff at today's room sizes.
- Not a problem: str0m 0.26 keeps `MediaData.data` as `Arc<[u8]>`, so the per-recipient `data.clone()` (`client.rs:628`) does
  not copy the payload. The SFU thread holds no locks.

### Desktop (not video)

- Finding 5 (audio callback lock).
- `voice/engine.rs:888` collects a new `Vec<f32>` per 10 ms frame; `:918-919` clone `speaking` twice per tick; `:567`
  allocates `stream_id().to_string()` per received packet; `voice/denoise.rs:330` sends `chunk.to_vec()` to the worker per
  frame. These run on the engine thread, not the device callback. S each.
- `tokens(cx).clone()` copies a theme struct of about 55 fields 41 times, once per message row in `ui/chat.rs:502`. An `Arc`
  would make it cheap. Low priority: an idle window does not redraw.

### Web (not video)

- Finding 2.
- `ui/notify.ts:73` reads and parses the notification prefs from `localStorage` on every socket message, including `pong` and
  `typing`, before filtering by type. Return early for types that cannot chime. S.
- `voice.svelte.ts:444` rebuilds `voice.links` every 2 s even when nothing changed, and `stepLink` (`link-stats.ts:38`) always
  returns a new object, so the presence list, person card and call bar re-run for every peer. Return the old object when
  nothing changed. S.
- `session.svelte.ts:131-133`, `chat.svelte.ts:63`: every chat event replaces the whole `session.state` or `chat.state`, so the
  sidebar and shell re-sort rooms on any message in any room. Step 1 (S): copy `typing` only for `message_new`. Step 2 (M):
  split `AppState` into separate `$state.raw` fields; 10 call sites assign nested fields and would need whole-object writes.
- `session.svelte.ts:112-117`: every `hello` sends one `GET /messages?limit=1` per DM to seed activity. Putting the newest
  message id per DM into `hello` removes the burst; a protocol change. M.
- `MessageItem.svelte:70` builds a full date formatter per rendered message for a tooltip, and `Composer.svelte:94-97` rebuilds
  the typing list every second even with nobody typing. Both files are in the emoji work, so they are left to it.
- `audio/ring.ts:37` allocates a `Float32Array(480)` per 10 ms frame on the audio thread, on purpose so it can be transferred.
  A pool of returned buffers would remove it. M, low payoff.
- `ui/timeline.ts`: `dayLabel` builds an `Intl.DateTimeFormat` per day row; `dayKey` per message already uses a cached
  formatter. Low payoff.

## What I would do, in order

1. Merge the fix PRs: #253 (finding 1) and #258 (finding 6). #255 (finding 2) is merged.
2. **[Toby]** Choose the poisoned-lock policy (finding 3), then a small PR.
3. Encode broadcasts once (finding 4), together with a chat load mode in `vesper-loadtest` so the change is measured.
4. Hand finding 7 to the share CPU work; it is the SFU loop they are changing.
5. The audio ring in the desktop (finding 5).
6. After the soundboard, emoji, polls and deflake branches land: the per-room join lock (8), the `ws.rs` helpers, the web lint
   gate (9) and `assert_matches!` (10).
7. Size work as planned work, not cleanup: `model.rs` and `Vesper`, the server API helper modules, `push.rs`.
8. **[Toby]** The toolchain bump to 1.100.1 (section 1).
9. **[Toby]** Require branches to be up to date before merging, or a merge queue (finding 11).
