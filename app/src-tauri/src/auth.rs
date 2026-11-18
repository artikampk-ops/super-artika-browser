//! Device registration and sign-in against the existing ARTIKA server, with the device
//! token and the remembered sign-in kept in the encrypted vault (crates/store).

use artika_api::{ApiError, Client, RegisterRequest, User, Workspace};
use artika_store::Vault;
use serde::{Deserialize, Serialize};

pub const DEVICE_RECORD: &str = "device";
pub const SESSION_RECORD: &str = "session";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceRecord {
    pub server: String,
    pub id: String,
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub server: String,
    pub device_id: String,
    pub token: String,
    pub user: User,
}

/// The ARTIKA server: ARTIKA_SERVER_URL (as in 1.3.14) or the production server.
pub fn server_url() -> String {
    std::env::var("ARTIKA_SERVER_URL").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| artika_api::DEFAULT_SERVER.to_string())
}

fn host_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

fn platform() -> String {
    let os = if cfg!(windows) { "Windows_NT" } else if cfg!(target_os = "linux") { "Linux" } else { std::env::consts::OS };
    format!("{os} {} Super ARTIKA", std::env::consts::ARCH)
}

/// Registers this PC (or refreshes its existing registration) and keeps the token in the
/// client. Offline is not fatal when a registration is already saved.
pub async fn ensure_device(client: &mut Client, vault: &Vault, version: &str) -> Result<DeviceRecord, ApiError> {
    let server = client.server().to_string();
    let saved: Option<DeviceRecord> = vault.get(DEVICE_RECORD).ok().flatten().filter(|d: &DeviceRecord| d.server == server);
    let request = RegisterRequest {
        token: saved.as_ref().map(|d| d.token.clone()).unwrap_or_default(),
        name: host_name(),
        hostname: host_name(),
        platform: platform(),
        version: version.to_string(),
        recovery: false,
    };
    match client.register(&request).await {
        Ok(registration) => {
            let record = DeviceRecord { server, id: registration.id, token: registration.token };
            let _ = vault.put(DEVICE_RECORD, &record);
            client.set_device_token(Some(record.token.clone()));
            Ok(record)
        }
        Err(e) if e.is_transient() && saved.is_some() => {
            let record = saved.unwrap();
            client.set_device_token(Some(record.token.clone()));
            Ok(record)
        }
        Err(e) => Err(e),
    }
}

/// Signs in and remembers the session.
pub async fn login(client: &mut Client, vault: &Vault, device: &DeviceRecord, username: &str, password: &str) -> Result<(User, Workspace), ApiError> {
    let result = client.login(username.trim(), password).await?;
    let workspace = client.workspace(None).await?;
    let record = SessionRecord { server: device.server.clone(), device_id: device.id.clone(), token: result.token, user: result.user.clone() };
    let _ = vault.put(SESSION_RECORD, &record);
    Ok((result.user, workspace))
}

pub enum Restore {
    Restored(User, Workspace),
    /// Nothing saved, or the server no longer accepts it.
    None,
    /// Saved, but the server can't be reached right now.
    Offline,
}

/// Restores the remembered sign-in when it belongs to this server and device.
pub async fn restore(client: &mut Client, vault: &Vault, device: &DeviceRecord) -> Restore {
    let Some(saved) = vault.get::<SessionRecord>(SESSION_RECORD).ok().flatten() else { return Restore::None };
    if saved.server != device.server || saved.device_id != device.id {
        let _ = vault.remove(SESSION_RECORD);
        return Restore::None;
    }
    client.set_session_token(Some(saved.token.clone()));
    match client.workspace(None).await {
        Ok(workspace) => Restore::Restored(saved.user, workspace),
        Err(e) if e.is_transient() => Restore::Offline,
        Err(_) => {
            client.set_session_token(None);
            let _ = vault.remove(SESSION_RECORD);
            Restore::None
        }
    }
}

pub async fn logout(client: &mut Client, vault: &Vault) {
    let _ = client.logout().await;
    client.set_session_token(None);
    let _ = vault.remove(SESSION_RECORD);
}

/// Plain-language error for the sign-in screen.
pub fn describe(error: &ApiError, device_id: Option<&str>) -> String {
    match error {
        ApiError::Unauthorized { .. } => match device_id {
            Some(id) => format!("Wrong username or password, or this PC is not approved yet. Ask your admin to approve device {id} and add your username to it."),
            None => "Wrong username or password.".into(),
        },
        ApiError::RateLimited { .. } => "Too many sign-in attempts. Wait a few minutes and try again.".into(),
        ApiError::Network(_) => "Can't reach the ARTIKA server. Check the internet connection.".into(),
        ApiError::Forbidden { .. } => "Access denied by the ARTIKA server.".into(),
        other => other.to_string(),
    }
}
