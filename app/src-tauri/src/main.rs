//! Super ARTIKA Browser.
//!
//! The shell UI (ui/, Svelte) fills the window. X and Discord pages are native webviews
//! placed over the shell's content area (see pages.rs). The server is the existing ARTIKA
//! control plane, unchanged.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod auth;
mod pages;
mod team;

use artika_api::{Client, User, Workspace};
use std::collections::HashMap;
use artika_store::Vault;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;
use tauri::webview::WebviewBuilder;
use tauri::window::WindowBuilder;
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, State, WebviewUrl, WindowEvent};
use url::Url;

const INJECT: &str = include_str!("inject.js");
/// How many X/Discord pages stay loaded; older ones are suspended (they stay signed in).
const LIVE_PAGE_BUDGET: usize = 3;
const MAINTENANCE_CHECK: Duration = Duration::from_secs(15);

pub fn data_dir(app: &AppHandle) -> PathBuf {
    app.path().app_local_data_dir().unwrap_or_else(|_| std::env::temp_dir().join("super-artika"))
}

#[derive(Clone, Serialize)]
struct SessionView {
    user: User,
    workspace: Workspace,
}

#[derive(Clone, Serialize)]
struct LivePage {
    key: String,
    kind: String,
    id: i64,
    /// Whose workspace the page belongs to (the signed-in user, or someone they manage).
    owner: i64,
    #[serde(skip)]
    label: String,
}

#[derive(Default)]
struct Pages {
    live: Vec<LivePage>,
    active: Option<String>,
    bounds: Option<(f64, f64, f64, f64)>,
    counter: u64,
}

#[derive(Default)]
struct Session {
    device: Option<auth::DeviceRecord>,
    current: Option<SessionView>,
    /// Workspaces of other users the signed-in user opened (admins and managers), by user id.
    /// Their profiles may be opened only while they are listed here.
    viewed: HashMap<i64, Workspace>,
}

struct AppState {
    api: tokio::sync::Mutex<Client>,
    vault: Vault,
    session: Mutex<Session>,
    pages: Mutex<Pages>,
}

#[derive(Clone, Serialize)]
struct PagesView {
    active: Option<String>,
    live: Vec<LivePage>,
}

#[derive(Serialize)]
struct StartupView {
    version: String,
    server: String,
    device_id: Option<String>,
    /// Set when this PC could not be registered (offline and never registered before).
    device_error: Option<String>,
    session: Option<SessionView>,
    /// A remembered sign-in exists but the server is unreachable; the UI retries.
    offline: bool,
}

fn emit_pages(app: &AppHandle) {
    let state = app.state::<AppState>();
    let view = {
        let p = state.pages.lock().unwrap();
        PagesView { active: p.active.clone(), live: p.live.clone() }
    };
    let _ = app.emit("pages", view);
}

fn apply_layout(app: &AppHandle) {
    let state = app.state::<AppState>();
    let (active_label, bounds) = {
        let p = state.pages.lock().unwrap();
        let label = p.active.as_ref().and_then(|k| p.live.iter().find(|l| &l.key == k)).map(|l| l.label.clone());
        (label, p.bounds)
    };
    match bounds {
        Some(b) if b.2 > 1.0 && b.3 > 1.0 => pages::layout(app, active_label.as_deref(), b),
        _ => pages::layout(app, None, (0.0, 0.0, 0.0, 0.0)),
    }
}

fn close_all_pages(app: &AppHandle) {
    let state = app.state::<AppState>();
    let all: Vec<LivePage> = {
        let mut p = state.pages.lock().unwrap();
        p.active = None;
        p.live.drain(..).collect()
    };
    for page in all {
        pages::close(app, &page.label);
    }
    emit_pages(app);
}

