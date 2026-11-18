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
}

pub type Events = Arc<dyn Fn(PageEvent) + Send + Sync>;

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
    engine::cookies(app, label, url)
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
            let (popup_events, popup_label) = (events, label.clone());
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

    pub fn cookies(app: &AppHandle, label: &str, url: &str) -> Vec<(String, String)> {
        let (label, url) = (label.to_string(), url.to_string());
        on_main(app, move || {
            let mut out = Vec::new();
            with_page(&label, |w| {
                if let Ok(list) = w.cookies_for_url(&url) {
                    out = list.iter().map(|c| (c.name().to_string(), c.value().to_string())).collect();
                }
            });
            out
        })
        .unwrap_or_default()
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
    use tauri::webview::{NewWindowResponse, PageLoadEvent, WebviewBuilder};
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
        let builder = WebviewBuilder::new(&spec.label, WebviewUrl::External(spec.url.clone()))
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
        let builder = builder.on_new_window(move |url, _features| {
            popup_events(PageEvent::NewWindow { label: popup_label.clone(), url });
            NewWindowResponse::Deny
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

    pub fn cookies(app: &AppHandle, label: &str, url: &str) -> Vec<(String, String)> {
        let (Some(webview), Ok(url)) = (app.get_webview(label), Url::parse(url)) else { return Vec::new() };
        webview
            .cookies_for_url(url)
            .map(|list| list.iter().map(|c| (c.name().to_string(), c.value().to_string())).collect())
            .unwrap_or_default()
    }
}
