//! Site pages (X / Discord) behind one interface, with two backends:
//!
//! - **Tauri child webviews** (default). Each profile has its own data folder, which on
//!   Windows means its own WebView2 browser process group.
//! - **Shared WebView2** (Windows, `M0_SHARED=1`). Pages are wry child webviews that all use
//!   ONE WebView2 user-data folder (the shell's) and are isolated by WebView2 *profile
//!   names*, so every profile shares one browser, GPU and network process.
//!
//! Rules: functions that return data (`cookies_for_url`, `set_cookie`) must be called
//! from a worker thread, never the main thread. Everything else may be called anywhere.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::webview::{Cookie, WebviewBuilder};
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, WebviewUrl};
use url::Url;

pub struct PageSpec {
    pub key: String,
    pub label: String,
    pub url: Url,
    /// Tauri backend: this profile's own data folder.
    pub data_dir: PathBuf,
    pub user_agent: Option<&'static str>,
    pub init_script: &'static str,
}

static LABELS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

pub fn shared_mode() -> bool {
    cfg!(windows) && std::env::var("M0_SHARED").as_deref() == Ok("1")
}

/// The one WebView2 user-data folder shared by the shell and every page in shared mode.
pub fn shared_user_data(app: &AppHandle) -> PathBuf {
    crate::data_dir(app).join("webview2-shared")
}

pub fn labels() -> Vec<String> {
    LABELS.lock().unwrap().iter().cloned().collect()
}

pub fn exists(label: &str) -> bool {
    LABELS.lock().unwrap().contains(label)
}

pub fn create(
    app: &AppHandle,
    spec: PageSpec,
    on_navigation: impl Fn(&Url) -> bool + Send + 'static,
) -> Result<(), String> {
    LABELS.lock().unwrap().insert(spec.label.clone());
    let result = if shared_mode() { shared::create(app, spec.clone_meta(), on_navigation, &spec) } else { tauri_create(app, &spec, on_navigation) };
    if result.is_err() {
        LABELS.lock().unwrap().remove(&spec.label);
    }
    result
}

impl PageSpec {
    fn clone_meta(&self) -> (String, String) {
        (self.key.clone(), self.label.clone())
    }
}

