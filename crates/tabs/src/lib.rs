//! Tabs across all profiles and the live-page budget.
//!
//! Each tab belongs to one profile (an X profile or a Discord account of one workspace
//! owner) and is either *live* (it has a webview, named by `label`) or *suspended* (only
//! its address and title are kept; it reloads when shown). The budget counts *accounts*:
//! the tabs of at most `budget` profiles are live, so switching between those is instant
//! and keeps every page where it was. Opening one more profile suspends the tabs of the
//! least recently used profile (they stay listed). Every tab of a live profile stays live,
//! so going back to a page never reloads it. A suspended tab stays signed in because its
//! profile's cookies and storage stay on disk.
//!
//! This crate only decides; the app creates and closes the webviews it is told to.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// X's own pages, which are not someone's handle.
const X_NOT_A_HANDLE: &[&str] = &["home", "explore", "notifications", "messages", "i", "settings", "search", "compose", "login", "logout", "account", "tos", "privacy", "jobs", "hashtag"];

/// When an agent switches from one X ID to another that has no tab yet, the X post or X
/// profile page shown now is carried over (so they can follow from the same post with the
/// next ID). Returns that address, or None for any other page (home, search, settings,
/// chats, another site): those open the ID's home page as before.
pub fn x_page_to_carry(address: &str) -> Option<String> {
    let url = url::Url::parse(address).ok()?;
    if url.scheme() != "https" || !matches!(url.host_str(), Some("x.com" | "www.x.com" | "mobile.x.com" | "twitter.com" | "www.twitter.com")) {
        return None;
    }
    let parts: Vec<&str> = url.path().split('/').filter(|s| !s.is_empty()).collect();
    let handle = parts.first()?;
    let is_handle = handle.len() <= 15 && handle.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !X_NOT_A_HANDLE.contains(&handle.to_ascii_lowercase().as_str());
    let shape_ok = match parts.as_slice() {
        [_] => true,
        [_, "status", post, ..] => post.chars().all(|c| c.is_ascii_digit()),
        _ => false,
    };
    (is_handle && shape_ok).then(|| format!("https://x.com/{}", parts.join("/")))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    pub id: u64,
    /// The profile's storage key, e.g. `x-u3-p12` or `d-u3-a0`.
    pub key: String,
    /// "x" or "discord".
    pub kind: String,
    /// X profile id or Discord account id (0 = the default Discord).
    pub profile: i64,
    /// Whose workspace the profile belongs to.
    pub owner: i64,
    pub url: String,
    pub title: String,
    /// The webview label while live.
    #[serde(skip)]
    pub label: Option<String>,
    /// Order of use (higher = more recent); kept when tabs are saved and restored.
    #[serde(default)]
    pub last_used: u64,
    /// The tab a link was opened from ("open in new tab"); closing this tab goes back to it.
    #[serde(skip)]
    pub opener: Option<u64>,
    /// The addresses this tab has shown, in order, and where in them it is now: its own
    /// Back/Forward history, kept when the page is suspended or reloads (the page's own
    /// history is then empty, and X's back arrow would go to Home).
    #[serde(skip)]
    pub trail: Vec<String>,
    #[serde(skip)]
    pub pos: usize,
}

impl Tab {
    pub fn live(&self) -> bool {
        self.label.is_some()
    }
}

/// A tab the user closed, kept so Ctrl+Shift+T can bring it back.
#[derive(Debug, Clone, PartialEq)]
struct Closed {
    key: String,
    kind: String,
    profile: i64,
    owner: i64,
    url: String,
    title: String,
    /// The tab it sat after in the strip (reopened there when that tab still exists).
    after: Option<u64>,
    /// The tab it was opened from, if any.
    opener: Option<u64>,
}

/// How many closed tabs can be reopened.
const CLOSED_KEPT: usize = 25;

/// What the app must do after a change.
#[derive(Debug, Default, PartialEq)]
pub struct Changes {
    /// Create a webview `label` for tab `id` at `url`.
    pub create: Vec<(u64, String, String)>,
    /// Close these webviews (tabs suspended or closed).
    pub close: Vec<String>,
}

#[derive(Debug)]
pub struct Tabs {
    tabs: Vec<Tab>,
    active: Option<u64>,
    budget: usize,
    clock: u64,
    next_id: u64,
    next_label: u64,
    /// Tabs the user closed, most recent last.
    closed: Vec<Closed>,
}