/// Closes the pages of `workspace`'s owner whose profile or Discord account is no longer
/// assigned to them (the Discord default, id 0, always stays).
fn prune_pages(app: &AppHandle, workspace: &Workspace) {
    close_pages_where(app, |l| {
        l.owner == workspace.user_id
            && match l.kind.as_str() {
                "x" => !workspace.profiles.iter().any(|x| x.id == l.id),
                _ => l.id != 0 && !workspace.discord_accounts.iter().any(|a| a.id == l.id),
            }
    });
}

/// Closes every page of one owner (a deleted user).
fn close_owner_pages(app: &AppHandle, owner: i64) {
    close_pages_where(app, |l| l.owner == owner);
}

fn close_pages_where(app: &AppHandle, close: impl Fn(&LivePage) -> bool) {
    let state = app.state::<AppState>();
    let gone: Vec<LivePage> = {
        let mut p = state.pages.lock().unwrap();
        let (gone, kept): (Vec<_>, Vec<_>) = p.live.drain(..).partition(|l| close(l));
        p.live = kept;
        if p.active.as_ref().is_some_and(|k| gone.iter().any(|g| &g.key == k)) {
            p.active = None;
        }
        gone
    };
    if gone.is_empty() {
        return;
    }
    for page in gone {
        pages::close(app, &page.label);
    }
    apply_layout(app);
    emit_pages(app);
}

/// The signed-in user's own workspace changed (an admin action, or the 15-s check).
fn workspace_changed(app: &AppHandle, workspace: Workspace) {
    let state = app.state::<AppState>();
    let view = {
        let mut s = state.session.lock().unwrap();
        let Some(current) = s.current.as_mut() else { return };
        if current.workspace == workspace {
            return;
        }
        current.workspace = workspace.clone();
        current.clone()
    };
    prune_pages(app, &workspace);
    let _ = app.emit("session", view);
}

fn sign_out_locally(app: &AppHandle, reason: Option<&str>) {
    close_all_pages(app);
    {
        let state = app.state::<AppState>();
        let mut s = state.session.lock().unwrap();
        s.current = None;
        s.viewed.clear();
    }
    if let Some(reason) = reason {
        let _ = app.emit("forced-logout", reason.to_string());
    }
}

// ---------------- commands ----------------

#[tauri::command]
async fn startup(app: AppHandle, state: State<'_, AppState>) -> Result<StartupView, String> {
    let version = app.package_info().version.to_string();
    let mut api = state.api.lock().await;
    let server = api.server().to_string();
    let device = match auth::ensure_device(&mut api, &state.vault, &version).await {
        Ok(d) => d,
        Err(e) => {
            return Ok(StartupView { version, server, device_id: None, device_error: Some(auth::describe(&e, None)), session: None, offline: e.is_transient() });
        }
    };
    state.session.lock().unwrap().device = Some(device.clone());
    let (session, offline) = match auth::restore(&mut api, &state.vault, &device).await {
        auth::Restore::Restored(user, workspace) => (Some(SessionView { user, workspace }), false),
        auth::Restore::Offline => (None, true),
        auth::Restore::None => (None, false),
    };
    state.session.lock().unwrap().current = session.clone();
    Ok(StartupView { version, server, device_id: Some(device.id), device_error: None, session, offline })
}

#[tauri::command]
async fn login(state: State<'_, AppState>, username: String, password: String) -> Result<SessionView, String> {
    let device = state.session.lock().unwrap().device.clone().ok_or("This PC is not registered yet. Check the internet connection and restart the app.")?;
    let mut api = state.api.lock().await;
    let (user, workspace) = auth::login(&mut api, &state.vault, &device, &username, &password)
        .await
        .map_err(|e| auth::describe(&e, Some(&device.id)))?;
    let view = SessionView { user, workspace };
    state.session.lock().unwrap().current = Some(view.clone());
    Ok(view)
}

#[tauri::command]
async fn logout(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    sign_out_locally(&app, None);
    let mut api = state.api.lock().await;
    auth::logout(&mut api, &state.vault).await;
    Ok(())
}

