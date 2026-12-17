//! Notifications inbox (in the app only, no Windows pop-ups).
//!
//! Sources:
//! - Loaded pages: the page's own notifications (inject.js hooks `Notification`), picked
//!   up every 4 s, and the unread count in the page title, e.g. "(3) Home / X".
//! - The user's own X profiles: X's unread counts and notifications, checked with the
//!   cookies remembered from when the page was last loaded (every 30 s, open or not): new
//!   messages, follows and other notifications, as X lists them. X's pages show none.
//!   One failed check stops checks for that profile until its page is loaded again.
//!   X's badge API counts things the page does not show (message requests, items already
//!   seen elsewhere), so its first answer after a profile goes offline is only a baseline:
//!   a notice is added only when the count rises above X's own earlier answer. (Comparing
//!   it with the page title made the same phantom notice come back every time.)
//!
//! - Team members' IDs (team leaders, sales heads, admins): their PCs send each new
//!   notification to the server; this PC reads the team's every 15 s (start_team_feed).
//!
//! Each new notification also goes to the shell as "notice-popup" (a pop-up in the top bar).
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
/// Every 8 ticks (~30 s): check the user's own X profiles with X (new messages, follows).
const X_CHECK_TICKS: u64 = 8;
/// The team feed: own notifications sent and the team's read every 15 s.
const TEAM_EVERY: Duration = Duration::from_secs(15);
/// Own notifications kept while the server can't be reached.
const OUTBOX_KEEP: usize = 200;
const MANAGER_ROLES: [&str; 5] = ["sales_head", "team_lead", "assistant_team_lead", "admin", "super_admin"];

const DRAIN_JS: &str = "(() => { try { return JSON.stringify(window.__artikaSite ? window.__artikaSite.drain().filter(e => e.type === 'notification' || e.type === 'follow') : []); } catch (e) { return '[]'; } })()";

/// The public bearer token x.com's own web client sends with every API call. It names
/// the web app, not a user; the user is identified by the cookies.
const X_WEB_BEARER: &str = "AAAAAAAAAAAAAAAAAAAAANRILgAAAAAAnNwIzUejRCOuH5E6I8xnZz4puTs%3D1Zv7ttfk8LF81IUq16cHjhLTvJu4FA33AGWWjCpTnA";
const X_BADGE_URL: &str = "https://x.com/i/api/2/badge_count/badge_count.json?supports_ntab_urt=1";
const X_NOTIFICATIONS_URL: &str = "https://x.com/i/api/2/notifications/all.json?include_profile_interstitial_type=1&skip_status=1&count=20";

