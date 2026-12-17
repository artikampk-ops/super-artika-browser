//! Super ARTIKA Browser.
//!
//! The shell UI (ui/, Svelte) fills the window. X and Discord pages are native webviews
//! placed over the shell's content area (see pages.rs). Each profile can have several
//! tabs; only a few tabs are live at once (crates/tabs). The server is the existing ARTIKA
//! control plane, unchanged.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod apps;
mod follows;
mod auth;
mod handover;
mod idmanager;
mod logins;
mod notify;
mod pages;
mod team;
mod transfer;
mod tray;
mod upkeep;
mod updates;
mod zoom;

use artika_api::{Client, User, Workspace};
use artika_store::Vault;
use artika_tabs::{Changes, Tab, Tabs};
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::webview::WebviewBuilder;
use tauri::window::WindowBuilder;
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, State, WebviewUrl, WindowEvent};
use url::Url;

const INJECT: &str = include_str!("inject.js");
/// 1.3.14's X mass-unfollow tool (paced queue + panel on your own Following list).
const X_UNFOLLOW: [&str; 2] = [include_str!("x-unfollow/queue.js"), include_str!("x-unfollow/content.js")];
/// How many accounts (X profiles / Discord accounts) keep their tabs loaded. No limit for
/// now (to see how many a PC handles): accounts are only taken offline by the low-memory
/// guard (upkeep.rs), least recently used first. See artika_tabs.
const LIVE_PAGE_BUDGET: usize = 10_000;
const X_CHAT_JS: &str = r#"(() => {
  if (location.origin !== 'https://x.com') return;
  const link = document.querySelector('a[data-testid="AppTabBar_DirectMessage_Link"], nav a[href="/i/chat"], nav a[href="/messages"]');
  if (link && link.offsetParent !== null) { link.click(); return; }
  if (location.pathname.startsWith('/i/chat')) return;
  history.pushState(history.state, '', '/i/chat');
  dispatchEvent(new PopStateEvent('popstate', { state: history.state }));
})()"#;
const MAINTENANCE_CHECK: Duration = Duration::from_secs(15);
/// Address and title changes are saved at most this often.
const TAB_SAVE_INTERVAL: Duration = Duration::from_secs(3);
/// Restored tabs are capped so a long-lived list can't grow without bound.
const MAX_SAVED_TABS: usize = 60;

pub fn data_dir(app: &AppHandle) -> PathBuf {
    app.path().app_local_data_dir().unwrap_or_else(|_| std::env::temp_dir().join("super-artika"))
}

#[derive(Clone, Serialize)]
pub(crate) struct SessionView {
    user: User,
    workspace: Workspace,
}

struct Pages {
    tabs: Tabs,
    bounds: Option<(f64, f64, f64, f64)>,
    last_save: Option<Instant>,
}

impl Default for Pages {
    fn default() -> Self {
        Self { tabs: Tabs::new(LIVE_PAGE_BUDGET), bounds: None, last_save: None }
    }
}

#[derive(Default)]
struct Session {
    device: Option<auth::DeviceRecord>,
    current: Option<SessionView>,
    /// Workspaces of other users the signed-in user opened (admins and managers), by user id.
    /// Their profiles may be opened only while they are listed here.
    viewed: HashMap<i64, Workspace>,
    /// A manager's team (their whole branch, as the server lists it), refreshed every few
    /// minutes; their workspaces are in `viewed`. Used to receive the team's sign-ins and
    /// for search (team.rs).
    team: Vec<artika_api::DirectoryUser>,
}

struct AppState {
    api: tokio::sync::Mutex<Client>,
    vault: Vault,
    session: Mutex<Session>,
    pages: Mutex<Pages>,
    inbox: Mutex<notify::Inbox>,
}

#[derive(Clone, Serialize)]
struct TabView {
    id: u64,
    key: String,
    kind: String,
    profile: i64,
    owner: i64,
    url: String,
    title: String,
    live: bool,
    /// Page zoom of the tab's site, 1.0 = 100%.
    zoom: f64,
}

#[derive(Clone, Serialize)]
struct PagesView {
    active: Option<u64>,
    tabs: Vec<TabView>,
    /// A closed tab can be brought back (Ctrl+Shift+T).
    can_reopen: bool,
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

fn profile_key(kind: &str, owner: i64, id: i64) -> String {
    match kind {
        "x" => format!("x-u{owner}-p{id}"),
        _ => format!("d-u{owner}-a{id}"),
    }
}

fn home_url(kind: &str) -> &'static str {
    if kind == "x" {
        "https://x.com/home"
    } else {
        "https://discord.com/channels/@me"
    }
}

fn emit_pages(app: &AppHandle) {
    let state = app.state::<AppState>();
    let view = {
        let p = state.pages.lock().unwrap();
        PagesView {
            active: p.tabs.active_id(),
            tabs: p
                .tabs
                .all()
                .iter()
                .map(|t| TabView { id: t.id, key: t.key.clone(), kind: t.kind.clone(), profile: t.profile, owner: t.owner, url: t.url.clone(), title: t.title.clone(), live: t.live(), zoom: zoom::level_for(app, &t.url) })
                .collect(),
            can_reopen: p.tabs.can_reopen(),
        }
    };
    let _ = app.emit("pages", view);
}

fn apply_layout(app: &AppHandle) {
    let state = app.state::<AppState>();
    let (active_label, bounds) = {
        let p = state.pages.lock().unwrap();
        (p.tabs.active().and_then(|t| t.label.clone()), p.bounds)
    };
    match bounds {
        Some(b) if b.2 > 1.0 && b.3 > 1.0 => pages::layout(app, active_label.as_deref(), b),
        _ => pages::layout(app, None, (0.0, 0.0, 0.0, 0.0)),
    }
}

