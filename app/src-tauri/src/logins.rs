//! Saved logins (as 1.3.14), kept only in this PC's encrypted vault.
//!
//! - Source logins: a super admin saves the X/Discord username and password of a profile,
//!   and may send them along with that profile's sign-in.
//! - Received logins: arrive with a sign-in. When the profile is signed out and its login
//!   page is shown, the page fills the form itself (inject.js).

use crate::{pages, AppState};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;
use tauri::{AppHandle, Manager, State};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Login {
    pub username: String,
    pub password: String,
}

impl Login {
    pub fn checked(self) -> Result<Self, String> {
        let username = self.username.trim().to_string();
        if username.is_empty() || username.len() > 512 || self.password.is_empty() || self.password.len() > 4096 {
            return Err("Enter a username and password.".into());
        }
        Ok(Login { username, password: self.password })
    }
}

type Logins = HashMap<String, Login>;

fn source_record(me: i64) -> String {
    format!("logins-source-u{me}")
}
fn received_record(me: i64) -> String {
    format!("logins-received-u{me}")
}

/// "x-12" / "discord-4": source logins belong to a profile, whoever it is assigned to.
fn source_key(service: &str, profile: i64) -> String {
    format!("{service}-{profile}")
}

fn me_and_role(state: &State<'_, AppState>) -> Result<(i64, String), String> {
    let s = state.session.lock().unwrap();
    let view = s.current.as_ref().ok_or("Not signed in")?;
    Ok((view.user.id, view.user.role.clone()))
}

fn super_admin(state: &State<'_, AppState>) -> Result<i64, String> {
    match me_and_role(state)? {
        (me, role) if role == "super_admin" => Ok(me),
        _ => Err("Only a super admin can manage saved logins.".into()),
    }
}

fn valid_service(service: &str, profile: i64) -> Result<(), String> {
    if !matches!(service, "x" | "discord") || profile < 1 {
        return Err("Choose a named profile.".into());
    }
    Ok(())
}

/// The source login of a profile, for sending (super admins only).
pub fn source_login(app: &AppHandle, service: &str, profile: i64) -> Result<Login, String> {
    let state = app.state::<AppState>();
    let me = super_admin(&state)?;
    let logins: Logins = state.vault.get(&source_record(me)).ok().flatten().unwrap_or_default();
    logins.get(&source_key(service, profile)).cloned().ok_or_else(|| "Save the login for this profile first.".to_string())
}

/// A login that arrived with a sign-in, for profile `key` of the signed-in user.
pub fn save_received(app: &AppHandle, key: &str, login: Login) {
    let state = app.state::<AppState>();
    let Some(me) = state.session.lock().unwrap().current.as_ref().map(|c| c.user.id) else { return };
    let Ok(login) = login.checked() else { return };
    let mut logins: Logins = state.vault.get(&received_record(me)).ok().flatten().unwrap_or_default();
    logins.insert(key.to_string(), login);
    let _ = state.vault.put(&received_record(me), &logins);
}

#[derive(Serialize)]
pub struct SavedLogin {
    pub service: String,
    pub profile: i64,
    pub username: String,
}

#[tauri::command]
pub fn list_saved_logins(state: State<'_, AppState>) -> Result<Vec<SavedLogin>, String> {
    let me = super_admin(&state)?;
    let logins: Logins = state.vault.get(&source_record(me)).ok().flatten().unwrap_or_default();
    let mut out: Vec<SavedLogin> = logins
        .into_iter()
        .filter_map(|(key, login)| {
            let (service, profile) = key.split_once('-')?;
            Some(SavedLogin { service: service.into(), profile: profile.parse().ok()?, username: login.username })
        })
        .collect();
    out.sort_by(|a, b| (a.service.as_str(), a.profile).cmp(&(b.service.as_str(), b.profile)));
    Ok(out)
}

#[tauri::command]
pub fn reveal_saved_login(state: State<'_, AppState>, service: String, profile: i64) -> Result<String, String> {
    let me = super_admin(&state)?;
    let logins: Logins = state.vault.get(&source_record(me)).ok().flatten().unwrap_or_default();
    logins.get(&source_key(&service, profile)).map(|l| l.password.clone()).ok_or_else(|| "This saved login no longer exists.".into())
}

