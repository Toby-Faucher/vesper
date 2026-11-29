//! Soundboard clips ([ADR 0018](../../../docs/decisions/0018-soundboard-plays-on-each-client.md)).
//!
//! - `GET /api/sounds`: every clip and what this user may do ([`SoundList`]).
//! - `POST /api/sounds?name=`: the raw file (at most [`SOUND_MAX_BYTES`]), transcoded here to Ogg Opus. Who may add
//!   is `VESPER_SOUNDS_ADD`: members (the default) or moderators.
//! - `PATCH /api/sounds/{id}` ([`SoundPatch`]) and `DELETE /api/sounds/{id}`: moderators and the owner.
//! - `GET /api/sounds/{id}/audio?v=`: the clip, to any signed-in member. Immutable with the current `v`.
//!
//! Every change sends `sounds_changed` to every socket that has the `soundboard` feature. Plays go over the socket
//! (`play_sound`, `ws.rs`), not here.

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch};
use http_body_util::{BodyExt, LengthLimitError, Limited};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use vesper_protocol::{
    ApiErrorCode, Role, SOUND_MAX_BYTES, SOUND_MAX_MS, ServerMsg, Sound, SoundList, SoundPatch,
    UserInfo, sound_name,
};
use vesper_store::NewSound;

use crate::api_accounts::limit;
use crate::api_admin::{bad, path, require};
use crate::limits::Kind;
use crate::{ApiError, AppState, Authed};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/sounds", get(list).post(add))
        .route("/sounds/{id}", patch(rename).delete(remove))
        .route("/sounds/{id}/audio", get(audio))
}

fn can_add(st: &AppState, user: &UserInfo) -> bool {
    require(user, st.cfg.sounds_add).is_ok()
}

async fn changed(st: &AppState) -> Result<(), ApiError> {
    let sounds = st.store.sounds().await?;
    st.hub.broadcast(ServerMsg::SoundsChanged { sounds });
    Ok(())
}

async fn list(State(st): State<AppState>, a: Authed) -> Result<Json<SoundList>, ApiError> {
    Ok(Json(SoundList {
        sounds: st.store.sounds().await?,
        can_add: can_add(&st, &a.user),
        can_manage: require(&a.user, Role::Moderator).is_ok(),
        max_ms: SOUND_MAX_MS,
        max_bytes: SOUND_MAX_BYTES,
    }))
}

#[derive(Deserialize)]
struct AddQuery {
    name: String,
}

/// 16 hex of the audio's SHA-256: the version in its URL and the ETag.
fn version(b: &[u8]) -> String {
    vesper_store::hex(&Sha256::digest(b)[..8])
}

async fn add(
    State(st): State<AppState>,
    a: Authed,
    q: Result<Query<AddQuery>, QueryRejection>,
    body: Body,
) -> Result<Json<Sound>, ApiError> {
    if !can_add(&st, &a.user) {
        return Err(ApiError::new(
            ApiErrorCode::Forbidden,
            "only moderators add clips on this server",
        ));
    }
    let name = q
        .ok()
        .and_then(|Query(q)| sound_name(&q.name))
        .ok_or_else(|| bad("name: 1 to 32 characters"))?;
    // Before the body is read, so a limited client cannot make the server buffer it.
    limit(&st, Kind::Upload, &a.user.user_id)?;
    let body = Limited::new(body, SOUND_MAX_BYTES as usize)
        .collect()
        .await
        .map_err(|e| {
            if e.is::<LengthLimitError>() {
                ApiError::new(ApiErrorCode::TooLarge, "clip file over 512 KiB")
            } else {
                bad("upload interrupted")
            }
        })?
        .to_bytes();
    let clip =
        tokio::task::spawn_blocking(move || vesper_clip::transcode::transcode(&body, SOUND_MAX_MS))
            .await
            .map_err(|e| {
                tracing::error!("clip transcode task failed: {e}");
                ApiError::new(ApiErrorCode::Internal, "the server could not read the clip")
            })?
            .map_err(|why| match why {
                vesper_clip::transcode::Refused::TooLong(_) => bad(&format!(
                    "{why}: clips are at most {} s",
                    SOUND_MAX_MS / 1000
                )),
                _ => bad(&why.to_string()),
            })?;
    let sound = st
        .store
        .add_sound(
            NewSound {
                name: &name,
                duration_ms: clip.duration_ms,
                added_by: &a.user.user_id,
                version: &version(&clip.ogg),
                audio: &clip.ogg,
            },
            vesper_store::now_ms(),
        )
        .await?;
    changed(&st).await?;
    Ok(Json(sound))
}

async fn rename(
    State(st): State<AppState>,
    a: Authed,
    id: Result<Path<i64>, PathRejection>,
    Json(req): Json<SoundPatch>,
) -> Result<Json<Sound>, ApiError> {
    require(&a.user, Role::Moderator)?;
    limit(&st, Kind::Change, &a.user.user_id)?;
    let name = sound_name(&req.name).ok_or_else(|| bad("name: 1 to 32 characters"))?;
    let sound = st.store.rename_sound(path(id)?, &name).await?;
    changed(&st).await?;
    Ok(Json(sound))
}

async fn remove(
    State(st): State<AppState>,
    a: Authed,
    id: Result<Path<i64>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    require(&a.user, Role::Moderator)?;
    limit(&st, Kind::Change, &a.user.user_id)?;
    st.store.delete_sound(path(id)?).await?;
    changed(&st).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct VersionQuery {
    v: Option<String>,
}

/// Served like a profile picture: a fixed type, nosniff, a sandbox CSP, same-origin only.
async fn audio(
    State(st): State<AppState>,
    _a: Authed,
    id: Result<Path<i64>, PathRejection>,
    q: Result<Query<VersionQuery>, QueryRejection>,
    req: HeaderMap,
) -> Result<Response, ApiError> {
    let (data, ver) = st.store.sound_audio(path(id)?).await?;
    let etag = format!("\"{ver}\"");
    let fresh = req
        .get(header::IF_NONE_MATCH)
        .is_some_and(|v| v.as_bytes() == etag.as_bytes());
    let immutable = q.ok().and_then(|Query(q)| q.v).as_deref() == Some(ver.as_str());
    let mut res = if fresh {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        data.into_response()
    };
    let h = res.headers_mut();
    let fixed = [
        (header::CONTENT_TYPE, "audio/ogg".to_string()),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; sandbox".into(),
        ),
        (
            header::HeaderName::from_static("cross-origin-resource-policy"),
            "same-origin".into(),
        ),
        (header::ETAG, etag),
        (
            header::CACHE_CONTROL,
            if immutable {
                "private, max-age=31536000, immutable"
            } else {
                "private, no-cache"
            }
            .into(),
        ),
    ];
    for (k, v) in fixed {
        h.insert(k, HeaderValue::from_str(&v).expect("ascii header"));
    }
    Ok(res)
}
