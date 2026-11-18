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
