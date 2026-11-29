//! Custom emoji (feature `custom_emoji`): `GET /api/emoji` lists them, `PUT /api/emoji/{name}` adds one from the raw
//! picture bytes, `DELETE` removes it, and `GET /api/emoji/{name}` serves the picture. Who may add is
//! `VESPER_EMOJI_ADD`; moderators, the owner and the person who added an emoji may delete it. Each change goes to every
//! socket with the feature as `emoji_changed`, the whole list. The picture is checked like a profile picture (see
//! `avatars.rs`), and must also be at most 128 px a side and not animated. The bytes live in the database.

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use http_body_util::{BodyExt, LengthLimitError, Limited};
use sha2::{Digest, Sha256};
use vesper_protocol::{
    ApiErrorCode, CustomEmoji, EMOJI_MAX, EMOJI_MAX_BYTES, EmojiAdders, EmojiList, Role, ServerMsg,
    valid_emoji_name,
};
use vesper_store::{NewEmoji, now_ms};

use crate::api_accounts::limit;
use crate::api_admin::{bad, path, require};
use crate::avatars::{VersionQuery, emoji_mime, picture_response};
use crate::limits::Kind;
use crate::{ApiError, AppState, Authed};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/emoji", get(list))
        .route("/emoji/{name}", get(serve).put(add).delete(remove))
}

async fn list(State(st): State<AppState>, _a: Authed) -> Result<Json<EmojiList>, ApiError> {
    Ok(Json(EmojiList {
        emoji: st.store.emoji().await?,
        adders: st.cfg.emoji_adders,
        max: EMOJI_MAX as u32,
    }))
}

fn name(p: Result<Path<String>, PathRejection>) -> Result<String, ApiError> {
    let n = path(p)?;
    if valid_emoji_name(&n) {
        Ok(n)
    } else {
        Err(bad("emoji name: 2 to 32 of a-z, 0-9 and _"))
    }
}

/// Sends the whole list to every socket that has the feature (the adapter drops it for the rest).
async fn changed(st: &AppState) -> Result<(), ApiError> {
    st.hub.broadcast(ServerMsg::EmojiChanged {
        emoji: st.store.emoji().await?,
    });
    Ok(())
}

async fn add(
    State(st): State<AppState>,
    a: Authed,
    n: Result<Path<String>, PathRejection>,
    body: Body,
) -> Result<(StatusCode, Json<CustomEmoji>), ApiError> {
    if st.cfg.emoji_adders == EmojiAdders::Moderators {
        require(&a.user, Role::Moderator)?;
    }
    let name = name(n)?;
    // Before the body is read, so a limited client cannot make the server buffer it.
    limit(&st, Kind::Upload, &a.user.user_id)?;
    let body = Limited::new(body, EMOJI_MAX_BYTES)
        .collect()
        .await
        .map_err(|e| {
            if e.is::<LengthLimitError>() {
                ApiError::new(ApiErrorCode::TooLarge, "emoji over 256 KiB")
            } else {
                ApiError::new(ApiErrorCode::BadRequest, "upload interrupted")
            }
        })?
        .to_bytes();
    let mime = emoji_mime(&body)
        .ok_or_else(|| bad("emoji: a still png, jpeg or webp image, at most 128 px a side"))?;
    let version = vesper_store::hex(&Sha256::digest(&body)[..8]);
    let emoji = st
        .store
        .add_emoji(&NewEmoji {
            name: &name,
            mime,
            data: &body,
            version: &version,
            added_by: &a.user.user_id,
            now: now_ms(),
        })
        .await?;
    changed(&st).await?;
    Ok((StatusCode::CREATED, Json(emoji)))
}

async fn remove(
    State(st): State<AppState>,
    a: Authed,
    n: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    let name = name(n)?;
    let emoji = st.store.emoji_info(&name).await?;
    if emoji.added_by != a.user.user_id {
        require(&a.user, Role::Moderator)?;
    }
    limit(&st, Kind::Change, &a.user.user_id)?;
    st.store.delete_emoji(&name).await?;
    changed(&st).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn serve(
    State(st): State<AppState>,
    _a: Authed,
    n: Result<Path<String>, PathRejection>,
    q: Result<Query<VersionQuery>, QueryRejection>,
    req: HeaderMap,
) -> Result<Response, ApiError> {
    let (mime, data, ver) = st.store.emoji_image(&name(n)?).await?;
    Ok(picture_response(mime, data, &ver, q, &req))
}
