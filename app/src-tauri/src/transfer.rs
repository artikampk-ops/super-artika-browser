//! Session transfer, compatible with ARTIKA 1.3.14 in both directions.
//!
//! - This PC has one RSA transfer key (kept in the encrypted vault); its public half is
//!   registered with the server at every sign-in.
//! - Receiving: every 15 s, for the signed-in user's own X profiles and Discord accounts,
//!   fetch this device's encrypted session; when it is newer than the last one installed, decrypt it and install it in
//!   that profile's own store. A failed install puts the previous sign-in back.
//!   Managers (sales head, team lead, assistant team lead) also receive the sign-ins sent
//!   for their whole branch (the server addresses every send to the owner's management
//!   chain too), checked in turn, TEAM_PER_POLL per round, so they are ready to open.
//! - Sending (admins): take the sign-in of a profile as stored on this PC, encrypt it for
//!   every device the server lists, and upload it in batches of 100.
//!
//! Envelopes: RSA-OAEP-SHA256 + AES-256-GCM, bound to user, profile and device
//! (crates/transfer). Payloads use Electron's cookie format (pages::PageCookie).

use crate::{pages, profile_key, AppState};
use artika_api::{ApiError, Client, OutgoingBundle, MAX_BUNDLES_PER_REQUEST};
use artika_transfer::{encrypt_for_device, Context, DeviceKey, Envelope};
use pages::PageCookie;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};
use url::Url;

pub(crate) const KEY_RECORD: &str = "transfer-key";
const POLL: Duration = Duration::from_secs(15);
/// Team profiles checked per round (a branch of 150 profiles: every ~2 minutes).
const TEAM_PER_POLL: usize = 20;
/// How often a manager's team and their workspaces are fetched again.
const TEAM_REFRESH: Duration = Duration::from_secs(5 * 60);
const MAX_COOKIES: usize = 500;
const DISCORD_CONTEXT: &str = "discord-profile-v2";
pub(crate) const DISCORD_STORAGE_URL: &str = "https://discord.com/robots.txt";

static UTIL_PAGES: AtomicU64 = AtomicU64::new(1);

// ---------------- the device key ----------------

#[derive(Serialize, Deserialize)]
pub(crate) struct KeyRecord {
    pub(crate) private_pem: String,
}

/// This PC's transfer key, created on first use and kept in the vault.
fn device_key(app: &AppHandle) -> Result<DeviceKey, String> {
    let state = app.state::<AppState>();
    if let Some(record) = state.vault.get::<KeyRecord>(KEY_RECORD).ok().flatten() {
        if let Ok(key) = DeviceKey::from_private_pem(&record.private_pem) {
            return Ok(key);
        }
    }
    let key = DeviceKey::generate().map_err(|e| e.to_string())?;
    let record = KeyRecord { private_pem: key.private_pem().map_err(|e| e.to_string())? };
    state.vault.put(KEY_RECORD, &record).map_err(|e| e.to_string())?;
    Ok(key)
}

fn client(app: &AppHandle) -> Client {
    tauri::async_runtime::block_on(app.state::<AppState>().api.lock()).clone()
}

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    tauri::async_runtime::block_on(f)
}

// ---------------- cookie checks ----------------

pub(crate) fn belongs(cookie: &PageCookie, kind: &str) -> bool {
    let domain = cookie.domain.trim_start_matches('.').to_ascii_lowercase();
    let roots: &[&str] = if kind == "x" { &["x.com", "twitter.com"] } else { &["discord.com", "discordapp.com"] };
    roots.iter().any(|r| domain == *r || domain.ends_with(&format!(".{r}")))
}

/// The same limits as 1.3.14's validateProfileCookies.
fn validate(cookies: &[PageCookie], kind: &str) -> Result<(), String> {
    let bad = cookies.len() > MAX_COOKIES
        || cookies.iter().any(|c| !belongs(c, kind) || c.name.is_empty() || c.name.len() > 4096 || c.value.len() > 16384 || !c.path.starts_with('/'));
    if bad {
        Err("The received sign-in is not valid.".into())
    } else {
        Ok(())
    }
}

fn now_secs() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn not_expired(c: &PageCookie) -> bool {
    c.expires.is_none_or(|e| e > now_secs())
}

/// A Discord token as stored in localStorage: a JSON string.
fn validate_discord_token(value: &str) -> Result<String, String> {
    let token: String = serde_json::from_str(value).map_err(|_| "Open the Discord account, sign in, wait for it to load, then send again.".to_string())?;
    if token.len() < 20 || token.len() > 8192 || token.chars().any(char::is_whitespace) {
        return Err("Open the Discord account, sign in, wait for it to load, then send again.".into());
    }
    Ok(token)
}

enum Check {
    Valid,
    Rejected,
    Later(String),
}

