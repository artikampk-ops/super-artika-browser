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
use std::sync::{Arc, Mutex};
use tauri::AppHandle;
use url::Url;

/// What a page reports back. Called on the main thread; must not block.
pub enum PageEvent {
    /// The page's address and/or title changed.
    Changed { label: String, url: Option<String>, title: Option<String> },
    /// The page asked for a new window (window.open, target=_blank). It is never opened as
    /// a window; the app decides (a new tab, or an ARTIKA shortcut).
    NewWindow { label: String, url: Url },
    /// A file the page downloaded (an attachment, an agreement, an invoice) finished, or
    /// failed. `path` is where it was saved.
    Downloaded { path: Option<PathBuf>, success: bool },
}

/// Where a download is saved: the user's Downloads folder, under the name the site gave,
/// never over an existing file ("agreement (2).pdf").
pub fn download_target(app: &AppHandle, suggested: &std::path::Path) -> PathBuf {
    use tauri::Manager;
    let folder = app.path().download_dir().unwrap_or_else(|_| std::env::temp_dir());
    let name = suggested.file_name().and_then(|n| n.to_str()).filter(|n| !n.trim().is_empty()).unwrap_or("download");
    // Only the file name: no folders from the site.
    let name: String = name.chars().map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c }).collect();
    let path = folder.join(&name);
    if !path.exists() {
        return path;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    (2..1000).map(|n| folder.join(format!("{stem} ({n}){ext}"))).find(|p| !p.exists()).unwrap_or(path)
}

pub type Events = Arc<dyn Fn(PageEvent) + Send + Sync>;

/// A cookie in the format 1.3.14 (Electron) uses inside session-transfer envelopes, so
/// either app can read what the other sends.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PageCookie {
    pub name: String,
    pub value: String,
    /// ".x.com" for a domain cookie (sent to subdomains too), "x.com" for a host-only one.
    pub domain: String,
    #[serde(default = "root_path")]
    pub path: String,
    #[serde(default)]
    pub secure: bool,
    #[serde(default, rename = "httpOnly")]
    pub http_only: bool,
    /// Seconds since 1970; none for a session cookie.
    #[serde(default, rename = "expirationDate", skip_serializing_if = "Option::is_none")]
    pub expires: Option<f64>,
    /// "no_restriction", "lax", "strict" or "unspecified".
    #[serde(default, rename = "sameSite", skip_serializing_if = "Option::is_none")]
    pub same_site: Option<String>,
    #[serde(default, rename = "hostOnly")]
    pub host_only: bool,
    #[serde(default)]
    pub session: bool,
}

fn root_path() -> String {
    "/".into()
}

impl PageCookie {
    /// The domain as the cookie store wants it: a leading dot unless host-only.
    pub fn store_domain(&self) -> String {
        let bare = self.domain.trim_start_matches('.');
        if self.host_only {
            bare.to_string()
        } else {
            format!(".{bare}")
        }
    }
}

pub struct PageSpec {
    pub key: String,
    pub label: String,
    pub url: Url,
    /// Linux: this profile's own data folder.
    pub data_dir: PathBuf,
    pub init_script: String,
    pub events: Events,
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
    // The folder also records which profiles exist on this PC (Booster, storage limit).
    let _ = std::fs::create_dir_all(&spec.data_dir);
    LABELS.lock().unwrap().insert(spec.label.clone());
    let result = engine::create(app, &spec, on_navigation);
    if result.is_err() {
        LABELS.lock().unwrap().remove(&spec.label);
    }
    result
}

