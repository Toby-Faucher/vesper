//! REST bodies and the structs shared by the REST API and the store.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A string that `Debug` never shows: a password, an invite or reset code, a capability URL.
/// It is a plain string on the wire and in TypeScript. Read it through `Deref` (`&*secret`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

impl std::ops::Deref for Secret {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl From<String> for Secret {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl From<&str> for Secret {
    fn from(s: &str) -> Self {
        Self(s.into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Role {
    Owner,
    Moderator,
    Member,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UserInfo {
    pub user_id: String,
    pub username: String,
    pub display_name: String,
    pub accent: String,
    pub role: Role,
    pub banned: bool,
    /// At most 160 characters, one line. Empty when unset.
    pub bio: String,
    /// The picture's version, or null for the letter avatar. Fetch
    /// `/api/users/{user_id}/avatar?v={avatar}`; a new picture gets a new version.
    pub avatar: Option<String>,
    /// The person's chosen UI accent: an `AccentPreset` key or `#rrggbb`. Null means amber, the default.
    /// Not the avatar colour (`accent`).
    pub ui_accent: Option<String>,
}

/// The accent presets of Settings > Appearance. `web/src/lib/ui/accent.ts` holds their colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AccentPreset {
    Amber,
    Rose,
    Orchid,
    Violet,
    Indigo,
    Sky,
    Teal,
    Lime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Device {
    #[ts(type = "number")]
    pub id: i64,
    pub label: String,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub last_seen_at: i64,
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InviteInfo {
    #[ts(type = "number")]
    pub id: i64,
    pub role: Role,
    pub uses: u32,
    pub max_uses: u32,
    #[ts(type = "number")]
    pub expires_at: i64,
    pub created_by: Option<String>,
    pub revoked: bool,
}

/// Error body of every failed `/api` call. The HTTP status follows `code`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApiError {
    pub code: ApiErrorCode,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ApiErrorCode {
    BadRequest,
    Unauthorized,
    Forbidden,
    NotFound,
    Conflict,
    RateLimited,
    TooLarge,
    QuotaFull,
    InviteInvalid,
    /// A reset code that is unknown, used, replaced or expired: all look the same.
    ResetInvalid,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SignupReq {
    #[ts(as = "String")]
    pub invite: Secret,
    pub username: String,
    #[ts(as = "String")]
    pub password: Secret,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LoginReq {
    pub username: String,
    #[ts(as = "String")]
    pub password: Secret,
}

/// A missing field is left as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProfilePatch {
    #[serde(default)]
    #[ts(optional)]
    pub display_name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub accent: Option<String>,
    /// 0 to 160 characters; empty clears it.
    #[serde(default)]
    #[ts(optional)]
    pub bio: Option<String>,
    /// An `AccentPreset` key or `#rrggbb`. The client also checks a custom colour's contrast.
    #[serde(default)]
    #[ts(optional)]
    pub ui_accent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PasswordChange {
    #[ts(as = "String")]
    pub old: Secret,
    #[ts(as = "String")]
    pub new: Secret,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Me {
    pub user: UserInfo,
    #[ts(type = "number")]
    pub session_id: i64,
    /// The server that answered. A tab compares `build` with the one it loaded under (v1.4).
    pub server: ServerBuild,
    /// Largest upload this server takes, in bytes (`VESPER_UPLOAD_MAX_MB`).
    #[ts(type = "number")]
    pub upload_max: i64,
}

/// The running server: `version` is the release number, `build` tells two builds of it apart
/// (the git commit, else the version). In `Me` (so in `hello` too) and in `/health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ServerBuild {
    pub version: String,
    pub build: String,
    /// The newest protocol this server speaks, and the oldest it still serves. 2 and 2 from a server before the
    /// protocol contract.
    #[serde(default = "crate::protocol_unsaid")]
    pub protocol: u16,
    #[serde(default = "crate::protocol_unsaid")]
    pub min_protocol: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InvitePreview {
    pub role: Role,
}

/// `POST /api/invites`. `max_uses` 1 to 50, `expires_hours` 1 to 720, `role` not `owner`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InviteCreate {
    pub role: Role,
    pub max_uses: u32,
    pub expires_hours: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InviteCreated {
    pub info: InviteInfo,
    #[ts(as = "String")]
    pub url: Secret,
}

/// `POST /api/users/{id}/reset`: the caller's own password, checked again before a link is made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ResetCreate {
    #[ts(as = "String")]
    pub password: Secret,
}

/// `GET /api/resets` (owner): for each account its latest reset link, plus every reset used in the
/// last 30 days. Newest first. No code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ResetInfo {
    pub user_id: String,
    /// Null: made on the server command line.
    pub created_by: Option<String>,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub expires_at: i64,
    #[ts(type = "number | null")]
    pub used_at: Option<i64>,
    /// `lan` or `internet` when used.
    pub used_from: Option<String>,
    /// Replaced, or ended by a role change, a ban or a password change.
    pub cancelled: bool,
}

/// `POST /api/me/reset-notices`: resets of your password not shown to you yet; asking marks them shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ResetNotice {
    /// Display name of who made the link; null for the server command line. Not unique: show
    /// `by_username` with it.
    pub by: Option<String>,
    /// Username (unique) of who made the link; null for the server command line.
    pub by_username: Option<String>,
    #[ts(type = "number")]
    pub at: i64,
}

/// `POST /api/users/{id}/reset`: a one-use link to set a new password, shown once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ResetCreated {
    #[ts(as = "String")]
    pub url: Secret,
    #[ts(type = "number")]
    pub expires_at: i64,
}

/// `POST /api/reset`: the code from the link and the new password (8 to 128 characters).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ResetReq {
    #[ts(as = "String")]
    pub code: Secret,
    #[ts(as = "String")]
    pub password: Secret,
}

/// `PATCH /api/users/{id}/role`. `role` not `owner`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RolePatch {
    pub role: Role,
}

/// `POST /api/users/{id}/force-mute`. `muted: false` lifts it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ForceMute {
    pub muted: bool,
    /// With `muted: true`: lift it on its own after this many seconds, 1 to 604800
    /// ([`FORCE_MUTE_MAX_S`], 7 days). Missing: it holds until a moderator lifts it.
    #[serde(default)]
    #[ts(optional)]
    pub seconds: Option<u32>,
}

/// The longest timed force-mute: 7 days.
pub const FORCE_MUTE_MAX_S: u32 = 7 * 24 * 3600;

/// A `dm` is a locked room of exactly two people. Its `name` is generated; show the other member.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RoomKind {
    #[default]
    Room,
    Dm,
}

/// `POST /api/dms`: the DM with this person, made if it does not exist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DmCreate {
    pub user_id: String,
}

/// A room has text and voice. `members` is filled only when `restricted`. An `archived` room is
/// sent to the owner only (for Admin > Rooms); nobody can open, post to, search or join it.
/// A `dm` is seen by its two members only, whatever their role.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RoomInfo {
    pub kind: RoomKind,
    #[ts(type = "number")]
    pub id: i64,
    pub name: String,
    #[ts(type = "number")]
    pub position: i64,
    pub restricted: bool,
    pub members: Vec<String>,
    pub archived: bool,
}