/// Asks Discord whether a token signs in (as 1.3.14 verifyDiscordSession).
fn verify_discord(token: &str) -> Check {
    let result = block(async {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).redirect(reqwest::redirect::Policy::none()).build().map_err(|e| e.to_string())?;
        let response = http.get("https://discord.com/api/v10/users/@me").header("authorization", token).send().await.map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        let body: serde_json::Value = response.json().await.unwrap_or_default();
        Ok::<_, String>((status, body.get("id").and_then(|v| v.as_str()).is_some_and(|id| !id.is_empty())))
    });
    match result {
        Ok((200..=299, true)) => Check::Valid,
        Ok((401 | 403, _)) => Check::Rejected,
        Ok((429, _)) => Check::Later("Discord is rate limiting; trying again later.".into()),
        Ok((status, _)) => Check::Later(format!("Discord answered {status}; trying again later.")),
        Err(e) => Check::Later(e),
    }
}

// ---------------- running work in a profile's store ----------------

/// Runs a script in a page and waits for its string result.
pub(crate) fn script(app: &AppHandle, label: &str, js: &str, wait: Duration) -> Option<String> {
    let (tx, rx) = mpsc::channel();
    pages::run_script(app, label, js, move |r| drop(tx.send(r)));
    rx.recv_timeout(wait).ok().flatten()
}

/// Runs `work` with a page of profile `key`: a loaded tab if there is one, otherwise a
/// hidden page at `url` that is closed afterwards.
pub(crate) fn with_profile_page<T>(app: &AppHandle, key: &str, url: &str, need_url: bool, work: impl FnOnce(&str) -> Result<T, String>) -> Result<T, String> {
    let live = app.state::<AppState>().pages.lock().unwrap().tabs.all().iter().find(|t| t.key == key && t.live()).and_then(|t| t.label.clone());
    if let (Some(label), false) = (live.clone(), need_url) {
        return work(&label);
    }
    let label = format!("util-{}", UTIL_PAGES.fetch_add(1, Ordering::Relaxed));
    let spec = pages::PageSpec {
        key: key.to_string(),
        label: label.clone(),
        url: Url::parse(url).map_err(|e| e.to_string())?,
        data_dir: crate::data_dir(app).join("profiles").join(key),
        init_script: String::new(),
        events: std::sync::Arc::new(|_| {}),
    };
    let target = Url::parse(url).map_err(|e| e.to_string())?;
    pages::create(app, spec, move |u| u.origin() == target.origin() || u.scheme() == "about")?;
    // Wait until the page has loaded its address (its origin's storage is reachable then).
    let deadline = Instant::now() + Duration::from_secs(25);
    let origin = Url::parse(url).map(|u| u.origin().ascii_serialization()).unwrap_or_default();
    let ready = loop {
        let state = script(app, &label, "location.origin + ' ' + document.readyState", Duration::from_secs(3)).unwrap_or_default();
        if state.ends_with("complete") && (state.starts_with(&origin) || url.starts_with("about:")) {
            break true;
        }
        if Instant::now() > deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(400));
    };
    // "later: " = temporary; the receive loop tries again.
    let result = if ready { work(&label) } else { Err("later: The profile's storage did not open in time.".into()) };
    pages::close(app, &label);
    result
}

/// Suspends every loaded tab of a profile (their pages go; the tabs stay). Returns the
/// tab that was shown, to show again afterwards.
fn suspend_profile(app: &AppHandle, key: &str) -> Option<u64> {
    let state = app.state::<AppState>();
    let (changes, shown) = {
        let mut p = state.pages.lock().unwrap();
        let shown = p.tabs.active().filter(|t| t.key == key).map(|t| t.id);
        let ids: Vec<u64> = p.tabs.all().iter().filter(|t| t.key == key && t.live()).map(|t| t.id).collect();
        let mut close = Vec::new();
        for id in ids {
            close.extend(p.tabs.suspend(id).close);
        }
        (artika_tabs::Changes { create: Vec::new(), close }, shown)
    };
    let _ = crate::apply(app, changes);
    shown
}

fn reload_profile(app: &AppHandle, key: &str) {
    let labels: Vec<String> = app.state::<AppState>().pages.lock().unwrap().tabs.all().iter().filter(|t| t.key == key).filter_map(|t| t.label.clone()).collect();
    for label in labels {
        pages::eval(app, &label, "location.reload()");
    }
}

fn show_again(app: &AppHandle, tab: Option<u64>) {
    if let Some(id) = tab {
        let changes = app.state::<AppState>().pages.lock().unwrap().tabs.show(id);
        let _ = crate::apply(app, changes);
    }
}

// ---------------- installing a received sign-in ----------------

#[derive(Deserialize)]
struct XPayload {
    cookies: Vec<PageCookie>,
    /// A super admin's saved login, sent along on request.
    #[serde(default)]
    login: Option<crate::logins::Login>,
}