fn tauri_create(app: &AppHandle, spec: &PageSpec, on_navigation: impl Fn(&Url) -> bool + Send + 'static) -> Result<(), String> {
    let window = app.get_window("main").ok_or("no main window")?;
    let mut builder = WebviewBuilder::new(&spec.label, WebviewUrl::External(spec.url.clone()))
        .data_directory(spec.data_dir.clone())
        .initialization_script(spec.init_script)
        .on_navigation(on_navigation);
    if let Some(ua) = spec.user_agent {
        builder = builder.user_agent(ua);
    }
    window
        .add_child(builder, LogicalPosition::new(0.0, crate::SHELL_HEIGHT), LogicalSize::new(800.0, 600.0))
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub fn close(app: &AppHandle, label: &str) {
    LABELS.lock().unwrap().remove(label);
    if shared_mode() {
        shared::close(app, label);
    } else if let Some(w) = app.get_webview(label) {
        let _ = w.close();
    }
}

/// Shows `active` at the given logical bounds and hides every other page.
pub fn layout(app: &AppHandle, active: Option<&str>, x: f64, y: f64, width: f64, height: f64) {
    for label in labels() {
        let show = Some(label.as_str()) == active;
        if shared_mode() {
            shared::place(app, &label, show, x, y, width, height);
        } else if let Some(w) = app.get_webview(&label) {
            if show {
                let _ = w.set_position(LogicalPosition::new(x, y));
                let _ = w.set_size(LogicalSize::new(width, height));
                let _ = w.show();
            } else {
                let _ = w.hide();
            }
        }
    }
}

pub fn navigate(app: &AppHandle, label: &str, url: &Url) -> Result<(), String> {
    if shared_mode() {
        shared::navigate(app, label, url.as_str());
        Ok(())
    } else {
        app.get_webview(label).ok_or("page gone")?.navigate(url.clone()).map_err(|e| e.to_string())
    }
}

pub fn reload(app: &AppHandle, label: &str) -> Result<(), String> {
    if shared_mode() {
        shared::eval(app, label, "location.reload()".into(), None);
        Ok(())
    } else {
        app.get_webview(label).ok_or("page gone")?.reload().map_err(|e| e.to_string())
    }
}

/// Runs `js`; `callback` receives the result as JSON text.
pub fn eval_with_callback(app: &AppHandle, label: &str, js: &str, callback: impl Fn(String) + Send + 'static) -> bool {
    if shared_mode() {
        shared::eval(app, label, js.to_string(), Some(Box::new(callback)));
        true
    } else {
        app.get_webview(label).map(|w| w.eval_with_callback(js, callback).is_ok()).unwrap_or(false)
    }
}

/// (name, value) pairs for `url`. Worker threads only.
pub fn cookies_for_url(app: &AppHandle, label: &str, url: &str) -> Option<Vec<(String, String)>> {
    if shared_mode() {
        shared::cookies_for_url(app, label, url)
    } else {
        let cookies = app.get_webview(label)?.cookies_for_url(Url::parse(url).ok()?).ok()?;
        Some(cookies.iter().map(|c| (c.name().to_string(), c.value().to_string())).collect())
    }
}

/// All cookies in the page's profile (count only). Worker threads only.
pub fn cookie_count(app: &AppHandle, label: &str) -> usize {
    if shared_mode() {
        shared::cookie_count(app, label)
    } else {
        app.get_webview(label).and_then(|w| w.cookies().ok()).map(|c| c.len()).unwrap_or(0)
    }
}

/// Sets a secure cookie for `domain` on `/`. Worker threads only.
pub fn set_cookie(app: &AppHandle, label: &str, name: &str, value: &str, domain: &str) -> Result<(), String> {
    if shared_mode() {
        return shared::set_cookie(app, label, name, value, domain);
    }
    let mut cookie = Cookie::new(name.to_string(), value.to_string());
    cookie.set_domain(domain.to_string());
    cookie.set_path("/");
    cookie.set_secure(true);
    {
        app.get_webview(label).ok_or("page gone")?.set_cookie(cookie).map_err(|e| e.to_string())
    }
}

#[cfg(windows)]
mod shared {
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
        /// wry webviews are main-thread only; they live here and are reached through run_on_main_thread.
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

    fn with_page<T>(label: &str, f: impl FnOnce(&WebView) -> T) -> Option<T> {
        PAGES.with(|pages| pages.borrow().get(label).map(|(w, _)| f(w)))
    }

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect { position: LogicalPosition::new(x, y).into(), size: LogicalSize::new(width, height).into() }
    }

    pub fn create(
        app: &AppHandle,
        (key, label): (String, String),
        on_navigation: impl Fn(&Url) -> bool + Send + 'static,
        spec: &PageSpec,
    ) -> Result<(), String> {
        let url = spec.url.to_string();
        let user_agent = spec.user_agent;
        let script = spec.init_script;
        let udf = super::shared_user_data(app);
        let handle = app.clone();
        on_main(app, move || -> Result<(), String> {
            let window = handle.get_window("main").ok_or("no main window")?;
            let mut context = WebContext::new(Some(udf));
            let mut builder = WebViewBuilder::new_with_web_context(&mut context)
                .with_url(url)
                .with_bounds(rect(0.0, crate::SHELL_HEIGHT, 800.0, 600.0))
                .with_initialization_script(script)
                .with_navigation_handler(move |target| Url::parse(&target).map(|u| on_navigation(&u)).unwrap_or(true))
                // WebView2 profile: isolated cookies/storage/cache, shared browser process.
                .with_profile_name(format!("artika-{key}"));
            if let Some(ua) = user_agent {
                builder = builder.with_user_agent(ua);
            }
            let webview = builder.build_as_child(&window).map_err(|e| e.to_string())?;
            PAGES.with(|pages| pages.borrow_mut().insert(label, (webview, context)));
            Ok(())
        })
        .unwrap_or_else(|| Err("main thread did not answer".into()))
    }

    pub fn close(app: &AppHandle, label: &str) {
        let label = label.to_string();
        later(app, move || {
            PAGES.with(|pages| pages.borrow_mut().remove(&label));
        });
    }

    pub fn place(app: &AppHandle, label: &str, show: bool, x: f64, y: f64, width: f64, height: f64) {
        let label = label.to_string();
        later(app, move || {
            with_page(&label, |w| {
                if show {
                    let _ = w.set_bounds(rect(x, y, width, height));
                }
                let _ = w.set_visible(show);
            });
        });
    }

    pub fn navigate(app: &AppHandle, label: &str, url: &str) {
        let (label, url) = (label.to_string(), url.to_string());
        later(app, move || {
            with_page(&label, |w| {
                let _ = w.load_url(&url);
            });
        });
    }

    pub fn eval(app: &AppHandle, label: &str, js: String, callback: Option<Box<dyn Fn(String) + Send + 'static>>) {
        let label = label.to_string();
        later(app, move || {
            with_page(&label, |w| {
                let _ = match callback {
                    Some(cb) => w.evaluate_script_with_callback(&js, move |s| cb(s)),
                    None => w.evaluate_script(&js),
                };
            });
        });
    }

    pub fn cookies_for_url(app: &AppHandle, label: &str, url: &str) -> Option<Vec<(String, String)>> {
        let (label, url) = (label.to_string(), url.to_string());
        on_main(app, move || {
            with_page(&label, |w| w.cookies_for_url(&url).ok()).flatten().map(|cookies| {
                cookies.iter().map(|c| (c.name().to_string(), c.value().to_string())).collect::<Vec<_>>()
            })
        })
        .flatten()
    }

    pub fn cookie_count(app: &AppHandle, label: &str) -> usize {
        let label = label.to_string();
        on_main(app, move || with_page(&label, |w| w.cookies().map(|c| c.len()).unwrap_or(0)).unwrap_or(0)).unwrap_or(0)
    }

    pub fn set_cookie(app: &AppHandle, label: &str, name: &str, value: &str, domain: &str) -> Result<(), String> {
        let label = label.to_string();
        let mut cookie = wry::cookie::Cookie::new(name.to_string(), value.to_string());
        cookie.set_domain(domain.to_string());
        cookie.set_path("/");
        cookie.set_secure(true);
        on_main(app, move || with_page(&label, |w| w.set_cookie(&cookie).map_err(|e| e.to_string())).unwrap_or_else(|| Err("page gone".into())))
            .unwrap_or_else(|| Err("main thread did not answer".into()))
    }
}

/// Shared mode is Windows-only; on other systems these are never reached.
#[cfg(not(windows))]
mod shared {
    use super::PageSpec;
    use tauri::AppHandle;
    use url::Url;

    pub fn create(_: &AppHandle, _: (String, String), _: impl Fn(&Url) -> bool + Send + 'static, _: &PageSpec) -> Result<(), String> {
        Err("shared WebView2 mode is Windows-only".into())
    }
    pub fn close(_: &AppHandle, _: &str) {}
    pub fn place(_: &AppHandle, _: &str, _: bool, _: f64, _: f64, _: f64, _: f64) {}
    pub fn navigate(_: &AppHandle, _: &str, _: &str) {}
    pub fn eval(_: &AppHandle, _: &str, _: String, _: Option<Box<dyn Fn(String) + Send + 'static>>) {}
    pub fn cookies_for_url(_: &AppHandle, _: &str, _: &str) -> Option<Vec<(String, String)>> {
        None
    }
    pub fn cookie_count(_: &AppHandle, _: &str) -> usize {
        0
    }
    pub fn set_cookie(_: &AppHandle, _: &str, _: &str, _: &str, _: &str) -> Result<(), String> {
        Err("shared WebView2 mode is Windows-only".into())
    }
}