/// Unread state of one room for the signed-in user, sent in `Hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Unread {
    #[ts(type = "number")]
    pub room_id: i64,
    #[ts(type = "number")]
    pub last_read_id: i64,
    pub unread: u32,
    pub mentions: u32,
    /// For a DM, the id of its newest message (a deleted one too), 0 when it has none. The apps order DMs by it.
    /// Absent for other rooms, and from an older server: then a client asks for the DM's newest page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub newest_id: Option<i64>,
}

/// A chat message. A deleted one keeps its id and times with an empty body and no reactions,
/// attachments, mentions or pin. A live one has an empty body only when it has attachments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Message {
    #[ts(type = "number")]
    pub id: i64,
    #[ts(type = "number")]
    pub room_id: i64,
    pub author_id: String,
    pub body: String,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number | null")]
    pub edited_at: Option<i64>,
    /// Unix ms, raised by every edit, delete, reaction and pin change and never equal to an
    /// earlier copy's: of two copies of one message, the larger `updated_at` is the newer.
    #[ts(type = "number")]
    pub updated_at: i64,
    pub deleted: bool,
    pub reply_to: Option<ReplyPreview>,
    pub reactions: Vec<Reaction>,
    pub attachments: Vec<Attachment>,
    /// User ids mentioned in the body; `@everyone` and `@here` add the members they reach.
    pub mentions: Vec<String>,
    pub pinned: bool,
    /// A poll (feature `polls`). Its message's body is the question. Left out when there is none, and for a client
    /// without the feature, which gets the poll as text in the body instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub poll: Option<Poll>,
}

/// Fewest and most options a poll has.
pub const POLL_OPTIONS: std::ops::RangeInclusive<usize> = 2..=6;
/// A poll question's most characters.
pub const POLL_QUESTION_MAX: usize = 200;
/// A poll option's most characters.
pub const POLL_OPTION_MAX: usize = 80;

