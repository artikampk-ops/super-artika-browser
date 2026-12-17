//! Client for the ARTIKA control-plane server that 1.3.14 already uses
//! (`server/artika_admin.py` in artika-control-plane). Apart from the following counter
//! (`/api/app/follows`, `/api/app/follow-counts`, `/api/app/follow-report`), this crate
//! speaks the same endpoints, headers and JSON.
//!
//! Auth headers, as on the server:
//! - device calls: `Authorization: Device <device token>`
//! - app calls:    `Authorization: Bearer <session token>` + `X-ARTIKA-Device: <device token>`

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use url::Url;

/// The production server, as hard-coded in 1.3.14.
pub const DEFAULT_SERVER: &str = "https://artika-control-plane.onrender.com";
const TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("the ARTIKA server must use HTTPS (only loopback may use HTTP): {0}")]
    InsecureServer(String),
    #[error("invalid server address: {0}")]
    BadUrl(#[from] url::ParseError),
    #[error("this device is not registered yet")]
    NotRegistered,
    #[error("not signed in")]
    NotSignedIn,
    #[error("{message}")]
    Unauthorized { message: String },
    #[error("{message}")]
    Forbidden { message: String },
    /// The server refused the request as invalid (HTTP 400), e.g. a failed admin action.
    #[error("{message}")]
    Rejected { message: String },
    #[error("too many attempts; wait and try again ({message})")]
    RateLimited { message: String },
    #[error("server error {status}: {message}")]
    Server { status: u16, message: String },
    #[error("cannot reach the ARTIKA server: {0}")]
    Network(String),
    #[error("unexpected server response: {0}")]
    Decode(String),
}

impl ApiError {
    /// Session or device no longer valid: the app must sign the user out.
    pub fn ends_session(&self) -> bool {
        matches!(self, ApiError::Unauthorized { .. } | ApiError::Forbidden { .. })
    }
    /// Worth retrying later (offline, timeouts, 5xx, rate limits).
    pub fn is_transient(&self) -> bool {
        match self {
            ApiError::Network(_) | ApiError::RateLimited { .. } => true,
            ApiError::Server { status, .. } => *status == 408 || *status >= 500,
            _ => false,
        }
    }
}

pub type Result<T> = std::result::Result<T, ApiError>;

// ---------- request / response types (field names match the server) ----------

