//! Taking over from ARTIKA 1.3.15 on the same PC (crates/handover reads the file).
//!
//! At start, before anything reads the vault: the PC's approved device identity, its
//! session-transfer key, the remembered sign-in and the saved tabs go into the vault, and
//! the hand-over files are deleted. Each profile's X/Discord cookies and Discord token are
//! kept (encrypted) as "pending" and installed into the profile stores once the window is
//! up; one that can't be installed yet (offline) is tried again later.

use crate::pages::PageCookie;
use crate::{auth, data_dir, pages, profile_key, transfer, AppState};
use artika_api::User;
use artika_store::Vault;
use artika_tabs::Tab;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tauri::{AppHandle, Manager};

const PENDING_RECORD: &str = "handover-pending";

#[derive(Clone, Serialize, Deserialize)]
struct Pending {
    kind: String,
    user_id: i64,
    profile_id: i64,
    cookies: Vec<PageCookie>,
    token: Option<String>,
}

/// Imports a hand-over left by ARTIKA 1.3.15, if there is one. Returns what happened, for
/// the log. Never fails start-up.
pub fn import_on_start(app: &AppHandle, vault: &Vault) -> Option<String> {
    let dir = data_dir(app).join("handover");
    let handover = match artika_handover::read(&dir) {
        Ok(Some(h)) => h,
        Ok(None) => return None,
        Err(e) => return Some(format!("hand-over not imported: {e}")),
    };
    let server = auth::server_url();
    if handover.server.trim_end_matches('/') != server.trim_end_matches('/') {
        // Written for another server (a test setup): leave it for that one.
        return Some(format!("hand-over is for {}, this app uses {server}", handover.server));
    }
    let server = artika_api::check_server(&server).map(|u| u.to_string()).unwrap_or(server);
    let device = auth::DeviceRecord { server: server.clone(), id: handover.device.id.clone(), token: handover.device.token.clone() };
    if vault.put(auth::DEVICE_RECORD, &device).is_err() {
        return Some("hand-over not imported: the vault could not be written".into());
    }
    if let Some(key) = &handover.transfer_key {
        let _ = vault.put(transfer::KEY_RECORD, &transfer::KeyRecord { private_pem: key.private_pem.clone() });
    }
    if let Some(login) = &handover.login {
        if let Ok(user) = serde_json::from_value::<User>(login.user.clone()) {
            let tabs: Vec<Tab> = handover
                .tabs
                .iter()
                .filter(|t| t.user_id == user.id && matches!(t.kind.as_str(), "x" | "discord"))
                .enumerate()
                .map(|(i, t)| Tab {
                    id: 0,
                    key: profile_key(&t.kind, t.user_id, t.profile_id),
                    kind: t.kind.clone(),
                    profile: t.profile_id,
                    owner: t.user_id,
                    url: t.url.clone(),
                    title: t.title.clone(),
                    label: None,
                    last_used: i as u64,
                    opener: None,
                    trail: Vec::new(),
                    pos: 0,
                })
                .collect();
            if !tabs.is_empty() {
                let _ = vault.put(&format!("tabs-u{}", user.id), &tabs);
            }
            let session = auth::SessionRecord { server: server.clone(), device_id: device.id.clone(), token: login.token.clone(), user };
            let _ = vault.put(auth::SESSION_RECORD, &session);
        }
    }
    let pending: Vec<Pending> = handover
        .profiles
        .iter()
        .map(|p| Pending {
            kind: p.kind.clone(),
            user_id: p.user_id,
            profile_id: p.profile_id,
            cookies: p.cookies.iter().filter_map(|c| serde_json::from_value::<PageCookie>(c.clone()).ok()).filter(|c| transfer::belongs(c, &p.kind)).collect(),
            token: p.token.clone(),
        })
        .collect();
    let _ = vault.put(PENDING_RECORD, &pending);
    let _ = std::fs::remove_dir_all(&dir);
    Some(format!("hand-over imported: device {}, {} profiles", device.id, pending.len()))
}

fn install(app: &AppHandle, p: &Pending) -> Result<(), String> {
    let key = profile_key(&p.kind, p.user_id, p.profile_id);
    if p.kind == "x" {
        if p.cookies.is_empty() {
            return Ok(());
        }
        return transfer::with_profile_page(app, &key, "about:blank", false, |label| pages::write_cookies(app, label, &[], &p.cookies));
    }
    transfer::with_profile_page(app, &key, transfer::DISCORD_STORAGE_URL, true, |label| {
        pages::write_cookies(app, label, &[], &p.cookies)?;
        if let Some(token) = &p.token {
            let value = serde_json::to_string(token).map_err(|e| e.to_string())?;
            let js = format!("(() => {{ try {{ localStorage.setItem('token', {value}); return localStorage.getItem('token') === {value} ? 'ok' : 'no'; }} catch (e) {{ return 'no'; }} }})()");
            if transfer::script(app, label, &js, Duration::from_secs(5)).as_deref() != Some("ok") {
                return Err("Could not store the Discord sign-in.".into());
            }
        }
        Ok(())
    })
}

/// Installs the pending profiles in the background, retrying every 5 minutes until done.
pub fn start(app: AppHandle) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(5));
        loop {
            let state = app.state::<AppState>();
            let pending: Vec<Pending> = state.vault.get(PENDING_RECORD).ok().flatten().unwrap_or_default();
            if pending.is_empty() {
                let _ = state.vault.remove(PENDING_RECORD);
                return;
            }
            let left: Vec<Pending> = pending.into_iter().filter(|p| install(&app, p).is_err()).collect();
            let _ = state.vault.put(PENDING_RECORD, &left);
            if left.is_empty() {
                let _ = state.vault.remove(PENDING_RECORD);
                eprintln!("hand-over: every profile installed");
                return;
            }
            std::thread::sleep(Duration::from_secs(300));
        }
    });
}