/// A poll in a message: one question, 2 to 6 options, one vote per person, which they may change or take back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Poll {
    pub question: String,
    pub options: Vec<PollOption>,
}

/// One option and who voted for it (account ids, oldest vote first).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PollOption {
    pub text: String,
    pub voters: Vec<String>,
}

impl Poll {
    /// The poll as text, for a client without the feature: the question, then one `- option` line each.
    pub fn as_text(&self) -> String {
        let mut s = format!("Poll: {}", self.question);
        for o in &self.options {
            s.push_str("\n- ");
            s.push_str(&o.text);
        }
        s
    }
}

/// A new poll in `SendMessage`. The message's body is ignored and becomes the question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NewPoll {
    pub question: String,
    pub options: Vec<String>,
}

/// `PUT /api/messages/{id}/vote`: your vote, by option index, or null to take it back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PollVote {
    pub option: Option<u8>,
}

/// The message a reply points at. `excerpt` is its first 100 characters (the first file's name when it has files and
/// no text), empty when it was deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ReplyPreview {
    #[ts(type = "number")]
    pub id: i64,
    pub author_id: String,
    pub excerpt: String,
}

/// One emoji on a message and who added it, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Reaction {
    pub emoji: String,
    pub user_ids: Vec<String>,
}

/// The most custom emoji a server holds.
pub const EMOJI_MAX: usize = 200;
/// An emoji picture's largest side, in px. Clients scale a picture down to fit before they send it.
pub const EMOJI_SIDE: u32 = 128;
/// An emoji picture's largest size, in bytes.
pub const EMOJI_MAX_BYTES: usize = 256 * 1024;

/// One of the group's own emoji (feature `custom_emoji`). It is written `:name:` in a message body and as a reaction.
/// Fetch the picture at `/api/emoji/{name}?v={version}`; a new picture gets a new version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CustomEmoji {
    /// 2 to 32 of `a-z`, `0-9` and `_`.
    pub name: String,
    pub version: String,
    /// The account that added it.
    pub added_by: String,
    #[ts(type = "number")]
    pub created_at: i64,
}

/// Who may add custom emoji (`VESPER_EMOJI_ADD`). Moderators and the owner may always delete one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum EmojiAdders {
    /// Any member. The default.
    Members,
    /// Moderators and the owner only.
    Moderators,
}

/// `GET /api/emoji`: every custom emoji, by name, and who may add one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct EmojiList {
    pub emoji: Vec<CustomEmoji>,
    pub adders: EmojiAdders,
    /// [`EMOJI_MAX`].
    pub max: u32,
}

/// A custom emoji's name: 2 to 32 of `a-z`, `0-9` and `_`.
pub fn valid_emoji_name(s: &str) -> bool {
    (2..=32).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// The name in a `:name:` token (a custom emoji in a reaction), or None for any other text.
pub fn emoji_token(s: &str) -> Option<&str> {
    s.strip_prefix(':')
        .and_then(|s| s.strip_suffix(':'))
        .filter(|n| valid_emoji_name(n))
}

/// An uploaded file attached to a message. `kind` says how it is shown: anything but `file` is
/// inline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub mime: String,
    #[ts(type = "number")]
    pub size: i64,
    pub kind: AttachmentKind,
    /// An image's drawn width and height in pixels (its EXIF turn applied), so a client keeps the exact box before it
    /// loads. Both or neither: none for other files, an image whose header could not be read, and servers before v3.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub height: Option<u32>,
}

/// How an attachment is shown, from the type the server sniffed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AttachmentKind {
    Image,
    Audio,
    Video,
    File,
}

impl AttachmentKind {
    /// The kind of a stored `mime`. Only a type the server sniffed or `application/octet-stream`
    /// is ever stored, so the top-level type is enough.
    pub fn of(mime: &str) -> Self {
        match mime.split('/').next() {
            Some("image") => Self::Image,
            Some("audio") => Self::Audio,
            Some("video") => Self::Video,
            _ => Self::File,
        }
    }
}

/// `POST /api/rooms/{id}/uploads`: the stored file, not attached yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UploadDone {
    pub attachment: Attachment,
}

/// `GET /api/admin/disk`, in bytes. `warn` when uploads pass 80% of the quota or the
/// filesystem is over 80% full.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiskUse {
    /// The database file plus its WAL.
    #[ts(type = "number")]
    pub db_bytes: i64,
    #[ts(type = "number")]
    pub upload_bytes: i64,
    #[ts(type = "number")]
    pub quota_bytes: i64,
    #[ts(type = "number")]
    pub fs_total: i64,
    #[ts(type = "number")]
    pub fs_free: i64,
    pub warn: bool,
}