#[derive(Deserialize)]
struct DiscordPayload {
    #[serde(rename = "type")]
    kind: String,
    token: String,
    #[serde(default)]
    cookies: Vec<PageCookie>,
    #[serde(default)]
    login: Option<crate::logins::Login>,
}

fn install_x(app: &AppHandle, key: &str, payload: XPayload) -> Result<bool, String> {
    // A saved login sent without a sign-in: kept, and used to sign in to X by itself.
    if payload.cookies.is_empty() {
        let login = payload.login.ok_or("The received X sign-in is empty.")?;
        crate::logins::save_received(app, key, login);
        return Ok(false);
    }
    validate(&payload.cookies, "x")?;
    if let Some(login) = payload.login.clone() {
        crate::logins::save_received(app, key, login);
    }
    let incoming: Vec<PageCookie> = payload.cookies.into_iter().filter(not_expired).collect();
    let auth = incoming.iter().find(|c| c.name == "auth_token" && !c.value.is_empty()).cloned().ok_or("The received X sign-in has expired. Ask for a current one.")?;
    let changed = with_profile_page(app, key, "about:blank", false, |label| {
        let previous: Vec<PageCookie> = pages::read_cookies(app, label, "https://x.com/").into_iter().filter(|c| belongs(c, "x")).collect();
        if previous.iter().any(|c| c.name == "auth_token" && c.value == auth.value) {
            return Ok(false);
        }
        let installed = pages::write_cookies(app, label, &previous, &incoming).and_then(|_| {
            let saved = pages::read_cookies(app, label, "https://x.com/");
            if saved.iter().any(|c| c.name == "auth_token" && c.value == auth.value) {
                Ok(())
            } else {
                Err("later: The profile's cookie store did not keep the sign-in.".to_string())
            }
        });
        if let Err(e) = installed {
            let _ = pages::write_cookies(app, label, &incoming, &previous);
            return Err(e);
        }
        Ok(true)
    })?;
    if changed {
        reload_profile(app, key);
    }
    Ok(changed)
}

const READ_TOKEN_JS: &str = "(() => { try { return localStorage.getItem('token') || ''; } catch (e) { return ''; } })()";

fn install_discord(app: &AppHandle, key: &str, payload: DiscordPayload) -> Result<(), String> {
    if payload.kind != DISCORD_CONTEXT {
        return Err("The received Discord sign-in is not valid.".into());
    }
    let token = validate_discord_token(&payload.token)?;
    validate(&payload.cookies, "discord")?;
    if let Some(login) = payload.login.clone() {
        crate::logins::save_received(app, key, login);
    }
    match verify_discord(&token) {
        Check::Valid => {}
        Check::Rejected => return Err("Discord rejected this sign-in. Sign in again on the sending computer and resend it.".into()),
        Check::Later(e) => return Err(format!("later: {e}")),
    }
    // Discord writes its token back when a page closes, so close the profile's pages first.
    let shown = suspend_profile(app, key);
    std::thread::sleep(Duration::from_millis(800));
    let value = payload.token.clone();
    let result = with_profile_page(app, key, DISCORD_STORAGE_URL, true, |label| {
        let previous_token = script(app, label, READ_TOKEN_JS, Duration::from_secs(5)).unwrap_or_default();
        let previous: Vec<PageCookie> = pages::read_cookies(app, label, "https://discord.com/").into_iter().filter(|c| belongs(c, "discord")).collect();
        let set = format!("(() => {{ try {{ localStorage.setItem('token', {v}); return localStorage.getItem('token') === {v} ? 'ok' : 'no'; }} catch (e) {{ return 'no'; }} }})()", v = serde_json::to_string(&value).unwrap());
        let applied = pages::write_cookies(app, label, &previous, &payload.cookies).and_then(|_| match script(app, label, &set, Duration::from_secs(5)).as_deref() {
            Some("ok") => Ok(()),
            _ => Err("Could not store the Discord sign-in.".to_string()),
        });
        if let Err(e) = applied {
            let _ = pages::write_cookies(app, label, &payload.cookies, &previous);
            let restore = if previous_token.is_empty() {
                "localStorage.removeItem('token'), 'ok'".to_string()
            } else {
                format!("localStorage.setItem('token', {}), 'ok'", serde_json::to_string(&previous_token).unwrap())
            };
            let _ = script(app, label, &restore, Duration::from_secs(5));
            return Err(e);
        }
        Ok(())
    });
    show_again(app, shown);
    result
}

// ---------------- the receive loop ----------------

#[derive(Default, Serialize, Deserialize)]
struct Synced {
    /// The server version of the last sign-in installed (or found broken), per profile key.
    versions: HashMap<String, i64>,
}

