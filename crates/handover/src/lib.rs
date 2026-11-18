//! The hand-over from ARTIKA 1.3.15 (artika-control-plane `desktop/src/main/handover-export.js`).
//!
//! 1.3.15 writes into Super ARTIKA's data folder:
//! - `handover/handover.key`: base64 of a 32-byte AES key, protected with DPAPI for the
//!   current Windows user (label "super-artika-handover-v1"); on Linux stored as is in an
//!   owner-only file.
//! - `handover/handover.json`: `{ v: 1, nonce, data }`, AES-256-GCM (data = ciphertext +
//!   tag) with associated data "artika-handover-v1".
//!
//! All user and profile ids inside are the server's ids.

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde::Deserialize;
use std::path::Path;

pub const AAD: &[u8] = b"artika-handover-v1";
pub const KEY_LABEL: &[u8] = b"super-artika-handover-v1";

#[derive(Debug, thiserror::Error)]
pub enum HandoverError {
    #[error("hand-over file: {0}")]
    Io(#[from] std::io::Error),
    #[error("the hand-over key could not be unlocked: {0}")]
    Key(String),
    #[error("the hand-over file is damaged or not for this user")]
    Damaged,
    #[error("unsupported hand-over file: {0}")]
    Format(String),
}

pub type Result<T> = std::result::Result<T, HandoverError>;

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Device {
    pub id: String,
    pub token: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct TransferKey {
    pub private_pem: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Login {
    pub token: String,
    /// The server user: id, username, employee_name, role, parent_id.
    pub user: serde_json::Value,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ProfileData {
    /// "x" or "discord".
    pub kind: String,
    pub user_id: i64,
    /// X profile id, or Discord account id (0 = the user's default Discord).
    pub profile_id: i64,
    /// Electron-format cookies of x.com/twitter.com or discord.com.
    #[serde(default)]
    pub cookies: Vec<serde_json::Value>,
    /// Discord: the token as stored in localStorage (a JSON string).
    #[serde(default)]
    pub token: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct TabData {
    pub kind: String,
    pub user_id: i64,
    pub profile_id: i64,
    pub url: String,
    #[serde(default)]
    pub title: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Handover {
    pub version: u32,
    pub created_at: i64,
    #[serde(default)]
    pub source: String,
    pub server: String,
    pub device: Device,
    #[serde(default)]
    pub transfer_key: Option<TransferKey>,
    #[serde(default)]
    pub login: Option<Login>,
    #[serde(default)]
    pub profiles: Vec<ProfileData>,
    #[serde(default)]
    pub tabs: Vec<TabData>,
}

#[derive(Deserialize)]
struct Sealed {
    v: u32,
    nonce: String,
    data: String,
}

/// The AES key from `handover.key` (unlocked with the OS on Windows).
pub fn read_key(text: &str) -> Result<[u8; 32]> {
    let stored = B64.decode(text.trim()).map_err(|e| HandoverError::Key(e.to_string()))?;
    let raw = artika_store::os_unprotect(&stored, KEY_LABEL).map_err(|e| HandoverError::Key(e.to_string()))?;
    raw.try_into().map_err(|_| HandoverError::Key("wrong key length".into()))
}

/// Decrypts and checks `handover.json`.
pub fn open(sealed_json: &str, key: &[u8; 32]) -> Result<Handover> {
    let sealed: Sealed = serde_json::from_str(sealed_json).map_err(|e| HandoverError::Format(e.to_string()))?;
    if sealed.v != 1 {
        return Err(HandoverError::Format(format!("version {}", sealed.v)));
    }
    let nonce = B64.decode(&sealed.nonce).map_err(|_| HandoverError::Damaged)?;
    let data = B64.decode(&sealed.data).map_err(|_| HandoverError::Damaged)?;
    if nonce.len() != 12 {
        return Err(HandoverError::Damaged);
    }
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| HandoverError::Damaged)?;
    let plain = cipher.decrypt(Nonce::from_slice(&nonce), Payload { msg: &data, aad: AAD }).map_err(|_| HandoverError::Damaged)?;
    let handover: Handover = serde_json::from_slice(&plain).map_err(|e| HandoverError::Format(e.to_string()))?;
    if handover.version != 1 || handover.device.id.is_empty() || handover.device.token.is_empty() {
        return Err(HandoverError::Format("missing device".into()));
    }
    Ok(handover)
}

/// Reads the hand-over in `dir` (its `handover.key` and `handover.json`), if there is one.
pub fn read(dir: &Path) -> Result<Option<Handover>> {
    let (key_file, data_file) = (dir.join("handover.key"), dir.join("handover.json"));
    if !data_file.exists() || !key_file.exists() {
        return Ok(None);
    }
    let key = read_key(&std::fs::read_to_string(key_file)?)?;
    open(&std::fs::read_to_string(data_file)?, &key).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures")
    }

    /// Written by 1.3.15's exporter (handover-export.test.js, Linux-style key file).
    #[test]
    fn opens_what_artika_1_3_15_writes() {
        let key: [u8; 32] = B64.decode(std::fs::read_to_string(fixture().join("handover.key")).unwrap().trim()).unwrap().try_into().unwrap();
        assert_eq!(key, [7u8; 32]);
        let h = open(&std::fs::read_to_string(fixture().join("handover.json")).unwrap(), &key).unwrap();
        assert_eq!(h.server, "https://artika-control-plane.onrender.com");
        assert_eq!(h.device, Device { id: "artika-1234abcd".into(), token: "device-token".into() });
        assert!(h.transfer_key.unwrap().private_pem.starts_with("-----BEGIN PRIVATE KEY-----"));
        let login = h.login.unwrap();
        assert_eq!(login.token, "session-token");
        assert_eq!(login.user["id"], 7);
        assert_eq!(h.profiles.len(), 2);
        assert_eq!(h.profiles[0].kind, "x");
        assert_eq!(h.profiles[0].profile_id, 12);
        assert_eq!(h.profiles[0].cookies[0]["name"], "auth_token");
        assert_eq!(h.profiles[0].cookies[0]["domain"], ".x.com");
        assert_eq!(h.profiles[1].token.as_deref(), Some("\"discord-token-of-enough-length\""));
        assert_eq!(h.tabs.len(), 1);
        assert_eq!(h.tabs[0].url, "https://x.com/messages");
    }

    #[test]
    fn a_wrong_key_or_changed_file_is_refused() {
        let text = std::fs::read_to_string(fixture().join("handover.json")).unwrap();
        assert!(matches!(open(&text, &[8u8; 32]), Err(HandoverError::Damaged)));
        let mut sealed: serde_json::Value = serde_json::from_str(&text).unwrap();
        let mut data = B64.decode(sealed["data"].as_str().unwrap()).unwrap();
        data[3] ^= 1;
        sealed["data"] = B64.encode(data).into();
        assert!(matches!(open(&sealed.to_string(), &[7u8; 32]), Err(HandoverError::Damaged)));
        assert!(read(Path::new("/definitely/not/here")).unwrap().is_none());
    }
}