/// `GET /api/admin/server` (owner): how the server is doing. No secrets and no one's address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ServerStatus {
    pub server: ServerBuild,
    /// Seconds since this process started serving.
    #[ts(type = "number")]
    pub uptime_s: i64,
    pub disk: DiskUse,
    /// People in a voice room now (connection checks not counted).
    pub voice: u32,
    /// Pushes the push services did not take in the last 24 hours (since start, if shorter).
    pub push_failures: u32,
    /// The newest `*.db` in `<data dir>/backups`, made by hand or automatically.
    pub last_backup: Option<BackupInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BackupInfo {
    pub name: String,
    /// When the file was last written, unix ms.
    #[ts(type = "number")]
    pub at: i64,
}

/// A slice of a room's history, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MessagePage {
    pub messages: Vec<Message>,
    pub more_before: bool,
    pub more_after: bool,
}

/// `GET /api/search?q=&room_id=&author_id=&from=&to=&before=`. `from` and `to` are unix ms, both
/// inclusive (the client turns local dates into ms). For the next page send `before` =
/// `SearchPage.next_before`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SearchQuery {
    pub q: String,
    #[serde(default)]
    #[ts(type = "number | null")]
    pub room_id: Option<i64>,
    #[serde(default)]
    pub author_id: Option<String>,
    #[serde(default)]
    #[ts(type = "number | null")]
    pub from: Option<i64>,
    #[serde(default)]
    #[ts(type = "number | null")]
    pub to: Option<i64>,
    /// Page cursor: only messages with a smaller id.
    #[serde(default)]
    #[ts(type = "number | null")]
    pub before: Option<i64>,
}

/// One search result. `snippet` marks each match with `\u0002` before and `\u0003` after; it is
/// plain text, never HTML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SearchHit {
    pub message: Message,
    pub snippet: String,
}

/// Newest first. `next_before` is set when there is more.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SearchPage {
    pub hits: Vec<SearchHit>,
    #[ts(type = "number | null")]
    pub next_before: Option<i64>,
}

/// `POST /api/rooms/{id}/messages`. `attachments` are upload ids. `body` may be empty only when there are
/// attachments: a message of files has no text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SendMessage {
    pub body: String,
    #[serde(default)]
    #[ts(type = "number | null")]
    pub reply_to: Option<i64>,
    #[serde(default)]
    pub attachments: Vec<String>,
    /// Makes the message a poll (feature `polls`).
    #[serde(default)]
    #[ts(optional)]
    pub poll: Option<NewPoll>,
}

/// `PATCH /api/messages/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct EditMessage {
    pub body: String,
}

/// `PUT /api/messages/{id}/reaction`: add (`on`) or remove your own reaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ReactionReq {
    pub emoji: String,
    pub on: bool,
}

/// `PUT /api/messages/{id}/pin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PinReq {
    pub on: bool,
}

/// `PUT /api/rooms/{id}/read`: the newest message id you have seen in that room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ReadReq {
    #[ts(type = "number")]
    pub last_read_id: i64,
}

/// `POST /api/rooms`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RoomCreate {
    pub name: String,
}

/// `PATCH /api/rooms/{id}`. A missing field is left as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RoomPatch {
    #[serde(default)]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub restricted: Option<bool>,
    /// The last room that is not archived cannot be archived (409).
    #[serde(default)]
    #[ts(optional)]
    pub archived: Option<bool>,
}

/// `PUT /api/rooms/order`: every room id once, in the new order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RoomOrder {
    #[ts(type = "number[]")]
    pub ids: Vec<i64>,
}

/// `PUT /api/rooms/{id}/members`: the whole member list, replacing the old one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RoomMembers {
    pub user_ids: Vec<String>,
}

/// `GET /api/push`: the server's VAPID public key (base64url, 65-byte P-256 point), or null when
/// push is off on this server, and the devices of this account that get push.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PushInfo {
    pub public_key: Option<String>,
    pub devices: Vec<PushDevice>,
}

/// A browser that gets push for this account. `current` is the one the request came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PushDevice {
    #[ts(type = "number")]
    pub id: i64,
    pub label: String,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number | null")]
    pub last_ok_at: Option<i64>,
    pub current: bool,
    pub mentions: bool,
    pub voice: bool,
    pub dms: bool,
}