fn synced_record(user_id: i64) -> String {
    format!("transfer-synced-u{user_id}")
}

struct Target {
    key: String,
    kind: String,
    profile: i64,
    owner: i64,
    name: String,
}

fn targets(app: &AppHandle) -> Vec<Target> {
    let state = app.state::<AppState>();
    let s = state.session.lock().unwrap();
    let Some(view) = s.current.as_ref() else { return Vec::new() };
    let mut out = Vec::new();
    let mut add = |kind: &str, profile: i64, owner: i64, name: &str| {
        let key = profile_key(kind, owner, profile);
        if !out.iter().any(|t: &Target| t.key == key) {
            out.push(Target { key, kind: kind.into(), profile, owner, name: name.into() });
        }
    };
    // The user's own profiles, and a manager's whole branch. Not for admins: team
    // members' profiles opened by an admin are the admin's working copy (they send from
    // them); installing sends there would overwrite a fresh sign-in with an older one.
    let mut workspaces = vec![&view.workspace];
    if crate::team::is_manager(&view.user.role) {
        workspaces.extend(s.team.iter().filter_map(|u| s.viewed.get(&u.id)));
    }
    for ws in workspaces {
        for p in &ws.profiles {
            add("x", p.id, ws.user_id, &p.name);
        }
        let discord: Vec<(i64, String)> = if ws.discord_accounts.is_empty() { vec![(0, "Discord".into())] } else { ws.discord_accounts.iter().map(|a| (a.id, a.name.clone())).collect() };
        for (id, name) in discord {
            add("discord", id, ws.user_id, &name);
        }
    }
    out
}

pub fn start(app: AppHandle) {
    std::thread::spawn(move || {
        let mut registered_for: Option<String> = None;
        let mut retry_at: HashMap<String, (Instant, u32)> = HashMap::new();
        let mut team_for: Option<(i64, Instant)> = None;
        let mut team_cursor = 0usize;
        loop {
            std::thread::sleep(POLL);
            let state = app.state::<AppState>();
            let (Some((me, role)), Some(device)) = ({
                let s = state.session.lock().unwrap();
                (s.current.as_ref().map(|c| (c.user.id, c.user.role.clone())), s.device.as_ref().map(|d| d.id.clone()))
            }) else {
                registered_for = None;
                team_for = None;
                continue;
            };
            let api = client(&app);
            let Some(session_token) = api.session_token().map(str::to_string) else { continue };
            let Ok(key) = device_key(&app) else { continue };
            // Register the key once per sign-in (the server keeps it per device).
            if registered_for.as_deref() != Some(session_token.as_str()) {
                let Ok(pem) = key.public_pem() else { continue };
                if block(api.register_session_key(&pem)).is_ok() {
                    registered_for = Some(session_token.clone());
                } else {
                    continue;
                }
            }
            // A manager's branch: fetched at sign-in, then every few minutes.
            if crate::team::is_manager(&role) && team_for.is_none_or(|(who, at)| who != me || at.elapsed() >= TEAM_REFRESH) {
                if let Ok((users, workspaces)) = block(crate::team::fetch_team(&api, me)) {
                    crate::team::store_team(&state, me, users, workspaces);
                    team_for = Some((me, Instant::now()));
                }
            }
            let mut synced: Synced = state.vault.get(&synced_record(me)).ok().flatten().unwrap_or_default();
            let mut dirty = false;
            // Own profiles every round; the team's in turn.
            let (own, team): (Vec<Target>, Vec<Target>) = targets(&app).into_iter().partition(|t| t.owner == me);
            let mut round = own;
            if !team.is_empty() {
                let n = team.len();
                let start = team_cursor % n;
                let take = TEAM_PER_POLL.min(n);
                let mut team = team;
                team.rotate_left(start);
                round.extend(team.into_iter().take(take));
                team_cursor = (start + take) % n;
            }
            for target in round {
                if retry_at.get(&target.key).is_some_and(|(at, _)| Instant::now() < *at) {
                    continue;
                }
                let bundle = if target.kind == "x" { block(api.session_bundle(target.profile, Some(target.owner))) } else { block(api.discord_session_bundle(target.owner, target.profile)) };
                let Ok(bundle) = bundle else { continue };
                let (Some(envelope), Some(version)) = (bundle.envelope, bundle.updated_at) else { continue };
                if synced.versions.get(&target.key).is_some_and(|v| *v >= version) {
                    continue;
                }
                let device_id = bundle.device_id.unwrap_or_else(|| device.clone());
                let Ok(envelope) = serde_json::from_value::<Envelope>(envelope) else { continue };
                let result = if target.kind == "x" {
                    key.decrypt::<XPayload>(&envelope, &Context::x(target.owner, target.profile, &device_id)).map_err(|e| e.to_string()).and_then(|p| install_x(&app, &target.key, p))
                } else {
                    key.decrypt::<DiscordPayload>(&envelope, &Context::discord(target.owner, target.profile, &device_id)).map_err(|e| e.to_string()).and_then(|p| install_discord(&app, &target.key, p).map(|_| true))
                };
                match result {
                    Ok(changed) => {
                        retry_at.remove(&target.key);
                        synced.versions.insert(target.key.clone(), version);
                        dirty = true;
                        if changed {
                            received(&app, &target, None);
                        }
                    }
                    // Temporary (Discord busy, storage slow): try again, 30 s up to 10 min.
                    Err(e) if e.starts_with("later: ") => {
                        let tries = retry_at.get(&target.key).map(|(_, n)| n + 1).unwrap_or(1);
                        let wait = Duration::from_secs((30u64 << (tries - 1).min(5)).min(600));
                        retry_at.insert(target.key.clone(), (Instant::now() + wait, tries));
                    }
                    // A definite failure waits for a newer send.
                    Err(e) => {
                        synced.versions.insert(target.key.clone(), version);
                        dirty = true;
                        received(&app, &target, Some(e));
                    }
                }
            }
            if dirty {
                let _ = state.vault.put(&synced_record(me), &synced);
            }
        }
    });
}

