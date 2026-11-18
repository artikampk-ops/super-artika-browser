//! Tabs across all profiles and the live-page budget.
//!
//! Each tab belongs to one profile (an X profile or a Discord account of one workspace
//! owner) and is either *live* (it has a webview, named by `label`) or *suspended* (only
//! its address and title are kept; it reloads when shown). At most `budget` tabs are live;
//! showing a suspended tab suspends the least recently used live ones. A suspended tab
//! stays signed in because its profile's cookies and storage stay on disk.
//!
//! This crate only decides; the app creates and closes the webviews it is told to.

use serde::{Deserialize, Serialize};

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
}

impl Tab {
    pub fn live(&self) -> bool {
        self.label.is_some()
    }
}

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
}

impl Tabs {
    pub fn new(budget: usize) -> Self {
        Self { tabs: Vec::new(), active: None, budget: budget.max(1), clock: 0, next_id: 1, next_label: 1 }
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

    /// Changes the number of live tabs allowed (e.g. lower when memory is short).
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
        self.tabs.push(Tab { id, key: key.into(), kind: kind.into(), profile, owner, url: url.into(), title: title.into(), label: None, last_used: 0 });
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
        let tab = self.tabs.remove(pos);
        if let Some(label) = tab.label {
            changes.close.push(label);
        }
        if self.active == Some(id) {
            self.active = None;
            let next = self.tabs.iter().filter(|t| t.key == tab.key).max_by_key(|t| (t.last_used, t.id)).map(|t| t.id);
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
        if let Some(url) = url.filter(|u| !u.is_empty() && *u != tab.url) {
            tab.url = url.to_string();
            changed = true;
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

    fn enforce_budget(&mut self, changes: &mut Changes) {
        while self.live_count() > self.budget {
            let victim = self
                .tabs
                .iter_mut()
                .filter(|t| t.live() && Some(t.id) != self.active)
                .min_by_key(|t| t.last_used);
            let Some(victim) = victim else { break };
            if let Some(label) = victim.label.take() {
                // A webview created and suspended in the same step need not exist at all.
                if let Some(pos) = changes.create.iter().position(|(_, l, _)| *l == label) {
                    changes.create.remove(pos);
                } else {
                    changes.close.push(label);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        // a is suspended (budget 2: b and other live).
        assert!(!t.get(a).unwrap().live());
        let ch = t.close(b);
        assert_eq!(t.active_id(), Some(a));
        assert_eq!(ch.close.len(), 1);
        assert_eq!(ch.create.len(), 1, "a is resumed");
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
}
