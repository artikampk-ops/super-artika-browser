//! Site pages (X / Discord): one native webview per live profile, placed over the shell's
//! content area.
//!
//! - **Windows:** wry child webviews that all share ONE WebView2 user-data folder (the
//!   shell's) and are isolated by WebView2 *profile names*, so every profile shares one
//!   browser, GPU and network process. Measured in M0: 3 X pages 1488 MB, against 2471 MB
//!   with a browser per profile (docs/M0-RESULTS.md).
//! - **Linux:** Tauri child webviews, one WebKitGTK data folder per profile. Each profile
//!   gets its own WebKit network process (~100 MB), which WebKitGTK 2.50 never ends, even
//!   after the profile's page closes (tauri-apps/tauri#14626). So when a page is suspended
//!   we end that profile's network process ourselves; WebKit starts a new one the next time
//!   the profile opens.
//!
//! Functions that return data must be called from a worker thread, never the main thread.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::AppHandle;
use url::Url;

pub struct PageSpec {
    pub key: String,
    pub label: String,
    pub url: Url,
    /// Linux: this profile's own data folder.
    pub data_dir: PathBuf,
    pub init_script: String,
}

static LABELS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// The WebView2 user-data folder shared by the shell and every page (Windows).
pub fn shared_user_data(app: &AppHandle) -> PathBuf {
    crate::data_dir(app).join("webview2")
}

pub fn exists(label: &str) -> bool {
    LABELS.lock().unwrap().contains(label)
}

fn labels() -> Vec<String> {
    LABELS.lock().unwrap().iter().cloned().collect()
}

pub fn create(app: &AppHandle, spec: PageSpec, on_navigation: impl Fn(&Url) -> bool + Send + 'static) -> Result<(), String> {
    LABELS.lock().unwrap().insert(spec.label.clone());
    let result = engine::create(app, &spec, on_navigation);
    if result.is_err() {
        LABELS.lock().unwrap().remove(&spec.label);
    }
    result
}

pub fn close(app: &AppHandle, label: &str) {
    LABELS.lock().unwrap().remove(label);
    engine::close(app, label);
}

/// Shows `active` at the given logical bounds and hides every other page.
pub fn layout(app: &AppHandle, active: Option<&str>, bounds: (f64, f64, f64, f64)) {
    for label in labels() {
        engine::place(app, &label, Some(label.as_str()) == active, bounds);
    }
}

pub fn navigate(app: &AppHandle, label: &str, url: &Url) {
    engine::navigate(app, label, url);
}

pub fn eval(app: &AppHandle, label: &str, js: &str) {
    engine::eval(app, label, js);
}

#[cfg(windows)]
mod engine {
    use super::PageSpec;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::mpsc;
    use std::time::Duration;
    use tauri::{AppHandle, Manager};
    use url::Url;
    use wry::dpi::{LogicalPosition, LogicalSize};
    use wry::{Rect, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows};

    thread_local! {
        /// wry webviews are main-thread only; they live here and are reached via run_on_main_thread.
        static PAGES: RefCell<HashMap<String, (WebView, WebContext)>> = RefCell::new(HashMap::new());
    }

    fn on_main<T: Send + 'static>(app: &AppHandle, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        let (tx, rx) = mpsc::channel();
        app.run_on_main_thread(move || {
            let _ = tx.send(f());
        })
        .ok()?;
        rx.recv_timeout(Duration::from_secs(30)).ok()
    }

    fn later(app: &AppHandle, f: impl FnOnce() + Send + 'static) {
        let _ = app.run_on_main_thread(f);
    }

    fn with_page(label: &str, f: impl FnOnce(&WebView)) {
        PAGES.with(|pages| {
            if let Some((w, _)) = pages.borrow().get(label) {
                f(w)
            }
        });
    }

    fn rect((x, y, width, height): (f64, f64, f64, f64)) -> Rect {
        Rect { position: LogicalPosition::new(x, y).into(), size: LogicalSize::new(width, height).into() }
    }

    pub fn create(app: &AppHandle, spec: &PageSpec, on_navigation: impl Fn(&Url) -> bool + Send + 'static) -> Result<(), String> {
        let url = spec.url.to_string();
        let script = spec.init_script.clone();
        let label = spec.label.clone();
        // WebView2 profile names: letters, digits, '.', '_', '-', ' ', at most 64.
        let profile: String = format!("artika-{}", spec.key).chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(64).collect();
        let udf = super::shared_user_data(app);
        let handle = app.clone();
        on_main(app, move || -> Result<(), String> {
            let window = handle.get_window("main").ok_or("no main window")?;
            let mut context = WebContext::new(Some(udf));
            let webview = WebViewBuilder::new_with_web_context(&mut context)
                .with_url(url)
                .with_visible(false)
                .with_bounds(rect((0.0, 0.0, 10.0, 10.0)))
                .with_initialization_script(script)
                .with_navigation_handler(move |target| Url::parse(&target).map(|u| on_navigation(&u)).unwrap_or(true))
                .with_profile_name(profile)
                .build_as_child(&window)
                .map_err(|e| e.to_string())?;
            PAGES.with(|pages| pages.borrow_mut().insert(label, (webview, context)));
            Ok(())
        })
        .unwrap_or_else(|| Err("the window did not respond".into()))
    }

    pub fn close(app: &AppHandle, label: &str) {
        let label = label.to_string();
        later(app, move || {
            PAGES.with(|pages| pages.borrow_mut().remove(&label));
        });
    }

    pub fn place(app: &AppHandle, label: &str, show: bool, bounds: (f64, f64, f64, f64)) {
        let label = label.to_string();
        later(app, move || {
            with_page(&label, |w| {
                if show {
                    let _ = w.set_bounds(rect(bounds));
                }
                let _ = w.set_visible(show);
                if show {
                    let _ = w.focus();
                }
            });
        });
    }

    pub fn navigate(app: &AppHandle, label: &str, url: &Url) {
        let (label, url) = (label.to_string(), url.to_string());
        later(app, move || with_page(&label, |w| drop(w.load_url(&url))));
    }

    pub fn eval(app: &AppHandle, label: &str, js: &str) {
        let (label, js) = (label.to_string(), js.to_string());
        later(app, move || with_page(&label, |w| drop(w.evaluate_script(&js))));
    }
}