/// Tells the user in the inbox that a sign-in arrived (or could not be used).
fn received(app: &AppHandle, target: &Target, error: Option<String>) {
    let state = app.state::<AppState>();
    let (title, body) = match error {
        None => (format!("New sign-in received for {}", target.name), "Your admin sent it; the profile is ready.".to_string()),
        Some(e) => (format!("A sign-in for {} could not be used", target.name), e),
    };
    state.inbox.lock().unwrap().add(&target.key, &target.kind, target.profile, target.owner, &title, &body, crate::notify::now_ms());
    let _ = app.emit("inbox", state.inbox.lock().unwrap().view());
}

// ---------------- sending (admins) ----------------

#[derive(Clone, Serialize)]
pub struct SendResult {
    pub devices: usize,
}

fn describe(e: ApiError) -> String {
    match e {
        ApiError::Rejected { message } | ApiError::Forbidden { message } => message,
        ApiError::Network(_) => "Can't reach the ARTIKA server.".into(),
        other => other.to_string(),
    }
}

fn send_blocking(app: &AppHandle, kind: &str, owner: i64, profile: i64, with_login: bool) -> Result<usize, String> {
    let login = if with_login { Some(crate::logins::source_login(app, kind, profile)?) } else { None };
    let key = profile_key(kind, owner, profile);
    let api = client(app);
    let me_is_admin = app.state::<AppState>().session.lock().unwrap().current.as_ref().is_some_and(|c| matches!(c.user.role.as_str(), "admin" | "super_admin"));
    if !me_is_admin {
        return Err("Only an admin can send sign-ins.".into());
    }
    let (payload, recipients) = if kind == "x" {
        let cookies: Vec<PageCookie> = with_profile_page(app, &key, "about:blank", false, |label| Ok(pages::read_cookies(app, label, "https://x.com/")))?.into_iter().filter(|c| belongs(c, "x")).collect();
        if !cookies.iter().any(|c| c.name == "auth_token") {
            return Err("Sign in to X in this profile on this PC first, then send.".into());
        }
        let millis = (now_secs() * 1000.0) as i64;
        (serde_json::json!({ "cookies": cookies, "created_at": millis }), block(api.session_keys(owner, profile)).map_err(describe)?)
    } else {
        // The token Discord's own requests carry (live page), else the stored one.
        let live = app.state::<AppState>().pages.lock().unwrap().tabs.all().iter().find(|t| t.key == key && t.live()).and_then(|t| t.label.clone());
        let from_page = live.and_then(|label| script(app, &label, "(() => { try { const t = window.__artikaSite && window.__artikaSite.discordToken(); return t ? JSON.stringify(t) : ''; } catch (e) { return ''; } })()", Duration::from_secs(5))).filter(|t| !t.is_empty());
        let (token, cookies) = with_profile_page(app, &key, DISCORD_STORAGE_URL, from_page.is_none(), |label| {
            let token = match &from_page {
                Some(t) => t.clone(),
                None => script(app, label, READ_TOKEN_JS, Duration::from_secs(5)).unwrap_or_default(),
            };
            Ok((token, pages::read_cookies(app, label, "https://discord.com/")))
        })?;
        let plain = validate_discord_token(&token)?;
        match verify_discord(&plain) {
            Check::Valid => {}
            Check::Rejected => return Err("Discord rejected this sign-in. Sign in again in this profile, then send.".into()),
            Check::Later(e) => return Err(e),
        }
        let cookies: Vec<PageCookie> = cookies.into_iter().filter(|c| belongs(c, "discord")).take(MAX_COOKIES).collect();
        (serde_json::json!({ "type": DISCORD_CONTEXT, "token": token, "cookies": cookies }), block(api.discord_session_keys(owner, profile)).map_err(describe)?)
    };
    if recipients.is_empty() {
        return Err("Nobody can receive this yet: the person must sign in to ARTIKA once on their PC.".into());
    }
    let mut payload = payload;
    if let Some(login) = login {
        payload["login"] = serde_json::to_value(login).map_err(|e| e.to_string())?;
    }
    let mut sent = 0;
    // A device whose key cannot be used is left out (and named if nobody else could be
    // reached); one bad key must not stop the sign-in reaching everyone else.
    let mut skipped: Vec<String> = Vec::new();
    for batch in recipients.chunks(MAX_BUNDLES_PER_REQUEST) {
        let mut bundles = Vec::with_capacity(batch.len());
        for device in batch {
            let context = if kind == "x" { Context::x(owner, profile, &device.device_id) } else { Context::discord(owner, profile, &device.device_id) };
            match encrypt_for_device(&payload, &device.public_key, &context) {
                Ok(envelope) => bundles.push(OutgoingBundle { device_id: device.device_id.clone(), envelope: serde_json::to_value(envelope).map_err(|e| e.to_string())? }),
                Err(e) => {
                    eprintln!("Sign-in not sent to {}: {e}", device.device_id);
                    skipped.push(device.device_id.clone());
                }
            }
        }
        if bundles.is_empty() {
            continue;
        }
        sent += if kind == "x" { block(api.save_session_bundles(owner, profile, &bundles)) } else { block(api.save_discord_session_bundles(owner, profile, &bundles)) }.map_err(describe)?;
    }
    if sent == 0 && !skipped.is_empty() {
        return Err(format!("No device could receive it: the encryption key of {} could not be used.", skipped.join(", ")));
    }
    Ok(sent)
}