/// The UI's content area, in CSS pixels; pages are placed there.
#[tauri::command]
fn set_page_bounds(app: AppHandle, state: State<'_, AppState>, x: f64, y: f64, width: f64, height: f64) {
    state.pages.lock().unwrap().bounds = Some((x, y, width, height));
    apply_layout(&app);
}

/// Hides every page (Home or a full-screen dialog in the shell).
#[tauri::command]
fn show_home(app: AppHandle, state: State<'_, AppState>) {
    state.pages.lock().unwrap().active = None;
    apply_layout(&app);
    emit_pages(&app);
}

/// Opens an X profile (`kind` "x") or a Discord account (`kind` "discord", id 0 = default)
/// of the signed-in user, or of `owner` when an admin or manager opened that person's
/// workspace. Each owner's profiles keep their own sign-in, as in 1.3.14.
#[tauri::command]
async fn open_profile(app: AppHandle, state: State<'_, AppState>, kind: String, id: i64, owner: Option<i64>) -> Result<(), String> {
    let (user, owner, allowed) = {
        let s = state.session.lock().unwrap();
        let view = s.current.as_ref().ok_or("Not signed in")?;
        let owner = owner.unwrap_or(view.user.id);
        let workspace = if owner == view.user.id { Some(&view.workspace) } else { s.viewed.get(&owner) };
        let allowed = workspace.is_some_and(|w| match kind.as_str() {
            "x" => w.profiles.iter().any(|p| p.id == id),
            "discord" => id == 0 || w.discord_accounts.iter().any(|a| a.id == id),
            _ => false,
        });
        (view.user.clone(), owner, allowed)
    };
    if !allowed {
        return Err("This profile is not assigned to this workspace".into());
    }
    let key = match kind.as_str() {
        "x" => format!("x-u{owner}-p{id}"),
        _ => format!("d-u{owner}-a{id}"),
    };
    let (evict, create) = {
        let mut p = state.pages.lock().unwrap();
        p.active = Some(key.clone());
        if let Some(pos) = p.live.iter().position(|l| l.key == key) {
            let page = p.live.remove(pos);
            p.live.push(page);
            (Vec::new(), None)
        } else {
            let mut evict = Vec::new();
            while p.live.len() >= LIVE_PAGE_BUDGET {
                evict.push(p.live.remove(0));
            }
            p.counter += 1;
            let page = LivePage { key: key.clone(), kind: kind.clone(), id, owner, label: format!("page-{}", p.counter) };
            p.live.push(page.clone());
            (evict, Some(page))
        }
    };
    for page in evict {
        pages::close(&app, &page.label);
    }
    if let Some(page) = create {
        let home = if kind == "x" { "https://x.com/home" } else { "https://discord.com/channels/@me" };
        let role = user.role.clone();
        let nav_app = app.clone();
        let nav_label = page.label.clone();
        let spec = pages::PageSpec {
            key: key.clone(),
            label: page.label.clone(),
            url: Url::parse(home).unwrap(),
            data_dir: data_dir(&app).join("profiles").join(&key),
            init_script: INJECT.replacen("\"__ARTIKA_ROLE__\";", &format!("{};", serde_json::to_string(&role).unwrap()), 1),
        };
        let created = pages::create(&app, spec, move |url| {
            if artika_policy::is_restricted_url(url, &role) {
                let fallback = Url::parse(artika_policy::fallback_for(url)).unwrap();
                let (app, label) = (nav_app.clone(), nav_label.clone());
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(50));
                    pages::navigate(&app, &label, &fallback);
                });
                let _ = nav_app.emit("blocked", url.to_string());
                return false;
            }
            true
        });
        if let Err(e) = created {
            let mut p = state.pages.lock().unwrap();
            p.live.retain(|l| l.key != key);
            p.active = None;
            drop(p);
            emit_pages(&app);
            return Err(format!("Could not open the page: {e}"));
        }
    }
    apply_layout(&app);
    emit_pages(&app);
    Ok(())
}

