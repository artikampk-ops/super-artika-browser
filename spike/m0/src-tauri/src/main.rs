//! Super ARTIKA Browser — M0 feasibility spike. Throwaway code: it exists to answer
//! "can Tauri (WebView2 on Windows, WebKitGTK on Linux) run X and Discord on our old PCs,
//! with isolated profiles, a live-page budget and the account guard, using less memory?"
//! See docs/M0-CHECKLIST.md.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autotest;
mod memory;
mod policy;
mod xbadge;

use serde::Serialize;
use std::collections::HashMap;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::webview::{Cookie, WebviewBuilder};
use tauri::window::WindowBuilder;
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, State, WebviewUrl, WindowEvent};
use url::Url;

const INJECT: &str = include_str!("inject.js");
const SHELL_HEIGHT: f64 = 112.0;
const SAFARI_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Safari/605.1.15";
const CHROME_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36";

struct ProfileDef {
    key: &'static str,
    label: &'static str,
    home: &'static str,
}

/// Ten profiles, matching the "10 profiles assigned" measurement in the checklist.
const PROFILES: &[ProfileDef] = &[
    ProfileDef { key: "x-1", label: "X 1", home: "https://x.com/home" },
    ProfileDef { key: "x-2", label: "X 2", home: "https://x.com/home" },
    ProfileDef { key: "x-3", label: "X 3", home: "https://x.com/home" },
    ProfileDef { key: "x-4", label: "X 4", home: "https://x.com/home" },
    ProfileDef { key: "x-5", label: "X 5", home: "https://x.com/home" },
    ProfileDef { key: "x-6", label: "X 6", home: "https://x.com/home" },
    ProfileDef { key: "x-7", label: "X 7", home: "https://x.com/home" },
    ProfileDef { key: "x-8", label: "X 8", home: "https://x.com/home" },
    ProfileDef { key: "discord-1", label: "Discord 1", home: "https://discord.com/channels/@me" },
    ProfileDef { key: "discord-2", label: "Discord 2", home: "https://discord.com/channels/@me" },
];

fn profile(key: &str) -> Option<&'static ProfileDef> {
    PROFILES.iter().find(|p| p.key == key)
}

struct Live {
    key: String,
    label: String,
}

struct Inner {
    /// Live (loaded) profiles, least recently used first.
    live: Vec<Live>,
    active: Option<String>,
    budget: usize,
    ua_mode: String,
    counter: u64,
    shell_expanded: bool,
    /// x.com cookies captured when a profile is suspended, for the background badge poll.
    cookie_cache: HashMap<String, Vec<(String, String)>>,
}

struct Spike {
    inner: Mutex<Inner>,
    sys: Mutex<sysinfo::System>,
}

#[derive(Clone, Serialize)]
struct ProfileState {
    key: String,
    label: String,
    state: &'static str,
    active: bool,
    cached_cookies: bool,
}

#[derive(Clone, Serialize)]
struct SpikeEvent {
    kind: String,
    profile: Option<String>,
    detail: serde_json::Value,
}

/// Every event, kept for the automatic test report.
pub(crate) static EVENTS: Mutex<Vec<(String, Option<String>, serde_json::Value)>> = Mutex::new(Vec::new());

fn emit(app: &AppHandle, kind: &str, profile: Option<&str>, detail: serde_json::Value) {
    if let Ok(mut events) = EVENTS.lock() {
        if events.len() < 5000 {
            events.push((kind.to_string(), profile.map(String::from), detail.clone()));
        }
    }
    let _ = app.emit(
        "m0-event",
        SpikeEvent { kind: kind.into(), profile: profile.map(Into::into), detail },
    );
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn data_dir(app: &AppHandle) -> PathBuf {
    app.path().app_local_data_dir().unwrap_or_else(|_| std::env::temp_dir().join("super-artika-m0"))
}

fn user_agent_for(mode: &str) -> Option<&'static str> {
    match mode {
        "safari" => Some(SAFARI_UA),
        "chrome" => Some(CHROME_UA),
        _ => None,
    }
}

