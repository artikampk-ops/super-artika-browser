//! Notifications inbox (as 1.3.14: in the app only, no system pop-ups).
//!
//! Sources:
//! - Loaded pages: the page's own notifications (inject.js hooks `Notification`), picked
//!   up every 4 s, and the unread count in the page title, e.g. "(3) Home / X".
//! - X profiles whose pages are suspended: X's unread count, checked every 90 s with the
//!   cookies remembered from when the page was last loaded, so no page has to stay open.
//!   One failed check stops checks for that profile until its page is loaded again.
//!   X's badge API counts things the page does not show (message requests, items already
//!   seen elsewhere), so its first answer after a profile goes offline is only a baseline:
//!   a notice is added only when the count rises above X's own earlier answer. (Comparing
//!   it with the page title made the same phantom notice come back every time.)
//!
//! The inbox holds at most 200 items per signed-in user and drops repeats within 15 s.

use crate::{pages, AppState};
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

const CAP: usize = 200;
const REPEAT_WINDOW_MS: i64 = 15_000;
const TICK: Duration = Duration::from_secs(4);
/// Every 15 ticks (60 s): remember the X cookies of loaded pages.
const COOKIE_TICKS: u64 = 15;
/// Every 22 ticks (~90 s): check suspended X profiles.
const BACKGROUND_TICKS: u64 = 22;

const DRAIN_JS: &str = "(() => { try { return JSON.stringify(window.__artikaSite ? window.__artikaSite.drain().filter(e => e.type === 'notification' || e.type === 'follow') : []); } catch (e) { return '[]'; } })()";

/// The public bearer token x.com's own web client sends with every API call. It names
/// the web app, not a user; the user is identified by the cookies.
const X_WEB_BEARER: &str = "AAAAAAAAAAAAAAAAAAAAANRILgAAAAAAnNwIzUejRCOuH5E6I8xnZz4puTs%3D1Zv7ttfk8LF81IUq16cHjhLTvJu4FA33AGWWjCpTnA";
const X_BADGE_URL: &str = "https://x.com/i/api/2/badge_count/badge_count.json?supports_ntab_urt=1";

#[derive(Clone, Serialize)]
pub struct Notice {
    pub id: u64,
    /// The profile's storage key (x-u3-p12 / d-u3-a0).
    pub key: String,
    pub kind: String,
    pub profile: i64,
    pub owner: i64,
    pub title: String,
    pub body: String,
    /// Milliseconds since 1970.
    pub at: i64,
    pub read: bool,
}

#[derive(Clone, Serialize)]
pub struct InboxView {
    pub items: Vec<Notice>,
    /// Unread count per profile key, as the site shows it.
    pub counts: HashMap<String, u32>,
}

#[derive(Clone)]
struct Remembered {
    kind: String,
    profile: i64,
    owner: i64,
    cookies: Vec<(String, String)>,
    user_agent: String,
}

#[derive(Default)]
pub struct Inbox {
    items: VecDeque<Notice>,
    next: u64,
    counts: HashMap<String, u32>,
    remembered: HashMap<String, Remembered>,
    stopped: HashSet<String>,
    /// X's badge count at the last background check, per offline profile.
    baseline: HashMap<String, u32>,
    /// The count in each loaded page's title, by webview label.
    title_counts: HashMap<String, u32>,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// The unread count at the start of a page title: "(3) Home / X" → 3.
pub fn title_count(title: &str) -> Option<u32> {
    let rest = title.trim_start().strip_prefix('(')?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let after = &rest[digits.len()..];
    if digits.is_empty() || !(after.starts_with(')') || after.starts_with("+)")) {
        return None;
    }
    digits.parse().ok()
}

impl Inbox {
    #[allow(clippy::too_many_arguments)]
    pub fn add(&mut self, key: &str, kind: &str, profile: i64, owner: i64, title: &str, body: &str, at: i64) -> bool {
        let title: String = title.chars().take(120).collect();
        let body: String = body.chars().take(200).collect();
        if self.items.iter().any(|n| n.key == key && n.title == title && n.body == body && (at - n.at).abs() < REPEAT_WINDOW_MS) {
            return false;
        }
        self.next += 1;
        self.items.push_front(Notice { id: self.next, key: key.into(), kind: kind.into(), profile, owner, title, body, at, read: false });
        self.items.truncate(CAP);
        true
    }

