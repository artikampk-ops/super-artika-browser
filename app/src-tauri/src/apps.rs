//! The other ARTIKA software on this PC (Windows only):
//! - ARTIKA Browser 1.3.x is removed once the switch has moved this PC to Super ARTIKA
//!   (1.3.x then leaves `super-artika-switch.json` in its data folder): since then its
//!   icon only opened Super ARTIKA. Its uninstaller keeps that data folder, so saved
//!   logins can still be read from it (logins.rs). A per-machine install needs an
//!   administrator and is left alone.
//! - Artika communication, the office messenger, is installed as its own app: the
//!   version pinned below, from its public release, and only when the download matches
//!   the pinned SHA-256. The installer is per-user and runs silently, so no administrator
//!   and no Windows prompt is needed. An older version is updated the same way; while it
//!   is open, only once nobody has used the PC for 10 minutes (the installer closes it),
//!   and it is opened again afterwards.
//! - The old Electron Artika communication (0.3/0.4) is removed once 0.5 has moved its
//!   account into its own folder (0.5 does that on its first start): that uninstaller
//!   deletes the account key it finds, so it must not run before.
//! Runs a minute after start and then every 6 hours. What it did goes to apps.log in the
//! data folder.

use crate::data_dir;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use tauri::AppHandle;
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use winreg::RegKey;

const COMM_VERSION: &str = "0.5.1";
const COMM_URL: &str = "https://github.com/artikampk-ops/artika-communication-releases/releases/download/v0.5.1/Artika-communication-0.5.1-setup.exe";
const COMM_SHA256: &str = "f912cd6c771e7dc80f222896afeb1e2dc12f0192ee587ae79c595a6d17e7b32a";
const COMM_MAX_BYTES: usize = 64 * 1024 * 1024;

const COMM_EXE: &str = "artika-communication.exe";
/// A running messenger is only updated once nobody has used the PC for this long: the
/// installer closes it, and it then asks for its password again.
const UPGRADE_IDLE: Duration = Duration::from_secs(10 * 60);

const FIRST_RUN: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// While an update waits for the PC to be idle.
const RETRY_SOON: Duration = Duration::from_secs(10 * 60);
const UNINSTALL_WAIT: Duration = Duration::from_secs(120);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const UNINSTALL_KEYS: [&str; 2] = [r"Software\Microsoft\Windows\CurrentVersion\Uninstall", r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"];

pub fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_RUN).await;
        loop {
            let worker = app.clone();
            let (lines, waiting) = tauri::async_runtime::spawn_blocking(move || run_once(&worker)).await.unwrap_or_default();
            log(&app, &lines);
            tokio::time::sleep(if waiting { RETRY_SOON } else { EVERY }).await;
        }
    });
}

/// One pass; returns what happened (nothing when there was nothing to do), and whether
/// an update is waiting for the PC to be idle.
fn run_once(app: &AppHandle) -> (Vec<String>, bool) {
    let mut lines = vec![];
    remove_old_browser(&mut lines);
    let waiting = install_communication(app, &mut lines);
    remove_old_communication(&mut lines);
    (lines, waiting)
}

// ---- Programs and Features entries ----

#[derive(Clone, Debug)]
struct Entry {
    per_user: bool,
    path: String,
    name: String,
    version: String,
    uninstall: String,
    quiet: Option<String>,
}

impl Entry {
    /// "ARTIKA Browser 1.3.16": electron-builder already puts the version in the name.
    fn label(&self) -> String {
        if self.version.is_empty() || self.name.ends_with(&self.version) {
            self.name.clone()
        } else {
            format!("{} {}", self.name, self.version)
        }
    }
}

fn entries() -> Vec<Entry> {
    let mut out = vec![];
    for (hive, per_user) in [(HKEY_CURRENT_USER, true), (HKEY_LOCAL_MACHINE, false)] {
        let root = RegKey::predef(hive);
        for base in UNINSTALL_KEYS {
            let Ok(list) = root.open_subkey(base) else { continue };
            for sub in list.enum_keys().flatten() {
                let Ok(key) = list.open_subkey(&sub) else { continue };
                let Ok(name) = key.get_value::<String, _>("DisplayName") else { continue };
                out.push(Entry {
                    per_user,
                    path: format!(r"{base}\{sub}"),
                    name,
                    version: key.get_value("DisplayVersion").unwrap_or_default(),
                    uninstall: key.get_value("UninstallString").unwrap_or_default(),
                    quiet: key.get_value("QuietUninstallString").ok(),
                });
            }
        }
    }
    out
}

