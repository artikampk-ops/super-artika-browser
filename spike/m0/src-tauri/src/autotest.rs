//! Automatic M0 run (M0_AUTOTEST=1). Drives the app like a tester would, without any
//! sign-in: opens X and Discord in isolated profiles, checks what loads, exercises the
//! account guard, profile isolation and the live-page budget, measures memory, and writes
//! m0-report.json (+ .md) to the app data folder (and to M0_REPORT if set).
//! M0_AUTOTEST_EXIT=1 quits the app when done.

use crate::{data_dir, live_pages, memory, open_profile_now, suspend_all_now, Spike, EVENTS};
use serde_json::{json, Value};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};
use tauri::webview::Cookie;
use tauri::{AppHandle, Manager};
use url::Url;

pub fn enabled() -> bool {
    std::env::var("M0_AUTOTEST").as_deref() == Ok("1")
}

const PROBE_JS: &str = r#"(() => {
  const text = document.body ? document.body.innerText : '';
  const q = s => !!document.querySelector(s);
  return {
    url: location.href, title: document.title, ready: document.readyState, ua: navigator.userAgent,
    injected: !!window.__artikaM0,
    xLogin: q('input[autocomplete="username"],input[name="text"],a[href="/login"],a[href="/i/flow/login"],[data-testid="loginButton"],[data-testid="login"]'),
    xHome: q('[data-testid="primaryColumn"],[data-testid="SideNav_AccountSwitcher_Button"]'),
    discordLogin: q('input[name="email"],input[name="password"],[class*="qrCode"]'),
    unsupported: /unsupported browser|browser (is )?(not|no longer) supported|isn.t supported|update your browser|upgrade your browser|switch to a supported browser/i.test(text),
    textSample: text.replace(/\s+/g, ' ').slice(0, 300)
  };
})()"#;

fn label_of(app: &AppHandle, key: &str) -> Option<String> {
    live_pages(app).into_iter().find(|(k, _)| k == key).map(|(_, l)| l)
}

fn parse_eval(raw: &str) -> Value {
    let mut value: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
    if let Value::String(inner) = &value {
        if let Ok(v) = serde_json::from_str(inner) {
            value = v;
        }
    }
    value
}

fn eval_json(app: &AppHandle, key: &str, js: &str) -> Option<Value> {
    let webview = app.get_webview(&label_of(app, key)?)?;
    let (tx, rx) = mpsc::channel::<String>();
    let tx = Mutex::new(Some(tx));
    webview
        .eval_with_callback(js, move |raw| {
            if let Some(tx) = tx.lock().unwrap().take() {
                let _ = tx.send(raw);
            }
        })
        .ok()?;
    rx.recv_timeout(Duration::from_secs(5)).ok().map(|raw| parse_eval(&raw))
}

fn flag(v: &Value, name: &str) -> bool {
    v.get(name).and_then(Value::as_bool).unwrap_or(false)
}

/// Polls the page until `done` says it rendered, or `timeout` passes. Returns (seconds, last probe).
fn wait_page(app: &AppHandle, key: &str, timeout: Duration, done: impl Fn(&Value) -> bool) -> (f64, Value) {
    let started = Instant::now();
    let mut last = Value::Null;
    while started.elapsed() < timeout {
        std::thread::sleep(Duration::from_millis(1500));
        if let Some(v) = eval_json(app, key, PROBE_JS) {
            last = v;
            if done(&last) {
                break;
            }
        }
    }
    (started.elapsed().as_secs_f64(), last)
}

fn x_rendered(v: &Value) -> bool {
    flag(v, "xLogin") || flag(v, "xHome") || flag(v, "unsupported")
}
fn discord_rendered(v: &Value) -> bool {
    flag(v, "discordLogin") || flag(v, "unsupported")
}

fn mem(app: &AppHandle) -> Value {
    let state = app.state::<Spike>();
    let sample = memory::sample(&mut state.sys.lock().unwrap());
    serde_json::to_value(sample).unwrap_or(Value::Null)
}

struct Report {
    steps: Vec<Value>,
    memory: Vec<Value>,
}

impl Report {
    fn step(&mut self, name: &str, ok: bool, detail: Value) {
        eprintln!("[m0-autotest] {} {name}", if ok { "PASS" } else { "FAIL" });
        self.steps.push(json!({ "name": name, "ok": ok, "detail": detail }));
    }
    fn memory(&mut self, app: &AppHandle, label: &str, settle_secs: u64) {
        std::thread::sleep(Duration::from_secs(settle_secs));
        let sample = mem(app);
        eprintln!("[m0-autotest] memory {label}: {} MB", sample["total_rss_mb"]);
        self.memory.push(json!({ "when": label, "live": live_pages(app).into_iter().map(|(k, _)| k).collect::<Vec<_>>(), "sample": sample }));
    }
}