    pub fn set_count(&mut self, key: &str, count: u32) -> bool {
        self.counts.insert(key.to_string(), count) != Some(count)
    }

    /// Records one page's title count and sets the account's count from its loaded tabs.
    pub fn title_count_for(&mut self, key: &str, label: &str, count: u32, siblings: &[String]) -> bool {
        self.title_counts.insert(label.to_string(), count);
        let best = siblings.iter().chain(std::iter::once(&label.to_string())).filter_map(|l| self.title_counts.get(l)).copied().max().unwrap_or(count);
        self.set_count(key, best)
    }

    /// A background (badge API) count for an offline profile. Returns how many are new
    /// since the last check, if any; the first check only sets the baseline.
    pub fn background_count(&mut self, key: &str, count: u32) -> Option<u32> {
        let before = self.baseline.insert(key.to_string(), count)?;
        if count > before {
            let more = count - before;
            let shown = self.counts.get(key).copied().unwrap_or(0);
            self.counts.insert(key.to_string(), shown.saturating_add(more));
            Some(more)
        } else {
            if count == 0 {
                // Read elsewhere (e.g. on the phone).
                self.counts.insert(key.to_string(), 0);
            }
            None
        }
    }

    /// A profile's page is loaded again: its title is the count from now on.
    pub fn forget_baselines_except(&mut self, offline: impl Fn(&str) -> bool) {
        self.baseline.retain(|k, _| offline(k));
    }

    pub fn view(&self) -> InboxView {
        InboxView { items: self.items.iter().cloned().collect(), counts: self.counts.clone() }
    }