fn still_listed(entry: &Entry) -> bool {
    let hive = if entry.per_user { HKEY_CURRENT_USER } else { HKEY_LOCAL_MACHINE };
    RegKey::predef(hive).open_subkey(&entry.path).is_ok()
}

fn is_old_browser(e: &Entry) -> bool {
    e.name.starts_with("ARTIKA Browser")
}

/// The Electron messenger (0.3/0.4): electron-builder's uninstaller has the app's name.
fn is_old_communication(e: &Entry) -> bool {
    e.name.starts_with("Artika communication") && e.uninstall.contains("Uninstall Artika communication")
}

/// The Rust messenger (0.5 and later).
fn is_communication(e: &Entry) -> bool {
    e.name.starts_with("Artika communication") && !is_old_communication(e)
}

fn version_parts(v: &str) -> Vec<u64> {
    v.trim().trim_start_matches('v').split(['.', '-', '+']).map_while(|p| p.parse().ok()).collect()
}

fn at_least(version: &str, wanted: &str) -> bool {
    let (mut a, mut b) = (version_parts(version), version_parts(wanted));
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a >= b
}

/// `"C:\path\Uninstall X.exe" /currentuser` -> (program, arguments).
fn split_command(command: &str) -> Option<(PathBuf, Vec<String>)> {
    let command = command.trim();
    let (program, rest) = if let Some(quoted) = command.strip_prefix('"') {
        let end = quoted.find('"')?;
        (&quoted[..end], &quoted[end + 1..])
    } else {
        let end = command.to_ascii_lowercase().find(".exe")? + 4;
        (&command[..end], &command[end..])
    };
    Some((PathBuf::from(program), rest.split_whitespace().map(str::to_string).collect()))
}