pub fn close(app: &AppHandle, label: &str) {
    LABELS.lock().unwrap().remove(label);
    crate::zoom::forget(label);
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

/// Page zoom, 1.0 = 100% (see zoom.rs).
pub fn set_zoom(app: &AppHandle, label: &str, level: f64) {
    engine::set_zoom(app, label, level);
}

/// Linux: lets pages be placed over the shell (see the Linux engine). Call once, right
/// after the shell webview is created.
#[cfg(not(windows))]
pub fn prepare_shell(shell: &tauri::Webview) {
    engine::prepare_shell(shell);
}

/// Runs `js` (an expression that evaluates to a string) in the page and hands the string
/// to `done` (None when the page is gone or the script failed). Returns at once.
pub fn run_script(app: &AppHandle, label: &str, js: &str, done: impl FnOnce(Option<String>) + Send + 'static) {
    engine::run_script(app, label, js, done);
}

/// The cookies (name, value) the page's profile has for `url`, HTTP-only ones included.
/// Blocks; never call it on the main thread.
pub fn cookies(app: &AppHandle, label: &str, url: &str) -> Vec<(String, String)> {
    read_cookies(app, label, url).into_iter().map(|c| (c.name, c.value)).collect()
}

/// Every cookie the page's profile has for `url`, with all attributes. Blocks; never call
/// it on the main thread.
pub fn read_cookies(app: &AppHandle, label: &str, url: &str) -> Vec<PageCookie> {
    engine::read_cookies(app, label, url)
}

/// Deletes `remove` then stores `add` in the page's profile. Blocks; never call it on the
/// main thread.
pub fn write_cookies(app: &AppHandle, label: &str, remove: &[PageCookie], add: &[PageCookie]) -> Result<(), String> {
    engine::write_cookies(app, label, remove.to_vec(), add.to_vec())
}

/// Is this cookie an X or Discord sign-in (kept by Booster)?
pub fn is_id_cookie_domain(domain: &str) -> bool {
    let d = domain.trim_start_matches('.').to_ascii_lowercase();
    ["x.com", "twitter.com", "discord.com", "discordapp.com"].iter().any(|r| d == *r || d.ends_with(&format!(".{r}")))
}

/// Booster for one profile: removes every cookie that is not an X or Discord sign-in and
/// empties the HTTP cache, offline site caches and service workers. Local Storage (the
/// Discord token) and IndexedDB (X chat keys) stay. `label` is a page of that profile
/// (Windows); on Linux the profile must have no loaded page. Returns cookies removed.
pub fn boost(app: &AppHandle, label: &str, data_dir: &std::path::Path) -> Result<usize, String> {
    engine::boost(app, label, data_dir)
}

/// Moves keyboard focus into the page.
pub fn focus(app: &AppHandle, label: &str) {
    engine::focus(app, label);
}

#[cfg(windows)]
mod engine {
    use super::{PageEvent, PageSpec};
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
        let events = spec.events.clone();
        on_main(app, move || -> Result<(), String> {
            let window = handle.get_window("main").ok_or("no main window")?;
            let mut context = WebContext::new(Some(udf));
            let (title_events, title_label, title_app) = (events.clone(), label.clone(), handle.clone());
            let (load_events, load_label) = (events.clone(), label.clone());
            let (popup_events, popup_label) = (events.clone(), label.clone());
            let download_app = handle.clone();
            let done_events = events;
            let webview = WebViewBuilder::new_with_web_context(&mut context)
                .with_url(url)
                .with_visible(false)
                .with_bounds(rect((0.0, 0.0, 10.0, 10.0)))
                .with_initialization_script(script)
                .with_navigation_handler(move |target| Url::parse(&target).map(|u| on_navigation(&u)).unwrap_or(true))
                .with_document_title_changed_handler(move |title| {
                    title_events(PageEvent::Changed { label: title_label.clone(), url: None, title: Some(title) });
                    // X changes its title on in-page navigation, so read the address too.
                    let (events, label) = (title_events.clone(), title_label.clone());
                    later(&title_app, move || {
                        with_page(&label, |w| {
                            if let Ok(url) = w.url() {
                                events(PageEvent::Changed { label: label.clone(), url: Some(url), title: None });
                            }
                        })
                    });
                })
                .with_on_page_load_handler(move |event, url| {
                    if matches!(event, wry::PageLoadEvent::Finished) {
                        load_events(PageEvent::Changed { label: load_label.clone(), url: Some(url), title: None });
                    }
                })
                .with_new_window_req_handler(move |url, _features| {
                    if let Ok(url) = Url::parse(&url) {
                        popup_events(PageEvent::NewWindow { label: popup_label.clone(), url });
                    }
                    wry::NewWindowResponse::Deny
                })
                // Files (PDFs, Word and Excel files, images): saved to Downloads, then the
                // app opens them (see main.rs). Before this, only files the page could show
                // itself opened.
                .with_download_started_handler(move |_url, path| {
                    *path = super::download_target(&download_app, path);
                    true
                })
                .with_download_completed_handler(move |_url, path, success| {
                    done_events(PageEvent::Downloaded { path, success });
                })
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

    pub fn set_zoom(app: &AppHandle, label: &str, level: f64) {
        let label = label.to_string();
        later(app, move || with_page(&label, |w| drop(w.zoom(level))));
    }

    pub fn focus(app: &AppHandle, label: &str) {
        let label = label.to_string();
        later(app, move || with_page(&label, |w| drop(w.focus())));
    }

    pub fn run_script(app: &AppHandle, label: &str, js: &str, done: impl FnOnce(Option<String>) + Send + 'static) {
        let (label, js) = (label.to_string(), js.to_string());
        let done = std::sync::Arc::new(std::sync::Mutex::new(Some(done)));
        later(app, move || {
            let mut started = false;
            with_page(&label, |w| {
                let done = done.clone();
                started = w
                    .evaluate_script_with_callback(&js, move |json| {
                        // WebView2 hands back the result as JSON: a string comes quoted.
                        let text = serde_json::from_str::<String>(&json).unwrap_or(json);
                        if let Some(f) = done.lock().unwrap().take() {
                            f(Some(text));
                        }
                    })
                    .is_ok();
            });
            if !started {
                if let Some(f) = done.lock().unwrap().take() {
                    f(None);
                }
            }
        });
    }

    // Cookies go through WebView2's cookie manager directly: wry's helpers pass the domain
    // through the cookie crate, which drops the leading dot and so turns domain cookies
    // (".x.com", needed on api.x.com and upload.x.com) into host-only ones.
    mod native {
        use super::super::PageCookie;
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        use webview2_com::{take_pwstr, wait_with_pump, ClearBrowsingDataCompletedHandler, GetCookiesCompletedHandler};
        use windows::core::{Interface, BOOL, HSTRING, PWSTR};
        use windows::Win32::Foundation::E_UNEXPECTED;
        use wry::{WebView, WebViewExtWindows};

        fn manager(w: &WebView) -> windows::core::Result<ICoreWebView2CookieManager> {
            unsafe { w.webview().cast::<ICoreWebView2_2>()?.CookieManager() }
        }

        unsafe fn read(cookie: &ICoreWebView2Cookie) -> windows::core::Result<PageCookie> {
            let text = |f: &dyn Fn(*mut PWSTR) -> windows::core::Result<()>| -> windows::core::Result<String> {
                let mut p = PWSTR::null();
                f(&mut p)?;
                Ok(take_pwstr(p))
            };
            let name = text(&|p| cookie.Name(p))?;
            let value = text(&|p| cookie.Value(p))?;
            let domain = text(&|p| cookie.Domain(p))?;
            let path = text(&|p| cookie.Path(p))?;
            let (mut http_only, mut secure, mut session) = (BOOL::default(), BOOL::default(), BOOL::default());
            cookie.IsHttpOnly(&mut http_only)?;
            cookie.IsSecure(&mut secure)?;
            cookie.IsSession(&mut session)?;
            let mut expires = -1.0;
            cookie.Expires(&mut expires)?;
            let mut same_site = COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX;
            cookie.SameSite(&mut same_site)?;
            let same_site = match same_site {
                COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT => "strict",
                COREWEBVIEW2_COOKIE_SAME_SITE_KIND_NONE => "no_restriction",
                _ => "lax",
            };
            let session = session.as_bool() || expires < 0.0;
            Ok(PageCookie {
                host_only: !domain.starts_with('.'),
                name,
                value,
                domain,
                path: if path.is_empty() { "/".into() } else { path },
                secure: secure.as_bool(),
                http_only: http_only.as_bool(),
                expires: if session { None } else { Some(expires) },
                same_site: Some(same_site.into()),
                session,
            })
        }

        unsafe fn build(manager: &ICoreWebView2CookieManager, c: &PageCookie) -> windows::core::Result<ICoreWebView2Cookie> {
            let cookie = manager.CreateCookie(&HSTRING::from(c.name.as_str()), &HSTRING::from(c.value.as_str()), &HSTRING::from(c.store_domain()), &HSTRING::from(c.path.as_str()))?;
            cookie.SetIsHttpOnly(c.http_only)?;
            cookie.SetIsSecure(c.secure)?;
            if let Some(expires) = c.expires {
                cookie.SetExpires(expires)?;
            }
            match c.same_site.as_deref() {
                Some("strict") => cookie.SetSameSite(COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT)?,
                Some("no_restriction") => cookie.SetSameSite(COREWEBVIEW2_COOKIE_SAME_SITE_KIND_NONE)?,
                Some("lax") => cookie.SetSameSite(COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX)?,
                _ => {}
            }
            Ok(cookie)
        }

        pub fn get(w: &WebView, url: &str) -> Result<Vec<PageCookie>, String> {
            let manager = manager(w).map_err(|e| e.to_string())?;
            let (tx, rx) = std::sync::mpsc::channel();
            unsafe {
                manager
                    .GetCookies(
                        &HSTRING::from(url),
                        &GetCookiesCompletedHandler::create(Box::new(move |error, list| {
                            let result = (|| {
                                error?;
                                let mut out = Vec::new();
                                if let Some(list) = list {
                                    let mut count = 0;
                                    list.Count(&mut count)?;
                                    for i in 0..count {
                                        if let Ok(cookie) = read(&list.GetValueAtIndex(i)?) {
                                            out.push(cookie);
                                        }
                                    }
                                }
                                Ok(out)
                            })();
                            tx.send(result).map_err(|_| windows::core::Error::from(E_UNEXPECTED))
                        })),
                    )
                    .map_err(|e| e.to_string())?;
            }
            wait_with_pump(rx).map_err(|e| e.to_string())?.map_err(|e: windows::core::Error| e.to_string())
        }

        pub fn boost(w: &WebView) -> Result<usize, String> {
            let manager = manager(w).map_err(|e| e.to_string())?;
            // Every cookie of the profile (no address = all).
            let (tx, rx) = std::sync::mpsc::channel();
            unsafe {
                manager
                    .GetCookies(
                        windows::core::PCWSTR::null(),
                        &GetCookiesCompletedHandler::create(Box::new(move |error, list| {
                            let result = (|| {
                                error?;
                                let mut out = Vec::new();
                                if let Some(list) = list {
                                    let mut count = 0;
                                    list.Count(&mut count)?;
                                    for i in 0..count {
                                        if let Ok(cookie) = read(&list.GetValueAtIndex(i)?) {
                                            out.push(cookie);
                                        }
                                    }
                                }
                                Ok(out)
                            })();
                            tx.send(result).map_err(|_| windows::core::Error::from(E_UNEXPECTED))
                        })),
                    )
                    .map_err(|e| e.to_string())?;
            }
            let all: Vec<PageCookie> = wait_with_pump(rx).map_err(|e| e.to_string())?.map_err(|e: windows::core::Error| e.to_string())?;
            let remove: Vec<PageCookie> = all.into_iter().filter(|c| !super::super::is_id_cookie_domain(&c.domain)).collect();
            write(w, &remove, &[])?;
            // HTTP cache, offline site caches and service workers; never DOM storage.
            let kinds = COREWEBVIEW2_BROWSING_DATA_KINDS(
                COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE.0 | COREWEBVIEW2_BROWSING_DATA_KINDS_CACHE_STORAGE.0 | COREWEBVIEW2_BROWSING_DATA_KINDS_SERVICE_WORKERS.0,
            );
            let (tx, rx) = std::sync::mpsc::channel();
            unsafe {
                let profile: ICoreWebView2Profile2 = w.webview().cast::<ICoreWebView2_13>().and_then(|v| v.Profile()).and_then(|p| p.cast()).map_err(|e| e.to_string())?;
                profile
                    .ClearBrowsingData(
                        kinds,
                        &ClearBrowsingDataCompletedHandler::create(Box::new(move |result| tx.send(result).map_err(|_| windows::core::Error::from(E_UNEXPECTED)))),
                    )
                    .map_err(|e| e.to_string())?;
            }
            wait_with_pump(rx).map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
            Ok(remove.len())
        }

        pub fn write(w: &WebView, remove: &[PageCookie], add: &[PageCookie]) -> Result<(), String> {
            let manager = manager(w).map_err(|e| e.to_string())?;
            unsafe {
                for c in remove {
                    manager
                        .DeleteCookiesWithDomainAndPath(&HSTRING::from(c.name.as_str()), &HSTRING::from(c.store_domain()), &HSTRING::from(c.path.as_str()))
                        .map_err(|e| e.to_string())?;
                }
                for c in add {
                    let cookie = build(&manager, c).map_err(|e| e.to_string())?;
                    manager.AddOrUpdateCookie(&cookie).map_err(|e| e.to_string())?;
                }
            }
            Ok(())
        }
    }

    pub fn read_cookies(app: &AppHandle, label: &str, url: &str) -> Vec<super::PageCookie> {
        let (label, url) = (label.to_string(), url.to_string());
        on_main(app, move || {
            let mut out = Vec::new();
            with_page(&label, |w| out = native::get(w, &url).unwrap_or_default());
            out
        })
        .unwrap_or_default()
    }

    pub fn boost(app: &AppHandle, label: &str, _data_dir: &std::path::Path) -> Result<usize, String> {
        let label = label.to_string();
        on_main(app, move || {
            let mut result = Err("the page is gone".to_string());
            with_page(&label, |w| result = native::boost(w));
            result
        })
        .unwrap_or_else(|| Err("the window did not respond".into()))
    }

    pub fn write_cookies(app: &AppHandle, label: &str, remove: Vec<super::PageCookie>, add: Vec<super::PageCookie>) -> Result<(), String> {
        let label = label.to_string();
        on_main(app, move || {
            let mut result = Err("the page is gone".to_string());
            with_page(&label, |w| result = native::write(w, &remove, &add));
            result
        })
        .unwrap_or_else(|| Err("the window did not respond".into()))
    }
}

#[cfg(not(windows))]
mod engine {
    //! Tauri child webviews. On Linux, Tauri packs every child webview into the window's
    //! vertical GtkBox, so they stack and ignore their positions. The shell is therefore
    //! wrapped in a GtkOverlay whose top layer is a GtkFixed; each page's widget is moved
    //! into that layer and placed exactly over the shell's content area.
    use super::{PageEvent, PageSpec};
    use gtk::prelude::*;
    use javascriptcore::ValueExt;
    use std::cell::RefCell;
    use webkit2gtk::WebViewExt;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::Duration;
    use tauri::webview::{DownloadEvent, NewWindowResponse, PageLoadEvent, WebviewBuilder};
    use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, WebviewUrl};
    use url::Url;

    /// Each open page's profile data folder, by page label.
    static DIRS: Mutex<Option<HashMap<String, PathBuf>>> = Mutex::new(None);
    /// Time for a closed page's last cookie and storage writes to land before its network
    /// process is ended.
    const SETTLE: Duration = Duration::from_secs(4);

    thread_local! {
        /// Main thread only: the layer pages live in, and each page's widget.
        static LAYER: RefCell<Option<gtk::Fixed>> = const { RefCell::new(None) };
        static WIDGETS: RefCell<HashMap<String, webkit2gtk::WebView>> = RefCell::new(HashMap::new());
    }

    /// Wraps the shell webview in an overlay with a free-positioning layer for the pages.
    pub fn prepare_shell(shell: &tauri::Webview) {
        let _ = shell.with_webview(|platform| {
            let widget: gtk::Widget = platform.inner().upcast();
            let Some(vbox) = widget.parent().and_then(|p| p.downcast::<gtk::Box>().ok()) else { return };
            let overlay = gtk::Overlay::new();
            let layer = gtk::Fixed::new();
            vbox.remove(&widget);
            overlay.add(&widget);
            overlay.add_overlay(&layer);
            // Clicks outside the pages reach the shell underneath.
            overlay.set_overlay_pass_through(&layer, true);
            vbox.pack_start(&overlay, true, true, 0);
            overlay.show_all();
            LAYER.with(|l| *l.borrow_mut() = Some(layer));
        });
    }

    pub fn create(app: &AppHandle, spec: &PageSpec, on_navigation: impl Fn(&Url) -> bool + Send + 'static) -> Result<(), String> {
        let window = app.get_window("main").ok_or("no main window")?;
        std::fs::create_dir_all(&spec.data_dir).map_err(|e| e.to_string())?;
        let (title_events, load_events, popup_events) = (spec.events.clone(), spec.events.clone(), spec.events.clone());
        // File drops go to the page (X and Discord take files dropped into a chat); with
        // the handler on, the window swallows them.
        let builder = WebviewBuilder::new(&spec.label, WebviewUrl::External(spec.url.clone()))
            .disable_drag_drop_handler()
            .data_directory(spec.data_dir.clone())
            .initialization_script(spec.init_script.clone())
            .on_navigation(on_navigation)
            .on_document_title_changed(move |webview, title| {
                let url = webview.url().ok().map(|u| u.to_string());
                title_events(PageEvent::Changed { label: webview.label().to_string(), url, title: Some(title) });
            })
            .on_page_load(move |webview, payload| {
                if matches!(payload.event(), PageLoadEvent::Finished) {
                    load_events(PageEvent::Changed { label: webview.label().to_string(), url: Some(payload.url().to_string()), title: None });
                }
            });
        let popup_label = spec.label.clone();
        let download_events = spec.events.clone();
        let download_app = app.clone();
        let builder = builder
            .on_new_window(move |url, _features| {
                popup_events(PageEvent::NewWindow { label: popup_label.clone(), url });
                NewWindowResponse::Deny
            })
            // Files: saved to Downloads, then opened by the app (see main.rs). Without this
            // WebKit has nowhere to put a download and the file never arrives.
            .on_download(move |_webview, event| {
                match event {
                    DownloadEvent::Requested { destination, .. } => {
                        *destination = super::download_target(&download_app, destination);
                    }
                    DownloadEvent::Finished { path, success, .. } => {
                        download_events(PageEvent::Downloaded { path, success });
                    }
                    _ => {}
                }
                true
            });
        let webview = window
            .add_child(builder, LogicalPosition::new(0.0, 0.0), LogicalSize::new(10.0, 10.0))
            .map_err(|e| e.to_string())?;
        let label = spec.label.clone();
        let _ = webview.with_webview(move |platform| {
            let widget = platform.inner();
            LAYER.with(|layer| {
                if let Some(layer) = layer.borrow().as_ref() {
                    if let Some(parent) = widget.parent().and_then(|p| p.downcast::<gtk::Container>().ok()) {
                        parent.remove(&widget);
                    }
                    layer.put(&widget, 0, 0);
                }
            });
            widget.hide();
            WIDGETS.with(|w| w.borrow_mut().insert(label, widget));
        });
        DIRS.lock().unwrap().get_or_insert_with(HashMap::new).insert(spec.label.clone(), spec.data_dir.clone());
        Ok(())
    }

    pub fn close(app: &AppHandle, label: &str) {
        let key = label.to_string();
        let _ = app.run_on_main_thread(move || {
            WIDGETS.with(|w| w.borrow_mut().remove(&key));
        });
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

    /// Linux Booster: with the profile's network process stopped, edit its cookie file
    /// (Mozilla text format) and remove its cache folders.
    pub fn boost(_app: &AppHandle, _label: &str, dir: &std::path::Path) -> Result<usize, String> {
        if DIRS.lock().unwrap().as_ref().is_some_and(|d| d.values().any(|v| v == dir)) {
            return Err("the profile is open".into());
        }
        release_network_process(dir);
        std::thread::sleep(Duration::from_millis(500));
        let mut removed = 0;
        let file = dir.join("cookies");
        if let Ok(text) = std::fs::read_to_string(&file) {
            let kept: Vec<&str> = text
                .lines()
                .filter(|line| {
                    let cookie = line.strip_prefix("#HttpOnly_").unwrap_or(line);
                    if line.trim().is_empty() || (line.starts_with('#') && !line.starts_with("#HttpOnly_")) {
                        return true;
                    }
                    let keep = super::is_id_cookie_domain(cookie.split('\t').next().unwrap_or(""));
                    removed += usize::from(!keep);
                    keep
                })
                .collect();
            let tmp = dir.join("cookies.tmp");
            std::fs::write(&tmp, kept.join("\n") + "\n").map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, &file).map_err(|e| e.to_string())?;
        }
        for cache in ["WebKitCache", "CacheStorage", "serviceworkers"] {
            let _ = std::fs::remove_dir_all(dir.join(cache));
        }
        Ok(removed)
    }

    pub fn place(app: &AppHandle, label: &str, show: bool, (x, y, width, height): (f64, f64, f64, f64)) {
        let label = label.to_string();
        let _ = app.run_on_main_thread(move || {
            WIDGETS.with(|widgets| {
                let widgets = widgets.borrow();
                let Some(widget) = widgets.get(&label) else { return };
                if show {
                    LAYER.with(|layer| {
                        if let Some(layer) = layer.borrow().as_ref() {
                            layer.move_(widget, x.round() as i32, y.round() as i32);
                        }
                    });
                    widget.set_size_request(width.round().max(1.0) as i32, height.round().max(1.0) as i32);
                    widget.show();
                    widget.grab_focus();
                } else {
                    widget.hide();
                }
            });
        });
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

    pub fn set_zoom(app: &AppHandle, label: &str, level: f64) {
        use webkit2gtk::WebViewExt;
        let label = label.to_string();
        let _ = app.run_on_main_thread(move || {
            WIDGETS.with(|w| {
                if let Some(view) = w.borrow().get(&label) {
                    view.set_zoom_level(level);
                }
            })
        });
    }

    pub fn focus(app: &AppHandle, label: &str) {
        let label = label.to_string();
        let _ = app.run_on_main_thread(move || {
            WIDGETS.with(|w| {
                if let Some(widget) = w.borrow().get(&label) {
                    widget.grab_focus();
                }
            })
        });
    }

    pub fn run_script(app: &AppHandle, label: &str, js: &str, done: impl FnOnce(Option<String>) + Send + 'static) {
        let (label, js) = (label.to_string(), js.to_string());
        let _ = app.run_on_main_thread(move || {
            let view = WIDGETS.with(|w| w.borrow().get(&label).cloned());
            match view {
                Some(view) => view.evaluate_javascript(&js, None, None, None::<&gtk::gio::Cancellable>, move |result| {
                    done(result.ok().map(|value| value.to_str().to_string()));
                }),
                None => done(None),
            }
        });
    }

    // Cookies go through WebKit's cookie manager directly (libsoup cookies keep the
    // domain exactly, unlike the cookie crate used by Tauri's helpers).
    fn cookie_manager(label: &str) -> Option<webkit2gtk::CookieManager> {
        use webkit2gtk::WebContextExt;
        WIDGETS.with(|w| w.borrow().get(label).and_then(|v| v.context()).and_then(|c| c.cookie_manager()))
    }

    fn from_soup(mut c: soup::Cookie) -> Option<super::PageCookie> {
        let domain = c.domain()?.to_string();
        let expires = c.expires().map(|d| d.to_unix() as f64);
        let same_site = match c.same_site_policy() {
            soup::SameSitePolicy::Strict => "strict",
            soup::SameSitePolicy::Lax => "lax",
            _ => "no_restriction",
        };
        Some(super::PageCookie {
            name: c.name()?.to_string(),
            value: c.value().map(|v| v.to_string()).unwrap_or_default(),
            host_only: !domain.starts_with('.'),
            domain,
            path: c.path().map(|p| p.to_string()).unwrap_or_else(|| "/".into()),
            secure: c.is_secure(),
            http_only: c.is_http_only(),
            session: expires.is_none(),
            expires,
            same_site: Some(same_site.into()),
        })
    }

    fn to_soup(c: &super::PageCookie) -> soup::Cookie {
        let mut cookie = soup::Cookie::new(&c.name, &c.value, &c.store_domain(), &c.path, -1);
        cookie.set_http_only(c.http_only);
        cookie.set_secure(c.secure);
        if let Some(expires) = c.expires.and_then(|e| gtk::glib::DateTime::from_unix_utc(e as i64).ok()) {
            cookie.set_expires(&expires);
        }
        match c.same_site.as_deref() {
            Some("strict") => cookie.set_same_site_policy(soup::SameSitePolicy::Strict),
            Some("lax") => cookie.set_same_site_policy(soup::SameSitePolicy::Lax),
            Some("no_restriction") => cookie.set_same_site_policy(soup::SameSitePolicy::None),
            _ => {}
        }
        cookie
    }

    const COOKIE_TIMEOUT: Duration = Duration::from_secs(15);

    pub fn read_cookies(app: &AppHandle, label: &str, url: &str) -> Vec<super::PageCookie> {
        use webkit2gtk::CookieManagerExt;
        let (label, url) = (label.to_string(), url.to_string());
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = app.run_on_main_thread(move || match cookie_manager(&label) {
            Some(manager) => manager.cookies(&url, None::<&gtk::gio::Cancellable>, move |result| {
                let _ = tx.send(result.map(|list| list.into_iter().filter_map(from_soup).collect()).unwrap_or_default());
            }),
            None => drop(tx.send(Vec::new())),
        });
        rx.recv_timeout(COOKIE_TIMEOUT).unwrap_or_default()
    }

    pub fn write_cookies(app: &AppHandle, label: &str, remove: Vec<super::PageCookie>, add: Vec<super::PageCookie>) -> Result<(), String> {
        use webkit2gtk::CookieManagerExt;
        let label = label.to_string();
        let total = remove.len() + add.len();
        let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let _ = app.run_on_main_thread(move || {
            let Some(manager) = cookie_manager(&label) else {
                let _ = tx.send(Err("the page is gone".into()));
                return;
            };
            if total == 0 {
                let _ = tx.send(Ok(()));
            }
            for c in &remove {
                let tx = tx.clone();
                manager.delete_cookie(&mut to_soup(c), None::<&gtk::gio::Cancellable>, move |r| drop(tx.send(r.map_err(|e| e.to_string()))));
            }
            for c in &add {
                let tx = tx.clone();
                manager.add_cookie(&mut to_soup(c), None::<&gtk::gio::Cancellable>, move |r| drop(tx.send(r.map_err(|e| e.to_string()))));
            }
        });
        for _ in 0..total.max(1) {
            rx.recv_timeout(COOKIE_TIMEOUT).map_err(|_| "the cookie store did not answer".to_string())??;
        }
        Ok(())
    }
}
