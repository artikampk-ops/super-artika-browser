//! Keeping old PCs running well, as 1.3.14 did:
//! - Booster: sign out, then clear caches and every cookie that is not an X or Discord
//!   sign-in, in every profile on this PC. The IDs stay signed in.
//! - Idle logout: ARTIKA_IDLE_LOGOUT_MINUTES (unset or 0 = off) signs the user out after
//!   that long without input in the app or its pages.
//! - Storage limit: at start, if the data folder is over 2 GiB, cache folders are removed,
//!   the least recently used first, until it is under 90%. Sign-ins and site storage are
//!   never touched.
//! - Low memory: when less than 15% of RAM is free, fewer tabs stay loaded (the others
//!   are suspended and reload when shown); back to normal above 30%.

use crate::{apply, auth, data_dir, pages, AppState, LIVE_PAGE_BUDGET};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

const STORAGE_LIMIT: u64 = 2 * 1024 * 1024 * 1024;
const STORAGE_TARGET: u64 = STORAGE_LIMIT / 10 * 9;
/// Folders browsers rebuild on their own (HTTP, script and graphics caches, offline caches).
const CACHE_FOLDERS: &[&str] = &["Cache", "Code Cache", "GPUCache", "DawnGraphiteCache", "DawnWebGPUCache", "GrShaderCache", "ShaderCache", "WebKitCache", "CacheStorage"];
/// Below this share of free memory one account goes offline (never fewer than
/// MIN_LIVE_ACCOUNTS); above MEMORY_OK the limit goes away again (offline accounts reload
/// only when opened). Unloading pages is what users see as "refreshing", so only when
/// memory is really short.
const LOW_MEMORY: f64 = 0.08;
const MEMORY_OK: f64 = 0.20;
const MIN_LIVE_ACCOUNTS: usize = 2;

static LAST_SHELL_INPUT: AtomicI64 = AtomicI64::new(0);
static BOOSTING: AtomicBool = AtomicBool::new(false);

fn now_ms() -> i64 {
    crate::notify::now_ms()
}

/// Minutes from ARTIKA_IDLE_LOGOUT_MINUTES, or None when idle logout is off.
pub fn idle_minutes() -> Option<u64> {
    std::env::var("ARTIKA_IDLE_LOGOUT_MINUTES").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|m| *m > 0)
}

/// The shell saw keyboard or mouse input (the UI reports at most every few seconds).
#[tauri::command]
pub fn report_activity() {
    LAST_SHELL_INPUT.store(now_ms(), Ordering::Relaxed);
}

// ---------------- Booster ----------------

#[derive(Clone, Serialize)]
pub struct BoostResult {
    pub profiles: usize,
    pub failed: usize,
    pub cookies_removed: usize,
}

fn profile_dirs(app: &AppHandle) -> Vec<(String, PathBuf)> {
    let root = data_dir(app).join("profiles");
    std::fs::read_dir(root)
        .map(|entries| entries.flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().to_str().map(|k| (k.to_string(), e.path()))).collect())
        .unwrap_or_default()
}

fn boost_profile(app: &AppHandle, key: &str, dir: &Path) -> Result<usize, String> {
    if cfg!(windows) {
        // A hidden page of the profile gives access to its store.
        let label = format!("boost-{}", now_ms());
        let spec = pages::PageSpec {
            key: key.to_string(),
            label: label.clone(),
            url: url::Url::parse("about:blank").unwrap(),
            data_dir: dir.to_path_buf(),
            init_script: String::new(),
            events: std::sync::Arc::new(|_| {}),
        };
        pages::create(app, spec, |_| true)?;
        std::thread::sleep(Duration::from_millis(500));
        let result = pages::boost(app, &label, dir);
        pages::close(app, &label);
        result
    } else {
        pages::boost(app, "", dir)
    }
}

/// Signs out, then cleans every profile on this PC. The user signs in again afterwards.
#[tauri::command]
pub async fn run_booster(app: AppHandle) -> Result<BoostResult, String> {
    if BOOSTING.swap(true, Ordering::SeqCst) {
        return Err("Booster is already running.".into());
    }
    let state = app.state::<AppState>();
    if state.session.lock().unwrap().current.is_none() {
        BOOSTING.store(false, Ordering::SeqCst);
        return Err("Sign in first.".into());
    }
    crate::sign_out_locally(&app, None);
    auth::logout(&mut *state.api.lock().await, &state.vault).await;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let worker = app.clone();
    std::thread::spawn(move || {
        // Linux: let the closed pages' network processes stop first.
        std::thread::sleep(Duration::from_secs(if cfg!(windows) { 1 } else { 5 }));
        let mut result = BoostResult { profiles: 0, failed: 0, cookies_removed: 0 };
        for (key, dir) in profile_dirs(&worker) {
            result.profiles += 1;
            match boost_profile(&worker, &key, &dir) {
                Ok(n) => result.cookies_removed += n,
                Err(_) => result.failed += 1,
            }
        }
        let _ = tx.send(result);
    });
    let result = rx.await.map_err(|_| "Booster stopped.".to_string());
    BOOSTING.store(false, Ordering::SeqCst);
    result
}

// ---------------- storage limit ----------------

fn size_of(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return 0 };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if !meta.is_dir() {
        return meta.len();
    }
    std::fs::read_dir(path).map(|entries| entries.flatten().map(|e| size_of(&e.path())).sum()).unwrap_or(0)
}