#[derive(Debug, Clone, Serialize)]
pub struct RegisterRequest {
    /// Empty for a new device; the saved token to refresh an existing one.
    pub token: String,
    pub name: String,
    pub hostname: String,
    pub platform: String,
    pub version: String,
    /// Re-enrol after the saved registration was lost; the server keeps it disabled until approved.
    pub recovery: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Registration {
    pub id: String,
    pub token: String,
    #[serde(default)]
    pub update: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct User {
    pub id: i64,
    pub username: String,
    #[serde(default)]
    pub employee_name: Option<String>,
    pub role: String,
    #[serde(default)]
    pub parent_id: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LoginResult {
    pub token: String,
    pub username: String,
    pub user: User,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct Profile {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct DiscordAccount {
    pub id: i64,
    pub user_id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct Workspace {
    pub user_id: i64,
    pub actor_role: String,
    pub username: String,
    #[serde(default)]
    pub employee_name: Option<String>,
    pub maintenance: bool,
    pub profiles: Vec<Profile>,
    pub discord_accounts: Vec<DiscordAccount>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SessionBundle {
    /// The encrypted envelope for this device, or `None` when nothing was sent yet.
    #[serde(default)]
    pub envelope: Option<serde_json::Value>,
    #[serde(default)]
    pub updated_at: Option<i64>,
    #[serde(default)]
    pub device_id: Option<String>,
}

/// A person in the signed-in user's view: everyone for admins, otherwise the user and
/// everyone who reports to them (`/api/app/users`).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct DirectoryUser {
    pub id: i64,
    pub username: String,
    #[serde(default)]
    pub employee_name: Option<String>,
    pub role: String,
    #[serde(default)]
    pub application_role: Option<String>,
    #[serde(default)]
    pub parent_id: Option<i64>,
    /// Locked by a manager or admin (the server stores 0/1).
    #[serde(default, deserialize_with = "int_flag")]
    pub maintenance: bool,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub created_at: Option<String>,
    /// Admins only ("" otherwise); Reserve Accounts assigns by it.
    #[serde(default)]
    pub phone: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct AdminProfile {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub user_ids: Vec<i64>,
}

/// Everything the admin screens show (`/api/app/admin/data`, admins only).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct AdminData {
    pub users: Vec<DirectoryUser>,
    pub profiles: Vec<AdminProfile>,
    pub discord_accounts: Vec<DiscordAccount>,
}

fn int_flag<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<bool, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Bool(b) => b,
        serde_json::Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
        _ => false,
    })
}

/// User changes a manager or admin may make (`/api/app/user-action`). The server checks
/// the hierarchy rules; these are only the shapes it accepts. `set-hierarchy` (bulk
/// import) is deliberately not offered.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum UserAction {
    CreateUser {
        username: String,
        employee_name: String,
        password: String,
        role: String,
        parent_id: Option<i64>,
        /// Set by admins only; left out = none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        phone: Option<String>,
    },
    UpdateUser {
        user_id: i64,
        username: String,
        employee_name: String,
        role: String,
        parent_id: Option<i64>,
        /// Admins only; left out = unchanged.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        phone: Option<String>,
    },
    DeleteUser { user_id: i64 },
    EmployeeName { user_id: i64, employee_name: String },
    Maintenance { user_id: i64, locked: bool },
    ResetPassword {
        user_id: i64,
        password: String,
        #[serde(default)]
        current_password: Option<String>,
    },
}

/// Profile and Discord-account changes, admins only (`/api/app/admin/action`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum AdminAction {
    /// Creates a profile (no `id`, assigned to `user_ids`) or renames one.
    Profile {
        #[serde(default)]
        id: Option<i64>,
        name: String,
        #[serde(default)]
        user_ids: Vec<i64>,
    },
    DeleteProfile { id: i64 },
    /// Replaces the full list of users the profile is assigned to.
    Assign { profile_id: i64, user_ids: Vec<i64> },
    /// Adds (no `id`) or renames a Discord account of `user_id`.
    DiscordAccount {
        user_id: i64,
        #[serde(default)]
        id: Option<i64>,
        name: String,
    },
    DeleteDiscordAccount { user_id: i64, id: i64 },
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct ActionResult {
    pub success: bool,
    /// The new record's id, for creates.
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub message: Option<String>,
}

/// A device that may receive a profile's session, with its transfer public key (SPKI PEM).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct RecipientKey {
    pub device_id: String,
    pub public_key: String,
}

/// One encrypted session for one device.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct OutgoingBundle {
    pub device_id: String,
    pub envelope: serde_json::Value,
}


/// An agent holding an account (`/api/app/accounts`).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct AccountAgent {
    pub user_id: i64,
    pub username: String,
    #[serde(default)]
    pub employee_name: String,
    /// "ST-001" for ST-001SE01; "" when the username has none.
    #[serde(default)]
    pub room: String,
}

/// The central record of one X profile; secrets are only flagged here.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct AccountRecord {
    pub profile_id: i64,
    pub name: String,
    /// "Active", "Reserve" or "Deleted".
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub agents: Vec<AccountAgent>,
    #[serde(default)]
    pub x_username: String,
    #[serde(default)]
    pub discord_username: String,
    #[serde(default)]
    pub has_x_password: bool,
    #[serde(default)]
    pub has_discord_password: bool,
    #[serde(default)]
    pub has_2fa: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub updated_at: i64,
}

/// The Google Sheet link as the server reports it.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct SheetStatus {
    #[serde(default)]
    pub configured: bool,
    #[serde(default)]
    pub service_account: String,
    #[serde(default)]
    pub last_sync: i64,
    #[serde(default)]
    pub rows: i64,
    #[serde(default)]
    pub error: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct AccountsView {
    pub accounts: Vec<AccountRecord>,
    #[serde(default)]
    pub statuses: Vec<String>,
    /// Super admins edit and reveal; admins only look.
    #[serde(default)]
    pub can_edit: bool,
    #[serde(default)]
    pub sheet: SheetStatus,
}

