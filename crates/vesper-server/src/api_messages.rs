//! Chat routes: history, pins, send, edit, delete, reactions, pins and read markers. Each one
//! checks `can_see` first: a room you cannot see (or a message in one) is 404, never 403.
//! Changes are pushed to the sockets that can see the room. Message bodies are never logged.
//! Sends have their own rate limit; edits, reactions and pins share one (`Kind::Change`).

use std::collections::HashSet;

use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, patch, put};
use axum::{Json, Router};
use serde::Deserialize;
use unicode_normalization::UnicodeNormalization;
use vesper_protocol::compat::Wire;
use vesper_protocol::{
    ApiErrorCode, EditMessage, Message, MessagePage, NewPoll, POLL_OPTION_MAX, POLL_OPTIONS,
    POLL_QUESTION_MAX, PinReq, PollVote, ReactionReq, ReadReq, Role, RoomInfo, RoomKind,
    SearchPage, SearchQuery, SendMessage, ServerMsg, UserInfo, emoji_token,
};
use vesper_store::{Cursor, NewMessage, StoreError, now_ms};

use crate::api_accounts::{body, limit};
use crate::api_admin::{bad, path, require};
use crate::api_rooms::{can_see, visible_room};
use crate::limits::Kind;
use crate::{ApiError, AppState, Authed};

pub const MAX_BODY_CHARS: usize = 4000;
pub const MAX_MENTIONS: usize = 20;
const PAGE: u32 = 50;
const SEARCH_PAGE: u32 = 20;

/// NFC, trimmed, 1 to 4000 chars, no control characters except `\n` and `\t`.
pub fn valid_body(s: &str) -> Option<String> {
    let nfc: String = s.nfc().collect();
    let s = nfc.trim();
    let ok = (1..=MAX_BODY_CHARS).contains(&s.chars().count())
        && !s.chars().any(|c| c.is_control() && c != '\n' && c != '\t');
    ok.then(|| s.to_string())
}

/// `@name` at a word start, `name` being `[a-z0-9_]{3,24}` after an ASCII lowercase (not a
/// Unicode one: the Kelvin sign would become `k`). Deduplicated, first 20.
pub fn mentioned_usernames(body: &str) -> Vec<String> {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let chars: Vec<char> = body.chars().map(|c| c.to_ascii_lowercase()).collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < chars.len() && out.len() < MAX_MENTIONS {
        let start = i == 0 || !(word(chars[i - 1]) || chars[i - 1] == '@');
        if chars[i] != '@' || !start {
            i += 1;
            continue;
        }
        let end = (i + 1..chars.len())
            .find(|&j| !word(chars[j]))
            .unwrap_or(chars.len());
        let name: String = chars[i + 1..end].iter().collect();
        if (3..=24).contains(&name.len()) && !out.contains(&name) {
            out.push(name);
        }
        i = end;
    }
    out
}

/// 1 to 32 bytes with no ASCII letter or digit, whitespace or control character (plan Ruling:
/// no emoji table, odd symbols pass), or a custom emoji's `:name:` token (whether that emoji exists is
/// checked apart).
pub fn valid_reaction(s: &str) -> bool {
    let symbol = (1..=32).contains(&s.len())
        && !s
            .chars()
            .any(|c| c.is_ascii_alphanumeric() || c.is_whitespace() || c.is_control());
    symbol || emoji_token(s).is_some()
}

/// One line of poll text: NFC, trimmed, 1 to `max` chars, no control characters (no newlines either).
fn poll_line(s: &str, max: usize) -> Option<String> {
    let nfc: String = s.nfc().collect();
    let s = nfc.trim();
    let ok = (1..=max).contains(&s.chars().count()) && !s.chars().any(char::is_control);
    ok.then(|| s.to_string())
}

/// A poll's question and options, or None: 1 to 200 chars of question, 2 to 6 options of 1 to 80 chars, no two the
/// same.
pub fn valid_poll(p: &NewPoll) -> Option<(String, Vec<String>)> {
    let q = poll_line(&p.question, POLL_QUESTION_MAX)?;
    if !POLL_OPTIONS.contains(&p.options.len()) {
        return None;
    }
    let opts = p
        .options
        .iter()
        .map(|o| poll_line(o, POLL_OPTION_MAX))
        .collect::<Option<Vec<_>>>()?;
    let distinct: HashSet<String> = opts.iter().map(|o| o.to_lowercase()).collect();
    (distinct.len() == opts.len()).then_some((q, opts))
}