/// Sends the sign-in of `owner`'s X profile or Discord account, as stored on this PC.
#[tauri::command]
pub async fn send_session(app: AppHandle, kind: String, owner: i64, profile: i64, with_login: Option<bool>) -> Result<SendResult, String> {
    if kind != "x" && kind != "discord" {
        return Err("Unknown profile type".into());
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || drop(tx.send(send_blocking(&app, &kind, owner, profile, with_login.unwrap_or(false)))));
    let devices = rx.await.map_err(|_| "The send stopped.".to_string())??;
    Ok(SendResult { devices })
}

#[derive(Clone, Serialize)]
pub struct BulkProgress {
    pub done: usize,
    pub total: usize,
    pub sent: usize,
    pub failed: Vec<String>,
}

/// Sends every X profile and Discord account of `owner` that is signed in on this PC,
/// reporting progress as "transfer-progress" events.
#[tauri::command]
pub async fn send_all_sessions(app: AppHandle, state: State<'_, AppState>, owner: i64, with_login: Option<bool>, service: Option<String>) -> Result<BulkProgress, String> {
    let with_login = with_login.unwrap_or(false);
    let workspace = {
        let s = state.session.lock().unwrap();
        let view = s.current.as_ref().ok_or("Not signed in")?;
        if view.user.id == owner { Some(view.workspace.clone()) } else { s.viewed.get(&owner).cloned() }
    }
    .ok_or("Open this person in People first.")?;
    let mut jobs: Vec<(String, i64, String)> = workspace.profiles.iter().map(|p| ("x".to_string(), p.id, p.name.clone())).collect();
    let discord: Vec<(i64, String)> = if workspace.discord_accounts.is_empty() { vec![(0, "Discord".into())] } else { workspace.discord_accounts.iter().map(|a| (a.id, a.name.clone())).collect() };
    jobs.extend(discord.into_iter().map(|(id, name)| ("discord".to_string(), id, name)));
    // "Send all X sessions" / "Send all Discord sessions" (as 1.3.14): one service only.
    if let Some(service) = service.as_deref() {
        jobs.retain(|(kind, _, _)| kind == service);
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let mut progress = BulkProgress { done: 0, total: jobs.len(), sent: 0, failed: Vec::new() };
        for (kind, profile, name) in jobs {
            // "With saved logins" adds a login where one is saved; profiles without one
            // (e.g. the default Discord account) still get their sign-in.
            let login = with_login && crate::logins::source_login(&app, &kind, profile).is_ok();
            match send_blocking(&app, &kind, owner, profile, login) {
                Ok(n) => progress.sent += usize::from(n > 0),
                Err(e) => progress.failed.push(format!("{name}: {e}")),
            }
            progress.done += 1;
            let _ = app.emit("transfer-progress", progress.clone());
        }
        let _ = tx.send(progress);
    });
    rx.await.map_err(|_| "The send stopped.".to_string())
}