#[tauri::command]
pub fn save_login(state: State<'_, AppState>, service: String, profile: i64, username: String, password: String) -> Result<(), String> {
    let me = super_admin(&state)?;
    valid_service(&service, profile)?;
    let login = Login { username, password }.checked()?;
    let mut logins: Logins = state.vault.get(&source_record(me)).ok().flatten().unwrap_or_default();
    logins.insert(source_key(&service, profile), login);
    state.vault.put(&source_record(me), &logins).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn forget_login(state: State<'_, AppState>, service: String, profile: i64) -> Result<(), String> {
    let me = super_admin(&state)?;
    let mut logins: Logins = state.vault.get(&source_record(me)).ok().flatten().unwrap_or_default();
    logins.remove(&source_key(&service, profile));
    state.vault.put(&source_record(me), &logins).map_err(|e| e.to_string())
}

/// Login pages: 1.3.14's, plus where X sends signed-out users today (its start page and
/// /i/jf/onboarding/web). The page itself only fills a visible login form.
fn is_login_page(kind: &str, url: &str) -> bool {
    let Ok(url) = url::Url::parse(url) else { return false };
    match kind {
        "x" => url.origin().ascii_serialization() == "https://x.com" && matches!(url.path(), "/" | "/login" | "/i/flow/login" | "/i/jf/onboarding/web"),
        _ => url.origin().ascii_serialization() == "https://discord.com" && url.path() == "/login",
    }
}

/// Called every few seconds: when the shown tab of one of the user's own profiles is on
/// its login page and a received login exists, hand it to the page, which fills the form
/// once per step (inject.js `provideLogin`).
pub fn offer_autofill(app: &AppHandle) {
    let state = app.state::<AppState>();
    let Some(me) = state.session.lock().unwrap().current.as_ref().map(|c| c.user.id) else { return };
    let Some(tab) = state.pages.lock().unwrap().tabs.active().cloned() else { return };
    let Some(label) = tab.label.clone() else { return };
    if tab.owner != me || !is_login_page(&tab.kind, &tab.url) {
        return;
    }
    let logins: Logins = state.vault.get(&received_record(me)).ok().flatten().unwrap_or_default();
    let Some(login) = logins.get(&tab.key) else { return };
    let js = format!(
        "(() => {{ try {{ return String(window.__artikaSite && window.__artikaSite.provideLogin({}, {}, {})); }} catch (e) {{ return 'no'; }} }})()",
        serde_json::to_string(&tab.kind).unwrap(),
        serde_json::to_string(&login.username).unwrap(),
        serde_json::to_string(&login.password).unwrap()
    );
    let (tx, rx) = std::sync::mpsc::channel();
    pages::run_script(app, &label, &js, move |r| drop(tx.send(r)));
    let _ = rx.recv_timeout(Duration::from_secs(3));
}

// ---------------- saved logins from ARTIKA 1.3.x ----------------

/// The 1.3.x hand-over did not carry saved logins, so on its first sign-in on a PC that
/// had ARTIKA 1.3.x, Super ARTIKA reads them from 1.3.x's own files (left in place for
/// rollback): the super admin's saved logins and the logins that arrived with sign-ins.
/// Runs once per user (Windows; 1.3.x on Linux could not keep saved logins in a form
/// another program can open). Logins already in Super ARTIKA are never replaced.
pub fn import_legacy_once(app: &AppHandle, me: i64, role: &str) {
    let state = app.state::<AppState>();
    let mark = format!("logins-legacy-u{me}");
    if state.vault.get::<serde_json::Value>(&mark).ok().flatten().is_some() {
        return;
    }
    #[cfg(windows)]
    let found = match legacy::read(me) {
        Ok(found) => found,
        Err(e) => {
            // Tried again at the next sign-in.
            eprintln!("Saved logins from ARTIKA 1.3 could not be read: {e}");
            return;
        }
    };
    #[cfg(not(windows))]
    let found: Option<legacy_types::Found> = None;
    let (mut sources, mut received) = (0, 0);
    if let Some(found) = found {
        if role == "super_admin" && !found.source.is_empty() {
            let mut logins: Logins = state.vault.get(&source_record(me)).ok().flatten().unwrap_or_default();
            for (service, profile, login) in found.source {
                logins.entry(source_key(&service, profile)).or_insert_with(|| {
                    sources += 1;
                    login
                });
            }
            if state.vault.put(&source_record(me), &logins).is_err() {
                return;
            }
        }
        if !found.received.is_empty() {
            let mut logins: Logins = state.vault.get(&received_record(me)).ok().flatten().unwrap_or_default();
            for (service, owner, profile, login) in found.received {
                logins.entry(crate::profile_key(&service, owner, profile)).or_insert_with(|| {
                    received += 1;
                    login
                });
            }
            if state.vault.put(&received_record(me), &logins).is_err() {
                return;
            }
        }
    }
    let _ = state.vault.put(&mark, &serde_json::json!({ "source": sources, "received": received, "at": crate::notify::now_ms() }));
}

mod legacy_types {
    use super::Login;
    /// Logins found, with server ids: (service, profile) and (service, owner, profile).
    #[derive(Default)]
    pub struct Found {
        pub source: Vec<(String, i64, Login)>,
        pub received: Vec<(String, i64, i64, Login)>,
    }
}

#[cfg(windows)]
mod legacy {
    //! ARTIKA 1.3.x data on Windows: `%LOCALAPPDATA%\ARTIKA Browser\User Data`.
    //! - `login-<scope>-<local user>-<local owner or 0>-<service>-<local profile>.json`,
    //!   each `{"mode":"os","data":base64}`: Electron safeStorage, i.e. Chromium OSCrypt
    //!   ("v10" + 12-byte nonce + AES-256-GCM) with the key in `Local State`
    //!   (`os_crypt.encrypted_key`, "DPAPI" + a DPAPI blob of this Windows user).
    //! - `data\browser.db`: SQLite, maps its local ids to server ids (`remote_id`).
    use super::legacy_types::Found;
    use super::Login;
    use aes_gcm::{aead::Aead, Aes256Gcm, KeyInit, Nonce};
    use base64::{engine::general_purpose::STANDARD, Engine};
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    fn data_dir() -> Option<PathBuf> {
        let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("ARTIKA Browser").join("User Data");
        (dir.join("Local State").is_file() && dir.join("data").join("browser.db").is_file()).then_some(dir)
    }

    fn os_key(dir: &Path) -> Result<Vec<u8>, String> {
        let text = std::fs::read_to_string(dir.join("Local State")).map_err(|e| e.to_string())?;
        let state: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let encoded = state["os_crypt"]["encrypted_key"].as_str().ok_or("no os_crypt key")?;
        let raw = STANDARD.decode(encoded).map_err(|e| e.to_string())?;
        let blob = raw.strip_prefix(b"DPAPI").ok_or("unexpected os_crypt key")?;
        let key = artika_store::os_unprotect(blob, &[]).map_err(|e| e.to_string())?;
        if key.len() != 32 {
            return Err("unexpected os_crypt key length".into());
        }
        Ok(key)
    }

    pub(super) fn open_sealed(key: &[u8], text: &str) -> Option<Login> {
        let sealed: serde_json::Value = serde_json::from_str(text).ok()?;
        if sealed["mode"].as_str()? != "os" {
            return None;
        }
        let data = STANDARD.decode(sealed["data"].as_str()?).ok()?;
        let rest = data.strip_prefix(b"v10")?;
        if rest.len() < 12 + 16 {
            return None;
        }
        let (nonce, sealed) = rest.split_at(12);
        let plain = Aes256Gcm::new_from_slice(key).ok()?.decrypt(Nonce::from_slice(nonce), sealed).ok()?;
        serde_json::from_slice::<Login>(&plain).ok()?.checked().ok()
    }

    /// local id -> server id, from a copy of the database (1.3.x may have left a WAL file).
    fn id_maps(dir: &Path) -> Result<[HashMap<i64, i64>; 3], String> {
        let tmp = std::env::temp_dir().join(format!("super-artika-legacy-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        let result = (|| {
            for suffix in ["", "-wal"] {
                let from = dir.join("data").join(format!("browser.db{suffix}"));
                if from.is_file() {
                    std::fs::copy(&from, tmp.join(format!("browser.db{suffix}"))).map_err(|e| e.to_string())?;
                }
            }
            let db = rusqlite::Connection::open(tmp.join("browser.db")).map_err(|e| e.to_string())?;
            let map = |table: &str| -> Result<HashMap<i64, i64>, String> {
                let mut stmt = db.prepare(&format!("SELECT id, remote_id FROM {table} WHERE remote_id IS NOT NULL")).map_err(|e| e.to_string())?;
                let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).map_err(|e| e.to_string())?;
                Ok(rows.filter_map(Result::ok).collect())
            };
            let discord = map("discord_accounts").unwrap_or_default();
            Ok([map("users")?, map("profiles")?, discord])
        })();
        let _ = std::fs::remove_dir_all(&tmp);
        result
    }

    /// `login-source-3-0-x-12.json` -> ("source", 3, 0, "x", 12)
    pub(super) fn parse_name(name: &str) -> Option<(&str, i64, i64, &str, i64)> {
        let rest = name.strip_prefix("login-")?.strip_suffix(".json")?;
        let mut parts = rest.split('-');
        let scope = parts.next()?;
        let user = parts.next()?.parse().ok()?;
        let owner = parts.next()?.parse().ok()?;
        let service = parts.next()?;
        let profile = parts.next()?.parse().ok()?;
        if parts.next().is_some() || !matches!(scope, "source" | "received") || !matches!(service, "x" | "discord") {
            return None;
        }
        Some((scope, user, owner, service, profile))
    }

    /// The logins 1.3.x kept for the user with server id `me`; None when this PC has no
    /// 1.3.x data or that user never signed in to it.
    pub fn read(me: i64) -> Result<Option<Found>, String> {
        let Some(dir) = data_dir() else { return Ok(None) };
        let names: Vec<String> = std::fs::read_dir(&dir).map_err(|e| e.to_string())?.filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(|n| n.starts_with("login-")).collect();
        if names.is_empty() {
            return Ok(None);
        }
        let [users, profiles, discord] = id_maps(&dir)?;
        let Some(local_me) = users.iter().find(|(_, remote)| **remote == me).map(|(local, _)| *local) else { return Ok(None) };
        let key = os_key(&dir)?;
        let mut found = Found::default();
        for name in names {
            let Some((scope, user, owner, service, profile)) = parse_name(&name) else { continue };
            if user != local_me {
                continue;
            }
            let remote_profile = if service == "x" { profiles.get(&profile) } else { discord.get(&profile) };
            let Some(&remote_profile) = remote_profile else { continue };
            let Ok(text) = std::fs::read_to_string(dir.join(&name)) else { continue };
            let Some(login) = open_sealed(&key, &text) else { continue };
            match scope {
                "source" => found.source.push((service.to_string(), remote_profile, login)),
                _ => {
                    let Some(&remote_owner) = users.get(&owner) else { continue };
                    found.received.push((service.to_string(), remote_owner, remote_profile, login));
                }
            }
        }
        Ok(Some(found))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn names() {
            assert_eq!(parse_name("login-source-3-0-x-12.json"), Some(("source", 3, 0, "x", 12)));
            assert_eq!(parse_name("login-received-4-7-discord-2.json"), Some(("received", 4, 7, "discord", 2)));
            assert_eq!(parse_name("login-source-3-0-x-12.json.tmp"), None);
            assert_eq!(parse_name("login-other-3-0-x-12.json"), None);
            assert_eq!(parse_name("app-login.json"), None);
        }

        #[test]
        fn opens_electron_safe_storage() {
            // "v10" + nonce + AES-256-GCM, as Chromium OSCrypt writes it.
            let key = [7u8; 32];
            let nonce = [9u8; 12];
            let plain = br#"{"username":"alpha","password":"p@ss"}"#;
            let sealed = Aes256Gcm::new_from_slice(&key).unwrap().encrypt(Nonce::from_slice(&nonce), plain.as_ref()).unwrap();
            let data = [b"v10".as_ref(), &nonce, &sealed].concat();
            let text = serde_json::json!({ "mode": "os", "data": STANDARD.encode(data) }).to_string();
            let login = open_sealed(&key, &text).unwrap();
            assert_eq!((login.username.as_str(), login.password.as_str()), ("alpha", "p@ss"));
            assert!(open_sealed(&[8u8; 32], &text).is_none());
            assert!(open_sealed(&key, r#"{"mode":"device","data":""}"#).is_none());
        }
    }
}
