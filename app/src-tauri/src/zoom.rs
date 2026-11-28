//! Page zoom, as in Chrome: Ctrl+plus / Ctrl+minus / Ctrl+0 and Ctrl+mouse wheel, in
//! Chrome's steps. One level per site (x.com, discord.com, ...) for every ID on this PC,
//! remembered across restarts in zoom.json (nothing private: site names and numbers).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use tauri::AppHandle;
use url::Url;

/// Chrome's zoom steps.
pub const LEVELS: [f64; 17] = [0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0];

const FILE: &str = "zoom.json";

struct Store {
    path: PathBuf,
    sites: HashMap<String, f64>,
}

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();

fn store(app: &AppHandle) -> &'static Mutex<Store> {
    STORE.get_or_init(|| {
        let path = crate::data_dir(app).join(FILE);
        let sites = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<HashMap<String, f64>>(&b).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, z)| z.is_finite())
            .map(|(s, z)| (s, nearest(z)))
            .collect();
        Mutex::new(Store { path, sites })
    })
}

/// The site a zoom level belongs to: the host without "www." / "mobile.".
pub fn site(url: &str) -> Option<String> {
    let host = Url::parse(url).ok()?.host_str()?.to_ascii_lowercase();
    let host = host.strip_prefix("www.").or_else(|| host.strip_prefix("mobile.")).unwrap_or(&host).to_string();
    (!host.is_empty()).then_some(host)
}

fn nearest(z: f64) -> f64 {
    *LEVELS.iter().min_by(|a, b| (*a - z).abs().total_cmp(&(*b - z).abs())).unwrap()
}

/// The next level for "in" / "out"; "reset" (or anything else) is 100%.
pub fn step(current: f64, direction: &str) -> f64 {
    match direction {
        "in" => LEVELS.iter().copied().find(|l| *l > current + 0.001).unwrap_or(LEVELS[LEVELS.len() - 1]),
        "out" => LEVELS.iter().rev().copied().find(|l| *l < current - 0.001).unwrap_or(LEVELS[0]),
        _ => 1.0,
    }
}

/// The zoom for a page at `url` (100% for anything without a saved level).
pub fn level_for(app: &AppHandle, url: &str) -> f64 {
    site(url).and_then(|s| store(app).lock().unwrap().sites.get(&s).copied()).unwrap_or(1.0)
}

/// Saves the level for `url`'s site; 100% removes the entry, as Chrome does.
pub fn set_for(app: &AppHandle, url: &str, level: f64) {
    let Some(site) = site(url) else { return };
    let mut s = store(app).lock().unwrap();
    if (level - 1.0).abs() < 0.001 {
        s.sites.remove(&site);
    } else {
        s.sites.insert(site, nearest(level));
    }
    if let Ok(json) = serde_json::to_vec_pretty(&s.sites) {
        let _ = std::fs::write(&s.path, json);
    }
}

/// The level each live page was last given, so a page is only told when it changes.
static APPLIED: Mutex<Vec<(String, f64)>> = Mutex::new(Vec::new());

/// Records that page `label` now has `level`; false when it already had it.
pub fn mark_applied(label: &str, level: f64) -> bool {
    let mut applied = APPLIED.lock().unwrap();
    match applied.iter_mut().find(|(l, _)| l == label) {
        Some((_, current)) if (*current - level).abs() < 0.001 => false,
        Some((_, current)) => {
            *current = level;
            true
        }
        // A new page starts at 100%: nothing to change.
        None => {
            applied.push((label.to_string(), level));
            (level - 1.0).abs() >= 0.001
        }
    }
}

/// The page is gone.
pub fn forget(label: &str) {
    APPLIED.lock().unwrap().retain(|(l, _)| l != label);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_like_chrome() {
        assert_eq!(step(1.0, "in"), 1.1);
        assert_eq!(step(1.0, "out"), 0.9);
        assert_eq!(step(1.25, "in"), 1.5);
        assert_eq!(step(5.0, "in"), 5.0);
        assert_eq!(step(0.25, "out"), 0.25);
        assert_eq!(step(1.75, "reset"), 1.0);
        // An odd stored value moves to the next real step.
        assert_eq!(step(1.2, "in"), 1.25);
        assert_eq!(step(1.2, "out"), 1.1);
    }

    #[test]
    fn applied_only_on_change() {
        assert!(!mark_applied("t-new", 1.0));
        assert!(mark_applied("t-new", 1.25));
        assert!(!mark_applied("t-new", 1.25));
        assert!(mark_applied("t-zoomed", 1.5));
        forget("t-new");
        assert!(mark_applied("t-new", 1.1));
    }

    #[test]
    fn sites() {
        assert_eq!(site("https://x.com/home").as_deref(), Some("x.com"));
        assert_eq!(site("https://www.x.com/a").as_deref(), Some("x.com"));
        assert_eq!(site("https://mobile.x.com/a").as_deref(), Some("x.com"));
        assert_eq!(site("https://discord.com/channels/@me").as_deref(), Some("discord.com"));
        assert_eq!(site("about:blank"), None);
        assert_eq!(nearest(1.26), 1.25);
    }
}