/// The wire a REST request reads: its `Vesper-Protocol` header ([ADR 0017](../../../docs/decisions/0017-protocol-contract.md)).
/// A client without it (2.x) gets messages without what needs a feature.
pub(crate) fn rest_wire(h: &HeaderMap) -> Wire {
    Wire::rest(h.get("vesper-protocol").and_then(|v| v.to_str().ok()))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/rooms/{id}/messages", get(history).post(send))
        .route("/rooms/{id}/pins", get(pins))
        .route("/rooms/{id}/read", put(read))
        .route("/messages/{id}", patch(edit).delete(remove))
        .route("/messages/{id}/reaction", put(react))
        .route("/messages/{id}/pin", put(pin))
        .route("/messages/{id}/vote", put(vote))
        .route("/search", get(search))
}

/// The message and its room, if `user` can see the room.
async fn visible_message(
    st: &AppState,
    user: &UserInfo,
    id: i64,
) -> Result<(Message, RoomInfo), ApiError> {
    let msg = st.store.message(id).await?;
    let room = visible_room(st, user, msg.room_id).await?;
    Ok((msg, room))
}

/// [`visible_message`] for a change that needs nothing of the message: only its room.
async fn visible_message_room(
    st: &AppState,
    user: &UserInfo,
    id: i64,
) -> Result<RoomInfo, ApiError> {
    let room = st.store.message_room(id).await?;
    Ok(visible_room(st, user, room).await?)
}

/// `@everyone` mentions every member who can see the room; `@here` only those with a socket open.
/// Neither can be a username (signup refuses them).
pub const EVERYONE: &str = "everyone";
pub const HERE: &str = "here";

/// User ids of the `@names` in `body` that can see `room` and are not banned. `@everyone` and
/// `@here` add the other members (not `author`) who can see it, `@here` only those online now.
async fn mentions(
    st: &AppState,
    room: &RoomInfo,
    author: &str,
    body: &str,
) -> Result<Vec<String>, ApiError> {
    let names: HashSet<String> = mentioned_usernames(body).into_iter().collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let (all, here) = (names.contains(EVERYONE), names.contains(HERE));
    Ok(st
        .store
        .users()
        .await?
        .into_iter()
        .filter(|u| !u.banned && can_see(u, room))
        .filter(|u| {
            names.contains(&u.username)
                || (u.user_id != author && (all || (here && st.hub.online(&u.user_id))))
        })
        .map(|u| u.user_id)
        .collect())
}

/// The trimmed body. Empty is allowed only for a message that has files (`files`).
fn body_text(s: &str, files: bool) -> Result<String, ApiError> {
    if files && s.trim().is_empty() {
        return Ok(String::new());
    }
    valid_body(s).ok_or_else(|| {
        bad("message: 1 to 4000 characters, no control characters except newline and tab")
    })
}

#[derive(Deserialize)]
struct HistoryQuery {
    before: Option<i64>,
    after: Option<i64>,
    around: Option<i64>,
    limit: Option<u32>,
}

async fn history(
    State(st): State<AppState>,
    a: Authed,
    id: Result<Path<i64>, PathRejection>,
    q: Result<Query<HistoryQuery>, QueryRejection>,
    h: HeaderMap,
) -> Result<Json<MessagePage>, ApiError> {
    let room = visible_room(&st, &a.user, path(id)?).await?;
    let Query(q) = q.map_err(|_| bad("invalid query"))?;
    let cursor = match (q.before, q.after, q.around) {
        (None, None, None) => Cursor::Latest,
        (Some(id), None, None) => Cursor::Before(id),
        (None, Some(id), None) => Cursor::After(id),
        (None, None, Some(id)) => Cursor::Around(id),
        _ => return Err(bad("use one of before, after and around")),
    };
    let mut page = st
        .store
        .history(room.id, cursor, q.limit.unwrap_or(PAGE))
        .await?;
    let w = rest_wire(&h);
    page.messages = page.messages.into_iter().map(|m| w.message(m)).collect();
    Ok(Json(page))
}