/// Places the shell band and the active site page; hides every other site page.
fn relayout(app: &AppHandle) {
    let Some(window) = app.get_window("main") else { return };
    let (Ok(physical), Ok(scale)) = (window.inner_size(), window.scale_factor()) else { return };
    let size = physical.to_logical::<f64>(scale);
    let state = app.state::<Spike>();
    let (active_label, expanded) = {
        let g = state.inner.lock().unwrap();
        let active = g
            .active
            .as_ref()
            .and_then(|k| g.live.iter().find(|l| &l.key == k))
            .map(|l| l.label.clone());
        (active, g.shell_expanded)
    };
    let shell_h = if expanded { size.height } else { SHELL_HEIGHT };
    if let Some(shell) = app.get_webview("shell") {
        let _ = shell.set_position(LogicalPosition::new(0.0, 0.0));
        let _ = shell.set_size(LogicalSize::new(size.width, shell_h));
    }
    for (label, webview) in app.webviews() {
        if !label.starts_with("p-") {
            continue;
        }
        if !expanded && Some(&label) == active_label.as_ref() {
            let _ = webview.set_position(LogicalPosition::new(0.0, SHELL_HEIGHT));
            let _ = webview.set_size(LogicalSize::new(size.width, (size.height - SHELL_HEIGHT).max(100.0)));
            let _ = webview.show();
        } else {
            let _ = webview.hide();
        }
    }
}

fn x_cookie_pairs(webview: &tauri::Webview) -> Vec<(String, String)> {
    let url = Url::parse("https://x.com/").unwrap();
    webview
        .cookies_for_url(url)
        .unwrap_or_default()
        .into_iter()
        .map(|c| (c.name().to_string(), c.value().to_string()))
        .collect()
}

/// Closes a live page. Its cookies and storage stay in its data directory.
fn suspend_label(app: &AppHandle, key: &str, label: &str) {
    if let Some(webview) = app.get_webview(label) {
        if key.starts_with("x-") {
            let cookies = x_cookie_pairs(&webview);
            if cookies.iter().any(|(n, _)| n == "auth_token") {
                app.state::<Spike>().inner.lock().unwrap().cookie_cache.insert(key.to_string(), cookies);
            }
        }
        let _ = webview.close();
    }
    emit(app, "suspended", Some(key), serde_json::json!({ "label": label }));
}

#[tauri::command]
fn profiles(state: State<'_, Spike>) -> Vec<ProfileState> {
    let g = state.inner.lock().unwrap();
    PROFILES
        .iter()
        .map(|p| ProfileState {
            key: p.key.into(),
            label: p.label.into(),
            state: if g.live.iter().any(|l| l.key == p.key) { "live" } else { "suspended" },
            active: g.active.as_deref() == Some(p.key),
            cached_cookies: g.cookie_cache.contains_key(p.key),
        })
        .collect()
}

#[tauri::command]
async fn open_profile(app: AppHandle, key: String) -> Result<(), String> {
    open_profile_now(&app, &key)
}

/// Opens (or shows) a profile's page. Must not be called on the main thread.
pub(crate) fn open_profile_now(app: &AppHandle, key: &str) -> Result<(), String> {
    let app = app.clone();
    let key = key.to_string();
    let state = app.state::<Spike>();
    let def = profile(&key).ok_or("unknown profile")?;
    let (to_close, create_label, ua_mode) = {
        let mut g = state.inner.lock().unwrap();
        g.shell_expanded = false;
        g.active = Some(key.clone());
        if let Some(pos) = g.live.iter().position(|l| l.key == key) {
            let live = g.live.remove(pos);
            g.live.push(live);
            (Vec::new(), None, g.ua_mode.clone())
        } else {
            let mut closing = Vec::new();
            while g.live.len() >= g.budget.max(1) {
                let old = g.live.remove(0);
                closing.push((old.key, old.label));
            }
            g.counter += 1;
            let label = format!("p-{}-{}", key, g.counter);
            g.live.push(Live { key: key.clone(), label: label.clone() });
            (closing, Some(label), g.ua_mode.clone())
        }
    };
    for (old_key, old_label) in to_close {
        suspend_label(&app, &old_key, &old_label);
    }
    if let Some(label) = create_label {
        let window = app.get_window("main").ok_or("no main window")?;
        let dir = data_dir(&app).join("profiles").join(&key);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let nav_app = app.clone();
        let nav_key = key.clone();
        let nav_label = label.clone();
        let home: Url = def.home.parse().map_err(|e: url::ParseError| e.to_string())?;
        let mut builder = WebviewBuilder::new(&label, WebviewUrl::External(home))
            .data_directory(dir)
            .initialization_script(INJECT)
            .on_navigation(move |url| {
                if policy::is_restricted_url(url) {
                    emit(&nav_app, "blocked-navigation", Some(nav_key.as_str()), serde_json::json!({ "url": url.as_str() }));
                    let fallback: Url = policy::fallback_for(url).parse().unwrap();
                    let redirect_app = nav_app.clone();
                    let redirect_label = nav_label.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(50));
                        if let Some(wv) = redirect_app.get_webview(&redirect_label) {
                            let _ = wv.navigate(fallback);
                        }
                    });
                    return false;
                }
                true
            });
        if let Some(ua) = user_agent_for(&ua_mode) {
            builder = builder.user_agent(ua);
        }
        let started = std::time::Instant::now();
        window
            .add_child(builder, LogicalPosition::new(0.0, SHELL_HEIGHT), LogicalSize::new(800.0, 600.0))
            .map_err(|e| e.to_string())?;
        emit(&app, "created", Some(key.as_str()), serde_json::json!({ "label": label, "ms": started.elapsed().as_millis(), "ua": ua_mode }));
    }
    relayout(&app);
    Ok(())
}

