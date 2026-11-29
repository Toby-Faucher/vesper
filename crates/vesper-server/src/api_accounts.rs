//! Account routes: invite preview, signup, login, logout, profile, password and devices.
//! Handlers never log request bodies: they hold passwords, tokens and invite codes.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{ConnectInfo, FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use vesper_protocol::{
    ApiErrorCode, CLOSE_SESSION_ENDED, Device, InvitePreview, LoginReq, Me, PasswordChange,
    ProfilePatch, ResetNotice, ResetReq, Role, ServerMsg, SignupReq, UserInfo,
};
use vesper_store::{NewAccount, NewSession, StoreError, now_ms};

use crate::AppState;
use crate::api_messages::{EVERYONE, HERE};
use crate::auth::{
    clear_cookie, client_ip, cookie_token, device_label, hash_password, hash_token, is_private,
    new_token, session_cookie, valid_accent, valid_bio, valid_display_name, valid_password,
    valid_ui_accent, valid_username, verify_password,
};
use crate::limits::Kind;

const WRONG_LOGIN: &str = "wrong username or password";
const BAD_INVITE: &str = "invite not valid";
const BAD_RESET: &str = "reset link not valid";

/// A failed `/api` call: the wire body plus, for 429, how long to wait.
#[derive(Debug)]
pub struct ApiError {
    pub body: vesper_protocol::ApiError,
    pub retry_after: Option<Duration>,
}

impl ApiError {
    pub fn new(code: ApiErrorCode, message: impl Into<String>) -> ApiError {
        ApiError {
            body: vesper_protocol::ApiError {
                code,
                message: message.into(),
            },
            retry_after: None,
        }
    }