fn hidden(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

fn running(image: &str) -> bool {
    hidden("tasklist")
        .args(["/FI", &format!("IMAGENAME eq {image}"), "/NH", "/FO", "CSV"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_ascii_lowercase().contains(&format!("\"{}\"", image.to_ascii_lowercase())))
        .unwrap_or(false)
}

/// Runs the entry's uninstaller silently and waits until it is gone from the list (NSIS
/// uninstallers copy themselves away and return at once).
fn uninstall(entry: &Entry) -> Result<(), String> {
    let command = entry.quiet.clone().unwrap_or_else(|| entry.uninstall.clone());
    let (program, mut args) = split_command(&command).ok_or("no uninstaller")?;
    if !program.exists() {
        return Err(format!("uninstaller missing: {}", program.display()));
    }
    if !args.iter().any(|a| a.eq_ignore_ascii_case("/S")) {
        args.push("/S".into());
    }
    hidden(&program).args(&args).status().map_err(|e| e.to_string())?;
    let started = Instant::now();
    while started.elapsed() < UNINSTALL_WAIT {
        if !still_listed(entry) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    Err("still installed after 2 minutes".into())
}

// ---- ARTIKA Browser 1.3.x ----

fn local_app_data() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

/// Written by 1.3.15+ when it moved this PC to Super ARTIKA.
fn switched_to_super_artika() -> bool {
    local_app_data().is_some_and(|d| d.join("ARTIKA Browser").join("User Data").join("super-artika-switch.json").exists())
}

fn remove_old_browser(lines: &mut Vec<String>) {
    let old: Vec<Entry> = entries().into_iter().filter(is_old_browser).collect();
    if old.is_empty() || !switched_to_super_artika() {
        return;
    }
    let mut removed = false;
    for entry in old {
        if !entry.per_user {
            lines.push(format!("{} is installed for all users; it needs an administrator to remove", entry.label()));
            continue;
        }
        // Since the switch it only opens Super ARTIKA, so nothing is lost by closing it.
        let _ = hidden("taskkill").args(["/F", "/IM", "ARTIKA Browser.exe"]).output();
        match uninstall(&entry) {
            Ok(()) => {
                removed = true;
                lines.push(format!("removed {}", entry.label()));
            }
            Err(e) => lines.push(format!("could not remove {}: {e}", entry.label())),
        }
    }
    if removed {
        // Its desktop icon is gone with it; users find Super ARTIKA in the same place.
        if let Some(exe) = local_app_data().map(|d| d.join("Super ARTIKA").join("super-artika.exe")) {
            if let Err(e) = ensure_desktop_shortcut("Super ARTIKA", &exe) {
                lines.push(format!("desktop icon for Super ARTIKA: {e}"));
            }
        }
    }
}

// ---- Artika communication ----

/// Installs or updates the messenger. Returns true while an update waits for the PC to
/// be idle (the messenger is open and someone is using the PC).
fn install_communication(app: &AppHandle, lines: &mut Vec<String>) -> bool {
    let installed: Vec<Entry> = entries().into_iter().filter(is_communication).collect();
    if installed.iter().any(|e| at_least(&e.version, COMM_VERSION)) {
        return false;
    }
    let update = !installed.is_empty();
    let was_open = running(COMM_EXE);
    if was_open && idle_time() < UPGRADE_IDLE {
        return true;
    }
    match download_and_install(app) {
        Ok(()) => {
            lines.push(format!("{} Artika communication {COMM_VERSION}", if update { "updated to" } else { "installed" }));
            // The installer closed it: open it again, as it was.
            if was_open {
                if let Some(exe) = local_app_data().map(|d| d.join("Artika communication").join(COMM_EXE)) {
                    let _ = Command::new(exe).spawn();
                }
            }
        }
        Err(e) => lines.push(format!("could not install Artika communication {COMM_VERSION}: {e}")),
    }
    false
}

/// How long since the last keyboard or mouse input anywhere on this PC.
fn idle_time() -> Duration {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: a correctly sized LASTINPUTINFO that lives for the call.
    unsafe {
        if GetLastInputInfo(&mut info).as_bool() {
            Duration::from_millis(u64::from(GetTickCount().wrapping_sub(info.dwTime)))
        } else {
            Duration::ZERO
        }
    }
}

fn download_and_install(app: &AppHandle) -> Result<(), String> {
    let bytes = tauri::async_runtime::block_on(async {
        let client = reqwest::Client::builder().timeout(Duration::from_secs(10 * 60)).build().map_err(|e| e.to_string())?;
        let response = client.get(COMM_URL).send().await.map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("download failed: {}", response.status()));
        }
        if response.content_length().is_some_and(|n| n as usize > COMM_MAX_BYTES) {
            return Err("download too large".into());
        }
        let bytes = response.bytes().await.map_err(|e| e.to_string())?;
        if bytes.len() > COMM_MAX_BYTES {
            return Err("download too large".into());
        }
        Ok(bytes)
    })?;
    let digest = hex(&Sha256::digest(&bytes));
    if digest != COMM_SHA256 {
        return Err(format!("the download does not match the expected file (SHA-256 {digest})"));
    }
    let dir = data_dir(app).join("apps");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let setup = dir.join(format!("Artika-communication-{COMM_VERSION}-setup.exe"));
    std::fs::write(&setup, &bytes).map_err(|e| e.to_string())?;
    let result = hidden(&setup).arg("/S").status();
    let _ = std::fs::remove_file(&setup);
    let status = result.map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("the installer stopped with code {}", status.code().unwrap_or(-1)));
    }
    if !entries().iter().any(|e| is_communication(e) && at_least(&e.version, COMM_VERSION)) {
        return Err("the installer finished but the app is not listed".into());
    }
    Ok(())
}

/// The old Electron messenger's account key, until 0.5 has moved it.
fn old_account_waiting() -> bool {
    std::env::var_os("APPDATA").is_some_and(|d| {
        let dir = PathBuf::from(d).join("Artika communication");
        dir.join("identity.enc").exists() || dir.join("identity.enc.tmp").exists()
    })
}

fn remove_old_communication(lines: &mut Vec<String>) {
    let old: Vec<Entry> = entries().into_iter().filter(is_old_communication).collect();
    if old.is_empty() || !entries().iter().any(|e| is_communication(e) && at_least(&e.version, COMM_VERSION)) {
        return;
    }
    // Its uninstaller deletes the account key it finds: wait until 0.5 has moved it.
    if old_account_waiting() || running("Artika communication.exe") {
        return;
    }
    for entry in old {
        if !entry.per_user {
            lines.push(format!("{} is installed for all users; it needs an administrator to remove", entry.label()));
            continue;
        }
        match uninstall(&entry) {
            Ok(()) => lines.push(format!("removed {}", entry.label())),
            Err(e) => lines.push(format!("could not remove {}: {e}", entry.label())),
        }
    }
    // Both versions used the same shortcut name; the old uninstaller took it away.
    if let Some(exe) = local_app_data().map(|d| d.join("Artika communication").join("artika-communication.exe")) {
        if exe.exists() {
            let _ = ensure_desktop_shortcut("Artika communication", &exe);
            let _ = ensure_start_menu_shortcut("Artika communication", &exe);
        }
    }
}