#[tauri::command]
async fn suspend_profile(app: AppHandle, state: State<'_, Spike>, key: String) -> Result<(), String> {
    let label = {
        let mut g = state.inner.lock().unwrap();
        let pos = g.live.iter().position(|l| l.key == key).ok_or("profile is not live")?;
        if g.active.as_deref() == Some(key.as_str()) {
            g.active = None;
        }
        g.live.remove(pos).label
    };
    suspend_label(&app, &key, &label);
    relayout(&app);
    Ok(())
}

#[tauri::command]
async fn suspend_all(app: AppHandle) -> Result<(), String> {
    suspend_all_now(&app);
    Ok(())
}

pub(crate) fn suspend_all_now(app: &AppHandle) {
    let all: Vec<Live> = {
        let state = app.state::<Spike>();
        let mut g = state.inner.lock().unwrap();
        g.active = None;
        g.live.drain(..).collect()
    };
    for live in all {
        suspend_label(app, &live.key, &live.label);
    }
    relayout(app);
}

/// (key, webview label) of every live page, least recently used first.
pub(crate) fn live_pages(app: &AppHandle) -> Vec<(String, String)> {
    let state = app.state::<Spike>();
    let g = state.inner.lock().unwrap();
    g.live.iter().map(|l| (l.key.clone(), l.label.clone())).collect()
}

#[tauri::command]
async fn set_budget(app: AppHandle, state: State<'_, Spike>, budget: usize) -> Result<(), String> {
    let closing: Vec<Live> = {
        let mut g = state.inner.lock().unwrap();
        g.budget = budget.clamp(1, 10);
        let mut closing = Vec::new();
        while g.live.len() > g.budget {
            let old = g.live.remove(0);
            if g.active.as_deref() == Some(old.key.as_str()) {
                g.active = None;
            }
            closing.push(old);
        }
        closing
    };
    for live in closing {
        suspend_label(&app, &live.key, &live.label);
    }
    relayout(&app);
    Ok(())
}

/// Changing the user agent needs new webviews, so every live page is suspended.
#[tauri::command]
async fn set_ua_mode(app: AppHandle, state: State<'_, Spike>, mode: String) -> Result<(), String> {
    state.inner.lock().unwrap().ua_mode = mode;
    suspend_all_now(&app);
    Ok(())
}

#[tauri::command]
fn set_shell_expanded(app: AppHandle, state: State<'_, Spike>, expanded: bool) {
    state.inner.lock().unwrap().shell_expanded = expanded;
    relayout(&app);
}

fn active_webview(app: &AppHandle) -> Result<(String, tauri::Webview), String> {
    let state = app.state::<Spike>();
    let g = state.inner.lock().unwrap();
    let key = g.active.clone().ok_or("no active profile")?;
    let label = g.live.iter().find(|l| l.key == key).map(|l| l.label.clone()).ok_or("active profile not live")?;
    drop(g);
    let webview = app.get_webview(&label).ok_or("webview gone")?;
    Ok((key, webview))
}

#[tauri::command]
async fn navigate_active(app: AppHandle, url: String) -> Result<(), String> {
    let (_, webview) = active_webview(&app)?;
    let url = if url.contains("://") { url } else { format!("https://{url}") };
    webview.navigate(url.parse().map_err(|e: url::ParseError| e.to_string())?).map_err(|e| e.to_string())
}