// ---------------- Reserve Accounts (admins) ----------------
//
// An X profile assigned to nobody is "in reserve". Its sign-in is kept on the server
// encrypted for every admin PC (owner 0 in the envelope context). Moving a profile, to
// the reserve or to an agent, carries the sign-in along so nobody signs in again:
//   1. take the sign-in this PC can reach: its own copy of the profile (as "Send" does),
//      else the copy the server holds for this PC (sent earlier, or the reserve copy);
//   2. store it in the reserve first, so a failure later loses nothing;
//   3. reassign the profile (the previous agent loses it at once);
//   4. send it to the new agent's devices (the reserve copy is retired by the server then).

/// The owner number of the reserve in envelope contexts and this PC's profile stores.
pub(crate) const RESERVE_OWNER: i64 = 0;

#[derive(Clone, Serialize)]
pub struct MoveResult {
    /// Whether a sign-in went along.
    pub signed_in: bool,
    /// Devices of the new agent (and their managers) that received it.
    pub devices: usize,
    /// Something the admin should know (nobody could receive it yet, ...).
    pub note: Option<String>,
}

/// The sign-in this PC can reach for X profile `profile`, held by `owners` (or the reserve).
fn reachable_sign_in(app: &AppHandle, api: &Client, profile: i64, owners: &[i64]) -> Option<serde_json::Value> {
    let state = app.state::<AppState>();
    let device = state.session.lock().unwrap().device.as_ref().map(|d| d.id.clone())?;
    let key = device_key(app).ok()?;
    let mut holders: Vec<i64> = owners.to_vec();
    holders.push(RESERVE_OWNER);
    // The server's copies for this PC (they may carry a saved login too).
    let mut payload: Option<serde_json::Value> = None;
    for owner in &holders {
        let bundle = if *owner == RESERVE_OWNER { block(api.reserve_bundle(profile)) } else { block(api.session_bundle(profile, Some(*owner))) };
        let Ok(bundle) = bundle else { continue };
        let Some(envelope) = bundle.envelope.and_then(|e| serde_json::from_value::<Envelope>(e).ok()) else { continue };
        let device_id = bundle.device_id.unwrap_or_else(|| device.clone());
        if let Ok(value) = key.decrypt::<serde_json::Value>(&envelope, &Context::x(*owner, profile, &device_id)) {
            let usable = value.get("cookies").and_then(|c| serde_json::from_value::<Vec<PageCookie>>(c.clone()).ok()).is_some_and(|c| c.iter().any(|c| c.name == "auth_token" && not_expired(c)));
            if usable {
                payload = Some(value);
                break;
            }
        }
    }
    // This PC's own copy is the freshest (the admin works in it): its cookies win.
    for owner in &holders {
        let store = profile_key("x", *owner, profile);
        let opened = state.pages.lock().unwrap().tabs.all().iter().any(|t| t.key == store);
        if !opened && !crate::data_dir(app).join("profiles").join(&store).exists() {
            continue;
        }
        let Ok(cookies) = with_profile_page(app, &store, "about:blank", false, |label| Ok(pages::read_cookies(app, label, "https://x.com/"))) else { continue };
        let cookies: Vec<PageCookie> = cookies.into_iter().filter(|c| belongs(c, "x") && not_expired(c)).collect();
        if cookies.iter().any(|c| c.name == "auth_token" && !c.value.is_empty()) {
            let millis = (now_secs() * 1000.0) as i64;
            let mut value = payload.take().unwrap_or_else(|| serde_json::json!({}));
            value["cookies"] = serde_json::to_value(cookies).ok()?;
            value["created_at"] = serde_json::json!(millis);
            return Some(value);
        }
    }
    payload
}

/// Encrypts `payload` for every device in `recipients`; a device whose key can't be used is left out.
fn encrypt_all(payload: &serde_json::Value, recipients: &[artika_api::RecipientKey], context: impl Fn(&str) -> Context) -> Vec<OutgoingBundle> {
    recipients
        .iter()
        .filter_map(|device| match encrypt_for_device(payload, &device.public_key, &context(&device.device_id)) {
            Ok(envelope) => serde_json::to_value(envelope).ok().map(|envelope| OutgoingBundle { device_id: device.device_id.clone(), envelope }),
            Err(e) => {
                eprintln!("Sign-in not sent to {}: {e}", device.device_id);
                None
            }
        })
        .collect()
}