/// An account's login details (super admins only).
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct AccountSecrets {
    #[serde(default)]
    pub x_username: String,
    #[serde(default)]
    pub discord_username: String,
    #[serde(default)]
    pub x_password: String,
    #[serde(default)]
    pub discord_password: String,
    #[serde(default)]
    pub totp_secret: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct AccountEvent {
    pub at: i64,
    #[serde(default)]
    pub actor: String,
    pub action: String,
    #[serde(default)]
    pub details: String,
}
/// The server accepts at most this many bundles per request.
pub const MAX_BUNDLES_PER_REQUEST: usize = 100;

/// One follow made in an X profile: `target` is the followed account's numeric id, `at`
/// seconds since 1970.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct Follow {
    pub profile_id: i64,
    pub target: String,
    pub at: i64,
}

/// The server accepts at most this many follows per report.
pub const MAX_FOLLOWS_PER_REQUEST: usize = 100;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct MemberFollows {
    pub user_id: i64,
    pub total: i64,
    pub today: i64,
}
/// One person's follows from one X ID (the ID-wise following counter).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct IdFollows {
    pub user_id: i64,
    pub profile_id: Option<i64>,
    pub name: String,
    pub total: i64,
    pub today: i64,
    /// Seconds since 1970.
    #[serde(default)]
    pub last_at: Option<i64>,
}


#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct DayFollows {
    /// "2026-12-09", in the PC's local time.
    pub day: String,
    pub count: i64,
}


/// A notification of one of the signed-in user's own IDs, sent for their managers.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct OutgoingNotice {
    /// "x" or "discord".
    pub kind: String,
    /// The X profile, or the Discord account (0 = the default one).
    pub profile_id: i64,
    pub title: String,
    pub body: String,
    /// Milliseconds since 1970.
    pub at: i64,
}

/// A notification of a team member's ID (Team Leader notification panel).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct TeamNotice {
    pub id: i64,
    pub owner: i64,
    pub owner_username: String,
    #[serde(default)]
    pub owner_name: String,
    #[serde(default)]
    pub room: String,
    pub kind: String,
    pub profile: i64,
    #[serde(default)]
    pub profile_name: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    pub at: i64,
    /// The agent's team leader (for room / team leader filters).
    #[serde(default)]
    pub team_lead_id: Option<i64>,
    #[serde(default)]
    pub team_lead: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct TeamNotices {
    pub items: Vec<TeamNotice>,
    /// Where the next call starts (`since`).
    pub last: i64,
}
/// Follows by the signed-in user's branch (everyone, for admins).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct FollowCounts {
    pub total: i64,
    pub today: i64,
    pub members: Vec<MemberFollows>,
    /// The last 14 days that had follows, oldest first.
    pub days: Vec<DayFollows>,
    /// Per person and X ID: total, today and the last follow's time.
    #[serde(default)]
    pub profiles: Vec<IdFollows>,
}

/// Follows made from one X profile (ID) in a report.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct ProfileFollows {
    pub profile_id: Option<i64>,
    pub name: String,
    pub count: i64,
    /// The last follow's time in that report, seconds since 1970.
    #[serde(default)]
    pub last_at: Option<i64>,
}

/// One person in a day's following report.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct ReportMember {
    pub user_id: i64,
    /// The agent code.
    pub username: String,
    #[serde(default)]
    pub employee_name: String,
    pub role: String,
    /// "ST-001" for ST-001SE01; empty when the username has none.
    pub room: String,
    pub team_lead_id: Option<i64>,
    pub total: i64,
    pub profiles: Vec<ProfileFollows>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct RoomFollows {
    pub room: String,
    pub total: i64,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct ReportLead {
    pub user_id: i64,
    pub username: String,
    #[serde(default)]
    pub employee_name: String,
}

/// The following report for one work day (11:00 to 11:00 local time).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct FollowReport {
    pub date: String,
    pub start: i64,
    pub end: i64,
    pub total: i64,
    pub members: Vec<ReportMember>,
    pub rooms: Vec<RoomFollows>,
    pub team_leads: Vec<ReportLead>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Health {

    pub ok: bool,
    #[serde(default)]
    pub revision: String,
}

// ---------- client ----------

#[derive(Debug, Clone)]
pub struct Client {
    base: Url,
    http: reqwest::Client,
    device_token: Option<String>,
    session_token: Option<String>,
}

/// HTTPS is required, except for loopback addresses (local development and tests).
pub fn check_server(server: &str) -> Result<Url> {
    let url = Url::parse(server)?;
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]" | "::1"));
    if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
        return Err(ApiError::InsecureServer(server.to_string()));
    }
    Ok(url)
}