#[tauri::command]
async fn reload_active(app: AppHandle) -> Result<(), String> {
    let (_, webview) = active_webview(&app)?;
    webview.reload().map_err(|e| e.to_string())
}

/// Reads the active profile's cookie names (never values), then writes and re-reads a
/// probe cookie. Proves per-profile cookie access, needed for session transfer and hand-over.
#[tauri::command]
async fn cookie_probe(app: AppHandle) -> Result<serde_json::Value, String> {
    let (key, webview) = active_webview(&app)?;
    let site = if key.starts_with("x-") { "https://x.com/" } else { "https://discord.com/" };
    let domain = if key.starts_with("x-") { ".x.com" } else { ".discord.com" };
    let url = Url::parse(site).unwrap();
    let before: Vec<String> = webview
        .cookies_for_url(url.clone())
        .map_err(|e| e.to_string())?
        .iter()
        .map(|c| c.name().to_string())
        .collect();
    let mut probe = Cookie::new("artika_m0_probe", now_secs().to_string());
    probe.set_domain(domain);
    probe.set_path("/");
    probe.set_secure(true);
    let set_result = webview.set_cookie(probe).map_err(|e| e.to_string());
    let after = webview.cookies_for_url(url).map_err(|e| e.to_string())?;
    let probe_seen = after.iter().any(|c| c.name() == "artika_m0_probe");
    let all_count = webview.cookies().map(|c| c.len()).unwrap_or(0);
    let result = serde_json::json!({
        "profile": key,
        "cookie_names": before,
        "all_cookies_in_profile": all_count,
        "set_cookie": set_result.err().unwrap_or_else(|| "ok".into()),
        "probe_read_back": probe_seen,
    });
    emit(&app, "cookie-probe", Some(key.as_str()), result.clone());
    Ok(result)
}

/// Polls X's unread counts for a profile using only its cookies (no page needed).
#[tauri::command]
async fn badge_probe(app: AppHandle, state: State<'_, Spike>, key: String) -> Result<serde_json::Value, String> {
    let live_label = {
        let g = state.inner.lock().unwrap();
        g.live.iter().find(|l| l.key == key).map(|l| l.label.clone())
    };
    let cookies = match live_label.and_then(|l| app.get_webview(&l)) {
        Some(webview) => x_cookie_pairs(&webview),
        None => state.inner.lock().unwrap().cookie_cache.get(&key).cloned().unwrap_or_default(),
    };
    let ua = user_agent_for(&state.inner.lock().unwrap().ua_mode).unwrap_or(CHROME_UA);
    let result = match xbadge::poll(&cookies, ua).await {
        Ok(r) => serde_json::to_value(r).unwrap(),
        Err(e) => serde_json::json!({ "ok": false, "error": e }),
    };
    emit(&app, "badge-probe", Some(key.as_str()), result.clone());
    Ok(result)
}

#[tauri::command]
fn memory_now(state: State<'_, Spike>) -> memory::Sample {
    memory::sample(&mut state.sys.lock().unwrap())
}

#[tauri::command]
fn measurements_path(app: AppHandle) -> String {
    data_dir(&app).join("m0-measurements.csv").display().to_string()
}

#[tauri::command]
fn engine_info() -> serde_json::Value {
    serde_json::json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "engine": if cfg!(windows) { "WebView2" } else if cfg!(target_os = "linux") { "WebKitGTK" } else { "other" },
        "dmabuf_disabled": std::env::var("WEBKIT_DISABLE_DMABUF_RENDERER").ok(),
        "compositing_disabled": std::env::var("WEBKIT_DISABLE_COMPOSITING_MODE").ok(),
    })
}

/// Every 4 s: collect what the injected script recorded in each live page.
fn start_page_drain(app: AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(4));
        let lives: Vec<(String, String)> = {
            let state = app.state::<Spike>();
            let g = state.inner.lock().unwrap();
            g.live.iter().map(|l| (l.key.clone(), l.label.clone())).collect()
        };
        for (key, label) in lives {
            let Some(webview) = app.get_webview(&label) else { continue };
            let cb_app = app.clone();
            let _ = webview.eval_with_callback(
                "(window.__artikaM0 ? window.__artikaM0.drain() : [{type:'not-injected', href: location.href}])",
                move |raw| {
                    let mut value: serde_json::Value = serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null);
                    if let serde_json::Value::String(inner) = &value {
                        value = serde_json::from_str(inner).unwrap_or(serde_json::Value::Null);
                    }
                    if let serde_json::Value::Array(items) = value {
                        for item in items {
                            let kind = item.get("type").and_then(|t| t.as_str()).unwrap_or("page").to_string();
                            emit(&cb_app, &format!("page:{kind}"), Some(key.as_str()), item);
                        }
                    }
                },
            );
        }
    });
}