/// `PUT /api/push/subscription`: this browser's push subscription (from
/// `PushSubscription.toJSON()`) and its three switches. Replaces this session's earlier one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PushSubscribe {
    #[ts(as = "String")]
    pub endpoint: Secret,
    /// base64url of the 65-byte P-256 public key.
    pub p256dh: String,
    /// base64url of the 16-byte auth secret.
    #[ts(as = "String")]
    pub auth: Secret,
    pub mentions: bool,
    pub voice: bool,
    /// Absent from an older client: on, as it was before this switch existed.
    #[serde(default = "yes")]
    pub dms: bool,
}

fn yes() -> bool {
    true
}

/// What a push is about. The service worker reads the snake_case name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PushPayloadKind {
    Mention,
    Dm,
    Voice,
    Test,
}

/// What the service worker gets, encrypted (RFC 8291): never a message body. `room_id` is 0
/// for `test`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PushPayload {
    pub kind: PushPayloadKind,
    #[ts(type = "number")]
    pub room_id: i64,
    pub title: String,
    pub body: String,
    /// A same-origin path to the sender's profile picture, for DM pushes. Null for the default icon.
    pub icon: Option<String>,
}

/// The noise suppression a call ended in (the web client's `DenoiseMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum CallMode {
    Deepfilter,
    Rnnoise,
    Browser,
    Off,
}

/// `POST /api/me/calls`: one summary of a call you just left, sent by your own client. Unknown
/// fields are ignored; the server checks every range (see `api_calls.rs`). A figure the client
/// never measured is null. `browser_ns_loading`: the browser filter ran while DeepFilterNet loaded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CallSummary {
    pub duration_s: u32,
    pub mode: CallMode,
    pub fallback_reason: String,
    pub loss_pct: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub concealed_pct: Option<f64>,
    pub rtt_ms: Option<f64>,
    pub browser_ns_loading: bool,
}

/// `GET /api/me/calls`: one of your own recent calls. Times are Unix ms, set by the server
/// (`ended_at` is when the summary arrived).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CallRecord {
    #[ts(type = "number")]
    pub id: i64,
    #[ts(type = "number")]
    pub started_at: i64,
    #[ts(type = "number")]
    pub ended_at: i64,
    #[serde(flatten)]
    pub summary: CallSummary,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_names_and_tokens() {
        for ok in ["ok", "sambruh", "a_1", &"z".repeat(32)] {
            assert!(valid_emoji_name(ok), "{ok}");
            assert_eq!(emoji_token(&format!(":{ok}:")), Some(ok));
        }
        for bad in [
            "",
            "a",
            "Sam",
            "sam bruh",
            "sam-bruh",
            "é1",
            &"z".repeat(33),
        ] {
            assert!(!valid_emoji_name(bad), "{bad:?}");
        }
        for not in ["sambruh", ":sambruh", "sambruh:", "::", ":Sam:", "👍"] {
            assert_eq!(emoji_token(not), None, "{not}");
        }
    }

    #[test]
    fn debug_hides_passwords_and_invite() {
        let secret = "s3cret-value";
        let out = [
            format!(
                "{:?}",
                SignupReq {
                    invite: secret.into(),
                    username: "alice".into(),
                    password: secret.into(),
                    display_name: "A".into(),
                }
            ),
            format!(
                "{:?}",
                LoginReq {
                    username: "alice".into(),
                    password: secret.into(),
                }
            ),
            format!(
                "{:?}",
                PasswordChange {
                    old: secret.into(),
                    new: secret.into(),
                }
            ),
            format!(
                "{:?}",
                InviteCreated {
                    info: InviteInfo {
                        id: 1,
                        role: Role::Member,
                        uses: 0,
                        max_uses: 1,
                        expires_at: 0,
                        created_by: None,
                        revoked: false,
                    },
                    url: format!("http://x/invite#{secret}").into(),
                }
            ),
            format!(
                "{:?}",
                ResetCreated {
                    url: format!("http://x/reset#{secret}").into(),
                    expires_at: 0,
                }
            ),
            format!(
                "{:?}",
                ResetCreate {
                    password: secret.into()
                }
            ),
            format!(
                "{:?}",
                ResetReq {
                    code: secret.into(),
                    password: secret.into(),
                }
            ),
            format!(
                "{:?}",
                PushSubscribe {
                    endpoint: format!("https://fcm.googleapis.com/fcm/send/{secret}").into(),
                    p256dh: "p".into(),
                    auth: secret.into(),
                    mentions: true,
                    voice: false,
                    dms: true,
                }
            ),
        ];
        for o in out {
            assert!(!o.contains(secret) && o.contains("***"), "{o}");
        }
    }
}