fn open_and_wait(app: &AppHandle, report: &mut Report, key: &str, discord: bool) -> Value {
    let started = Instant::now();
    if let Err(e) = open_profile_now(app, key) {
        report.step(&format!("open {key}"), false, json!({ "error": e }));
        return Value::Null;
    }
    let (secs, probe) = if discord {
        wait_page(app, key, Duration::from_secs(75), discord_rendered)
    } else {
        wait_page(app, key, Duration::from_secs(75), x_rendered)
    };
    let rendered = if discord { flag(&probe, "discordLogin") } else { flag(&probe, "xLogin") || flag(&probe, "xHome") };
    let ok = rendered && !flag(&probe, "unsupported") && flag(&probe, "injected");
    report.step(
        &format!("{key}: {} loads", if discord { "Discord login page" } else { "X login page" }),
        ok,
        json!({ "seconds_to_render": (secs * 10.0).round() / 10.0, "total_seconds": started.elapsed().as_secs(), "probe": probe }),
    );
    probe
}

fn cookie_names(app: &AppHandle, key: &str, site: &str) -> Vec<String> {
    label_of(app, key)
        .and_then(|l| app.get_webview(&l))
        .and_then(|w| w.cookies_for_url(Url::parse(site).unwrap()).ok())
        .map(|cookies| cookies.iter().map(|c| c.name().to_string()).collect())
        .unwrap_or_default()
}

pub fn run(app: AppHandle) {
    std::thread::spawn(move || {
        let started = Instant::now();
        let mut report = Report { steps: Vec::new(), memory: Vec::new() };
        let ua_mode = app.state::<Spike>().inner.lock().unwrap().ua_mode.clone();
        std::thread::sleep(Duration::from_secs(3));
        report.memory(&app, "shell only", 5);

        // 1. X in three separate profiles.
        let first = open_and_wait(&app, &mut report, "x-1", false);
        report.memory(&app, "1 X page", 10);
        open_and_wait(&app, &mut report, "x-2", false);
        open_and_wait(&app, &mut report, "x-3", false);
        report.memory(&app, "3 X pages", 15);

        // 2. Profile isolation: a cookie set in X 2 must not appear in X 3.
        let marker = format!("m0-{}", started.elapsed().as_millis());
        let set = label_of(&app, "x-2").and_then(|l| app.get_webview(&l)).map(|w| {
            let mut c = Cookie::new("artika_iso", marker.clone());
            c.set_domain(".x.com");
            c.set_path("/");
            c.set_secure(true);
            w.set_cookie(c).map_err(|e| e.to_string())
        });
        std::thread::sleep(Duration::from_secs(1));
        let in_x2 = cookie_names(&app, "x-2", "https://x.com/");
        let in_x3 = cookie_names(&app, "x-3", "https://x.com/");
        report.step(
            "profiles are isolated (cookie set in X 2 is absent from X 3)",
            in_x2.iter().any(|n| n == "artika_iso") && !in_x3.iter().any(|n| n == "artika_iso"),
            json!({ "set_cookie": format!("{set:?}"), "x2_cookie_names": in_x2, "x3_cookie_names": in_x3 }),
        );

        // 3. In-page request guard: an account change is refused, an ordinary request is not.
        eval_json(&app, "x-2", r#"(() => { window.__m0g = 'pending'; window.__m0ok = 'pending';
            fetch('https://x.com/i/api/1.1/account/settings.json', { method: 'POST', body: 'screen_name=m0test' })
              .then(() => window.__m0g = 'sent', e => window.__m0g = String(e));
            fetch('https://x.com/manifest.json').then(r => window.__m0ok = 'sent ' + r.status, e => window.__m0ok = String(e));
            return 1; })()"#);
        std::thread::sleep(Duration::from_secs(4));
        let guard = eval_json(&app, "x-2", "({ blocked: String(window.__m0g), allowed: String(window.__m0ok) })").unwrap_or(Value::Null);
        let blocked = guard["blocked"].as_str().unwrap_or("").contains("Blocked by ARTIKA");
        let allowed = !guard["allowed"].as_str().unwrap_or("Blocked").contains("Blocked by ARTIKA");
        report.step("in-page guard blocks an account change and allows normal requests", blocked && allowed, guard);

        // 4. Navigation guard: X's password page is refused and redirected.
        let before = EVENTS.lock().unwrap().len();
        if let Some(w) = label_of(&app, "x-2").and_then(|l| app.get_webview(&l)) {
            let _ = w.navigate(Url::parse("https://x.com/settings/password").unwrap());
        }
        std::thread::sleep(Duration::from_secs(6));
        let blocked_event = EVENTS.lock().unwrap()[before..]
            .iter()
            .any(|(kind, key, d)| kind == "blocked-navigation" && key.as_deref() == Some("x-2") && d["url"].as_str().unwrap_or("").contains("/settings/password"));
        let after = eval_json(&app, "x-2", PROBE_JS).unwrap_or(Value::Null);
        let left_page = !after["url"].as_str().unwrap_or("/settings/password").contains("/settings/password");
        report.step("navigation guard blocks x.com/settings/password", blocked_event && left_page, json!({ "event_seen": blocked_event, "url_after": after["url"] }));

        // 5. Discord, which also exercises the live-page budget (3): X 1 must be suspended.
        open_and_wait(&app, &mut report, "discord-1", true);
        let live: Vec<String> = live_pages(&app).into_iter().map(|(k, _)| k).collect();
        report.step(
            "live-page budget: opening a 4th page suspends the least recently used (X 1)",
            !live.contains(&"x-1".to_string()) && live.len() == 3,
            json!({ "live": live }),
        );
        report.memory(&app, "2 X + 1 Discord page (budget 3)", 15);

        // 6. A suspended profile comes back (and still has its storage folder).
        let reopened = open_and_wait(&app, &mut report, "x-1", false);
        let dirs: Vec<String> = ["x-1", "x-2", "x-3", "discord-1"]
            .iter()
            .filter(|k| data_dir(&app).join("profiles").join(k).is_dir())
            .map(|k| k.to_string())
            .collect();
        report.step("each profile has its own storage folder", dirs.len() == 4, json!({ "profiles_with_folder": dirs }));

        // 7. Suspending everything releases the memory.
        suspend_all_now(&app);
        report.memory(&app, "all pages suspended", 12);

        let passed = report.steps.iter().filter(|s| s["ok"] == true).count();
        let summary = json!({
            "app": "Super ARTIKA M0",
            "os": std::env::consts::OS,
            "engine": if cfg!(windows) { "WebView2" } else { "WebKitGTK" },
            "ua_mode": ua_mode,
            "user_agent_seen": first.get("ua").cloned().unwrap_or(Value::Null),
            "reopened_probe_url": reopened.get("url").cloned().unwrap_or(Value::Null),
            "passed": passed,
            "total": report.steps.len(),
            "seconds": started.elapsed().as_secs(),
            "steps": report.steps,
            "memory": report.memory,
            "events": EVENTS.lock().unwrap().iter().filter(|(k, _, _)| k != "memory").map(|(k, p, d)| json!({ "kind": k, "profile": p, "detail": d })).collect::<Vec<_>>(),
        });
        write_report(&app, &summary);
        eprintln!("[m0-autotest] done: {passed}/{} passed", summary["total"]);
        if std::env::var("M0_AUTOTEST_EXIT").as_deref() == Ok("1") {
            app.exit(0);
        }
    });
}