    pub fn clear_all(&mut self) {
        *self = Inbox::default();
    }
}

fn emit(app: &AppHandle) {
    let view = app.state::<AppState>().inbox.lock().unwrap().view();
    let _ = app.emit("inbox", view);
}

/// A loaded page's title changed: take the unread count from it. With several tabs of one
/// account, the highest count among its loaded tabs (a tab whose page shows no count, e.g.
/// a profile page or a settings page, must not clear it and make it flicker).
pub fn title_changed(app: &AppHandle, key: &str, label: &str, title: &str, siblings: &[String]) {
    let changed = app.state::<AppState>().inbox.lock().unwrap().title_count_for(key, label, title_count(title).unwrap_or(0), siblings);
    if changed {
        emit(app);
    }
}

/// A page event: a notification, or a follow (for the following counter).
#[derive(serde::Deserialize)]
struct PageNotice {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    target: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    at: i64,
}

#[derive(Clone)]
struct LiveTab {
    label: String,
    key: String,
    kind: String,
    profile: i64,
    owner: i64,
}

fn live_tabs(app: &AppHandle) -> Vec<LiveTab> {
    let state = app.state::<AppState>();
    let p = state.pages.lock().unwrap();
    p.tabs
        .all()
        .iter()
        .filter_map(|t| t.label.clone().map(|label| LiveTab { label, key: t.key.clone(), kind: t.kind.clone(), profile: t.profile, owner: t.owner }))
        .collect()
}

pub fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut tick: u64 = 0;
        loop {
            tokio::time::sleep(TICK).await;
            tick += 1;
            let state = app.state::<AppState>();
            let Some(me) = state.session.lock().unwrap().current.as_ref().map(|c| c.user.id) else { continue };
            let tabs = live_tabs(&app);

            // 1. Notifications the loaded pages tried to show.
            for tab in &tabs {
                let (app2, tab2) = (app.clone(), tab.clone());
                pages::run_script(&app, &tab.label, DRAIN_JS, move |result| {
                    let Some(list) = result.and_then(|json| serde_json::from_str::<Vec<PageNotice>>(&json).ok()) else { return };
                    if list.is_empty() {
                        return;
                    }
                    let mut added = false;
                    {
                        let state = app2.state::<AppState>();
                        let mut inbox = state.inbox.lock().unwrap();
                        for n in list {
                            let at = if n.at > 0 { n.at } else { now_ms() };
                            if n.kind == "follow" {
                                if tab2.kind == "x" {
                                    crate::follows::note(me, tab2.profile, &n.target, at);
                                }
                                continue;
                            }
                            added |= inbox.add(&tab2.key, &tab2.kind, tab2.profile, tab2.owner, &n.title, &n.body, at);
                        }
                    }
                    if added {
                        emit(&app2);
                    }
                });
            }

            // 2. Remember the X cookies of the user's own loaded X profiles.
            if tick % COOKIE_TICKS == 1 {
                let mut done = HashSet::new();
                for tab in tabs.iter().filter(|t| t.kind == "x" && t.owner == me) {
                    if !done.insert(tab.key.clone()) {
                        continue;
                    }
                    let (app2, label) = (app.clone(), tab.label.clone());
                    let cookies = tauri::async_runtime::spawn_blocking(move || pages::cookies(&app2, &label, "https://x.com/")).await.unwrap_or_default();
                    if !(cookies.iter().any(|(n, _)| n == "auth_token") && cookies.iter().any(|(n, _)| n == "ct0")) {
                        continue;
                    }
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    pages::run_script(&app, &tab.label, "navigator.userAgent", move |ua| drop(tx.send(ua)));
                    let user_agent = tokio::time::timeout(Duration::from_secs(5), rx).await.ok().and_then(|r| r.ok()).flatten().unwrap_or_default();
                    let mut inbox = state.inbox.lock().unwrap();
                    inbox.stopped.remove(&tab.key);
                    inbox.remembered.insert(tab.key.clone(), Remembered { kind: tab.kind.clone(), profile: tab.profile, owner: tab.owner, cookies, user_agent });
                }
            }

            // 3. Suspended X profiles: ask X for the unread count.
            if tick % BACKGROUND_TICKS == 0 {
                let live: HashSet<String> = tabs.iter().map(|t| t.key.clone()).collect();
                let jobs: Vec<(String, Remembered)> = {
                    let mut inbox = state.inbox.lock().unwrap();
                    inbox.forget_baselines_except(|k| !live.contains(k));
                    inbox.remembered.iter().filter(|(k, r)| r.owner == me && !live.contains(*k) && !inbox.stopped.contains(*k)).map(|(k, r)| (k.clone(), r.clone())).collect()
                };
                for (key, remembered) in jobs {
                    let result = x_unread(&remembered).await;
                    let mut changed = false;
                    {
                        let mut inbox = state.inbox.lock().unwrap();
                        match result {
                            Some(count) => {
                                let shown = inbox.counts.get(&key).copied();
                                if let Some(more) = inbox.background_count(&key, count) {
                                    let title = format!("{more} new on X");
                                    inbox.add(&key, &remembered.kind, remembered.profile, remembered.owner, &title, "Open the profile to see them.", now_ms());
                                }
                                changed = inbox.counts.get(&key).copied() != shown;
                            }
                            None => {
                                inbox.stopped.insert(key.clone());
                                inbox.remembered.remove(&key);
                            }
                        }
                    }
                    if changed {
                        emit(&app);
                    }
                }
            }
        }
    });
}

/// X's unread count (notifications + messages) for a profile, from its cookies alone.
async fn x_unread(profile: &Remembered) -> Option<u32> {
    let ct0 = profile.cookies.iter().find(|(n, _)| n == "ct0")?.1.clone();
    let cookie_header = profile.cookies.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; ");
    let client = reqwest::Client::builder().timeout(Duration::from_secs(12)).redirect(reqwest::redirect::Policy::none()).build().ok()?;
    let mut request = client
        .get(X_BADGE_URL)
        .header("authorization", format!("Bearer {X_WEB_BEARER}"))
        .header("x-csrf-token", ct0)
        .header("x-twitter-auth-type", "OAuth2Session")
        .header("x-twitter-active-user", "yes")
        .header("cookie", cookie_header);
    if !profile.user_agent.is_empty() {
        request = request.header("user-agent", &profile.user_agent);
    }
    let response = request.send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body: serde_json::Value = response.json().await.ok()?;
    let total = body.get("total_unread_count").and_then(|v| v.as_u64()).unwrap_or_else(|| {
        body.get("ntab_unread_count").and_then(|v| v.as_u64()).unwrap_or(0) + body.get("dm_unread_count").and_then(|v| v.as_u64()).unwrap_or(0)
    });
    Some(total.min(u32::MAX as u64) as u32)
}