impl Client {
    pub fn new(server: &str) -> Result<Self> {
        let base = check_server(server)?;
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("SuperARTIKA/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| ApiError::Network(e.to_string()))?;
        Ok(Self { base, http, device_token: None, session_token: None })
    }

    pub fn server(&self) -> &Url {
        &self.base
    }
    pub fn set_device_token(&mut self, token: Option<String>) {
        self.device_token = token.filter(|t| !t.is_empty());
    }
    pub fn device_token(&self) -> Option<&str> {
        self.device_token.as_deref()
    }
    pub fn set_session_token(&mut self, token: Option<String>) {
        self.session_token = token.filter(|t| !t.is_empty());
    }
    pub fn session_token(&self) -> Option<&str> {
        self.session_token.as_deref()
    }

    fn url(&self, path_and_query: &str) -> Result<Url> {
        Ok(self.base.join(path_and_query)?)
    }

    fn device_auth(&self) -> Result<String> {
        self.device_token.as_ref().map(|t| format!("Device {t}")).ok_or(ApiError::NotRegistered)
    }

    fn app_auth(&self, request: reqwest::RequestBuilder) -> Result<reqwest::RequestBuilder> {
        let session = self.session_token.as_ref().ok_or(ApiError::NotSignedIn)?;
        let device = self.device_token.as_ref().ok_or(ApiError::NotRegistered)?;
        Ok(request.header("Authorization", format!("Bearer {session}")).header("X-ARTIKA-Device", device))
    }

    async fn send<T: DeserializeOwned>(request: reqwest::RequestBuilder) -> Result<T> {
        let response = request.send().await.map_err(|e| ApiError::Network(e.to_string()))?;
        let status = response.status().as_u16();
        let text = response.text().await.map_err(|e| ApiError::Network(e.to_string()))?;
        if (200..300).contains(&status) {
            return serde_json::from_str(&text).map_err(|e| ApiError::Decode(format!("{e}: {}", truncate(&text))));
        }
        let message = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.get("error").or_else(|| v.get("message")).and_then(|m| m.as_str()).map(String::from))
            .unwrap_or_else(|| truncate(&text));
        Err(match status {
            401 => ApiError::Unauthorized { message },
            400 => ApiError::Rejected { message },
            403 => ApiError::Forbidden { message },
            429 => ApiError::RateLimited { message },
            _ => ApiError::Server { status, message },
        })
    }

    pub async fn health(&self) -> Result<Health> {
        Self::send(self.http.get(self.url("/health")?)).await
    }

    /// Enrols a new device (empty token) or refreshes an existing one. On success the
    /// returned token is also kept in this client.
    pub async fn register(&mut self, request: &RegisterRequest) -> Result<Registration> {
        let registration: Registration = Self::send(self.http.post(self.url("/api/register")?).json(request)).await?;
        self.device_token = Some(registration.token.clone());
        Ok(registration)
    }

    /// Signs in on this device. Fails with `Unauthorized` until an admin has enabled the
    /// device and bound the username to it. On success the session token is kept.
    pub async fn login(&mut self, username: &str, password: &str) -> Result<LoginResult> {
        let request = self
            .http
            .post(self.url("/api/auth/login")?)
            .header("Authorization", self.device_auth()?)
            .json(&serde_json::json!({ "username": username, "password": password }));
        let result: LoginResult = Self::send(request).await?;
        self.session_token = Some(result.token.clone());
        Ok(result)
    }

    pub async fn logout(&mut self) -> Result<()> {
        if let Some(session) = self.session_token.take() {
            let request = self.http.post(self.url("/api/auth/logout")?).header("Authorization", format!("Bearer {session}")).json(&serde_json::json!({}));
            let _: serde_json::Value = Self::send(request).await?;
        }
        Ok(())
    }

    /// The signed-in user's workspace, or another user's when `user_id` is set and the
    /// caller is an admin or that user's manager. Also renews the session on the server.
    pub async fn workspace(&self, user_id: Option<i64>) -> Result<Workspace> {
        let path = match user_id {
            Some(id) => format!("/api/client/workspace?user_id={id}"),
            None => "/api/client/workspace".to_string(),
        };
        Self::send(self.app_auth(self.http.get(self.url(&path)?))?).await
    }