impl Tabs {
    pub fn new(budget: usize) -> Self {
        Self { tabs: Vec::new(), active: None, budget: budget.max(1), clock: 0, next_id: 1, next_label: 1, closed: Vec::new() }
    }

    /// Can a closed tab be brought back (Ctrl+Shift+T)?
    pub fn can_reopen(&self) -> bool {
        !self.closed.is_empty()
    }

    /// Forgets every closed tab that `forget` matches (a profile no longer assigned, a
    /// deleted user, sign-out), so it can never be reopened. Arguments: key, kind, profile, owner.
    pub fn forget_closed(&mut self, forget: impl Fn(&str, &str, i64, i64) -> bool) {
        self.closed.retain(|c| !forget(&c.key, &c.kind, c.profile, c.owner));
    }

    /// Brings back the most recently closed tab, where it was in the strip, at the address
    /// it last showed, and shows it. Its profile is still signed in, so it reloads signed in.
    pub fn reopen_closed(&mut self) -> (Option<u64>, Changes) {
        let Some(c) = self.closed.pop() else { return (None, Changes::default()) };
        let id = self.add(&c.key, &c.kind, c.profile, c.owner, &c.url, &c.title);
        let tab = self.tabs.pop().unwrap();
        let at = c
            .after
            .and_then(|a| self.tabs.iter().position(|t| t.id == a && t.key == c.key))
            .map(|i| i + 1)
            .or_else(|| self.tabs.iter().rposition(|t| t.key == c.key).map(|i| i + 1))
            .unwrap_or(self.tabs.len());
        self.tabs.insert(at, tab);
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
            t.opener = c.opener.filter(|o| *o != id);
        }
        (Some(id), self.show(id))
    }

    pub fn all(&self) -> &[Tab] {
        &self.tabs
    }
    pub fn active(&self) -> Option<&Tab> {
        self.active.and_then(|id| self.get(id))
    }
    pub fn active_id(&self) -> Option<u64> {
        self.active
    }
    pub fn get(&self, id: u64) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }
    pub fn by_label(&self, label: &str) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.label.as_deref() == Some(label))
    }
    pub fn budget(&self) -> usize {
        self.budget
    }

    /// Changes the number of live profiles allowed (e.g. lower when memory is short).
    pub fn set_budget(&mut self, budget: usize) -> Changes {
        self.budget = budget.max(1);
        let mut changes = Changes::default();
        self.enforce_budget(&mut changes);
        changes
    }

    /// Adds a suspended tab (not shown). Returns its id.
    pub fn add(&mut self, key: &str, kind: &str, profile: i64, owner: i64, url: &str, title: &str) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab { id, key: key.into(), kind: kind.into(), profile, owner, url: url.into(), title: title.into(), label: None, last_used: 0, opener: None, trail: Vec::new(), pos: 0 });
        id
    }

    /// Adds a saved tab back, suspended, keeping its order of use.
    pub fn restore(&mut self, key: &str, kind: &str, profile: i64, owner: i64, url: &str, title: &str, last_used: u64) -> u64 {
        let id = self.add(key, kind, profile, owner, url, title);
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.last_used = last_used;
        }
        self.clock = self.clock.max(last_used);
        id
    }

    /// Adds a tab right after the active one of the same profile, and shows it.
    pub fn open(&mut self, key: &str, kind: &str, profile: i64, owner: i64, url: &str) -> (u64, Changes) {
        let id = self.add(key, kind, profile, owner, url, "");
        // Place it after the active tab when that tab is of the same profile.
        if let Some(active) = self.active().filter(|t| t.key == key).map(|t| t.id) {
            let tab = self.tabs.pop().unwrap();
            let at = self.tabs.iter().position(|t| t.id == active).map(|i| i + 1).unwrap_or(self.tabs.len());
            self.tabs.insert(at, tab);
        }
        (id, self.show(id))
    }

    /// Adds a tab right after tab `after` (a link opened "in a new tab") and loads it in
    /// the background: the shown tab stays shown.
    pub fn open_background(&mut self, after: u64, url: &str) -> (Option<u64>, Changes) {
        let mut changes = Changes::default();
        let Some(source) = self.get(after).cloned() else { return (None, changes) };
        let id = self.add(&source.key, &source.kind, source.profile, source.owner, url, "");
        let tab = self.tabs.pop().unwrap();
        let at = self.tabs.iter().position(|t| t.id == after).map(|i| i + 1).unwrap_or(self.tabs.len());
        self.tabs.insert(at, tab);
        self.clock += 1;
        let (clock, label) = (self.clock, format!("page-{}", self.next_label));
        self.next_label += 1;
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            // Just behind the source tab in recency, so it is not the first to be suspended.
            tab.last_used = clock;
            tab.label = Some(label.clone());
            tab.opener = Some(after);
        }
        if let Some(src) = self.tabs.iter_mut().find(|t| t.id == after) {
            if self.active == Some(after) {
                self.clock += 1;
                src.last_used = self.clock;
            }
        }
        changes.create.push((id, label, url.to_string()));
        self.enforce_budget(&mut changes);
        (Some(id), changes)
    }

    /// Moves tab `id` next to tab `target` (before it, or after it when `after`), as a
    /// tab dragged in the tab strip. Only within one profile.
    pub fn move_tab(&mut self, id: u64, target: u64, after: bool) -> bool {
        if id == target {
            return false;
        }
        let (Some(from), Some(key)) = (self.tabs.iter().position(|t| t.id == id), self.get(target).map(|t| t.key.clone())) else { return false };
        if self.tabs[from].key != key {
            return false;
        }
        let tab = self.tabs.remove(from);
        let at = self.tabs.iter().position(|t| t.id == target).map(|i| if after { i + 1 } else { i }).unwrap_or(self.tabs.len());
        self.tabs.insert(at, tab);
        true
    }

    /// Shows the profile: its most recently used tab, or a new tab at `home`.
    pub fn open_profile(&mut self, key: &str, kind: &str, profile: i64, owner: i64, home: &str) -> (u64, Changes) {
        match self.tabs.iter().filter(|t| t.key == key).max_by_key(|t| (t.last_used, t.id)).map(|t| t.id) {
            Some(id) => (id, self.show(id)),
            None => self.open(key, kind, profile, owner, home),
        }
    }

    /// Shows a tab, making it live if it was suspended.
    pub fn show(&mut self, id: u64) -> Changes {
        let mut changes = Changes::default();
        self.clock += 1;
        let clock = self.clock;
        let next_label = self.next_label;
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else { return changes };
        tab.last_used = clock;
        if tab.label.is_none() {
            let label = format!("page-{next_label}");
            self.next_label += 1;
            tab.label = Some(label.clone());
            changes.create.push((id, label, tab.url.clone()));
        }
        self.active = Some(id);
        self.enforce_budget(&mut changes);
        changes
    }

    /// Hides every tab (Home or another shell screen); they stay live.
    pub fn hide(&mut self) {
        self.active = None;
    }

    /// Closes a tab. If it was shown, the next tab of the same profile is shown instead
    /// (or nothing, i.e. Home).
    pub fn close(&mut self, id: u64) -> Changes {
        let mut changes = Changes::default();
        let Some(pos) = self.tabs.iter().position(|t| t.id == id) else { return changes };
        let after = self.tabs[..pos].iter().rev().find(|t| t.key == self.tabs[pos].key).map(|t| t.id);
        let tab = self.tabs.remove(pos);
        self.closed.push(Closed { key: tab.key.clone(), kind: tab.kind.clone(), profile: tab.profile, owner: tab.owner, url: tab.url.clone(), title: tab.title.clone(), after, opener: tab.opener });
        if self.closed.len() > CLOSED_KEPT {
            self.closed.remove(0);
        }
        if let Some(label) = tab.label {
            changes.close.push(label);
        }
        if self.active == Some(id) {
            self.active = None;
            // Back to the tab it was opened from (as Chrome does), else the profile's most
            // recently used tab.
            let opener = tab.opener.filter(|o| self.tabs.iter().any(|t| t.id == *o && t.key == tab.key));
            let next = opener.or_else(|| self.tabs.iter().filter(|t| t.key == tab.key).max_by_key(|t| (t.last_used, t.id)).map(|t| t.id));
            if let Some(next) = next {
                let more = self.show(next);
                changes.create.extend(more.create);
                changes.close.extend(more.close);
            }
        }
        changes
    }

    /// Closes every tab matching `remove` (unassigned profiles, a deleted user, sign-out).
    pub fn close_where(&mut self, remove: impl Fn(&Tab) -> bool) -> Changes {
        let mut changes = Changes::default();
        let active_gone = self.active().is_some_and(&remove);
        let (gone, kept): (Vec<_>, Vec<_>) = self.tabs.drain(..).partition(|t| remove(t));
        self.tabs = kept;
        changes.close.extend(gone.into_iter().filter_map(|t| t.label));
        if active_gone {
            self.active = None;
        }
        changes
    }

    /// Suspends a tab without closing it (its webview goes, its address stays).
    pub fn suspend(&mut self, id: u64) -> Changes {
        let mut changes = Changes::default();
        if let Some(label) = self.tabs.iter_mut().find(|t| t.id == id).and_then(|t| t.label.take()) {
            changes.close.push(label);
            if self.active == Some(id) {
                self.active = None;
            }
        }
        changes
    }

    /// The next (or previous) tab of the shown tab's profile, wrapping around.
    pub fn cycle(&self, forward: bool) -> Option<u64> {
        let active = self.active()?;
        let same: Vec<u64> = self.tabs.iter().filter(|t| t.key == active.key).map(|t| t.id).collect();
        let at = same.iter().position(|id| *id == active.id)?;
        let n = same.len();
        Some(same[if forward { (at + 1) % n } else { (at + n - 1) % n }])
    }

    /// Records a page's address and title as reported by its webview.
    pub fn update(&mut self, label: &str, url: Option<&str>, title: Option<&str>) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.label.as_deref() == Some(label)) else { return false };
        let mut changed = false;
        if let Some(url) = url.filter(|u| !u.is_empty()) {
            note_in_trail(tab, url);
            if url != tab.url {
                tab.url = url.to_string();
                changed = true;
            }
        }
        if let Some(title) = title.filter(|t| *t != tab.title) {
            tab.title = title.to_string();
            changed = true;
        }
        changed
    }

    pub fn live_count(&self) -> usize {
        self.tabs.iter().filter(|t| t.live()).count()
    }

    /// Profiles with live tabs, most recently used first.
    pub fn live_profiles(&self) -> Vec<String> {
        let mut recency: HashMap<&str, u64> = HashMap::new();
        for t in self.tabs.iter().filter(|t| t.live()) {
            let r = recency.entry(&t.key).or_default();
            *r = (*r).max(t.last_used);
        }
        let mut keys: Vec<(&str, u64)> = recency.into_iter().collect();
        keys.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        keys.into_iter().map(|(k, _)| k.to_string()).collect()
    }

    fn suspend_label(tab: &mut Tab, changes: &mut Changes) {
        if let Some(label) = tab.label.take() {
            // A webview created and suspended in the same step need not exist at all.
            if let Some(pos) = changes.create.iter().position(|(_, l, _)| *l == label) {
                changes.create.remove(pos);
            } else {
                changes.close.push(label);
            }
        }
    }

    fn enforce_budget(&mut self, changes: &mut Changes) {
        let active_key = self.active().map(|t| t.key.clone());
        // Across profiles: the least recently used profile goes offline as a whole.
        loop {
            let live = self.live_profiles();
            if live.len() <= self.budget {
                break;
            }
            let Some(victim) = live.iter().rev().find(|k| Some(k.as_str()) != active_key.as_deref()).cloned() else { break };
            for t in self.tabs.iter_mut().filter(|t| t.live() && t.key == victim) {
                Self::suspend_label(t, changes);
            }
        }
    }
}