/// Carries out what the tab list decided: close webviews, create webviews, then lay out,
/// tell the UI and save. Must not run on the main thread (creating a page waits for it).
fn apply(app: &AppHandle, changes: Changes) -> Result<(), String> {
    for label in &changes.close {
        pages::close(app, label);
    }
    let mut error = None;
    for (id, label, url) in changes.create {
        if let Err(e) = create_page(app, id, &label, &url) {
            let state = app.state::<AppState>();
            let more = state.pages.lock().unwrap().tabs.suspend(id);
            for label in more.close {
                pages::close(app, &label);
            }
            error = Some(format!("Could not open the page: {e}"));
        }
    }
    apply_layout(app);
    emit_pages(app);
    save_tabs(app, true);
    error.map_or(Ok(()), Err)
}

fn create_page(app: &AppHandle, tab_id: u64, label: &str, url: &str) -> Result<(), String> {
    let state = app.state::<AppState>();
    let tab = state.pages.lock().unwrap().tabs.get(tab_id).cloned().ok_or("tab closed")?;
    let role = state.session.lock().unwrap().current.as_ref().map(|c| c.user.role.clone()).ok_or("Not signed in")?;
    let url = Url::parse(url).ok().filter(|u| matches!(u.scheme(), "http" | "https")).unwrap_or_else(|| Url::parse(home_url(&tab.kind)).unwrap());
    let zoom_url = url.to_string();
    let nav_app = app.clone();
    let nav_label = label.to_string();
    let nav_role = role.clone();
    let spec = pages::PageSpec {
        key: tab.key.clone(),
        label: label.to_string(),
        url,
        data_dir: data_dir(app).join("profiles").join(&tab.key),
        init_script: {
            let mut script = INJECT.replacen("\"__ARTIKA_ROLE__\";", &format!("{};", serde_json::to_string(&role).unwrap()), 1);
            if tab.kind == "x" {
                for part in X_UNFOLLOW {
                    script.push('\n');
                    script.push_str(part);
                }
            }
            script
        },
        events: page_events(app.clone()),
    };
    let created = pages::create(app, spec, move |url| {
        if artika_policy::is_restricted_url(url, &nav_role) {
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
    if created.is_ok() {
        // Before the first paint, so a zoomed site doesn't jump.
        apply_zoom(app, label, &zoom_url);
    }
    created
}

/// Gives page `label` the zoom saved for the site it shows, unless it already has it.
fn apply_zoom(app: &AppHandle, label: &str, url: &str) {
    let level = zoom::level_for(app, url);
    if zoom::mark_applied(label, level) {
        pages::set_zoom(app, label, level);
    }
}

/// Ctrl+plus / Ctrl+minus / Ctrl+0 (or the toolbar's zoom buttons) for the shown tab:
/// "in", "out" or "reset". Every loaded tab of the same site follows, as in Chrome.
fn change_zoom(app: &AppHandle, direction: &str) -> Result<f64, String> {
    let state = app.state::<AppState>();
    let url = state.pages.lock().unwrap().tabs.active().map(|t| t.url.clone()).ok_or("No page is open")?;
    let site = zoom::site(&url).ok_or("This page can't be zoomed")?;
    let level = zoom::step(zoom::level_for(app, &url), direction);
    zoom::set_for(app, &url, level);
    let same_site: Vec<(String, String)> = state
        .pages
        .lock()
        .unwrap()
        .tabs
        .all()
        .iter()
        .filter_map(|t| Some((t.label.clone()?, t.url.clone())))
        .filter(|(_, u)| zoom::site(u).as_deref() == Some(site.as_str()))
        .collect();
    for (label, url) in same_site {
        apply_zoom(app, &label, &url);
    }
    emit_pages(app);
    Ok(level)
}

#[tauri::command]
fn zoom_page(app: AppHandle, direction: String) -> Result<f64, String> {
    change_zoom(&app, &direction)
}

/// Address/title reports and pop-up requests from the pages.
fn page_events(app: AppHandle) -> pages::Events {
    Arc::new(move |event| match event {
        pages::PageEvent::Changed { label, url, title } => {
            let (changed, key, siblings) = {
                let state = app.state::<AppState>();
                let mut p = state.pages.lock().unwrap();
                let changed = p.tabs.update(&label, url.as_deref(), title.as_deref());
                if let Some(url) = url.as_deref() {
                    // A link to another site gets that site's zoom.
                    apply_zoom(&app, &label, url);
                }
                let key = p.tabs.by_label(&label).map(|t| t.key.clone());
                // The account's other loaded tabs, for its unread count.
                let siblings: Vec<String> = key.as_ref().map(|k| p.tabs.all().iter().filter(|t| &t.key == k).filter_map(|t| t.label.clone()).collect()).unwrap_or_default();
                (changed, key, siblings)
            };
            if changed {
                emit_pages(&app);
                save_tabs(&app, false);
            }
            if let (Some(title), Some(key)) = (title, key) {
                notify::title_changed(&app, &key, &label, &title, &siblings);
            }
        }
        pages::PageEvent::Downloaded { path, success } => {
            let app = app.clone();
            std::thread::spawn(move || finish_download(&app, path, success));
        }
        pages::PageEvent::NewWindow { label, url } => {
            let app = app.clone();
            // Off the main thread: opening a tab waits for the main thread.
            std::thread::spawn(move || {
                if url.host_str() == Some("artika.invalid") {
                    // A picture picked for Google image search (see IMAGE_PICK_JS).
                    if url.path() == "/lens" {
                        if let Some((_, src)) = url.query_pairs().find(|(k, _)| k == "u") {
                            let _ = open_lens(&app, &src);
                        }
                        return;
                    }
                    if let Some(name) = url.path().strip_prefix("/key/") {
                        page_shortcut(&app, name);
                    }
                    return;
                }
                if !matches!(url.scheme(), "http" | "https") {
                    return;
                }
                let state = app.state::<AppState>();
                let changes = {
                    let mut p = state.pages.lock().unwrap();
                    // "Open link in new tab", Ctrl+click, target=_blank: a new tab of the
                    // same profile right after this one, loaded behind it (as in Chrome).
                    let Some(source) = p.tabs.by_label(&label).cloned() else { return };
                    p.tabs.open_background(source.id, url.as_str()).1
                };
                let _ = apply(&app, changes);
            });
        }
    })
}

/// Files that open by themselves after downloading: documents and pictures. Anything else
/// (programs, scripts, archives, Office files with macros) is only shown in its folder, so
/// a link can never start a program.
const OPEN_AFTER_DOWNLOAD: &[&str] = &["pdf", "doc", "docx", "xls", "xlsx", "csv", "ppt", "pptx", "txt", "rtf", "odt", "ods", "odp", "png", "jpg", "jpeg", "gif", "webp"];

#[derive(Clone, Serialize)]
struct DownloadView {
    name: String,
    /// Opened in its program; otherwise shown in the Downloads folder.
    opened: bool,
    success: bool,
}

fn finish_download(app: &AppHandle, path: Option<PathBuf>, success: bool) {
    let name = path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let file = path.filter(|p| success && p.is_file());
    let opened = match &file {
        Some(p) => {
            let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if OPEN_AFTER_DOWNLOAD.contains(&ext.as_str()) {
                open_with_system(p, false);
                true
            } else {
                open_with_system(p, true);
                false
            }
        }
        None => false,
    };
    let _ = app.emit("download", DownloadView { name, opened, success: file.is_some() });
}

/// Opens a file in its usual program, or (`reveal`) shows it selected in its folder.
fn open_with_system(path: &std::path::Path, reveal: bool) {
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("explorer.exe");
        if reveal {
            // Explorer wants the path quoted after the comma, which normal argument quoting
            // does not do.
            use std::os::windows::process::CommandExt;
            cmd.raw_arg(format!("/select,\"{}\"", path.display()));
        } else {
            cmd.arg(path);
        }
        let _ = cmd.spawn();
    }
    #[cfg(not(windows))]
    {
        let target = if reveal { path.parent().unwrap_or(path) } else { path };
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
}

/// A shortcut pressed while a page had the keyboard (see inject.js).
fn page_shortcut(app: &AppHandle, name: &str) {
    match name {
        "new-tab" => drop(new_tab_in_active(app, None)),
        "close-tab" => {
            let active = app.state::<AppState>().pages.lock().unwrap().tabs.active_id();
            if let Some(id) = active {
                let changes = app.state::<AppState>().pages.lock().unwrap().tabs.close(id);
                let _ = apply(app, changes);
            }
        }
        "next-tab" | "prev-tab" => {
            let state = app.state::<AppState>();
            let changes = {
                let mut p = state.pages.lock().unwrap();
                match p.tabs.cycle(name == "next-tab") {
                    Some(id) => p.tabs.show(id),
                    None => return,
                }
            };
            let _ = apply(app, changes);
        }
        // The shell knows the sidebar order and owns the address bar.
        "home" | "address" => {
            if let Some(shell) = app.get_webview("shell") {
                let _ = shell.set_focus();
            }
            let _ = app.emit("shortcut", name);
        }
        other if other.starts_with("profile-") => {
            let _ = app.emit("shortcut", other);
        }
        "zoom-in" | "zoom-out" | "zoom-reset" => drop(change_zoom(app, &name[5..])),
        "reopen-tab" => drop(reopen_closed_tab(app)),
        // X's own back arrow, when the page has no history of its own (see inject.js).
        "page-back" => drop(page_action(app.clone(), app.state::<AppState>(), "back".into())),
        _ => {}
    }
}

/// Ctrl+Shift+T: the most recently closed tab comes back, signed in, at its last address.
/// Google image search (Google Lens) of a picture on the web: a new tab in the shown tab's
/// profile with Google's matching images and the sites they appear on.
fn open_lens(app: &AppHandle, picture: &str) -> Result<(), String> {
    let picture = Url::parse(picture).ok().filter(|u| matches!(u.scheme(), "http" | "https")).ok_or("That picture has no web address to search with.")?;
    let mut lens = Url::parse("https://lens.google.com/uploadbyurl").unwrap();
    lens.query_pairs_mut().append_pair("url", picture.as_str());
    new_tab_in_active(app, Some(lens.as_str()))
}

/// Pick mode for Google image search: the next click on a picture in the page searches it.
const IMAGE_PICK_JS: &str = r#"(() => {
  if (window.__artikaPick) return;
  const tip = document.createElement('div');
  tip.textContent = 'Click a picture to search it on Google. Esc to cancel.';
  tip.style.cssText = 'position:fixed;z-index:2147483647;left:50%;top:12px;transform:translateX(-50%);background:#1a73e8;color:#fff;padding:8px 14px;border-radius:99px;font:600 13px system-ui,sans-serif;box-shadow:0 4px 16px rgba(0,0,0,.3);pointer-events:none';
  document.documentElement.appendChild(tip);
  const style = document.createElement('style');
  style.textContent = 'img{cursor:crosshair!important;outline:2px dashed rgba(26,115,232,.6)!important}';
  document.documentElement.appendChild(style);
  const done = () => { window.__artikaPick = false; tip.remove(); style.remove(); removeEventListener('click', pick, true); removeEventListener('keydown', key, true); };
  const pictureAt = e => {
    for (const el of document.elementsFromPoint(e.clientX, e.clientY)) {
      if (el.tagName === 'IMG' && (el.currentSrc || el.src)) return el.currentSrc || el.src;
      const bg = getComputedStyle(el).backgroundImage;
      const m = bg && bg.match(/url\(["']?(https?:[^"')]+)/);
      if (m) return m[1];
    }
    return null;
  };
  const pick = e => {
    e.preventDefault(); e.stopImmediatePropagation();
    const src = pictureAt(e);
    done();
    if (!src) return;
    // X shows smaller copies; ask for the large one.
    const big = /pbs\.twimg\.com\/media\//.test(src) ? src.replace(/([?&]name=)[a-z0-9]+/, '$1large') : src;
    window.open('https://artika.invalid/lens?u=' + encodeURIComponent(big), '_blank');
  };
  const key = e => { if (e.key === 'Escape') { e.preventDefault(); done(); } };
  window.__artikaPick = true;
  addEventListener('click', pick, true);
  addEventListener('keydown', key, true);
})()"#;

/// Google image search of a picture from the PC: a new tab at Google Lens, with the
/// picture put into Google's own upload box (as if dropped there). `data` is base64.
#[tauri::command]
fn image_search_upload(app: AppHandle, name: String, mime: String, data: String) -> Result<(), String> {
    if !mime.starts_with("image/") {
        return Err("Choose a picture (JPG, PNG, WEBP, ...).".into());
    }
    if data.len() > 27_000_000 || data.chars().any(|c| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))) {
        return Err("That picture is too big (20 MB at most).".into());
    }
    new_tab_in_active(&app, Some("https://lens.google.com/")).map_err(|_| "Open an X or Discord ID first; the search opens in a new tab of it.".to_string())?;
    let label = app.state::<AppState>().pages.lock().unwrap().tabs.active().and_then(|t| t.label.clone()).ok_or("No page is open")?;
    let script = format!(
        r#"(() => {{
  if (window.__artikaLensUpload) return;
  window.__artikaLensUpload = true;
  const bytes = Uint8Array.from(atob({data}), c => c.charCodeAt(0));
  const file = new File([bytes], {name}, {{ type: {mime} }});
  let tries = 0;
  const put = () => {{
    const input = document.querySelector('input[type=file][name=encoded_image]') || document.querySelector('input[type=file]');
    if (!input) {{ if (++tries < 60) setTimeout(put, 250); return; }}
    const dt = new DataTransfer();
    dt.items.add(file);
    input.files = dt.files;
    input.dispatchEvent(new Event('change', {{ bubbles: true }}));
  }};
  put();
}})()"#,
        data = serde_json::to_string(&data).unwrap(),
        name = serde_json::to_string(&name).unwrap(),
        mime = serde_json::to_string(&mime).unwrap(),
    );
    // Lens moves to Google's page with the upload box; put the picture in once it is there.
    std::thread::spawn(move || {
        for _ in 0..80 {
            std::thread::sleep(Duration::from_millis(250));
            let url = app.state::<AppState>().pages.lock().unwrap().tabs.by_label(&label).map(|t| t.url.clone());
            match url {
                None => return,
                Some(u) if u.contains("google.") && !u.contains("lens.google.com") => {
                    std::thread::sleep(Duration::from_millis(600));
                    pages::eval(&app, &label, &script);
                    return;
                }
                _ => {}
            }
        }
    });
    Ok(())
}