fn move_blocking(app: &AppHandle, profile: i64, to: Option<i64>, without_sign_in: bool) -> Result<MoveResult, String> {
    let is_admin = app.state::<AppState>().session.lock().unwrap().current.as_ref().is_some_and(|c| matches!(c.user.role.as_str(), "admin" | "super_admin"));
    if !is_admin {
        return Err("Only an admin can move accounts.".into());
    }
    let api = client(app);
    let data = block(api.admin_data()).map_err(describe)?;
    let current = data.profiles.iter().find(|p| p.id == profile).ok_or("This profile no longer exists.")?;
    if let Some(agent) = to {
        if !data.users.iter().any(|u| u.id == agent) {
            return Err("That person no longer exists.".into());
        }
        if current.user_ids == [agent] {
            return Ok(MoveResult { signed_in: false, devices: 0, note: Some("It is already with this person.".into()) });
        }
    } else if current.user_ids.is_empty() {
        return Ok(MoveResult { signed_in: false, devices: 0, note: Some("It is already in Reserve Accounts.".into()) });
    }
    let mut payload = reachable_sign_in(app, &api, profile, &current.user_ids);
    // A super admin sends the saved login (and 2FA) along, so the agent's PC can sign in
    // again by itself if X ever signs it out.
    if let Some(p) = payload.as_mut() {
        if p.get("login").is_none_or(|l| l.is_null()) {
            if let Ok(login) = crate::logins::source_login(app, "x", profile) {
                p["login"] = serde_json::to_value(login).unwrap_or_default();
            }
        }
    }
    // No live sign-in here, but a saved login: send that, so the agent's PC signs in to X
    // by itself (with the 2FA code). The login is kept in the central record whatever moves.
    let mut login_only = false;
    if payload.is_none() {
        if let Ok(login) = crate::logins::source_login(app, "x", profile) {
            payload = Some(serde_json::json!({ "cookies": [], "login": login }));
            login_only = true;
        }
    }
    if payload.is_none() && !without_sign_in {
        return Err("NO_SIGN_IN".into());
    }
    // 1. The reserve copy first: whatever happens next, the sign-in is kept. A login alone
    // never replaces a reserve copy that has the sign-in itself.
    if let Some(payload) = payload.as_ref().filter(|_| !login_only) {
        let keys = block(api.reserve_keys(profile)).map_err(describe)?;
        let bundles = encrypt_all(payload, &keys, |device| Context::x(RESERVE_OWNER, profile, device));
        if bundles.is_empty() {
            return Err("No admin PC could keep the sign-in; nothing was moved.".into());
        }
        for batch in bundles.chunks(MAX_BUNDLES_PER_REQUEST) {
            block(api.save_reserve_bundles(profile, batch)).map_err(describe)?;
        }
    }
    // 2. Reassign: the previous agent loses it now.
    block(api.admin_action(&artika_api::AdminAction::Assign { profile_id: profile, user_ids: to.into_iter().collect() })).map_err(describe)?;
    // 3. This PC keeps a working copy under the new owner, so "Send" works from here later.
    let holder = to.unwrap_or(RESERVE_OWNER);
    if let Some(payload) = &payload {
        if let Ok(x) = serde_json::from_value::<XPayload>(payload.clone()) {
            if let Err(e) = install_x(app, &profile_key("x", holder, profile), x) {
                eprintln!("reserve: local copy not installed: {e}");
            }
        }
    }
    let signed_in = payload.is_some();
    let (Some(agent), Some(payload)) = (to, payload) else {
        return Ok(MoveResult { signed_in, devices: 0, note: login_only.then(|| "Moved. Its saved login stays with it.".to_string()) });
    };
    // 4. Deliver to the agent (and their managers and admins).
    let recipients = block(api.session_keys(agent, profile)).map_err(|e| format!("Moved, but the sign-in was not sent yet: {}. It is kept in Reserve; use Send on their page.", describe(e)))?;
    let bundles = encrypt_all(&payload, &recipients, |device| Context::x(agent, profile, device));
    let mut devices = 0;
    for batch in bundles.chunks(MAX_BUNDLES_PER_REQUEST) {
        devices += block(api.save_session_bundles(agent, profile, batch)).map_err(|e| format!("Moved, but the sign-in was not sent yet: {}. It is kept in Reserve; use Send on their page.", describe(e)))?;
    }
    let note = (devices == 0).then(|| "Moved. They have not signed in to ARTIKA on a PC yet; use Send on their page once they have.".to_string());
    Ok(MoveResult { signed_in: true, devices, note })
}

/// Moves X profile `profile` to agent `to`, or to Reserve Accounts (`to` = None), taking
/// its sign-in along. Fails with "NO_SIGN_IN" when this PC can't reach a sign-in for it
/// (call again with `without_sign_in` to move it anyway).
#[tauri::command]
pub async fn move_profile(app: AppHandle, profile: i64, to: Option<i64>, without_sign_in: Option<bool>) -> Result<MoveResult, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || drop(tx.send(move_blocking(&app, profile, to, without_sign_in.unwrap_or(false)))));
    rx.await.map_err(|_| "The move stopped.".to_string())?
}
