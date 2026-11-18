//! Auto-updates (tauri-plugin-updater). The app checks 20 s after start and every 6 hours
//! against `latest.json` on the public artika-releases repo (tag super-latest), downloads
//! a newer version quietly, and offers "Restart to update". Every download must carry a
//! valid signature from the update key (public key in tauri.conf.json), so a changed
//! `latest.json` cannot install anything else.
//!
//! Windows installs with the NSIS installer in passive mode (no admin rights: per-user
//! install). Linux updates the AppImage in place; a .deb install needs an admin password,
//! which is why PCs get the AppImage.
//!
//! Testing: ARTIKA_UPDATE_URL=http://127.0.0.1:<port>/latest.json points the app at a
//! local server (plain http is allowed only for loopback, and only then).

use serde::Serialize;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

const FIRST_CHECK: Duration = Duration::from_secs(20);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Default)]
pub struct Pending(Mutex<Option<(Update, Vec<u8>)>>);

#[derive(Clone, Serialize)]
pub struct UpdateReady {
    pub version: String,
    pub notes: Option<String>,
}

/// A loopback test server from ARTIKA_UPDATE_URL, if set.
pub fn test_endpoint() -> Option<url::Url> {
    let url = url::Url::parse(&std::env::var("ARTIKA_UPDATE_URL").ok()?).ok()?;
    let loopback = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]" | "::1"));
    (loopback || url.scheme() == "https").then_some(url)
}

/// Adjusts the updater config before start: a loopback test endpoint (plain http allowed
/// for it only).
pub fn configure(context: &mut tauri::Context<tauri::Wry>) {
    let Some(url) = test_endpoint() else { return };
    if let Some(updater) = context.config_mut().plugins.0.get_mut("updater") {
        updater["endpoints"] = serde_json::json!([url.as_str()]);
        if url.scheme() == "http" {
            updater["dangerousInsecureTransportProtocol"] = serde_json::Value::Bool(true);
        }
    }
}

async fn check(app: &AppHandle) -> Result<Option<UpdateReady>, String> {
    if app.state::<Pending>().0.lock().unwrap().is_some() {
        return Ok(None);
    }
    let updater = app.updater_builder().timeout(Duration::from_secs(60)).build().map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(|e| e.to_string())? else { return Ok(None) };
    let bytes = update.download(|_, _| {}, || {}).await.map_err(|e| e.to_string())?;
    let ready = UpdateReady { version: update.version.clone(), notes: update.body.clone() };
    *app.state::<Pending>().0.lock().unwrap() = Some((update, bytes));
    Ok(Some(ready))
}

pub fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_CHECK).await;
        loop {
            match check(&app).await {
                Ok(Some(ready)) => {
                    eprintln!("update {} downloaded", ready.version);
                    let _ = app.emit("update-ready", ready);
                }
                Ok(None) => {}
                Err(e) => eprintln!("update check failed: {e}"),
            }
            tokio::time::sleep(EVERY).await;
        }
    });
}

/// The downloaded update, if any (the UI asks at start in case the event was missed).
#[tauri::command]
pub fn update_ready(app: AppHandle) -> Option<UpdateReady> {
    app.state::<Pending>().0.lock().unwrap().as_ref().map(|(u, _)| UpdateReady { version: u.version.clone(), notes: u.body.clone() })
}

/// Installs the downloaded update and restarts (Windows: the installer closes the app and
/// starts the new version).
#[tauri::command]
pub async fn install_update(app: AppHandle) -> Result<(), String> {
    let pending = app.state::<Pending>().0.lock().unwrap().take();
    let Some((update, bytes)) = pending else { return Err("No update is ready.".into()) };
    crate::save_tabs(&app, true);
    update.install(&bytes).map_err(|e| e.to_string())?;
    app.restart();
}
