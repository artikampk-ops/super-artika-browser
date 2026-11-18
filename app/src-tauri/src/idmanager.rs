//! The ID Manager (as 1.3.14): a small always-on-top window, toggled with Alt+Space, that
//! lists the signed-in user's profiles to open or close quickly. It is the shell UI at
//! `index.html#idmanager`.

use crate::AppState;
use tauri::{AppHandle, LogicalPosition, Manager, State, WebviewUrl, WebviewWindowBuilder};

const LABEL: &str = "idmanager";

/// Shows, hides or creates the window. Never call it on the main thread: creating a
/// window there waits for the main thread itself (Windows deadlock).
pub fn toggle(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(LABEL) {
        if window.is_visible().unwrap_or(false) {
            let _ = window.hide();
        } else {
            let _ = window.show();
            let _ = window.set_focus();
        }
        return;
    }
    let (width, height) = (340.0, 560.0);
    #[allow(unused_mut)]
    let mut builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html#idmanager".into()))
        .title("ID Manager")
        .inner_size(width, height)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focused(true);
    #[cfg(windows)]
    {
        // The same WebView2 browser as the rest of the app.
        builder = builder.data_directory(crate::pages::shared_user_data(app));
    }
    if let Ok(window) = builder.build() {
        if let Ok(Some(monitor)) = window.primary_monitor() {
            let size = monitor.size().to_logical::<f64>(monitor.scale_factor());
            let _ = window.set_position(LogicalPosition::new(size.width - width - 20.0, 50.0));
        }
    }
}

/// Global Alt+Space. Not fatal when another program owns the shortcut.
pub fn register_shortcut(app: &AppHandle) {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
    if app.plugin(tauri_plugin_global_shortcut::Builder::new().build()).is_err() {
        return;
    }
    let _ = app.global_shortcut().on_shortcut("alt+space", |app, _shortcut, event| {
        if event.state == ShortcutState::Pressed {
            // The shortcut arrives on the main thread.
            let app = app.clone();
            std::thread::spawn(move || toggle(&app));
        }
    });
}

#[tauri::command]
pub async fn toggle_id_manager(app: AppHandle) {
    toggle(&app);
}

/// Brings the main window to the front (after choosing a profile in the ID Manager).
#[tauri::command]
pub fn focus_main(app: AppHandle) {
    if let Some(window) = app.get_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// The signed-in user and the open tabs, for the ID Manager.
#[tauri::command]
pub fn current_view(state: State<'_, AppState>) -> Option<crate::SessionView> {
    state.session.lock().unwrap().current.clone()
}

/// Closes every tab of one of the user's profiles.
#[tauri::command]
pub async fn close_profile(app: AppHandle, state: State<'_, AppState>, key: String) -> Result<(), String> {
    let changes = state.pages.lock().unwrap().tabs.close_where(|t| t.key == key);
    crate::apply(&app, changes)
}

#[tauri::command]
pub fn pages_view(app: AppHandle) {
    crate::emit_pages(&app);
}