// ---- shortcuts and log ----

fn ensure_desktop_shortcut(name: &str, target: &Path) -> Result<(), String> {
    let desktop = std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Desktop")).ok_or("no desktop folder")?;
    ensure_shortcut(&desktop.join(format!("{name}.lnk")), target)
}

fn ensure_start_menu_shortcut(name: &str, target: &Path) -> Result<(), String> {
    let programs = std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs")).ok_or("no Start menu folder")?;
    ensure_shortcut(&programs.join(format!("{name}.lnk")), target)
}

/// Creates the .lnk with Windows' own shell object, unless it exists.
fn ensure_shortcut(link: &Path, target: &Path) -> Result<(), String> {
    if link.exists() {
        return Ok(());
    }
    if !target.exists() {
        return Err(format!("{} is missing", target.display()));
    }
    let quote = |p: &Path| p.display().to_string().replace('\'', "''");
    let script = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}');$s.TargetPath='{}';$s.WorkingDirectory='{}';$s.Save()",
        quote(link),
        quote(target),
        quote(target.parent().unwrap_or(target))
    );
    let status = hidden("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", &script]).status().map_err(|e| e.to_string())?;
    if status.success() && link.exists() {
        Ok(())
    } else {
        Err("could not create the shortcut".into())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Appends to apps.log, keeping the last 200 lines.
fn log(app: &AppHandle, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    let path = data_dir(app).join("apps.log");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let mut all: Vec<String> = std::fs::read_to_string(&path).unwrap_or_default().lines().map(str::to_string).collect();
    all.extend(lines.iter().map(|l| format!("{now} {l}")));
    let keep = all.len().saturating_sub(200);
    if let Ok(mut file) = std::fs::File::create(&path) {
        let _ = file.write_all((all[keep..].join("\n") + "\n").as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, version: &str, uninstall: &str) -> Entry {
        Entry { per_user: true, path: String::new(), name: name.into(), version: version.into(), uninstall: uninstall.into(), quiet: None }
    }

    #[test]
    fn tells_the_apps_apart() {
        let browser = entry("ARTIKA Browser 1.3.16", "1.3.16", r#""C:\Users\a\AppData\Local\Programs\artika-browser\Uninstall ARTIKA Browser.exe" /currentuser"#);
        let old = entry("Artika communication 0.4.2", "0.4.2", r#""C:\Users\a\AppData\Local\Programs\artika-communication\Uninstall Artika communication.exe" /currentuser"#);
        let new = entry("Artika communication", "0.5.0", r#""C:\Users\a\AppData\Local\Artika communication\uninstall.exe""#);
        let super_artika = entry("Super ARTIKA", "0.11.5", r#""C:\Users\a\AppData\Local\Super ARTIKA\uninstall.exe""#);
        assert!(is_old_browser(&browser) && !is_old_browser(&super_artika));
        assert!(is_old_communication(&old) && !is_communication(&old));
        assert!(is_communication(&new) && !is_old_communication(&new));
        assert!(!is_communication(&super_artika) && !is_old_browser(&new));
    }

    #[test]
    fn labels() {
        assert_eq!(entry("ARTIKA Browser 1.3.16", "1.3.16", "").label(), "ARTIKA Browser 1.3.16");
        assert_eq!(entry("Artika communication", "0.5.0", "").label(), "Artika communication 0.5.0");
    }

    #[test]
    fn versions() {
        assert!(at_least("0.5.0", "0.5.0"));
        assert!(at_least("0.5.1", "0.5.0"));
        assert!(at_least("0.10.0", "0.5.0"));
        assert!(!at_least("0.4.9", "0.5.0"));
        assert!(!at_least("", "0.5.0"));
        assert!(at_least("v0.5", "0.5.0"));
    }

    #[test]
    fn splits_uninstall_commands() {
        let (p, a) = split_command(r#""C:\Programs\x\Uninstall ARTIKA Browser.exe" /currentuser /S"#).unwrap();
        assert_eq!(p, PathBuf::from(r"C:\Programs\x\Uninstall ARTIKA Browser.exe"));
        assert_eq!(a, vec!["/currentuser", "/S"]);
        let (p, a) = split_command(r"C:\x\uninstall.exe").unwrap();
        assert_eq!(p, PathBuf::from(r"C:\x\uninstall.exe"));
        assert!(a.is_empty());
        assert!(split_command("").is_none());
    }

    #[test]
    fn hashes() {
        assert_eq!(hex(&Sha256::digest(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