#[cfg(not(windows))]
mod engine {
    use super::PageSpec;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::Duration;
    use tauri::webview::WebviewBuilder;
    use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, WebviewUrl};
    use url::Url;

    /// Each open page's profile data folder, by page label.
    static DIRS: Mutex<Option<HashMap<String, PathBuf>>> = Mutex::new(None);
    /// Time for a closed page's last cookie and storage writes to land before its network
    /// process is ended.
    const SETTLE: Duration = Duration::from_secs(4);

    pub fn create(app: &AppHandle, spec: &PageSpec, on_navigation: impl Fn(&Url) -> bool + Send + 'static) -> Result<(), String> {
        let window = app.get_window("main").ok_or("no main window")?;
        std::fs::create_dir_all(&spec.data_dir).map_err(|e| e.to_string())?;
        let builder = WebviewBuilder::new(&spec.label, WebviewUrl::External(spec.url.clone()))
            .data_directory(spec.data_dir.clone())
            .initialization_script(spec.init_script.clone())
            .on_navigation(on_navigation);
        let webview = window
            .add_child(builder, LogicalPosition::new(0.0, 0.0), LogicalSize::new(10.0, 10.0))
            .map_err(|e| e.to_string())?;
        let _ = webview.hide();
        DIRS.lock().unwrap().get_or_insert_with(HashMap::new).insert(spec.label.clone(), spec.data_dir.clone());
        Ok(())
    }

    pub fn close(app: &AppHandle, label: &str) {
        if let Some(w) = app.get_webview(label) {
            let _ = w.close();
        }
        let dir = DIRS.lock().unwrap().as_mut().and_then(|d| d.remove(label));
        if let Some(dir) = dir {
            std::thread::spawn(move || {
                std::thread::sleep(SETTLE);
                // Opened again in the meantime: its network process is in use.
                if DIRS.lock().unwrap().as_ref().is_some_and(|d| d.values().any(|v| v == &dir)) {
                    return;
                }
                release_network_process(&dir);
            });
        }
    }

    /// Ends the WebKit network process that serves the profile in `dir` (the one holding
    /// `dir/cookies` open). Only processes of this user that hold a file in `dir` qualify,
    /// so the shell's and other apps' processes are never touched.
    #[cfg(target_os = "linux")]
    fn release_network_process(dir: &std::path::Path) {
        let Ok(entries) = std::fs::read_dir("/proc") else { return };
        for entry in entries.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
            let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            if !String::from_utf8_lossy(&cmdline).contains("WebKitNetworkProcess") {
                continue;
            }
            let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
            let serves_profile = fds.flatten().any(|fd| std::fs::read_link(fd.path()).is_ok_and(|target| target.starts_with(dir)));
            if serves_profile {
                let _ = std::process::Command::new("kill").arg("-TERM").arg(pid.to_string()).status();
                eprintln!("released the network process {pid} of {}", dir.display());
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn release_network_process(_dir: &std::path::Path) {}

    pub fn place(app: &AppHandle, label: &str, show: bool, (x, y, width, height): (f64, f64, f64, f64)) {
        if let Some(w) = app.get_webview(label) {
            if show {
                let _ = w.set_position(LogicalPosition::new(x, y));
                let _ = w.set_size(LogicalSize::new(width, height));
                let _ = w.show();
                let _ = w.set_focus();
            } else {
                let _ = w.hide();
            }
        }
    }

    pub fn navigate(app: &AppHandle, label: &str, url: &Url) {
        if let Some(w) = app.get_webview(label) {
            let _ = w.navigate(url.clone());
        }
    }

    pub fn eval(app: &AppHandle, label: &str, js: &str) {
        if let Some(w) = app.get_webview(label) {
            let _ = w.eval(js);
        }
    }
}