    /// Registers this device's session-transfer public key (SPKI PEM). A different key
    /// than before makes the server drop every bundle stored for this device.
    pub async fn register_session_key(&self, public_key_pem: &str) -> Result<()> {
        let request = self.app_auth(self.http.post(self.url("/api/client/session-key")?))?.json(&serde_json::json!({ "public_key": public_key_pem }));
        let _: serde_json::Value = Self::send(request).await?;
        Ok(())
    }

    /// The encrypted X session bundle for this device, for `profile_id` in `user_id`'s workspace.
    pub async fn session_bundle(&self, profile_id: i64, user_id: Option<i64>) -> Result<SessionBundle> {
        let mut path = format!("/api/client/session-bundle?profile_id={profile_id}");
        if let Some(id) = user_id {
            path.push_str(&format!("&user_id={id}"));
        }
        Self::send(self.app_auth(self.http.get(self.url(&path)?))?).await
    }

    /// The people the signed-in user may see (and, for managers, manage).
    pub async fn users(&self) -> Result<Vec<DirectoryUser>> {
        #[derive(Deserialize)]
        struct Users {
            users: Vec<DirectoryUser>,
        }
        let list: Users = Self::send(self.app_auth(self.http.get(self.url("/api/app/users")?))?).await?;
        Ok(list.users)
    }

    /// Reports follows made by the signed-in user (at most [`MAX_FOLLOWS_PER_REQUEST`]).
    /// Returns how many were new; repeats within a day are not counted again.
    pub async fn record_follows(&self, follows: &[Follow]) -> Result<i64> {
        #[derive(Deserialize)]
        struct Recorded {
            #[serde(default)]
            recorded: i64,
        }
        let body = serde_json::json!({ "follows": follows });
        let r: Recorded = Self::send(self.app_auth(self.http.post(self.url("/api/app/follows")?))?.json(&body)).await?;
        Ok(r.recorded)
    }

    /// Sends new notifications of the signed-in user's own IDs (at most 50), for their
    /// managers' notification panel. Returns how many were kept.
    pub async fn send_notices(&self, notices: &[OutgoingNotice]) -> Result<i64> {
        #[derive(Deserialize)]
        struct Recorded {
            #[serde(default)]
            recorded: i64,
        }
        let body = serde_json::json!({ "notices": notices });
        let r: Recorded = Self::send(self.app_auth(self.http.post(self.url("/api/app/notices")?))?.json(&body)).await?;
        Ok(r.recorded)
    }

    /// The team's notifications newer than `since` (0: the latest few, to start from).
    /// Team leaders, sales heads and admins only.
    pub async fn team_notices(&self, since: i64) -> Result<TeamNotices> {
        Self::send(self.app_auth(self.http.get(self.url(&format!("/api/app/team-notices?since={since}"))?))?).await
    }

    /// Follow counts for the signed-in user's branch. `utc_offset_minutes` (east of UTC)
    /// decides where "today" starts.
    pub async fn follow_counts(&self, utc_offset_minutes: i32) -> Result<FollowCounts> {
        Self::send(self.app_auth(self.http.get(self.url(&format!("/api/app/follow-counts?tz_offset={utc_offset_minutes}"))?))?).await
    }

    /// The following report for the work day named `date` ("2026-12-09": 11:00 that day to
    /// 11:00 the next, local time) for the signed-in user's branch.
    pub async fn follow_report(&self, date: &str, utc_offset_minutes: i32) -> Result<FollowReport> {
        let mut url = self.url("/api/app/follow-report")?;
        url.query_pairs_mut().append_pair("date", date).append_pair("tz_offset", &utc_offset_minutes.to_string());
        Self::send(self.app_auth(self.http.get(url))?).await
    }

    /// Users, profiles with their assignments, and Discord accounts. Admins only.
    pub async fn admin_data(&self) -> Result<AdminData> {
        Self::send(self.app_auth(self.http.get(self.url("/api/app/admin/data")?))?).await
    }

    pub async fn user_action(&self, action: &UserAction) -> Result<ActionResult> {
        Self::checked(Self::send(self.app_auth(self.http.post(self.url("/api/app/user-action")?))?.json(action)).await)
    }

    pub async fn admin_action(&self, action: &AdminAction) -> Result<ActionResult> {
        Self::checked(Self::send(self.app_auth(self.http.post(self.url("/api/app/admin/action")?))?.json(action)).await)
    }