#[derive(Clone, Serialize, Default)]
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
    /// From a team member's ID (the server's team feed), with their name, the ID's name
    /// and their room.
    pub team: bool,
    pub owner_name: String,
    pub profile_name: String,
    pub room: String,
    /// The agent's team leader (team notices), for the room / team leader filters.
    pub team_lead_id: Option<i64>,
    pub team_lead: String,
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
    /// When each page first reported a title, so the count it opens with is no "new" one.
    title_since: HashMap<String, std::time::Instant>,
    x_seen: HashMap<String, XSeen>,
    /// X checks running now, by profile key.
    checking: HashSet<String>,
    /// The signed-in user's own new notifications, waiting to be sent for their managers.
    outbox: Vec<artika_api::OutgoingNotice>,
    outbox_user: i64,
    /// The team feed's cursor (None: not read yet since sign-in), and whose it is.
    team_since: Option<i64>,
    team_user: i64,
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
        self.items.push_front(Notice { id: self.next, key: key.into(), kind: kind.into(), profile, owner, title, body, at, read: false, ..Notice::default() });
        self.items.truncate(CAP);
        true
    }

    /// The newest notice (just added), for the pop-up.
    pub fn newest(&self) -> Option<Notice> {
        self.items.front().cloned()
    }

    /// A notification of a team member's ID (from the server). `read`: an older one,
    /// shown in the list but not popped up.
    pub fn add_team(&mut self, n: &artika_api::TeamNotice, read: bool) -> Option<Notice> {
        let key = if n.kind == "x" { format!("x-u{}-p{}", n.owner, n.profile) } else { format!("d-u{}-a{}", n.owner, n.profile) };
        if !self.add(&key, &n.kind, n.profile, n.owner, &n.title, &n.body, n.at) {
            return None;
        }
        let item = self.items.front_mut()?;
        item.team = true;
        item.read = read;
        item.owner_name = if n.owner_name.is_empty() { n.owner_username.clone() } else { n.owner_name.clone() };
        item.profile_name = n.profile_name.clone();
        item.room = n.room.clone();
        item.team_lead_id = n.team_lead_id;
        item.team_lead = n.team_lead.clone();
        Some(item.clone())
    }

    /// Queues a notification of the signed-in user's own ID for their managers.
    pub fn queue_outgoing(&mut self, me: i64, n: &Notice) {
        if n.owner != me || !(n.kind == "x" || n.kind == "discord") {
            return;
        }
        if self.outbox_user != me {
            self.outbox.clear();
            self.outbox_user = me;
        }
        self.outbox.push(artika_api::OutgoingNotice { kind: n.kind.clone(), profile_id: n.profile, title: n.title.clone(), body: n.body.clone(), at: n.at });
        let extra = self.outbox.len().saturating_sub(OUTBOX_KEEP);
        self.outbox.drain(..extra);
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
    let (changed, rose) = {
        let state = app.state::<AppState>();
        let mut inbox = state.inbox.lock().unwrap();
        let before = inbox.counts.get(key).copied().unwrap_or(0);
        // The count a page opens with is not new: only rises after its first 20 s count.
        let settled = inbox.title_since.entry(label.to_string()).or_insert_with(std::time::Instant::now).elapsed() > Duration::from_secs(20);
        let changed = inbox.title_count_for(key, label, title_count(title).unwrap_or(0), siblings);
        let after = inbox.counts.get(key).copied().unwrap_or(0);
        (changed, if settled && after > before { after - before } else { 0 })
    };
    if changed {
        emit(app);
    }
    if rose > 0 {
        count_rose(app, key, if key.starts_with("x-") { "x" } else { "discord" }, rose);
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
    let app_for_team = app.clone();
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
                    let mut popups = Vec::new();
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
                            if inbox.add(&tab2.key, &tab2.kind, tab2.profile, tab2.owner, &n.title, &n.body, at) {
                                if let Some(added) = inbox.newest() {
                                    inbox.queue_outgoing(me, &added);
                                    popups.push(added);
                                }
                            }
                        }
                    }
                    if !popups.is_empty() {
                        emit(&app2);
                        for n in popups {
                            let _ = app2.emit("notice-popup", n);
                        }
                    }
                });
            }

            // 2. Remember the X cookies of the user's own loaded X profiles. A profile seen
            //    for the first time gets its X baseline at once, so its next message counts.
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
                    let remembered = Remembered { kind: tab.kind.clone(), profile: tab.profile, owner: tab.owner, cookies, user_agent };
                    let first = {
                        let mut inbox = state.inbox.lock().unwrap();
                        inbox.stopped.remove(&tab.key);
                        inbox.remembered.insert(tab.key.clone(), remembered.clone()).is_none() && !inbox.x_seen.contains_key(&tab.key)
                    };
                    if first {
                        tauri::async_runtime::spawn(check_x(app.clone(), tab.key.clone(), remembered, me, true));
                    }
                }
            }

            // 3. The user's own X profiles, loaded or not: X's new messages, follows and
            //    other notifications, from X itself (X's pages show no notifications of
            //    their own). Suspended profiles also get their unread count from it.
            if tick % X_CHECK_TICKS == 0 {
                let live: HashSet<String> = tabs.iter().map(|t| t.key.clone()).collect();
                let jobs: Vec<(String, Remembered)> = {
                    let mut inbox = state.inbox.lock().unwrap();
                    inbox.forget_baselines_except(|k| !live.contains(k));
                    inbox.remembered.iter().filter(|(k, r)| r.owner == me && !inbox.stopped.contains(*k)).map(|(k, r)| (k.clone(), r.clone())).collect()
                };
                for (key, remembered) in jobs {
                    let live = live.contains(&key);
                    check_x(app.clone(), key, remembered, me, live).await;
                }
            }
        }
    });
    start_team_feed(app_for_team);
}