/// Restore Tabs: brings back every recently closed tab (up to 25), each at the address it
/// last showed and still signed in. Returns how many came back.
#[tauri::command]
fn restore_closed_tabs(app: AppHandle) -> Result<usize, String> {
    let mut restored = 0;
    loop {
        let (id, changes) = app.state::<AppState>().pages.lock().unwrap().tabs.reopen_closed();
        if id.is_none() {
            break;
        }
        restored += 1;
        apply(&app, changes)?;
    }
    if restored == 0 {
        return Err("No closed tabs to bring back.".into());
    }
    Ok(restored)
}

/// Saves a report (CSV text) to the user's Downloads folder; returns where.
#[tauri::command]
fn save_export(app: AppHandle, name: String, text: String) -> Result<String, String> {
    let name: String = name.chars().filter(|c| !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')).collect();
    let path = pages::download_target(&app, std::path::Path::new(if name.trim().is_empty() { "export.csv" } else { name.trim() }));
    // A byte-order mark, so Excel reads names in any language correctly.
    std::fs::write(&path, format!("\u{feff}{text}")).map_err(|e| format!("Could not save the file: {e}"))?;
    Ok(path.display().to_string())
}

fn reopen_closed_tab(app: &AppHandle) -> Result<(), String> {
    let changes = app.state::<AppState>().pages.lock().unwrap().tabs.reopen_closed().1;
    apply(app, changes)
}

fn new_tab_in_active(app: &AppHandle, url: Option<&str>) -> Result<(), String> {
    let state = app.state::<AppState>();
    let changes = {
        let mut p = state.pages.lock().unwrap();
        let active = p.tabs.active().cloned().ok_or("Open a profile first")?;
        let url = url.unwrap_or(home_url(&active.kind));
        p.tabs.open(&active.key, &active.kind, active.profile, active.owner, url).1
    };
    apply(app, changes)
}

// ---------------- saved tabs ----------------

fn tabs_record(user_id: i64) -> String {
    format!("tabs-u{user_id}")
}

/// Saves the signed-in user's own tabs (not team members' pages) so they come back,
/// suspended, at the next sign-in. Unforced saves are throttled.
fn save_tabs(app: &AppHandle, force: bool) {
    let state = app.state::<AppState>();
    let Some(user_id) = state.session.lock().unwrap().current.as_ref().map(|c| c.user.id) else { return };
    let tabs: Vec<Tab> = {
        let mut p = state.pages.lock().unwrap();
        if !force && p.last_save.is_some_and(|t| t.elapsed() < TAB_SAVE_INTERVAL) {
            return;
        }
        p.last_save = Some(Instant::now());
        p.tabs.all().iter().filter(|t| t.owner == user_id).take(MAX_SAVED_TABS).cloned().collect()
    };
    let _ = state.vault.put(&tabs_record(user_id), &tabs);
}

/// Brings back the user's saved tabs, suspended, for profiles still assigned to them.
fn restore_tabs(app: &AppHandle, view: &SessionView) {
    let state = app.state::<AppState>();
    let saved: Vec<Tab> = state.vault.get(&tabs_record(view.user.id)).ok().flatten().unwrap_or_default();
    let mut p = state.pages.lock().unwrap();
    if !p.tabs.all().is_empty() {
        return;
    }
    for tab in saved.into_iter().take(MAX_SAVED_TABS) {
        let assigned = match tab.kind.as_str() {
            "x" => view.workspace.profiles.iter().any(|x| x.id == tab.profile),
            "discord" => tab.profile == 0 || view.workspace.discord_accounts.iter().any(|a| a.id == tab.profile),
            _ => false,
        };
        let url_ok = Url::parse(&tab.url).is_ok_and(|u| matches!(u.scheme(), "http" | "https"));
        if assigned && url_ok {
            let key = profile_key(&tab.kind, view.user.id, tab.profile);
            p.tabs.restore(&key, &tab.kind, tab.profile, view.user.id, &tab.url, &tab.title, tab.last_used);
        }
    }
    drop(p);
    emit_pages(app);
}

// ---------------- workspace changes and sign-out ----------------

/// Closes the tabs of `workspace`'s owner whose profile or Discord account is no longer
/// assigned to them (the Discord default, id 0, always stays).
fn prune_pages(app: &AppHandle, workspace: &Workspace) {
    let gone = |kind: &str, profile: i64, owner: i64| {
        owner == workspace.user_id
            && match kind {
                "x" => !workspace.profiles.iter().any(|x| x.id == profile),
                _ => profile != 0 && !workspace.discord_accounts.iter().any(|a| a.id == profile),
            }
    };
    // A closed tab of a profile taken away must not be reopened either.
    app.state::<AppState>().pages.lock().unwrap().tabs.forget_closed(|_, kind, profile, owner| gone(kind, profile, owner));
    close_pages_where(app, |t| gone(&t.kind, t.profile, t.owner));
}

/// Closes every tab of one owner (a deleted user).
fn close_owner_pages(app: &AppHandle, owner: i64) {
    app.state::<AppState>().pages.lock().unwrap().tabs.forget_closed(|_, _, _, o| o == owner);
    close_pages_where(app, |t| t.owner == owner);
}

fn close_pages_where(app: &AppHandle, close: impl Fn(&Tab) -> bool) {
    let state = app.state::<AppState>();
    let changes = state.pages.lock().unwrap().tabs.close_where(close);
    if changes.close.is_empty() && changes.create.is_empty() {
        emit_pages(app);
        return;
    }
    let _ = apply(app, changes);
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
    save_tabs(app, true);
    let state = app.state::<AppState>();
    let changes = {
        let mut p = state.pages.lock().unwrap();
        let changes = p.tabs.close_where(|_| true);
        // The next person to sign in on this PC must not reopen these.
        p.tabs.forget_closed(|_, _, _, _| true);
        p.last_save = None;
        changes
    };
    {
        let mut s = state.session.lock().unwrap();
        s.current = None;
        s.viewed.clear();
        s.team.clear();
    }
    state.inbox.lock().unwrap().clear_all();
    let _ = app.emit("inbox", state.inbox.lock().unwrap().view());
    for label in changes.close {
        pages::close(app, &label);
    }
    apply_layout(app);
    emit_pages(app);
    if let Some(reason) = reason {
        let _ = app.emit("forced-logout", reason.to_string());
    }
}

fn signed_in(app: &AppHandle, view: &SessionView) {
    app.state::<AppState>().session.lock().unwrap().current = Some(view.clone());
    logins::import_legacy_once(app, view.user.id, &view.user.role);
    logins::upload_local_once(app, view.user.id, &view.user.role);
    restore_tabs(app, view);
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
    drop(api);
    if let Some(view) = &session {
        signed_in(&app, view);
    }
    Ok(StartupView { version, server, device_id: Some(device.id), device_error: None, session, offline })
}

#[tauri::command]
async fn login(app: AppHandle, state: State<'_, AppState>, username: String, password: String) -> Result<SessionView, String> {
    let device = state.session.lock().unwrap().device.clone().ok_or("This PC is not registered yet. Check the internet connection and restart the app.")?;
    let mut api = state.api.lock().await;
    let (user, workspace) = auth::login(&mut api, &state.vault, &device, &username, &password)
        .await
        .map_err(|e| auth::describe(&e, Some(&device.id)))?;
    drop(api);
    let view = SessionView { user, workspace };
    signed_in(&app, &view);
    Ok(view)
}

#[tauri::command]
async fn logout(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    sign_out_locally(&app, None);
    let mut api = state.api.lock().await;
    auth::logout(&mut api, &state.vault).await;
    Ok(())
}

/// The UI's content area, in the shell's CSS pixels, and the shell's devicePixelRatio; pages
/// are placed there. CSS pixels equal window units only at 100% zoom: Windows' "Make text
/// bigger" setting zooms the shell, so they are converted with the window's own scale.
#[tauri::command]
fn set_page_bounds(app: AppHandle, state: State<'_, AppState>, x: f64, y: f64, width: f64, height: f64, ratio: Option<f64>) {
    let scale = app.get_window("main").and_then(|w| w.scale_factor().ok()).unwrap_or(1.0);
    let zoom = match ratio {
        Some(r) if r.is_finite() && r > 0.0 && scale > 0.0 => r / scale,
        _ => 1.0,
    };
    // Rounding noise (1.0000001) must not move the page by a pixel.
    let zoom = if (zoom - 1.0).abs() < 0.01 { 1.0 } else { zoom };
    state.pages.lock().unwrap().bounds = Some((x * zoom, y * zoom, width * zoom, height * zoom));
    apply_layout(&app);
}

/// Hides every page (Home or another shell screen); tabs stay as they are.
#[tauri::command]
fn show_home(app: AppHandle, state: State<'_, AppState>) {
    state.pages.lock().unwrap().tabs.hide();
    apply_layout(&app);
    emit_pages(&app);
}

/// Shows an X profile (`kind` "x") or a Discord account (`kind` "discord", id 0 = default)
/// of the signed-in user, or of `owner` when an admin or manager opened that person's
/// workspace: its last used tab, or a new tab at its home page. Each owner's profiles keep
/// their own sign-in, as in 1.3.14.
///
/// Switching from an X post or X profile page to an X profile that has no tab yet opens
/// that profile on the same post or profile page instead of its home page, so an agent can
/// carry on from the same post with the next ID. A profile that already has tabs shows them
/// as they were (nothing reloads).
#[tauri::command]
async fn open_profile(app: AppHandle, state: State<'_, AppState>, kind: String, id: i64, owner: Option<i64>) -> Result<(), String> {
    let owner = check_profile(&state, &kind, id, owner)?;
    let role = state.session.lock().unwrap().current.as_ref().map(|c| c.user.role.clone()).unwrap_or_default();
    let key = profile_key(&kind, owner, id);
    let changes = {
        let mut p = state.pages.lock().unwrap();
        let has_tabs = p.tabs.all().iter().any(|t| t.key == key);
        if !p.tabs.all().iter().any(|t| t.key == key && t.live()) {
            check_x_limit(&role, &p.tabs, &key, &kind)?;
        }
        let carried = if has_tabs { None } else { p.tabs.active().and_then(|t| carry_over_url(t, &kind)) };
        match carried {
            Some(url) => p.tabs.open(&key, &kind, id, owner, &url).1,
            None => p.tabs.open_profile(&key, &kind, id, owner, home_url(&kind)).1,
        }
    };
    apply(&app, changes)
}

/// Opens the page shown now in another profile of the same site, in a new tab of that
/// profile (its other tabs stay as they are). For following from one post with several IDs.
#[tauri::command]
async fn open_in_profile(app: AppHandle, state: State<'_, AppState>, kind: String, id: i64, owner: Option<i64>) -> Result<(), String> {
    let owner = check_profile(&state, &kind, id, owner)?;
    let role = state.session.lock().unwrap().current.as_ref().map(|c| c.user.role.clone()).unwrap_or_default();
    let key = profile_key(&kind, owner, id);
    let changes = {
        let mut p = state.pages.lock().unwrap();
        let active = p.tabs.active().cloned().ok_or("No page is open")?;
        if active.kind != kind {
            return Err("Pick an ID of the same site".into());
        }
        if active.key == key {
            return Ok(());
        }
        check_x_limit(&role, &p.tabs, &key, &kind)?;
        p.tabs.open(&key, &kind, id, owner, &active.url).1
    };
    apply(&app, changes)
}

/// The X post or X profile address to carry over when switching to another X profile, or
/// None (another site, X's home, search, settings and other X pages).
fn carry_over_url(active: &Tab, kind: &str) -> Option<String> {
    if active.kind != "x" || kind != "x" {
        return None;
    }
    artika_tabs::x_page_to_carry(&active.url)
}

/// The profile may be opened by the signed-in user: their own, or one in a workspace they
/// opened (admins and managers). Returns the owner.
/// Team Leaders (and assistant team leaders) may have at most this many X IDs open at once.
const TEAM_LEAD_MAX_X_IDS: usize = 8;

/// Refuses a Team Leader's 9th open X ID. `key` is the ID about to get a tab.
fn check_x_limit(role: &str, tabs: &Tabs, key: &str, kind: &str) -> Result<(), String> {
    if kind != "x" {
        return Ok(());
    }
    if !matches!(role, "team_lead" | "assistant_team_lead") {
        return Ok(());
    }
    let open: std::collections::HashSet<&str> = tabs.all().iter().filter(|t| t.kind == "x" && t.live()).map(|t| t.key.as_str()).collect();
    if open.contains(key) || open.len() < TEAM_LEAD_MAX_X_IDS {
        return Ok(());
    }
    Err(format!("Team Leaders can have at most {TEAM_LEAD_MAX_X_IDS} X IDs loaded at a time. Close the tabs of one X ID first (the × on each of its tabs)."))
}

fn check_profile(state: &State<'_, AppState>, kind: &str, id: i64, owner: Option<i64>) -> Result<i64, String> {
    let (owner, allowed) = {
        let s = state.session.lock().unwrap();
        let view = s.current.as_ref().ok_or("Not signed in")?;
        let owner = owner.unwrap_or(view.user.id);
        // Reserve Accounts: an admin opens a reserve X ID on this PC (to sign in before
        // moving it); its sign-in is kept in the reserve's own profile store.
        if owner == transfer::RESERVE_OWNER {
            let admin = matches!(view.user.role.as_str(), "admin" | "super_admin");
            return if admin && kind == "x" { Ok(owner) } else { Err("Only an admin can open a reserve ID".into()) };
        }
        let workspace = if owner == view.user.id { Some(&view.workspace) } else { s.viewed.get(&owner) };
        let allowed = workspace.is_some_and(|w| match kind {
            "x" => w.profiles.iter().any(|p| p.id == id),
            "discord" => id == 0 || w.discord_accounts.iter().any(|a| a.id == id),
            _ => false,
        });
        (owner, allowed)
    };
    if !allowed {
        return Err("This profile is not assigned to this workspace".into());
    }
    Ok(owner)
}

/// Ctrl+Shift+T (or the button next to the tabs).
#[tauri::command]
async fn reopen_tab(app: AppHandle) -> Result<(), String> {
    reopen_closed_tab(&app)
}

#[tauri::command]
async fn show_tab(app: AppHandle, state: State<'_, AppState>, id: u64) -> Result<(), String> {
    let role = state.session.lock().unwrap().current.as_ref().map(|c| c.user.role.clone()).unwrap_or_default();
    let changes = {
        let mut p = state.pages.lock().unwrap();
        if let Some(tab) = p.tabs.get(id).filter(|t| !t.live()).map(|t| (t.key.clone(), t.kind.clone())) {
            check_x_limit(&role, &p.tabs, &tab.0, &tab.1)?;
        }
        p.tabs.show(id)
    };
    apply(&app, changes)
}

#[tauri::command]
async fn close_tab(app: AppHandle, state: State<'_, AppState>, id: u64) -> Result<(), String> {
    let changes = state.pages.lock().unwrap().tabs.close(id);
    apply(&app, changes)
}

/// A tab dragged in the tab strip: placed before (or after) another tab of its profile.
#[tauri::command]
async fn move_tab(app: AppHandle, state: State<'_, AppState>, id: u64, target: u64, after: bool) -> Result<(), String> {
    let moved = state.pages.lock().unwrap().tabs.move_tab(id, target, after);
    if moved {
        emit_pages(&app);
        save_tabs(&app, false);
    }
    Ok(())
}

/// A new tab in the shown tab's profile, at `url` or the profile's home page.
#[tauri::command]
async fn new_tab(app: AppHandle, url: Option<String>) -> Result<(), String> {
    let url = url.map(|u| address_to_url(&u)).transpose()?;
    new_tab_in_active(&app, url.as_ref().map(|u| u.as_str()))
}

/// Ctrl+Tab / Ctrl+Shift+Tab within the shown tab's profile.
#[tauri::command]
async fn cycle_tab(app: AppHandle, state: State<'_, AppState>, forward: bool) -> Result<(), String> {
    let changes = {
        let mut p = state.pages.lock().unwrap();
        match p.tabs.cycle(forward) {
            Some(id) => p.tabs.show(id),
            None => return Ok(()),
        }
    };
    apply(&app, changes)
}

/// What was typed in the address bar: a web address (https added when missing).
fn address_to_url(text: &str) -> Result<Url, String> {
    let text = text.trim();
    let candidate = if text.contains("://") { text.to_string() } else { format!("https://{text}") };
    Url::parse(&candidate)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some_and(|h| h.contains('.')))
        .ok_or_else(|| "Type a web address, like x.com/home".to_string())
}