async fn pins(
    State(st): State<AppState>,
    a: Authed,
    id: Result<Path<i64>, PathRejection>,
    h: HeaderMap,
) -> Result<Json<Vec<Message>>, ApiError> {
    let room = visible_room(&st, &a.user, path(id)?).await?;
    let w = rest_wire(&h);
    let pins = st.store.pins(room.id).await?;
    Ok(Json(pins.into_iter().map(|m| w.message(m)).collect()))
}

async fn send(
    State(st): State<AppState>,
    a: Authed,
    id: Result<Path<i64>, PathRejection>,
    h: HeaderMap,
    req: Result<Json<SendMessage>, JsonRejection>,
) -> Result<(StatusCode, Json<Message>), ApiError> {
    let id = path(id)?;
    let req = body(req)?;
    let room = visible_room(&st, &a.user, id).await?;
    limit(&st, Kind::Message, &a.user.user_id)?;
    // A poll's body is its question; it takes no files.
    let poll = match &req.poll {
        None => None,
        Some(_) if !req.attachments.is_empty() => return Err(bad("a poll has no files")),
        Some(p) => Some(valid_poll(p).ok_or_else(|| {
            bad("poll: a question of 1 to 200 characters and 2 to 6 different options of 1 to 80, one line each")
        })?),
    };
    let text = match &poll {
        Some((q, _)) => q.clone(),
        None => body_text(&req.body, !req.attachments.is_empty())?,
    };
    let mentions = mentions(&st, &room, &a.user.user_id, &text).await?;
    let new = NewMessage {
        room_id: room.id,
        author_id: &a.user.user_id,
        body: &text,
        reply_to: req.reply_to,
        mentions: &mentions,
        attachments: &req.attachments,
        now: now_ms(),
    };
    let msg = match &poll {
        Some((_, options)) => st.store.post_poll(new, options).await?,
        None => st.store.post_message(new).await?,
    };
    st.hub.broadcast_room(
        &room,
        ServerMsg::MessageNew {
            message: msg.clone(),
        },
    );
    // Edits do not push: a fixed typo should not ping anyone again.
    let push = st.push.clone();
    if room.kind == RoomKind::Dm {
        // Every DM message is addressed to the other person, so an @mention adds nothing.
        tokio::spawn(async move { push.direct_message(&room, &a.user).await });
    } else if !mentions.is_empty() {
        tokio::spawn(async move { push.mentioned(&room, &a.user, &mentions).await });
    }
    Ok((StatusCode::CREATED, Json(rest_wire(&h).message(msg))))
}

/// Pushes `MessageUpdated` to the room and gives the message back.
fn updated(st: &AppState, room: &RoomInfo, msg: Message) -> Message {
    st.hub.broadcast_room(
        room,
        ServerMsg::MessageUpdated {
            message: msg.clone(),
        },
    );
    msg
}

async fn edit(
    State(st): State<AppState>,
    a: Authed,
    id: Result<Path<i64>, PathRejection>,
    h: HeaderMap,
    req: Result<Json<EditMessage>, JsonRejection>,
) -> Result<Json<Message>, ApiError> {
    let id = path(id)?;
    let req = body(req)?;
    let (msg, room) = visible_message(&st, &a.user, id).await?;
    if msg.author_id != a.user.user_id {
        return Err(ApiError::new(ApiErrorCode::Forbidden, "not allowed"));
    }
    if msg.poll.is_some() {
        return Err(ApiError::new(
            ApiErrorCode::Conflict,
            "a poll cannot be edited",
        ));
    }
    limit(&st, Kind::Change, &a.user.user_id)?;
    let text = body_text(&req.body, !msg.attachments.is_empty())?;
    let mentions = mentions(&st, &room, &a.user.user_id, &text).await?;
    let msg = st
        .store
        .edit_message(id, &a.user.user_id, &text, &mentions, now_ms())
        .await?;
    Ok(Json(rest_wire(&h).message(updated(&st, &room, msg))))
}

/// The author, or a moderator or the owner, deletes.
async fn remove(
    State(st): State<AppState>,
    a: Authed,
    id: Result<Path<i64>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    let id = path(id)?;
    let (msg, room) = visible_message(&st, &a.user, id).await?;
    if msg.author_id != a.user.user_id {
        require(&a.user, Role::Moderator)?;
    }
    let (msg, uploads) = st
        .store
        .delete_message(id, now_ms(), &a.user.user_id)
        .await?;
    crate::uploads::remove_files(&st.cfg.data_dir, &uploads).await;
    updated(&st, &room, msg);
    Ok(StatusCode::NO_CONTENT)
}