fn markdown(r: &Value) -> String {
    let mut md = format!(
        "## M0 automatic run: {} / {} ({} user agent)\n\n**{} of {} checks passed** in {} s.\n\nUser agent seen by the page: `{}`\n\n| Check | Result |\n|---|---|\n",
        r["os"], r["engine"], r["ua_mode"], r["passed"], r["total"], r["seconds"], r["user_agent_seen"].as_str().unwrap_or("?")
    );
    for s in r["steps"].as_array().into_iter().flatten() {
        let extra = s["detail"]["seconds_to_render"].as_f64().map(|t| format!(" ({t} s)")).unwrap_or_default();
        md.push_str(&format!("| {} | {}{} |\n", s["name"].as_str().unwrap_or(""), if s["ok"] == true { "✅" } else { "❌" }, extra));
    }
    md.push_str("\n| Memory (whole app process tree) | MB | processes |\n|---|---|---|\n");
    for m in r["memory"].as_array().into_iter().flatten() {
        md.push_str(&format!(
            "| {} | {:.0} | {} |\n",
            m["when"].as_str().unwrap_or(""),
            m["sample"]["total_rss_mb"].as_f64().unwrap_or(0.0),
            m["sample"]["processes"]
        ));
    }
    for s in r["steps"].as_array().into_iter().flatten().filter(|s| s["ok"] != true) {
        md.push_str(&format!("\n**{}** failed: `{}`\n", s["name"].as_str().unwrap_or(""), s["detail"].to_string().chars().take(600).collect::<String>()));
    }
    md
}

fn write_report(app: &AppHandle, report: &Value) {
    let json_text = serde_json::to_string_pretty(report).unwrap_or_default();
    let md = markdown(report);
    let dir = data_dir(app);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("m0-report.json"), &json_text);
    let _ = std::fs::write(dir.join("m0-report.md"), &md);
    if let Ok(path) = std::env::var("M0_REPORT") {
        let _ = std::fs::write(&path, &json_text);
        let _ = std::fs::write(format!("{path}.md"), &md);
    }
}