/// What was last seen of one X profile, so only new items become notices.
#[derive(Clone, Default)]
struct XSeen {
    dm: u32,
    ntab: u32,
    /// The newest notification's time (X's clock, ms).
    notif_ms: i64,
}

/// Checks one of the user's own X profiles with its remembered cookies and adds a notice
/// (and a pop-up) for each new message, follow or other notification. The first check
/// only records what is there. `live`: its page is loaded (its title gives the count).
async fn check_x(app: AppHandle, key: String, r: Remembered, me: i64, live: bool) {
    let state = app.state::<AppState>();
    {
        let mut inbox = state.inbox.lock().unwrap();
        if !inbox.checking.insert(key.clone()) {
            return;
        }
    }
    let badge = x_badge(&r).await;
    let Some(badge) = badge else {
        let mut inbox = state.inbox.lock().unwrap();
        inbox.checking.remove(&key);
        if !live {
            inbox.stopped.insert(key.clone());
            inbox.remembered.remove(&key);
        }
        return;
    };
    let prev = state.inbox.lock().unwrap().x_seen.get(&key).cloned();
    let mut found: Vec<(String, String, i64)> = Vec::new();
    let mut notif_ms = prev.as_ref().map_or(0, |p| p.notif_ms);
    let ntab_rose = prev.as_ref().is_some_and(|p| badge.ntab > p.ntab);
    if prev.is_none() || ntab_rose {
        match x_recent(&r).await {
            Some(list) => {
                let newest = list.iter().map(|i| i.0).max().unwrap_or(0);
                if prev.is_some() && notif_ms > 0 {
                    let mut fresh: Vec<_> = list.into_iter().filter(|i| i.0 > notif_ms).collect();
                    fresh.sort_by_key(|i| i.0);
                    let skip = fresh.len().saturating_sub(5);
                    for (ms, text) in fresh.into_iter().skip(skip) {
                        found.push((text, String::new(), ms));
                    }
                }
                notif_ms = notif_ms.max(newest);
            }
            None if prev.is_none() => notif_ms = now_ms(),
            None => {}
        }
        if ntab_rose && found.is_empty() {
            let more = badge.ntab - prev.as_ref().map_or(0, |p| p.ntab);
            found.push((if more == 1 { "New notification on X".into() } else { format!("{more} new notifications on X") }, String::new(), now_ms()));
        }
    }
    if let Some(p) = &prev {
        if badge.dm > p.dm {
            let more = badge.dm - p.dm;
            found.push((if more == 1 { "New message on X".into() } else { format!("{more} new messages on X") }, String::new(), now_ms()));
        }
    }

    let mut popups = Vec::new();
    let mut changed = false;
    {
        let mut inbox = state.inbox.lock().unwrap();
        inbox.checking.remove(&key);
        inbox.x_seen.insert(key.clone(), XSeen { dm: badge.dm, ntab: badge.ntab, notif_ms });
        if !live {
            let shown = inbox.counts.get(&key).copied();
            inbox.background_count(&key, badge.total);
            changed |= inbox.counts.get(&key).copied() != shown;
        }
        for (title, body, at) in found {
            if inbox.add(&key, "x", r.profile, r.owner, &title, &body, at) {
                if let Some(n) = inbox.newest() {
                    inbox.queue_outgoing(me, &n);
                    popups.push(n);
                }
                changed = true;
            }
        }
    }
    if changed {
        emit(&app);
    }
    for n in popups {
        let _ = app.emit("notice-popup", n);
    }
}