/// back / forward / reload for the active page.
#[tauri::command]
fn page_action(app: AppHandle, state: State<'_, AppState>, action: String) -> Result<(), String> {
    let label = {
        let p = state.pages.lock().unwrap();
        p.active.as_ref().and_then(|k| p.live.iter().find(|l| &l.key == k)).map(|l| l.label.clone()).ok_or("No page is open")?
    };
    let js = match action.as_str() {
        "back" => "history.back()",
        "forward" => "history.forward()",
        "reload" => "location.reload()",
        _ => return Err("Unknown action".into()),
    };
    pages::eval(&app, &label, js);
    Ok(())
}

/// Every 15 s: renew the session and pick up profile changes; sign out on lock,
/// role change or revoked session (as 1.3.14 refreshMaintenanceLock does).
fn start_maintenance_check(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(MAINTENANCE_CHECK).await;
            let state = app.state::<AppState>();
            let Some(current) = state.session.lock().unwrap().current.clone() else { continue };
            let result = { state.api.lock().await.workspace(None).await };
            match result {
                Ok(workspace) => {
                    let _ = app.emit("connection", true);
                    if workspace.maintenance {
                        sign_out_locally(&app, Some("Your account was locked by an admin."));
                        auth::logout(&mut *state.api.lock().await, &state.vault).await;
                    } else if workspace.actor_role != current.user.role {
                        sign_out_locally(&app, Some("Your access changed. Please sign in again."));
                        auth::logout(&mut *state.api.lock().await, &state.vault).await;
                    } else {
                        workspace_changed(&app, workspace);
                    }
                }
                Err(e) if e.ends_session() => {
                    sign_out_locally(&app, Some("You were signed out by the ARTIKA server."));
                    auth::logout(&mut *state.api.lock().await, &state.vault).await;
                }
                Err(_) => {
                    let _ = app.emit("connection", false);
                }
            }
        }
    });
}

fn main() {
    let api = Client::new(&auth::server_url()).expect("valid ARTIKA server address");
    tauri::Builder::default()
        .setup(move |app| {
            let vault = Vault::open(data_dir(app.handle()).join("vault"))?;
            app.manage(AppState { api: tokio::sync::Mutex::new(api), vault, session: Mutex::new(Session::default()), pages: Mutex::new(Pages::default()) });

            let window = WindowBuilder::new(app, "main").title("Super ARTIKA").inner_size(1280.0, 800.0).min_inner_size(900.0, 600.0).maximized(true).build()?;
            #[allow(unused_mut)]
            let mut shell = WebviewBuilder::new("shell", WebviewUrl::App("index.html".into()));
            #[cfg(windows)]
            {
                // Same WebView2 user-data folder as the pages: one shared browser process.
                shell = shell.data_directory(pages::shared_user_data(app.handle()));
            }
            window.add_child(shell, LogicalPosition::new(0.0, 0.0), LogicalSize::new(1280.0, 800.0))?;
            let handle = app.handle().clone();
            window.on_window_event(move |event| match event {
                WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                    if let (Some(w), Some(shell)) = (handle.get_window("main"), handle.get_webview("shell")) {
                        if let (Ok(size), Ok(scale)) = (w.inner_size(), w.scale_factor()) {
                            let size = size.to_logical::<f64>(scale);
                            let _ = shell.set_size(LogicalSize::new(size.width, size.height));
                        }
                    }
                }
                _ => {}
            });
            start_maintenance_check(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            startup,
            login,
            logout,
            set_page_bounds,
            show_home,
            open_profile,
            page_action,
            team::team_users,
            team::admin_data,
            team::user_workspace,
            team::user_action,
            team::admin_action
        ])
        .run(tauri::generate_context!())
        .expect("error while running Super ARTIKA");
}