// ---------------- commands ----------------

#[tauri::command]
pub fn inbox(state: State<'_, AppState>) -> InboxView {
    state.inbox.lock().unwrap().view()
}

/// Marks one notice read, or all when `id` is missing.
#[tauri::command]
pub fn inbox_read(app: AppHandle, state: State<'_, AppState>, id: Option<u64>) {
    for n in state.inbox.lock().unwrap().items.iter_mut().filter(|n| id.is_none_or(|id| n.id == id)) {
        n.read = true;
    }
    emit(&app);
}

#[tauri::command]
pub fn inbox_dismiss(app: AppHandle, state: State<'_, AppState>, id: u64) {
    state.inbox.lock().unwrap().items.retain(|n| n.id != id);
    emit(&app);
}

#[tauri::command]
pub fn inbox_clear(app: AppHandle, state: State<'_, AppState>) {
    state.inbox.lock().unwrap().items.clear();
    emit(&app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_from_titles() {
        assert_eq!(title_count("(3) Home / X"), Some(3));
        assert_eq!(title_count("(20+) Discord | #general"), Some(20));
        assert_eq!(title_count("Home / X"), None);
        assert_eq!(title_count("(beta) thing"), None);
    }

    #[test]
    fn a_tab_without_a_count_does_not_clear_the_account_count() {
        let mut inbox = Inbox::default();
        let tabs = vec!["page-1".to_string(), "page-2".to_string()];
        inbox.title_count_for("x-u1-p1", "page-1", 2, &tabs);
        inbox.title_count_for("x-u1-p1", "page-2", 0, &tabs);
        assert_eq!(inbox.view().counts["x-u1-p1"], 2);
        inbox.title_count_for("x-u1-p1", "page-1", 0, &tabs);
        assert_eq!(inbox.view().counts["x-u1-p1"], 0, "read: gone everywhere");
        // page-1 closed: only page-2 counts.
        inbox.title_count_for("x-u1-p1", "page-2", 1, &["page-2".to_string()]);
        assert_eq!(inbox.view().counts["x-u1-p1"], 1);
    }

    #[test]
    fn background_counts_only_notify_on_real_increases() {
        let mut inbox = Inbox::default();
        // The page showed no count; X's badge API says 2 (hidden message requests).
        inbox.set_count("x-u1-p1", 0);
        assert_eq!(inbox.background_count("x-u1-p1", 2), None, "first answer is a baseline");
        assert_eq!(inbox.background_count("x-u1-p1", 2), None, "same count again: nothing");
        assert_eq!(inbox.view().counts["x-u1-p1"], 0, "no phantom count beside the ID");
        // Something really new arrives.
        assert_eq!(inbox.background_count("x-u1-p1", 3), Some(1));
        assert_eq!(inbox.view().counts["x-u1-p1"], 1);
        // The user opens the profile (title clears it), it goes offline again.
        inbox.set_count("x-u1-p1", 0);
        inbox.forget_baselines_except(|_| false);
        assert_eq!(inbox.background_count("x-u1-p1", 3), None, "the old count does not come back");
        assert_eq!(inbox.view().counts["x-u1-p1"], 0);
        // Read on the phone.
        inbox.set_count("x-u1-p1", 1);
        assert_eq!(inbox.background_count("x-u1-p1", 0), None);
        assert_eq!(inbox.view().counts["x-u1-p1"], 0);
    }

    #[test]
    fn repeats_are_dropped_and_the_inbox_is_capped() {
        let mut inbox = Inbox::default();
        assert!(inbox.add("x-u1-p1", "x", 1, 1, "Ann liked your post", "", 1_000));
        assert!(!inbox.add("x-u1-p1", "x", 1, 1, "Ann liked your post", "", 9_000));
        assert!(inbox.add("x-u1-p1", "x", 1, 1, "Ann liked your post", "", 20_000));
        for i in 0..300 {
            inbox.add("x-u1-p1", "x", 1, 1, &format!("n{i}"), "", 100_000 + i);
        }
        assert_eq!(inbox.view().items.len(), CAP);
        assert_eq!(inbox.view().items[0].title, "n299");
    }
}