    fn rate_limited(wait: Duration) -> ApiError {
        ApiError {
            retry_after: Some(wait),
            ..ApiError::new(
                ApiErrorCode::RateLimited,
                "too many attempts, try again later",
            )
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match self.body.code {
            ApiErrorCode::BadRequest => StatusCode::BAD_REQUEST,
            ApiErrorCode::Unauthorized => StatusCode::UNAUTHORIZED,
            ApiErrorCode::Forbidden => StatusCode::FORBIDDEN,
            ApiErrorCode::NotFound | ApiErrorCode::InviteInvalid | ApiErrorCode::ResetInvalid => {
                StatusCode::NOT_FOUND
            }
            ApiErrorCode::Conflict => StatusCode::CONFLICT,
            ApiErrorCode::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            ApiErrorCode::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            ApiErrorCode::QuotaFull => StatusCode::INSUFFICIENT_STORAGE,
            ApiErrorCode::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let mut res = (status, Json(self.body)).into_response();
        if let Some(wait) = self.retry_after {
            let secs = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
            res.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(secs.max(1)));
        }
        res
    }
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> ApiError {
        match e {
            StoreError::NotFound => ApiError::new(ApiErrorCode::NotFound, "not found"),
            StoreError::Conflict(what) => ApiError::new(ApiErrorCode::Conflict, what.to_string()),
            StoreError::InviteInvalid => ApiError::new(ApiErrorCode::InviteInvalid, BAD_INVITE),
            e @ (StoreError::Db(_) | StoreError::Io(_)) => {
                tracing::error!("store: {e}");
                ApiError::new(ApiErrorCode::Internal, "server error")
            }
        }
    }
}

fn bad(message: &str) -> ApiError {
    ApiError::new(ApiErrorCode::BadRequest, message)
}

fn unauthorized() -> ApiError {
    ApiError::new(ApiErrorCode::Unauthorized, "not signed in")
}

/// Unwraps a JSON body; the 32 KiB cap shows as 413, anything else as 400.
pub fn body<T>(r: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    match r {
        Ok(Json(t)) => Ok(t),
        Err(e) if e.status() == StatusCode::PAYLOAD_TOO_LARGE => Err(ApiError::new(
            ApiErrorCode::TooLarge,
            "request body too large",
        )),
        // Fixed text: the rejection's own text holds serde internals.
        Err(_) => Err(bad("invalid request body")),
    }
}

/// The signed-in user of the request's session cookie.
pub struct Authed {
    pub user: UserInfo,
    pub session_id: i64,
}

impl FromRequestParts<AppState> for Authed {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Authed, ApiError> {
        let (session_id, user) = session_of(&parts.headers, st)
            .await?
            .ok_or_else(unauthorized)?;
        Ok(Authed { user, session_id })
    }
}

/// The live session named by the cookie, if any.
pub(crate) async fn session_of(
    h: &HeaderMap,
    st: &AppState,
) -> Result<Option<(i64, UserInfo)>, ApiError> {
    let Some(hash) = cookie_token(h, st.cfg.secure_cookies).and_then(|t| hash_token(&t)) else {
        return Ok(None);
    };
    Ok(st.store.session_user(&hash, now_ms()).await?)
}

/// Session fixation: a cookie sent with a login or signup never survives it. Already gone
/// (another tab logged out meanwhile) is fine.
pub(crate) async fn drop_presented_session(h: &HeaderMap, st: &AppState) -> Result<(), ApiError> {
    if let Some((sid, old)) = session_of(h, st).await? {
        st.hub.close_session(sid, CLOSE_SESSION_ENDED);
        st.voice.end_devices(|_, d| d == sid);
        match st.store.delete_session(&old.user_id, sid).await {
            Ok(()) | Err(StoreError::NotFound) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Rate-limit key for an address: IPv6 clients are keyed on their /64, as one host usually
/// holds the whole prefix.
pub(crate) fn ip_key(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => {
            let s = v6.segments();
            let net = std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0);
            format!("{net}/64")
        }
    }
}

pub(crate) fn limit(st: &AppState, kind: Kind, key: &str) -> Result<(), ApiError> {
    st.limits
        .check(kind, key, st.limits.now())
        .map_err(ApiError::rate_limited)
}

/// A fresh session for `user_id`: the token goes only into the returned cookie.
pub(crate) async fn new_session(
    st: &AppState,
    user_id: &str,
    h: &HeaderMap,
) -> Result<(i64, HeaderValue), ApiError> {
    let (token, token_hash) = new_token();
    let label = device_label(h.get(header::USER_AGENT).and_then(|v| v.to_str().ok()));
    let s = NewSession {
        token_hash,
        label: &label,
        now: now_ms(),
    };
    let sid = st.store.create_session(user_id, s).await?;
    Ok((sid, session_cookie(&token, st.cfg.secure_cookies)))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/invites/preview", get(preview))
        .route("/signup", post(signup))
        .route("/login", post(login))
        .route("/logout", post(logout))
        .route("/me", get(me).patch(patch_me))
        .route("/me/password", post(change_password))
        .route("/reset", post(reset_password))
        .route("/me/reset-notices", post(reset_notices))
        .route("/sessions", get(sessions))
        .route("/sessions/{id}", delete(revoke))
}

#[derive(Deserialize)]
struct PreviewQuery {
    code: String,
}

/// The role an invite grants. Unknown, used, expired, revoked and spent owner invites all look
/// the same.
async fn preview(
    State(st): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    q: Result<Query<PreviewQuery>, QueryRejection>,
) -> Result<Json<InvitePreview>, ApiError> {
    limit(&st, Kind::Invite, &ip_key(client_ip(peer, &h)))?;
    let q = q.map_err(|_| bad("invalid query"))?;
    let invalid = || ApiError::new(ApiErrorCode::InviteInvalid, BAD_INVITE);
    let hash = hash_token(&q.code).ok_or_else(invalid)?;
    let role = st
        .store
        .invite_role(&hash, now_ms())
        .await?
        .ok_or_else(invalid)?;
    if role == Role::Owner && st.store.owner_exists().await? {
        return Err(invalid());
    }
    Ok(Json(InvitePreview { role }))
}

async fn signup(
    State(st): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    req: Result<Json<SignupReq>, JsonRejection>,
) -> Result<Response, ApiError> {
    limit(&st, Kind::Invite, &ip_key(client_ip(peer, &h)))?;
    let req = body(req)?;
    let username =
        valid_username(&req.username).ok_or_else(|| bad("username: 3 to 24 of a-z, 0-9 and _"))?;
    // `@everyone` and `@here` mention many people: never a person's name.
    if [EVERYONE, HERE].contains(&username.as_str()) {
        return Err(bad("username: everyone and here are taken"));
    }
    let display_name = valid_display_name(&req.display_name)
        .ok_or_else(|| bad("display name: 1 to 32 characters, no hidden characters"))?;
    if !valid_password(&req.password) {
        return Err(bad("password: 8 to 128 characters"));
    }
    let invite_hash = hash_token(&req.invite)
        .ok_or_else(|| ApiError::new(ApiErrorCode::InviteInvalid, BAD_INVITE))?;
    // Cheap check first so a junk code costs no argon2 hash; signup checks again in its transaction.
    if st
        .store
        .invite_role(&invite_hash, now_ms())
        .await?
        .is_none()
    {
        return Err(ApiError::new(ApiErrorCode::InviteInvalid, BAD_INVITE));
    }
    let phc = hash_password(req.password.0).await;
    let (token, token_hash) = new_token();
    let label = device_label(h.get(header::USER_AGENT).and_then(|v| v.to_str().ok()));
    let account = NewAccount {
        username: &username,
        display_name: &display_name,
        password_phc: Some(&phc),
        role: Role::Member,
    };
    let s = NewSession {
        token_hash,
        label: &label,
        now: now_ms(),
    };
    let (user, session_id) = st.store.signup(&invite_hash, account, s).await?;
    drop_presented_session(&h, &st).await?;
    st.hub
        .broadcast(ServerMsg::UserCreated { user: user.clone() });
    let cookie = session_cookie(&token, st.cfg.secure_cookies);
    Ok((
        StatusCode::CREATED,
        [(header::SET_COOKIE, cookie)],
        Json(Me {
            user,
            session_id,
            server: st.cfg.server_build(),
            upload_max: st.cfg.upload_max_bytes as i64,
        }),
    )
        .into_response())
}

/// Every failure is the same 401. An unknown user still costs one argon2 verify, so timing should
/// not tell whether the name exists (reasoned, not measured). A name that fails the format check
/// is refused before argon2.
async fn login(
    State(st): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    req: Result<Json<LoginReq>, JsonRejection>,
) -> Result<Response, ApiError> {
    let ip = ip_key(client_ip(peer, &h));
    limit(&st, Kind::LoginIp, &ip)?;
    let req = body(req)?;
    let wrong = || ApiError::new(ApiErrorCode::Unauthorized, WRONG_LOGIN);
    // Validated before it becomes part of a limiter key, so keys stay short.
    if st.cfg.dev_autologin.is_some() {
        drop_presented_session(&h, &st).await?;
        return autologin(&st, &h).await;
    }
    let username = valid_username(&req.username).ok_or_else(wrong)?;
    limit(&st, Kind::Login, &format!("{ip} {username}"))?;
    let row = st.store.login_row(&username).await?;
    let phc = row.as_ref().and_then(|r| r.password_phc.clone());
    let ok = verify_password(req.password.0, phc).await;
    let Some(row) = row.filter(|r| ok && !r.banned) else {
        return Err(wrong());
    };
    drop_presented_session(&h, &st).await?;
    let (session_id, cookie) = new_session(&st, &row.user_id, &h).await?;
    let user = st.store.user(&row.user_id).await?;
    Ok((
        [(header::SET_COOKIE, cookie)],
        Json(Me {
            user,
            session_id,
            server: st.cfg.server_build(),
            upload_max: st.cfg.upload_max_bytes as i64,
        }),
    )
        .into_response())
}

async fn logout(State(st): State<AppState>, a: Authed) -> Result<Response, ApiError> {
    st.store
        .delete_session(&a.user.user_id, a.session_id)
        .await?;
    st.hub.close_session(a.session_id, CLOSE_SESSION_ENDED);
    st.voice.end_devices(|_, d| d == a.session_id);
    let cookie = clear_cookie(st.cfg.secure_cookies);
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}

async fn me(State(st): State<AppState>, h: HeaderMap) -> Result<Response, ApiError> {
    match session_of(&h, &st).await? {
        Some((session_id, user)) => Ok(Json(Me {
            user,
            session_id,
            server: st.cfg.server_build(),
            upload_max: st.cfg.upload_max_bytes as i64,
        })
        .into_response()),
        None if st.cfg.dev_autologin.is_some() => autologin(&st, &h).await,
        None => Err(unauthorized()),
    }
}

/// Staging only (`VESPER_DEV_AUTOLOGIN`, which needs `VESPER_ENV=staging`): a new session for that account, with
/// no password. Unauthorized while the account does not exist yet or is banned.
async fn autologin(st: &AppState, h: &HeaderMap) -> Result<Response, ApiError> {
    let name = st.cfg.dev_autologin.as_deref().ok_or_else(unauthorized)?;
    let row = st.store.login_row(name).await?;
    let Some(row) = row.filter(|r| !r.banned) else {
        return Err(unauthorized());
    };
    let (session_id, cookie) = new_session(st, &row.user_id, h).await?;
    tracing::warn!("STAGING: signed a visitor in as {name} with VESPER_DEV_AUTOLOGIN");
    let user = st.store.user(&row.user_id).await?;
    Ok((
        [(header::SET_COOKIE, cookie)],
        Json(Me {
            user,
            session_id,
            server: st.cfg.server_build(),
            upload_max: st.cfg.upload_max_bytes as i64,
        }),
    )
        .into_response())
}

async fn patch_me(
    State(st): State<AppState>,
    a: Authed,
    req: Result<Json<ProfilePatch>, JsonRejection>,
) -> Result<Json<UserInfo>, ApiError> {
    let req = body(req)?;
    let display_name = match req.display_name {
        Some(n) => Some(
            valid_display_name(&n)
                .ok_or_else(|| bad("display name: 1 to 32 characters, no hidden characters"))?,
        ),
        None => None,
    };
    let accent = match req.accent {
        Some(c) => Some(valid_accent(&c).ok_or_else(|| bad("accent: a colour like #7c8cff"))?),
        None => None,
    };
    let bio = match req.bio {
        Some(b) => Some(
            valid_bio(&b)
                .ok_or_else(|| bad("bio: at most 160 characters, no hidden characters"))?,
        ),
        None => None,
    };
    let ui_accent = match req.ui_accent {
        Some(c) => Some(
            valid_ui_accent(&c)
                .ok_or_else(|| bad("ui_accent: a preset name or a colour like #f0b010"))?,
        ),
        None => None,
    };
    let user = st
        .store
        .update_profile(
            &a.user.user_id,
            display_name.as_deref(),
            accent.as_deref(),
            bio.as_deref(),
            ui_accent.as_deref(),
        )
        .await?;
    st.hub.update_user(user.clone());
    Ok(Json(user))
}

/// Checks the old password (rate-limited like a login), then drops every other session.
async fn change_password(
    State(st): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    a: Authed,
    req: Result<Json<PasswordChange>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let req = body(req)?;
    if !valid_password(&req.new) {
        return Err(bad("password: 8 to 128 characters"));
    }
    let ip = ip_key(client_ip(peer, &h));
    limit(&st, Kind::Login, &format!("{ip} {}", a.user.username))?;
    let phc = st
        .store
        .login_row(&a.user.username)
        .await?
        .and_then(|r| r.password_phc);
    // 403, not 401: the session is still good, only the old password is wrong.
    if !verify_password(req.old.0, phc).await {
        return Err(ApiError::new(ApiErrorCode::Forbidden, "wrong password"));
    }
    let phc = hash_password(req.new.0).await;
    st.store
        .set_password(&a.user.user_id, &phc, a.session_id)
        .await?;
    st.hub
        .close_user_except(&a.user.user_id, Some(a.session_id), CLOSE_SESSION_ENDED);
    let (me, keep) = (&a.user.user_id, a.session_id);
    st.voice.end_devices(|u, d| u == me && d != keep);
    Ok(StatusCode::NO_CONTENT)
}

/// Sets a new password with a reset code and ends every session of that account. Unknown, used,
/// replaced and expired codes all get the same 404. It does not sign in: the person signs in next.
async fn reset_password(
    State(st): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    req: Result<Json<ResetReq>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let ip = client_ip(peer, &h);
    limit(&st, Kind::Reset, &ip_key(ip))?;
    let req = body(req)?;
    if !valid_password(&req.password) {
        return Err(bad("password: 8 to 128 characters"));
    }
    let invalid = || ApiError::new(ApiErrorCode::ResetInvalid, BAD_RESET);
    let hash = hash_token(&req.code).ok_or_else(invalid)?;
    // Cheap check first so a junk code costs no argon2 hash; use_reset checks again in its transaction.
    if !st.store.reset_valid(&hash, now_ms()).await? {
        return Err(invalid());
    }
    let phc = hash_password(req.password.0).await;
    let from = if is_private(ip) { "lan" } else { "internet" };
    let (id, by) = st
        .store
        .use_reset(&hash, &phc, now_ms(), from)
        .await?
        .ok_or_else(invalid)?;
    st.voice.kick(&id);
    st.hub.close_user(&id, CLOSE_SESSION_ENDED);
    let by = by.as_deref().unwrap_or("command line");
    tracing::info!(user_id = %id, by, from, "password reset used");
    Ok(StatusCode::NO_CONTENT)
}

/// Resets of your password you were not told about yet; the sign-in page shows them once.
async fn reset_notices(
    State(st): State<AppState>,
    a: Authed,
) -> Result<Json<Vec<ResetNotice>>, ApiError> {
    Ok(Json(
        st.store
            .take_reset_notices(&a.user.user_id, now_ms())
            .await?,
    ))
}

async fn sessions(State(st): State<AppState>, a: Authed) -> Result<Json<Vec<Device>>, ApiError> {
    Ok(Json(
        st.store.sessions(&a.user.user_id, a.session_id).await?,
    ))
}

/// Revoking the current session also clears its cookie, like logout.
async fn revoke(
    State(st): State<AppState>,
    a: Authed,
    id: Result<Path<i64>, axum::extract::rejection::PathRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = id.map_err(|_| ApiError::new(ApiErrorCode::NotFound, "not found"))?;
    st.store.delete_session(&a.user.user_id, id).await?;
    st.hub.close_session(id, CLOSE_SESSION_ENDED);
    st.voice.end_devices(|_, d| d == id);
    if id == a.session_id {
        let cookie = clear_cookie(st.cfg.secure_cookies);
        return Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response());
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv6_is_keyed_on_the_64() {
        let k = |s: &str| ip_key(s.parse().unwrap());
        assert_eq!(k("1.2.3.4"), "1.2.3.4");
        assert_eq!(k("2001:db8:1:2:aaaa::1"), "2001:db8:1:2::/64");
        assert_eq!(k("2001:db8:1:2:bbbb::9"), k("2001:db8:1:2:aaaa::1"));
        assert_ne!(k("2001:db8:1:3::1"), k("2001:db8:1:2::1"));
    }
}