    /// Devices that may receive `user_id`'s X profile `profile_id` (admins only): that user's,
    /// their managers' and admins' enrolled devices.
    pub async fn session_keys(&self, user_id: i64, profile_id: i64) -> Result<Vec<RecipientKey>> {
        self.recipient_keys(&format!("/api/app/session-keys?user_id={user_id}&profile_id={profile_id}")).await
    }

    /// The same for a Discord account (`profile_id` 0 = the user's default Discord).
    pub async fn discord_session_keys(&self, user_id: i64, profile_id: i64) -> Result<Vec<RecipientKey>> {
        self.recipient_keys(&format!("/api/app/discord-session-keys?user_id={user_id}&profile_id={profile_id}")).await
    }

    async fn recipient_keys(&self, path: &str) -> Result<Vec<RecipientKey>> {
        #[derive(Deserialize)]
        struct Keys {
            #[serde(default)]
            devices: Vec<RecipientKey>,
        }
        let keys: Keys = Self::send(self.app_auth(self.http.get(self.url(path)?))?).await?;
        Ok(keys.devices)
    }

    /// Stores encrypted X sessions (at most 100 per call). Returns how many devices got one.
    pub async fn save_session_bundles(&self, user_id: i64, profile_id: i64, bundles: &[OutgoingBundle]) -> Result<usize> {
        self.save_bundles("/api/app/session-bundles", user_id, profile_id, bundles).await
    }

    pub async fn save_discord_session_bundles(&self, user_id: i64, profile_id: i64, bundles: &[OutgoingBundle]) -> Result<usize> {
        self.save_bundles("/api/app/discord-session-bundles", user_id, profile_id, bundles).await
    }

    async fn save_bundles(&self, path: &str, user_id: i64, profile_id: i64, bundles: &[OutgoingBundle]) -> Result<usize> {
        #[derive(Deserialize)]
        struct Saved {
            #[serde(default)]
            success: bool,
            #[serde(default)]
            devices: usize,
            #[serde(default)]
            message: Option<String>,
        }
        let body = serde_json::json!({ "user_id": user_id, "profile_id": profile_id, "bundles": bundles });
        let saved: Saved = Self::send(self.app_auth(self.http.post(self.url(path)?))?.json(&body)).await?;
        if !saved.success {
            return Err(ApiError::Rejected { message: saved.message.unwrap_or_else(|| "The server refused the session".into()) });
        }
        Ok(saved.devices)
    }

    /// Every account record, active, reserve and deleted (admins only).
    pub async fn accounts(&self) -> Result<AccountsView> {
        Self::send(self.app_auth(self.http.get(self.url("/api/app/accounts")?))?).await
    }

    /// What happened to an account, newest first.
    pub async fn account_history(&self, profile_id: i64) -> Result<Vec<AccountEvent>> {
        #[derive(Deserialize)]
        struct History {
            #[serde(default)]
            history: Vec<AccountEvent>,
        }
        let history: History = Self::send(self.app_auth(self.http.get(self.url(&format!("/api/app/account-history?profile_id={profile_id}"))?))?).await?;
        Ok(history.history)
    }

    /// Saves an account's login details (super admins). `changes` holds the fields to
    /// change: x_username, x_password, discord_username, discord_password, totp_secret,
    /// status; a field left out is kept, "" clears it.
    pub async fn save_account(&self, profile_id: i64, changes: &serde_json::Value) -> Result<()> {
        let mut body = changes.clone();
        body["action"] = "save".into();
        body["profile_id"] = profile_id.into();
        let result: ActionResult = Self::send(self.app_auth(self.http.post(self.url("/api/app/accounts")?))?.json(&body)).await?;
        Self::checked(Ok(result)).map(|_| ())
    }

    /// An account's login details (super admins). `purpose` ("view", "send", "open") is
    /// recorded in its history.
    pub async fn reveal_account(&self, profile_id: i64, purpose: &str) -> Result<AccountSecrets> {
        let body = serde_json::json!({ "action": "reveal", "profile_id": profile_id, "purpose": purpose });
        Self::send(self.app_auth(self.http.post(self.url("/api/app/accounts")?))?.json(&body)).await
    }