/// A loaded page's unread count went up. Discord: a "new message" notice, unless the page
/// itself showed one for it. X: check X for what it is (message, follow, ...).
fn count_rose(app: &AppHandle, key: &str, kind: &str, more: u32) {
    let (app, key, kind) = (app.clone(), key.to_string(), kind.to_string());
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let Some(me) = state.session.lock().unwrap().current.as_ref().map(|c| c.user.id) else { return };
        if kind == "x" {
            let remembered = state.inbox.lock().unwrap().remembered.get(&key).cloned();
            if let Some(r) = remembered {
                // Give X a moment to count it everywhere.
                tokio::time::sleep(Duration::from_secs(2)).await;
                check_x(app.clone(), key, r, me, true).await;
                return;
            }
        }
        // The page's own notification (Discord's, with the sender and text) comes within
        // a few seconds; only without one is a plain notice added.
        tokio::time::sleep(Duration::from_secs(7)).await;
        let Some(tab) = live_tabs(&app).into_iter().find(|t| t.key == key) else { return };
        let popup = {
            let mut inbox = state.inbox.lock().unwrap();
            let now = now_ms();
            if inbox.items.iter().any(|n| n.key == key && now - n.at < 12_000) {
                return;
            }
            let site = if kind == "x" { "X" } else { "Discord" };
            let title = if kind == "x" {
                if more == 1 { "New notification on X".to_string() } else { format!("{more} new on X") }
            } else if more == 1 {
                format!("New message on {site}")
            } else {
                format!("{more} new messages on {site}")
            };
            if !inbox.add(&key, &kind, tab.profile, tab.owner, &title, "", now) {
                return;
            }
            let n = inbox.newest();
            if let Some(n) = &n {
                inbox.queue_outgoing(me, n);
            }
            n
        };
        emit(&app);
        if let Some(n) = popup {
            let _ = app.emit("notice-popup", n);
        }
    });
}

/// The team feed (Team Leader notification panel): every 15 s this PC sends the signed-in
/// user's own new notifications to the server, and, for team leaders, sales heads and
/// admins, reads their team's new ones into the inbox (popped up as they arrive).
fn start_team_feed(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(TEAM_EVERY).await;
            let state = app.state::<AppState>();
            let Some((me, role)) = state.session.lock().unwrap().current.as_ref().map(|c| (c.user.id, c.user.role.clone())) else { continue };
            let api = state.api.lock().await.clone();

            // 1. Own notifications, for the managers.
            let batch: Vec<artika_api::OutgoingNotice> = {
                let inbox = state.inbox.lock().unwrap();
                if inbox.outbox_user == me { inbox.outbox.iter().take(50).cloned().collect() } else { Vec::new() }
            };
            if !batch.is_empty() {
                match api.send_notices(&batch).await {
                    Ok(_) | Err(artika_api::ApiError::Rejected { .. }) => {
                        let mut inbox = state.inbox.lock().unwrap();
                        if inbox.outbox_user == me {
                            let n = batch.len().min(inbox.outbox.len());
                            inbox.outbox.drain(..n);
                        }
                    }
                    // Offline or an older server: keep them for the next round.
                    Err(_) => {}
                }
            }

            // 2. The team's notifications.
            if !MANAGER_ROLES.contains(&role.as_str()) {
                continue;
            }
            let since = {
                let mut inbox = state.inbox.lock().unwrap();
                if inbox.team_user != me {
                    inbox.team_user = me;
                    inbox.team_since = None;
                }
                inbox.team_since
            };
            let Ok(feed) = api.team_notices(since.unwrap_or(0)).await else { continue };
            let mut popups = Vec::new();
            let mut added = false;
            {
                let mut inbox = state.inbox.lock().unwrap();
                if inbox.team_user != me {
                    continue;
                }
                // The first read after sign-in only fills the list: nothing pops up.
                let first = inbox.team_since.is_none();
                for n in &feed.items {
                    if let Some(notice) = inbox.add_team(n, first) {
                        added = true;
                        if !first {
                            popups.push(notice);
                        }
                    }
                }
                inbox.team_since = Some(feed.last);
            }
            if added {
                emit(&app);
            }
            for n in popups {
                let _ = app.emit("notice-popup", n);
            }
        }
    });
}

/// X's unread counts for a profile, from its cookies alone.
struct XBadge {
    dm: u32,
    ntab: u32,
    total: u32,
}