fn last_used(path: &Path) -> std::time::SystemTime {
    let mut newest = std::fs::metadata(path).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
    if let Ok(entries) = std::fs::read_dir(path) {
        for e in entries.flatten() {
            if let Ok(m) = e.metadata().and_then(|m| m.modified()) {
                newest = newest.max(m);
            }
        }
    }
    newest
}

/// Cache folders anywhere in the data folder (the WebView2 and WebKit stores), depth ≤ 6.
fn cache_units(root: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for e in entries.flatten() {
        let path = e.path();
        if !e.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        if e.file_name().to_str().is_some_and(|n| CACHE_FOLDERS.contains(&n)) {
            out.push(path);
        } else if e.file_name() != "vault" {
            cache_units(&path, depth + 1, out);
        }
    }
}

/// Trims the data folder to the limit; folders in use are skipped (Windows refuses to
/// delete them; on Linux, profiles with a loaded page are skipped).
fn trim_storage(app: &AppHandle) {
    let root = data_dir(app);
    let before = size_of(&root);
    if before <= STORAGE_LIMIT {
        return;
    }
    let open: Vec<String> = app.state::<AppState>().pages.lock().unwrap().tabs.all().iter().filter(|t| t.live()).map(|t| t.key.clone()).collect();
    let mut units = Vec::new();
    cache_units(&root, 0, &mut units);
    let mut units: Vec<(PathBuf, u64, std::time::SystemTime)> = units
        .into_iter()
        .filter(|p| !open.iter().any(|k| p.components().any(|c| c.as_os_str() == k.as_str())))
        .map(|p| {
            let size = size_of(&p);
            let used = last_used(&p);
            (p, size, used)
        })
        .collect();
    units.sort_by_key(|u| u.2);
    let mut total = before;
    for (path, size, _) in units {
        if total <= STORAGE_TARGET {
            break;
        }
        if std::fs::remove_dir_all(&path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
    eprintln!("storage: {} MB → {} MB", before / 1_048_576, total / 1_048_576);
}

// ---------------- memory ----------------

/// The share of RAM that is free (available), 0..1.
fn free_memory_share() -> Option<f64> {
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        unsafe { GlobalMemoryStatusEx(&mut status).ok()? };
        if status.ullTotalPhys == 0 {
            return None;
        }
        Some(status.ullAvailPhys as f64 / status.ullTotalPhys as f64)
    }
    #[cfg(not(windows))]
    {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        let field = |name: &str| text.lines().find(|l| l.starts_with(name)).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse::<f64>().ok());
        let (total, available) = (field("MemTotal:")?, field("MemAvailable:")?);
        (total > 0.0).then(|| available / total)
    }
}

fn adjust_budget(app: &AppHandle) {
    let Some(free) = free_memory_share() else { return };
    let state = app.state::<AppState>();
    let changes = {
        let mut p = state.pages.lock().unwrap();
        let budget = p.tabs.budget();
        let live = p.tabs.live_profiles().len();
        if free < LOW_MEMORY && live > MIN_LIVE_ACCOUNTS {
            // One account offline per check (every minute), least recently used first.
            Some(p.tabs.set_budget(live - 1))
        } else if free > MEMORY_OK && budget < LIVE_PAGE_BUDGET {
            Some(p.tabs.set_budget(LIVE_PAGE_BUDGET))
        } else {
            None
        }
    };
    if let Some(changes) = changes {
        let _ = apply(app, changes);
    }
}

// ---------------- the loop ----------------

const PAGE_INPUT_JS: &str = "(() => { try { return String(window.__artikaSite ? window.__artikaSite.lastInput() : 0); } catch (e) { return '0'; } })()";

pub fn start(app: AppHandle) {
    std::thread::spawn(move || {
        trim_storage(&app);
        let idle = idle_minutes().map(|m| m as i64 * 60_000);
        let mut last_memory_check = Instant::now();
        let mut signed_in_at: Option<i64> = None;
        loop {
            std::thread::sleep(Duration::from_secs(4));
            let state = app.state::<AppState>();
            let signed_in = state.session.lock().unwrap().current.is_some();
            if !signed_in {
                signed_in_at = None;
                continue;
            }
            let started = *signed_in_at.get_or_insert_with(now_ms);
            crate::logins::offer_autofill(&app);
            if last_memory_check.elapsed() >= Duration::from_secs(60) {
                last_memory_check = Instant::now();
                adjust_budget(&app);
            }
            let Some(timeout) = idle else { continue };
            // Input in the shown page counts too.
            let active = state.pages.lock().unwrap().tabs.active().and_then(|t| t.label.clone());
            let page_input = active
                .and_then(|label| {
                    let (tx, rx) = std::sync::mpsc::channel();
                    pages::run_script(&app, &label, PAGE_INPUT_JS, move |r| drop(tx.send(r)));
                    rx.recv_timeout(Duration::from_secs(3)).ok().flatten()
                })
                .and_then(|v| v.parse::<f64>().ok())
                .map(|v| v as i64)
                .unwrap_or(0);
            let last = started.max(LAST_SHELL_INPUT.load(Ordering::Relaxed)).max(page_input);
            if now_ms() - last >= timeout {
                let minutes = timeout / 60_000;
                crate::sign_out_locally(&app, Some(&format!("Signed out after {minutes} minutes without activity.")));
                tauri::async_runtime::block_on(async {
                    auth::logout(&mut *state.api.lock().await, &state.vault).await;
                });
                signed_in_at = None;
            }
        }
    });
}