async fn react(
    State(st): State<AppState>,
    a: Authed,
    id: Result<Path<i64>, PathRejection>,
    h: HeaderMap,
    req: Result<Json<ReactionReq>, JsonRejection>,
) -> Result<Json<Message>, ApiError> {
    let id = path(id)?;
    let req = body(req)?;
    let room = visible_message_room(&st, &a.user, id).await?;
    if !valid_reaction(&req.emoji) {
        return Err(bad(
            "reaction: 1 to 32 bytes, no letters, digits or spaces, or a custom emoji's :name:",
        ));
    }
    // Taking one off works after the emoji is deleted; adding one needs it to exist.
    if let Some(name) = emoji_token(&req.emoji)
        && req.on
        && !st.store.emoji_exists(name).await?
    {
        return Err(bad("reaction: no custom emoji with that name"));
    }
    limit(&st, Kind::Change, &a.user.user_id)?;
    let msg = st
        .store
        .set_reaction(id, &a.user.user_id, &req.emoji, req.on, now_ms())
        .await?;
    Ok(Json(rest_wire(&h).message(updated(&st, &room, msg))))
}

/// Your vote on a poll: an option's index, or null to take it back. Sends `poll_updated` to the room (sockets without
/// the feature get nothing).
async fn vote(
    State(st): State<AppState>,
    a: Authed,
    id: Result<Path<i64>, PathRejection>,
    h: HeaderMap,
    req: Result<Json<PollVote>, JsonRejection>,
) -> Result<Json<Message>, ApiError> {
    let id = path(id)?;
    let req = body(req)?;
    let room = visible_message_room(&st, &a.user, id).await?;
    limit(&st, Kind::Change, &a.user.user_id)?;
    let msg = st
        .store
        .set_vote(id, &a.user.user_id, req.option, now_ms())
        .await?;
    if let Some(poll) = msg.poll.clone() {
        st.hub.broadcast_room(
            &room,
            ServerMsg::PollUpdated {
                room_id: room.id,
                message_id: msg.id,
                poll,
            },
        );
    }
    Ok(Json(rest_wire(&h).message(msg)))
}

async fn pin(
    State(st): State<AppState>,
    a: Authed,
    id: Result<Path<i64>, PathRejection>,
    h: HeaderMap,
    req: Result<Json<PinReq>, JsonRejection>,
) -> Result<Json<Message>, ApiError> {
    let id = path(id)?;
    let req = body(req)?;
    let room = visible_message_room(&st, &a.user, id).await?;
    if room.kind == RoomKind::Dm {
        return Err(ApiError::new(ApiErrorCode::Forbidden, "a DM has no pins"));
    }
    limit(&st, Kind::Change, &a.user.user_id)?;
    let msg = st
        .store
        .set_pinned(id, &a.user.user_id, req.on, now_ms())
        .await?;
    Ok(Json(rest_wire(&h).message(updated(&st, &room, msg))))
}

/// Moves the marker forward. It must name a message of that room (0 means none read), so a
/// client cannot park it past every future message.
async fn read(
    State(st): State<AppState>,
    a: Authed,
    id: Result<Path<i64>, PathRejection>,
    req: Result<Json<ReadReq>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let id = path(id)?;
    let req = body(req)?;
    let room = visible_room(&st, &a.user, id).await?;
    let ok = req.last_read_id == 0
        || match st.store.message_room(req.last_read_id).await {
            Ok(r) => r == room.id,
            Err(StoreError::NotFound) => false,
            // A database error is a logged 500, not the client's fault.
            Err(e) => return Err(e.into()),
        };
    if !ok {
        return Err(bad("last_read_id: not a message of this room"));
    }
    let me = &a.user.user_id;
    // The marker never moves back, so tell the other tabs where it really is.
    let last_read_id = st.store.mark_read(me, room.id, req.last_read_id).await?;
    st.hub.send_user(
        me,
        ServerMsg::Read {
            room_id: room.id,
            last_read_id,
        },
    );
    Ok(StatusCode::NO_CONTENT)
}