    /// Admin devices a Reserve Accounts sign-in is encrypted for (admins only).
    pub async fn reserve_keys(&self, profile_id: i64) -> Result<Vec<RecipientKey>> {
        self.recipient_keys(&format!("/api/app/reserve-keys?profile_id={profile_id}")).await
    }

    /// Stores the sign-in of an X profile moved to Reserve Accounts (owner 0 in the envelope).
    pub async fn save_reserve_bundles(&self, profile_id: i64, bundles: &[OutgoingBundle]) -> Result<usize> {
        self.save_bundles("/api/app/reserve-bundles", 0, profile_id, bundles).await
    }

    /// This device's copy of a Reserve Accounts sign-in.
    pub async fn reserve_bundle(&self, profile_id: i64) -> Result<SessionBundle> {
        Self::send(self.app_auth(self.http.get(self.url(&format!("/api/app/reserve-bundle?profile_id={profile_id}"))?))?).await
    }

    /// This device's encrypted Discord session for `user_id`'s Discord account `profile_id`.
    pub async fn discord_session_bundle(&self, user_id: i64, profile_id: i64) -> Result<SessionBundle> {
        Self::send(self.app_auth(self.http.get(self.url(&format!("/api/client/discord-session-bundle?user_id={user_id}&profile_id={profile_id}"))?))?).await
    }

    fn checked(result: Result<ActionResult>) -> Result<ActionResult> {
        match result {
            Ok(r) if !r.success => Err(ApiError::Rejected { message: r.message.unwrap_or_else(|| "The server refused the change".into()) }),
            other => other,
        }
    }
}

fn truncate(
text: &str) -> String {
    let mut s: String = text.chars().take(200).collect();
    if text.chars().count() > 200 {
        s.push('…');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_required_except_loopback() {
        assert!(check_server("https://artika-control-plane.onrender.com").is_ok());
        assert!(check_server("http://127.0.0.1:8787").is_ok());
        assert!(check_server("http://localhost:8787").is_ok());
        assert!(matches!(check_server("http://artika-control-plane.onrender.com"), Err(ApiError::InsecureServer(_))));
        assert!(matches!(check_server("http://10.10.12.174"), Err(ApiError::InsecureServer(_))));
    }

    #[test]
    fn calls_need_registration_and_sign_in() {
        let client = Client::new("http://127.0.0.1:1").unwrap();
        assert!(matches!(client.device_auth(), Err(ApiError::NotRegistered)));
        assert!(matches!(client.app_auth(client.http.get("http://127.0.0.1:1/")), Err(ApiError::NotSignedIn)));
    }

    #[test]
    fn error_classes() {
        assert!(ApiError::Unauthorized { message: String::new() }.ends_session());
        assert!(ApiError::Network("x".into()).is_transient());
        assert!(ApiError::Server { status: 503, message: String::new() }.is_transient());
        assert!(!ApiError::Server { status: 400, message: String::new() }.is_transient());
        assert!(!ApiError::Rejected { message: String::new() }.ends_session());
    }

    #[test]
    fn actions_use_the_server_names() {
        let create = serde_json::to_value(UserAction::CreateUser { username: "u".into(), employee_name: "E".into(), password: "p".into(), role: "employee".into(), parent_id: Some(3), phone: None }).unwrap();
        assert_eq!(create["action"], "create-user");
        assert_eq!(create["parent_id"], 3);
        let reset = serde_json::to_value(UserAction::ResetPassword { user_id: 4, password: "p".into(), current_password: None }).unwrap();
        assert_eq!(reset["action"], "reset-password");
        let profile = serde_json::to_value(AdminAction::Profile { id: None, name: "n".into(), user_ids: vec![1] }).unwrap();
        assert_eq!(profile["action"], "profile");
        assert!(profile["id"].is_null());
        assert_eq!(serde_json::to_value(AdminAction::DeleteDiscordAccount { user_id: 1, id: 2 }).unwrap()["action"], "delete-discord-account");
        // The UI sends the same shape; an unknown action is refused before it reaches the server.
        assert!(serde_json::from_value::<UserAction>(serde_json::json!({ "action": "set-hierarchy", "users": [] })).is_err());
        let user: DirectoryUser = serde_json::from_value(serde_json::json!({ "id": 1, "username": "a", "role": "employee", "maintenance": 1, "online": false })).unwrap();
        assert!(user.maintenance);
    }

}
