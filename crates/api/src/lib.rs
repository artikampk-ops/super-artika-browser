//! Client for the ARTIKA control-plane server that 1.3.14 already uses
//! (`server/artika_admin.py` in artika-control-plane). The server is not changed:
//! this crate speaks exactly the same endpoints, headers and JSON.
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
}

fn truncate(text: &str) -> String {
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
    }
}