/// A GET on x.com's own API with a profile's cookies, as its web page makes it.
async fn x_get(profile: &Remembered, url: &str) -> Option<serde_json::Value> {
    let ct0 = profile.cookies.iter().find(|(n, _)| n == "ct0")?.1.clone();
    let cookie_header = profile.cookies.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; ");
    let client = reqwest::Client::builder().timeout(Duration::from_secs(12)).redirect(reqwest::redirect::Policy::none()).build().ok()?;
    let mut request = client
        .get(url)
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
    response.json().await.ok()
}

async fn x_badge(profile: &Remembered) -> Option<XBadge> {
    let body = x_get(profile, X_BADGE_URL).await?;
    let num = |k: &str| body.get(k).and_then(|v| v.as_u64()).unwrap_or(0).min(u32::MAX as u64) as u32;
    let (dm, ntab) = (num("dm_unread_count"), num("ntab_unread_count"));
    let total = body.get("total_unread_count").and_then(|v| v.as_u64()).map_or(dm.saturating_add(ntab), |v| v.min(u32::MAX as u64) as u32);
    Some(XBadge { dm, ntab, total })
}

/// The profile's latest X notifications: (time in ms, text such as "Ali followed you").
async fn x_recent(profile: &Remembered) -> Option<Vec<(i64, String)>> {
    let body = x_get(profile, X_NOTIFICATIONS_URL).await?;
    Some(x_notifications(&body))
}

fn x_notifications(body: &serde_json::Value) -> Vec<(i64, String)> {
    let Some(map) = body.pointer("/globalObjects/notifications").and_then(|v| v.as_object()) else { return Vec::new() };
    map.values()
        .filter_map(|n| {
            let ms = n.get("timestampMs").and_then(|v| v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_i64()))?;
            let text = n.pointer("/message/text").and_then(|v| v.as_str())?.trim();
            (!text.is_empty()).then(|| (ms, text.chars().take(120).collect()))
        })
        .collect()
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
    fn team_notices_and_the_outbox() {
        let mut inbox = Inbox::default();
        let team = artika_api::TeamNotice {
            id: 7, owner: 9, owner_username: "ST-001SE01".into(), owner_name: "Ali".into(), room: "ST-001".into(),
            kind: "x".into(), profile: 12, profile_name: "@ali_x".into(), title: "New message".into(), body: "hi".into(), at: 1_000, team_lead_id: Some(4), team_lead: "Sara".into(),
        };
        let n = inbox.add_team(&team, false).expect("added");
        assert_eq!((n.key.as_str(), n.team, n.owner_name.as_str(), n.room.as_str(), n.read), ("x-u9-p12", true, "Ali", "ST-001", false));
        assert!(inbox.add_team(&team, false).is_none(), "a repeat is dropped");
        // Only the signed-in user's own notifications go out for their managers.
        inbox.queue_outgoing(3, &n);
        assert!(inbox.outbox.is_empty());
        assert!(inbox.add("x-u3-p5", "x", 5, 3, "Followed you", "", 2_000));
        let own = inbox.newest().unwrap();
        inbox.queue_outgoing(3, &own);
        assert_eq!((inbox.outbox.len(), inbox.outbox[0].profile_id, inbox.outbox[0].title.as_str()), (1, 5, "Followed you"));
    }

    #[test]
    fn reads_x_notifications() {
        let body = serde_json::json!({ "globalObjects": { "notifications": {
            "1": { "timestampMs": "1700000000500", "icon": { "id": "person_icon" }, "message": { "text": "Ali followed you" } },
            "2": { "timestampMs": "1700000000100", "message": { "text": "  " } },
            "3": { "timestampMs": 1700000000900_i64, "message": { "text": "Sara liked your post" } }
        } } });
        let mut list = x_notifications(&body);
        list.sort();
        assert_eq!(list, vec![(1700000000500, "Ali followed you".to_string()), (1700000000900, "Sara liked your post".to_string())]);
        assert!(x_notifications(&serde_json::json!({})).is_empty());
    }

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