/// Search over the rooms the user can see, worked out here and applied inside the store's SQL.
/// A `room_id` the user cannot see is the same 404 as an unknown room.
async fn search(
    State(st): State<AppState>,
    a: Authed,
    q: Result<Query<SearchQuery>, QueryRejection>,
    h: HeaderMap,
) -> Result<Json<SearchPage>, ApiError> {
    let Query(q) = q.map_err(|_| bad("invalid query"))?;
    limit(&st, Kind::Search, &a.user.user_id)?;
    if let Some(id) = q.room_id {
        visible_room(&st, &a.user, id).await?;
    }
    let visible: Vec<i64> = st
        .store
        .rooms()
        .await?
        .iter()
        .filter(|r| can_see(&a.user, r))
        .map(|r| r.id)
        .collect();
    let mut page = st.store.search(&q, &visible, SEARCH_PAGE).await?;
    let w = rest_wire(&h);
    for hit in &mut page.hits {
        hit.message = w.message(hit.message.clone());
    }
    Ok(Json(page))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_rules() {
        assert_eq!(
            valid_body("  hi\n\tthere  ").as_deref(),
            Some("hi\n\tthere")
        );
        assert_eq!(
            valid_body(&"é".repeat(4000)).map(|s| s.chars().count()),
            Some(4000)
        );
        assert!(valid_body(&"a".repeat(4001)).is_none());
        for bad in ["", " \n\t ", "a\u{0}b", "a\rb", "a\u{7f}", "a\u{1b}[31m"] {
            assert!(valid_body(bad).is_none(), "{bad:?}");
        }
        // NFC: e + combining acute becomes one char.
        assert_eq!(valid_body("e\u{301}").as_deref(), Some("\u{e9}"));
    }

    #[test]
    fn mention_rules() {
        assert_eq!(
            mentioned_usernames("hi @Bob, @bob and @carol_1!"),
            ["bob", "carol_1"]
        );
        // Not at a word start, too short, too long, a Unicode lookalike.
        let long = format!("@{}", "a".repeat(25));
        for none in [
            "a@bob",
            "@@bob",
            "@ab",
            long.as_str(),
            "@\u{212a}ate",
            "_@bob",
        ] {
            assert!(mentioned_usernames(none).is_empty(), "{none}");
        }
        assert_eq!(mentioned_usernames("(@bob) @bob.x"), ["bob"]);
        let many = (0..30).fold(String::new(), |s, i| s + &format!("@user{i:02} "));
        assert_eq!(mentioned_usernames(&many).len(), MAX_MENTIONS);
    }

    #[test]
    fn poll_rules() {
        let p = |q: &str, o: &[&str]| NewPoll {
            question: q.into(),
            options: o.iter().map(|s| s.to_string()).collect(),
        };
        assert_eq!(
            valid_poll(&p(" Which game? ", &["Co-op ", "Racing"])),
            Some(("Which game?".into(), vec!["Co-op".into(), "Racing".into()]))
        );
        assert!(valid_poll(&p("q", &["a", "b", "c", "d", "e", "f"])).is_some());
        let long_q = "q".repeat(201);
        let long_o = "o".repeat(81);
        for (q, o, why) in [
            ("", &["a", "b"][..], "no question"),
            (long_q.as_str(), &["a", "b"][..], "long question"),
            ("two\nlines", &["a", "b"][..], "a newline"),
            ("q", &["a"][..], "one option"),
            (
                "q",
                &["a", "b", "c", "d", "e", "f", "g"][..],
                "seven options",
            ),
            ("q", &["a", " "][..], "an empty option"),
            ("q", &["a", long_o.as_str()][..], "a long option"),
            ("q", &["Same", "same "][..], "the same twice"),
        ] {
            assert_eq!(valid_poll(&p(q, o)), None, "{why}");
        }
    }

    #[test]
    fn reaction_rules() {
        for ok in ["👍", "❤️", "👨‍👩‍👧", "!", ":sambruh:", ":a_1:"] {
            assert!(valid_reaction(ok), "{ok}");
        }
        for bad in [
            "",
            "ab",
            " ",
            "1",
            "👍 ",
            "\u{3000}",
            "\u{0}",
            &"👍".repeat(9),
            ":Sam:",
            ":a:",
            ":sam bruh:",
            "sambruh",
        ] {
            assert!(!valid_reaction(bad), "{bad:?}");
        }
    }
}