/// Every 10 s: append the process-tree memory to m0-measurements.csv.
fn start_memory_log(app: AppHandle) {
    std::thread::spawn(move || {
        let path = data_dir(&app).join("m0-measurements.csv");
        let _ = std::fs::create_dir_all(path.parent().unwrap());
        let new_file = !path.exists();
        let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) else { return };
        if new_file {
            let _ = writeln!(file, "unix_time,os,ua_mode,budget,live_count,live_profiles,app_tree_rss_mb,app_processes,system_available_mb,system_total_mb");
        }
        loop {
            std::thread::sleep(Duration::from_secs(10));
            let state = app.state::<Spike>();
            let sample = memory::sample(&mut state.sys.lock().unwrap());
            let (ua, budget, live) = {
                let g = state.inner.lock().unwrap();
                (g.ua_mode.clone(), g.budget, g.live.iter().map(|l| l.key.clone()).collect::<Vec<_>>())
            };
            let _ = writeln!(
                file,
                "{},{},{},{},{},{},{:.1},{},{:.0},{:.0}",
                now_secs(),
                std::env::consts::OS,
                ua,
                budget,
                live.len(),
                live.join(" "),
                sample.total_rss_mb,
                sample.processes,
                sample.system_available_mb,
                sample.system_total_mb
            );
            emit(&app, "memory", None, serde_json::to_value(&sample).unwrap());
        }
    });
}

/// Every 60 s: badge-poll suspended X profiles from their cached cookies.
fn start_background_badges(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let jobs: Vec<(String, Vec<(String, String)>, &'static str)> = {
                let state = app.state::<Spike>();
                let g = state.inner.lock().unwrap();
                let ua = user_agent_for(&g.ua_mode).unwrap_or(CHROME_UA);
                g.cookie_cache
                    .iter()
                    .filter(|(k, _)| !g.live.iter().any(|l| &l.key == *k))
                    .map(|(k, c)| (k.clone(), c.clone(), ua))
                    .collect()
            };
            for (key, cookies, ua) in jobs {
                let detail = match xbadge::poll(&cookies, ua).await {
                    Ok(r) => serde_json::to_value(r).unwrap(),
                    Err(e) => serde_json::json!({ "ok": false, "error": e }),
                };
                emit(&app, "background-badge", Some(key.as_str()), detail);
            }
        }
    });
}

fn main() {
    tauri::Builder::default()
        .manage(Spike {
            inner: Mutex::new(Inner {
                live: Vec::new(),
                active: None,
                budget: std::env::var("M0_BUDGET").ok().and_then(|v| v.parse().ok()).unwrap_or(3),
                ua_mode: std::env::var("M0_UA").unwrap_or_else(|_| "default".into()),
                counter: 0,
                shell_expanded: false,
                cookie_cache: HashMap::new(),
            }),
            sys: Mutex::new(sysinfo::System::new()),
        })
        .invoke_handler(tauri::generate_handler![
            profiles,
            open_profile,
            suspend_profile,
            suspend_all,
            set_budget,
            set_ua_mode,
            set_shell_expanded,
            navigate_active,
            reload_active,
            cookie_probe,
            badge_probe,
            memory_now,
            measurements_path,
            engine_info
        ])
        .setup(|app| {
            let window = WindowBuilder::new(app, "main")
                .title("Super ARTIKA — M0 spike")
                .inner_size(1280.0, 800.0)
                .maximized(true)
                .build()?;
            window.add_child(
                WebviewBuilder::new("shell", WebviewUrl::App("index.html".into())),
                LogicalPosition::new(0.0, 0.0),
                LogicalSize::new(1280.0, SHELL_HEIGHT),
            )?;
            let handle = app.handle().clone();
            window.on_window_event(move |event| {
                if let WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } = event {
                    relayout(&handle);
                }
            });
            relayout(app.handle());
            start_page_drain(app.handle().clone());
            start_memory_log(app.handle().clone());
            start_background_badges(app.handle().clone());
            if autotest::enabled() {
                autotest::run(app.handle().clone());
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Super ARTIKA M0");
}
