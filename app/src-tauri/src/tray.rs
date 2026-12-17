//! The tray icon: closing the window keeps Super ARTIKA running in the background, so the
//! X and Discord checks go on and new notifications come as Windows notifications. The
//! tray icon opens the window again; its menu also quits for real.

use std::sync::atomic::{AtomicBool, Ordering};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};
use tauri_plugin_notification::NotificationExt;

/// The tray icon is there (closing the window then only hides it).
static TRAY: AtomicBool = AtomicBool::new(false);
/// "Quit" was chosen: the window really closes.
static QUITTING: AtomicBool = AtomicBool::new(false);
/// The "still running" note was shown this run.
static TOLD: AtomicBool = AtomicBool::new(false);

pub fn keeps_running() -> bool {
    TRAY.load(Ordering::Relaxed) && !QUITTING.load(Ordering::Relaxed)
}

pub fn create(app: &AppHandle) {
    let built = (|| -> tauri::Result<()> {
        let open = MenuItem::with_id(app, "open", "Open Super ARTIKA", true, None::<&str>)?;
        let quit = MenuItem::with_id(app, "quit", "Quit Super ARTIKA", true, None::<&str>)?;
        let menu = Menu::with_items(app, &[&open, &quit])?;
        let mut tray = TrayIconBuilder::with_id("main")
            .tooltip("Super ARTIKA")
            .menu(&menu)
            .show_menu_on_left_click(false)
            .on_menu_event(|app, event| match event.id.as_ref() {
                "open" => show_main(app),
                "quit" => {
                    QUITTING.store(true, Ordering::Relaxed);
                    crate::save_tabs(app, true);
                    app.exit(0);
                }
                _ => {}
            })
            .on_tray_icon_event(|tray, event| {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                    show_main(tray.app_handle());
                }
            });
        if let Some(icon) = app.default_window_icon() {
            tray = tray.icon(icon.clone());
        }
        tray.build(app)?;
        Ok(())
    })();
    // Without a tray (some Linux desktops), closing the window quits as before.
    TRAY.store(built.is_ok(), Ordering::Relaxed);
}

pub fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

pub fn hide_main(app: &AppHandle) {
    if let Some(window) = app.get_window("main") {
        let _ = window.hide();
    }
    if !TOLD.swap(true, Ordering::Relaxed) {
        toast(app, "Super ARTIKA is still running", "X and Discord notifications keep coming. Click the ARTIKA icon by the clock to open it, or right-click it to quit.");
    }
}

fn toast(app: &AppHandle, title: &str, body: &str) {
    let _ = app.notification().builder().title(title).body(body).show();
}

/// A new notification (already filtered by the shell): also a Windows notification when
/// the window is closed to the tray, minimized or behind another program.
#[tauri::command]
pub fn desktop_notify(app: AppHandle, title: String, body: String) {
    let away = app.get_window("main").is_none_or(|w| !w.is_visible().unwrap_or(false) || w.is_minimized().unwrap_or(false) || !w.is_focused().unwrap_or(false));
    if away {
        let title: String = title.chars().take(120).collect();
        let body: String = body.chars().take(240).collect();
        toast(&app, &title, &body);
    }
}