/// Loads an address in the shown tab. The account guard still applies.
#[tauri::command]
fn navigate(app: AppHandle, state: State<'_, AppState>, address: String) -> Result<(), String> {
    let url = address_to_url(&address)?;
    let label = state.pages.lock().unwrap().tabs.active().and_then(|t| t.label.clone()).ok_or("No page is open")?;
    pages::navigate(&app, &label, &url);
    pages::focus(&app, &label);
    Ok(())
}

/// back / forward / reload for the shown tab.
#[tauri::command]
fn page_action(app: AppHandle, state: State<'_, AppState>, action: String) -> Result<(), String> {
    let (label, back, forward) = {
        let p = state.pages.lock().unwrap();
        let tab = p.tabs.active().ok_or("No page is open")?;
        (tab.label.clone().ok_or("No page is open")?, tab.back_url().map(str::to_string), tab.forward_url().map(str::to_string))
    };
    let js = match action.as_str() {
        "back" => step_js("Back", back.as_deref()),
        "forward" => step_js("Forward", forward.as_deref()),
        "reload" => "location.reload()".into(),
        // X's Chat, inside the page (no reload): X's own link when it is on screen, else
        // the same in-page navigation X's router does.
        "chat" => X_CHAT_JS.into(),
        "image-pick" => IMAGE_PICK_JS.into(),
        _ => return Err("Unknown action".into()),
    };
    pages::eval(&app, &label, &js);
    Ok(())
}