/// Most addresses one tab remembers for Back.
const TRAIL_KEPT: usize = 100;

/// Records an address the tab now shows: a step back or forward along its trail when it is
/// the address there, otherwise a new step (dropping the ones ahead, as a browser does).
fn note_in_trail(tab: &mut Tab, url: &str) {
    if tab.trail.is_empty() {
        tab.trail.push(url.to_string());
        tab.pos = 0;
        return;
    }
    tab.pos = tab.pos.min(tab.trail.len() - 1);
    if tab.trail[tab.pos] == url {
        return;
    }
    if tab.pos > 0 && tab.trail[tab.pos - 1] == url {
        tab.pos -= 1;
    } else if tab.trail.get(tab.pos + 1).is_some_and(|u| u == url) {
        tab.pos += 1;
    } else {
        tab.trail.truncate(tab.pos + 1);
        tab.trail.push(url.to_string());
        if tab.trail.len() > TRAIL_KEPT {
            tab.trail.remove(0);
        }
        tab.pos = tab.trail.len() - 1;
    }
}

impl Tab {
    /// The address Back goes to by the tab's own trail.
    pub fn back_url(&self) -> Option<&str> {
        self.pos.checked_sub(1).and_then(|i| self.trail.get(i)).map(String::as_str)
    }

    /// The address Forward goes to by the tab's own trail.
    pub fn forward_url(&self) -> Option<&str> {
        self.trail.get(self.pos + 1).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_tab_keeps_its_own_back_trail() {
        let mut tabs = Tabs::new(10);
        let (id, _) = tabs.open("x-u1-p1", "x", 1, 1, "https://x.com/home");
        let label = tabs.get(id).unwrap().label.clone().unwrap();
        for url in ["https://x.com/home", "https://x.com/a/status/1", "https://x.com/a", "https://x.com/b"] {
            tabs.update(&label, Some(url), None);
        }
        let tab = tabs.get(id).unwrap();
        assert_eq!(tab.back_url(), Some("https://x.com/a"));
        assert_eq!(tab.forward_url(), None);
        // Back twice, then forward once: the trail stays.
        tabs.update(&label, Some("https://x.com/a"), None);
        tabs.update(&label, Some("https://x.com/a/status/1"), None);
        let tab = tabs.get(id).unwrap();
        assert_eq!((tab.back_url(), tab.forward_url()), (Some("https://x.com/home"), Some("https://x.com/a")));
        tabs.update(&label, Some("https://x.com/a"), None);
        assert_eq!(tabs.get(id).unwrap().back_url(), Some("https://x.com/a/status/1"));
        // A new page drops what was ahead.
        tabs.update(&label, Some("https://x.com/c"), None);
        let tab = tabs.get(id).unwrap();
        assert_eq!((tab.back_url(), tab.forward_url()), (Some("https://x.com/a"), None));
        // Suspended and shown again: the trail is still there.
        tabs.suspend(id);
        assert_eq!(tabs.get(id).unwrap().back_url(), Some("https://x.com/a"));
    }

    fn live(t: &Tabs) -> Vec<u64> {
        t.all().iter().filter(|t| t.live()).map(|t| t.id).collect()
    }

    #[test]
    fn opening_a_profile_creates_one_tab_and_reuses_it() {
        let mut t = Tabs::new(3);
        let (a, ch) = t.open_profile("x-u1-p1", "x", 1, 1, "https://x.com/home");
        assert_eq!(ch.create.len(), 1);
        assert_eq!(ch.create[0].2, "https://x.com/home");
        let (again, ch) = t.open_profile("x-u1-p1", "x", 1, 1, "https://x.com/home");
        assert_eq!(a, again);
        assert_eq!(ch, Changes::default());
        assert_eq!(t.active_id(), Some(a));
    }

    #[test]
    fn budget_suspends_least_recently_used_and_resumes_at_last_address() {
        let mut t = Tabs::new(3);
        let (a, _) = t.open_profile("x-u1-p1", "x", 1, 1, "https://x.com/home");
        let label_a = t.get(a).unwrap().label.clone().unwrap();
        assert!(t.update(&label_a, Some("https://x.com/messages"), Some("Messages / X")));
        let (b, _) = t.open_profile("x-u1-p2", "x", 2, 1, "https://x.com/home");
        let (c, _) = t.open_profile("d-u1-a0", "discord", 0, 1, "https://discord.com/channels/@me");
        t.show(b);
        let (d, ch) = t.open_profile("x-u1-p3", "x", 3, 1, "https://x.com/home");
        // a was used least recently: suspended.
        assert_eq!(ch.close, vec![label_a]);
        assert_eq!(live(&t), vec![b, c, d]);
        // Showing a again recreates it where it was and suspends c (now the oldest).
        let ch = t.show(a);
        assert_eq!(ch.create.len(), 1);
        assert_eq!(ch.create[0].2, "https://x.com/messages");
        assert_eq!(t.get(a).unwrap().title, "Messages / X");
        assert!(!t.get(c).unwrap().live());
        assert_eq!(t.live_count(), 3);
    }

    #[test]
    fn tabs_within_a_profile() {
        let mut t = Tabs::new(3);
        let (a, _) = t.open_profile("x-u1-p1", "x", 1, 1, "https://x.com/home");
        let (b, _) = t.open("x-u1-p1", "x", 1, 1, "https://x.com/explore");
        let (other, _) = t.open_profile("x-u1-p2", "x", 2, 1, "https://x.com/home");
        t.show(a);
        let (c, _) = t.open("x-u1-p1", "x", 1, 1, "https://x.com/notifications");
        // A new tab goes right after the shown one.
        let order: Vec<u64> = t.all().iter().map(|t| t.id).collect();
        assert_eq!(order, vec![a, c, b, other]);
        // The new tab is shown; Ctrl+Tab cycles only within the profile, in strip order.
        assert_eq!(t.active_id(), Some(c));
        assert_eq!(t.cycle(true), Some(b));
        t.show(b);
        assert_eq!(t.cycle(true), Some(a));
        assert_eq!(t.cycle(false), Some(c));
        // Opening the profile again returns to its most recently used tab.
        t.show(other);
        assert_eq!(t.open_profile("x-u1-p1", "x", 1, 1, "https://x.com/home").0, b);
    }

    #[test]
    fn closing_shows_the_next_tab_of_the_same_profile() {
        let mut t = Tabs::new(2);
        let (a, _) = t.open_profile("x-u1-p1", "x", 1, 1, "u");
        let (b, _) = t.open("x-u1-p1", "x", 1, 1, "u2");
        let (other, _) = t.open_profile("x-u1-p2", "x", 2, 1, "u");
        t.show(b);
        // Two profiles fit the budget: every tab stays live.
        assert!(t.get(a).unwrap().live());
        let ch = t.close(b);
        assert_eq!(t.active_id(), Some(a));
        assert_eq!(ch.close.len(), 1);
        assert!(ch.create.is_empty(), "a was still live: shown as it was");
        let ch = t.close(a);
        assert_eq!(t.active_id(), None, "no tab of that profile left: Home");
        assert!(ch.create.is_empty());
        assert!(t.get(other).unwrap().live());
    }

    #[test]
    fn close_where_and_lower_budget() {
        let mut t = Tabs::new(3);
        let (a, _) = t.open_profile("x-u1-p1", "x", 1, 1, "u");
        let (b, _) = t.open_profile("x-u2-p5", "x", 5, 2, "u");
        let (c, _) = t.open_profile("x-u2-p6", "x", 6, 2, "u");
        let ch = t.set_budget(1);
        assert_eq!(ch.close.len(), 2);
        assert_eq!(live(&t), vec![c]);
        let ch = t.close_where(|tab| tab.owner == 2);
        assert_eq!(ch.close.len(), 1);
        assert_eq!(t.active_id(), None);
        assert_eq!(t.all().iter().map(|t| t.id).collect::<Vec<_>>(), vec![a]);
        let _ = b;
    }

    #[test]
    fn restored_tabs_keep_their_order_of_use() {
        let mut t = Tabs::new(3);
        let first = t.restore("x-u1-p1", "x", 1, 1, "https://x.com/messages", "Messages", 7);
        let _second = t.restore("x-u1-p1", "x", 1, 1, "https://x.com/home", "Home", 3);
        assert_eq!(t.live_count(), 0);
        let (shown, ch) = t.open_profile("x-u1-p1", "x", 1, 1, "https://x.com/home");
        assert_eq!(shown, first, "the tab used last before the restart");
        assert_eq!(ch.create[0].2, "https://x.com/messages");
        assert!(t.get(first).unwrap().last_used > 7);
    }

    #[test]
    fn a_tab_suspended_in_the_same_step_is_never_created() {
        let mut t = Tabs::new(1);
        let a = t.add("x-u1-p1", "x", 1, 1, "u", "");
        let b = t.add("x-u1-p2", "x", 2, 1, "u", "");
        t.show(a);
        let ch = t.show(b);
        assert_eq!(ch.create.len(), 1);
        assert_eq!(ch.close.len(), 1);
        assert_eq!(live(&t), vec![b]);
    }

    #[test]
    fn five_accounts_stay_live_and_the_least_recently_used_goes_offline() {
        let mut t = Tabs::new(5);
        let mut first_tabs = Vec::new();
        let (a1, _) = t.open_profile("x-u1-p1", "x", 1, 1, "https://x.com/home");
        first_tabs.push(a1);
        let (a2, _) = t.open("x-u1-p1", "x", 1, 1, "https://x.com/i/chat");
        first_tabs.push(a2);
        for p in 2..=5 {
            t.open_profile(&format!("x-u1-p{p}"), "x", p, 1, "https://x.com/home");
        }
        assert_eq!(t.live_profiles().len(), 5);
        // Back to account 1: nothing is created or closed, its two tabs are as they were.
        let ch = t.open_profile("x-u1-p1", "x", 1, 1, "https://x.com/home");
        assert_eq!(ch.1, Changes::default());
        assert_eq!(ch.0, a2);
        // A 6th account: account 2 (least recently used) goes offline, its tab stays listed.
        let (_, ch) = t.open_profile("x-u1-p6", "x", 6, 1, "https://x.com/home");
        assert_eq!(ch.close.len(), 1);
        assert!(t.all().iter().any(|tab| tab.key == "x-u1-p2" && !tab.live()));
        assert!(first_tabs.iter().all(|id| t.get(*id).unwrap().live()));
        assert_eq!(t.live_profiles().len(), 5);
        assert_eq!(t.live_profiles()[0], "x-u1-p6");
    }

    #[test]
    fn closing_link_tabs_goes_back_to_the_post_without_reloading_it() {
        let mut t = Tabs::new(5);
        let (post, _) = t.open_profile("x-u1-p1", "x", 1, 1, "https://x.com/someone/status/1");
        // Eight accounts opened from the comments, each in a background tab.
        let opened: Vec<u64> = (0..8).map(|i| t.open_background(post, &format!("https://x.com/user{i}")).0.unwrap()).collect();
        assert!(t.all().iter().all(|tab| tab.live()), "every tab of the account stays loaded");
        // Look at each account, then close them one by one.
        for id in &opened {
            t.show(*id);
        }
        for id in opened.iter().rev() {
            let ch = t.close(*id);
            assert!(ch.create.is_empty(), "nothing is reloaded");
            assert_eq!(t.active_id(), Some(post), "back to the post");
            assert!(t.get(post).unwrap().live());
            // Show the next one again before closing it, as a user does.
            if let Some(prev) = opened.iter().rev().skip_while(|x| *x != id).nth(1) {
                t.show(*prev);
            }
        }
    }

    #[test]
    fn links_open_in_a_background_tab() {
        let mut t = Tabs::new(5);
        let (a, _) = t.open_profile("x-u1-p1", "x", 1, 1, "https://x.com/home");
        let (b, _) = t.open("x-u1-p1", "x", 1, 1, "https://x.com/explore");
        t.show(a);
        let (c, ch) = t.open_background(a, "https://x.com/somebody");
        let c = c.unwrap();
        assert_eq!(t.active_id(), Some(a), "the shown tab stays shown");
        assert_eq!(ch.create.len(), 1);
        assert!(t.get(c).unwrap().live());
        let order: Vec<u64> = t.all().iter().map(|t| t.id).collect();
        assert_eq!(order, vec![a, c, b], "right after the tab it came from");
    }

    #[test]
    fn x_posts_and_profiles_carry_over_to_the_next_id() {
        assert_eq!(x_page_to_carry("https://x.com/someone/status/123456"), Some("https://x.com/someone/status/123456".into()));
        assert_eq!(x_page_to_carry("https://x.com/someone/status/123456/photo/1?s=20"), Some("https://x.com/someone/status/123456/photo/1".into()));
        assert_eq!(x_page_to_carry("https://twitter.com/Some_One"), Some("https://x.com/Some_One".into()));
        assert_eq!(x_page_to_carry("https://x.com/someone/"), Some("https://x.com/someone".into()));
        for other in [
            "https://x.com/home",
            "https://x.com/",
            "https://x.com/explore",
            "https://x.com/i/chat",
            "https://x.com/messages",
            "https://x.com/settings/account",
            "https://x.com/search?q=a",
            "https://x.com/someone/followers",
            "https://x.com/someone/status/abc",
            "https://x.com/averyveryverylonghandle",
            "https://discord.com/channels/@me",
            "http://x.com/someone",
            "not an address",
        ] {
            assert_eq!(x_page_to_carry(other), None, "{other}");
        }
    }

    #[test]
    fn a_closed_tab_comes_back_where_it_was_at_its_last_address() {
        let mut t = Tabs::new(5);
        let (a, _) = t.open_profile("x-u1-p1", "x", 1, 1, "https://x.com/home");
        let (b, _) = t.open("x-u1-p1", "x", 1, 1, "https://x.com/explore");
        let (c, _) = t.open("x-u1-p1", "x", 1, 1, "https://x.com/notifications");
        let label_b = t.get(b).unwrap().label.clone().unwrap();
        assert!(t.update(&label_b, Some("https://x.com/someone/status/9"), Some("Post / X")));
        assert!(!t.can_reopen());
        t.close(b);
        assert!(t.can_reopen());
        let (back, ch) = t.reopen_closed();
        let back = back.unwrap();
        let order: Vec<u64> = t.all().iter().map(|t| t.id).collect();
        assert_eq!(order, vec![a, back, c], "between the same neighbours");
        assert_eq!(ch.create.len(), 1);
        assert_eq!(ch.create[0].2, "https://x.com/someone/status/9");
        assert_eq!(t.get(back).unwrap().title, "Post / X");
        assert_eq!(t.active_id(), Some(back));
        assert!(!t.can_reopen());
        assert_eq!(t.reopen_closed().0, None);
    }

    #[test]
    fn closed_tabs_reopen_newest_first_and_are_capped() {
        let mut t = Tabs::new(5);
        t.open_profile("x-u1-p1", "x", 1, 1, "https://x.com/home");
        let ids: Vec<u64> = (0..30).map(|i| t.open("x-u1-p1", "x", 1, 1, &format!("https://x.com/u{i}")).0).collect();
        for id in &ids {
            t.close(*id);
        }
        let (first, ch) = t.reopen_closed();
        assert!(first.is_some());
        assert_eq!(ch.create[0].2, "https://x.com/u29");
        let mut reopened = 1;
        while t.reopen_closed().0.is_some() {
            reopened += 1;
        }
        assert_eq!(reopened, CLOSED_KEPT);
    }

    #[test]
    fn signing_out_or_unassigning_forgets_closed_tabs() {
        let mut t = Tabs::new(5);
        let (a, _) = t.open_profile("x-u1-p1", "x", 1, 1, "u");
        let (b, _) = t.open_profile("x-u2-p5", "x", 5, 2, "u");
        t.close(a);
        t.close(b);
        // A profile closed by sign-out or unassignment is not a closed tab.
        let (c, _) = t.open_profile("x-u1-p3", "x", 3, 1, "u");
        t.close_where(|tab| tab.id == c);
        t.forget_closed(|key, _, _, _| key == "x-u1-p1");
        let (back, ch) = t.reopen_closed();
        assert_eq!(t.get(back.unwrap()).unwrap().key, "x-u2-p5");
        assert_eq!(ch.create.len(), 1);
        t.forget_closed(|_, _, _, _| true);
        assert!(!t.can_reopen());
    }

    #[test]
    fn tabs_can_be_reordered_within_a_profile() {
        let mut t = Tabs::new(5);
        let (a, _) = t.open_profile("x-u1-p1", "x", 1, 1, "u");
        let (b, _) = t.open("x-u1-p1", "x", 1, 1, "u");
        let (c, _) = t.open("x-u1-p1", "x", 1, 1, "u");
        let (other, _) = t.open_profile("x-u1-p2", "x", 2, 1, "u");
        let order = |t: &Tabs| t.all().iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(order(&t), vec![a, b, c, other]);
        assert!(t.move_tab(c, a, false));
        assert_eq!(order(&t), vec![c, a, b, other]);
        assert!(t.move_tab(c, b, true));
        assert_eq!(order(&t), vec![a, b, c, other]);
        assert!(!t.move_tab(a, other, false), "not across profiles");
        assert!(!t.move_tab(a, a, true));
    }
}