/// Back or Forward in a page: the page's own history when it has a step that way, else the
/// tab's own trail (after the page reloaded or was suspended its history is empty). Never
/// to X's Home page unless that is where the tab really was.
fn step_js(way: &str, trail_url: Option<&str>) -> String {
    let (can, step) = if way == "Back" { ("canGoBack", "history.back()") } else { ("canGoForward", "history.forward()") };
    let target = serde_json::to_string(&trail_url).unwrap_or_else(|_| "null".into());
    format!("(() => {{ const t = {target}; if (window.navigation && navigation.{can} === false) {{ if (t && t !== location.href) location.href = t; }} else {step}; }})()")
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

// Linux display settings, set before GTK starts. On a Wayland desktop (Zorin 18's default)
// Super ARTIKA runs through XWayland, the setup its page layering is tested on, unless
// ARTIKA_NATIVE_WAYLAND=1. WebKit's DMA-BUF renderer is off: on older Intel graphics it can
// leave the window blank. Anything already set by the user wins.
#[cfg(target_os = "linux")]
fn linux_display_defaults() {
    use std::env;
    let set = |key: &str| env::var_os(key).is_some_and(|v| !v.is_empty());
    if set("WAYLAND_DISPLAY") && set("DISPLAY") && !set("GDK_BACKEND") && env::var("ARTIKA_NATIVE_WAYLAND").as_deref() != Ok("1") {
        env::set_var("GDK_BACKEND", "x11");
    }
    if !set("WEBKIT_DISABLE_DMABUF_RENDERER") {
        env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    linux_display_defaults();
    let api = Client::new(&auth::server_url()).expect("valid ARTIKA server address");
    let mut context = tauri::generate_context!();
    updates::configure(&mut context);
    tauri::Builder::default()
        // One Super ARTIKA per user: a second start (e.g. ARTIKA 1.3.15 forwarding its
        // icon) brings the open window forward instead.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .manage(updates::Pending::default())
        .setup(move |app| {
            let vault = Vault::open(data_dir(app.handle()).join("vault"))?;
            // ARTIKA 1.3.15 may have left this PC's identity and sign-ins for us.
            if let Some(message) = handover::import_on_start(app.handle(), &vault) {
                eprintln!("{message}");
            }
            app.manage(AppState { api: tokio::sync::Mutex::new(api), vault, session: Mutex::new(Session::default()), pages: Mutex::new(Pages::default()), inbox: Mutex::new(notify::Inbox::default()) });

            let window = WindowBuilder::new(app, "main").title("Super ARTIKA").inner_size(1280.0, 800.0).min_inner_size(900.0, 600.0).maximized(true).build()?;
            // The shell handles no dropped files. Without this, Windows' file drop handling
            // takes every drag in the shell and dragging a tab in the tab strip does nothing.
            #[allow(unused_mut)]
            let mut shell = WebviewBuilder::new("shell", WebviewUrl::App("index.html".into())).disable_drag_drop_handler();
            #[cfg(windows)]
            {
                // Same WebView2 user-data folder as the pages: one shared browser process.
                shell = shell.data_directory(pages::shared_user_data(app.handle()));
            }
            #[allow(unused_variables)]
            let shell = window.add_child(shell, LogicalPosition::new(0.0, 0.0), LogicalSize::new(1280.0, 800.0))?;
            #[cfg(not(windows))]
            pages::prepare_shell(&shell);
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
                WindowEvent::CloseRequested { api, .. } => {
                    save_tabs(&handle, true);
                    // With the tray icon, closing the window keeps ARTIKA running: X and
                    // Discord notifications keep coming as Windows notifications.
                    if tray::keeps_running() {
                        api.prevent_close();
                        tray::hide_main(&handle);
                    }
                }
                _ => {}
            });
            tray::create(app.handle());
            start_maintenance_check(app.handle().clone());
            notify::start(app.handle().clone());
            follows::start(app.handle().clone());
            transfer::start(app.handle().clone());
            upkeep::start(app.handle().clone());
            #[cfg(windows)]
            apps::start(app.handle().clone());
            handover::start(app.handle().clone());
            idmanager::register_shortcut(app.handle());
            updates::start(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            startup,
            login,
            logout,
            set_page_bounds,
            show_home,
            open_profile,
            show_tab,
            close_tab,
            reopen_tab,
            open_in_profile,
            move_tab,
            new_tab,
            cycle_tab,
            navigate,
            page_action,
            restore_closed_tabs,
            save_export,
            image_search_upload,
            zoom_page,
            notify::inbox,
            notify::inbox_read,
            notify::inbox_dismiss,
            notify::inbox_clear,
            transfer::send_session,
            upkeep::run_booster,
            updates::update_ready,
            updates::install_update,
            idmanager::toggle_id_manager,
            idmanager::focus_main,
            idmanager::current_view,
            idmanager::close_profile,
            idmanager::pages_view,
            logins::list_saved_logins,
            logins::reveal_saved_login,
            logins::save_login,
            logins::forget_login,
            logins::accounts,
            logins::account_history,
            logins::save_account,
            logins::reveal_account,
            upkeep::report_activity,
            transfer::send_all_sessions,
            transfer::move_profile,
            team::team_users,
            team::admin_data,
            team::user_workspace,
            team::search_index,
            team::user_action,
            team::admin_action,
            follows::follow_counts,
            follows::follow_report,
            tray::desktop_notify
        ])
        .run(context)
        .expect("error while running Super ARTIKA");
}
