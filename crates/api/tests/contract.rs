//! Contract test: runs the real ARTIKA server (a pinned copy of artika-control-plane
//! server/artika_admin.py in tests/server/, standard-library Python only) on loopback
//! with a temporary database, and drives the full device + sign-in flow through this crate.
//!
//! Needs Python 3. Without it the test is skipped, unless ARTIKA_CONTRACT_REQUIRED=1
//! (set in CI), in which case it fails.

use artika_api::{AdminAction, ApiError, Client, Follow, MemberFollows, OutgoingBundle, RegisterRequest, UserAction};
use artika_transfer::{encrypt_for_device, Context, DeviceKey, Envelope};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const ADMIN_USER: &str = "contract-admin";
const ADMIN_PASSWORD: &str = "contract-admin-password-1";
const APP_USER: &str = "contract-owner";
const APP_PASSWORD: &str = "contract-owner-password-1";

struct Server {
    child: Child,
    base: String,
    _dir: TempDir,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn python() -> Option<String> {
    let candidates = std::env::var("ARTIKA_PYTHON").map(|p| vec![p]).unwrap_or_else(|_| vec!["python3".into(), "python".into()]);
    candidates.into_iter().find(|cmd| {
        Command::new(cmd)
            .args(["-c", "import sys; sys.exit(0 if sys.version_info >= (3, 9) else 1)"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn start_server() -> Option<Server> {
    let Some(python) = python() else {
        if std::env::var("ARTIKA_CONTRACT_REQUIRED").as_deref() == Ok("1") {
            panic!("Python 3 is required for the contract test (ARTIKA_CONTRACT_REQUIRED=1)");
        }
        eprintln!("SKIPPED: Python 3 not found; set ARTIKA_PYTHON to run the contract test");
        return None;
    };
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/server/artika_admin.py");
    let dir = std::env::temp_dir().join(format!("artika-contract-{}-{}", std::process::id(), free_port()));
    std::fs::create_dir_all(&dir).unwrap();
    let port = free_port();
    let child = Command::new(python)
        .arg("-I")
        .arg(&script)
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        .env("ARTIKA_DB_PATH", dir.join("artika.db"))
        .env("ARTIKA_REQUIRE_DEVICE_APPROVAL", "1")
        .env("ARTIKA_DISABLE_TOKEN_ADMIN", "1")
        .env("ARTIKA_USE_BUNDLED_RELEASE", "0")
        .env("ARTIKA_ADMIN_USER", ADMIN_USER)
        .env("ARTIKA_ADMIN_PASSWORD", ADMIN_PASSWORD)
        .env("ARTIKA_FIRST_USER", APP_USER)
        .env("ARTIKA_FIRST_PASSWORD", APP_PASSWORD)
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start the ARTIKA server");
    Some(Server { child, base: format!("http://127.0.0.1:{port}"), _dir: TempDir(dir) })
}

async fn wait_ready(client: &Client) {
    // Three servers start at once (one per test); Windows runners can be slow.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match client.health().await {
            Ok(health) if health.ok => return,
            _ if Instant::now() > deadline => panic!("ARTIKA server did not start"),
            _ => tokio::time::sleep(Duration::from_millis(150)).await,
        }
    }
}

/// The web admin panel: sign in, then enable the device and bind the user to it.
async fn approve(base: &str, device_id: &str, username: &str) {
    let http = reqwest::Client::new();
    let response = http
        .post(format!("{base}/api/admin/login"))
        .json(&serde_json::json!({ "username": ADMIN_USER, "password": ADMIN_PASSWORD }))
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success(), "admin login: {}", response.status());
    let cookie = response
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with("artika_admin_session="))
        .and_then(|v| v.split(';').next())
        .expect("admin session cookie")
        .to_string();
    for body in [
        serde_json::json!({ "action": "device-enable", "device_id": device_id }),
        serde_json::json!({ "action": "bind-device", "device_id": device_id, "username": username }),
    ] {
        let response = http.post(format!("{base}/api/admin/action")).header("Cookie", &cookie).json(&body).send().await.unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        assert!(status.is_success(), "{body}: {status} {text}");
    }
}

fn register_request(token: &str) -> RegisterRequest {
    RegisterRequest {
        token: token.into(),
        name: "contract-pc".into(),
        hostname: "contract-pc".into(),
        platform: format!("Super ARTIKA test {}", std::env::consts::OS),
        version: "0.1.0".into(),
        recovery: false,
    }
}

#[tokio::test]
async fn device_approval_sign_in_workspace_and_logout() {
    let Some(server) = start_server() else { return };
    let mut client = Client::new(&server.base).unwrap();
    wait_ready(&client).await;

    // 1. A new device registers and gets an id + token, but is disabled until approved.
    let registration = client.register(&register_request("")).await.unwrap();
    assert!(registration.id.starts_with("artika-"), "{}", registration.id);
    assert!(!registration.token.is_empty());
    let err = client.login(APP_USER, APP_PASSWORD).await.unwrap_err();
    assert!(matches!(err, ApiError::Unauthorized { .. }), "unapproved device must not sign in: {err:?}");

    // 2. Re-registering with the saved token keeps the same identity.
    let again = client.register(&register_request(&registration.token)).await.unwrap();
    assert_eq!(again.id, registration.id);
    assert_eq!(again.token, registration.token);

    // 3. The admin approves the device and binds the user.
    approve(&server.base, &registration.id, APP_USER).await;

    // 4. Wrong password fails; right password signs in.
    assert!(matches!(client.login(APP_USER, "wrong-password-123").await, Err(ApiError::Unauthorized { .. })));
    let login = client.login(APP_USER, APP_PASSWORD).await.unwrap();
    assert_eq!(login.user.username, APP_USER);
    assert_eq!(login.user.role, "super_admin");
    assert!(!login.token.is_empty());

    // 5. Workspace of the signed-in user.
    let workspace = client.workspace(None).await.unwrap();
    assert_eq!(workspace.user_id, login.user.id);
    assert_eq!(workspace.actor_role, "super_admin");
    assert!(!workspace.maintenance);
    assert!(workspace.profiles.is_empty());

    // 6. Session-transfer key registration; no bundle yet for an unknown profile.
    let pem = "-----BEGIN PUBLIC KEY-----\nMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEcontracttestkeyonlyplaceholderAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\n-----END PUBLIC KEY-----\n";
    client.register_session_key(pem).await.unwrap();
    let bundle = client.session_bundle(999_999, None).await;
    assert!(bundle.as_ref().map(|b| b.envelope.is_none()).unwrap_or(true), "{bundle:?}");

    // 7. Logout revokes the session.
    client.logout().await.unwrap();
    assert!(matches!(client.workspace(None).await, Err(ApiError::NotSignedIn)));
    let mut stale = client.clone();
    stale.set_session_token(Some(login.token.clone()));
    let err = stale.workspace(None).await.unwrap_err();
    assert!(err.ends_session(), "revoked session must be rejected: {err:?}");

    // 8. A device token the server never issued cannot sign in.
    let mut stranger = Client::new(&server.base).unwrap();
    stranger.set_device_token(Some("not-a-real-device-token".into()));
    assert!(matches!(stranger.login(APP_USER, APP_PASSWORD).await, Err(ApiError::Unauthorized { .. })));
}

/// What the admin and team screens do: users, profiles, assignments, Discord accounts,
/// another user's workspace, and the hierarchy rules the server enforces.
#[tokio::test]
async fn team_and_admin_actions() {
    let Some(server) = start_server() else { return };
    let mut admin = Client::new(&server.base).unwrap();
    wait_ready(&admin).await;
    let device = admin.register(&register_request("")).await.unwrap();
    approve(&server.base, &device.id, APP_USER).await;
    let owner = admin.login(APP_USER, APP_PASSWORD).await.unwrap().user;

    // Create a team lead under the owner and an employee under the team lead.
    let lead_id = admin
        .user_action(&UserAction::CreateUser { username: "contract-lead".into(), employee_name: "Lead One".into(), password: "lead-password-1".into(), role: "team_lead".into(), parent_id: Some(owner.id), phone: None })
        .await
        .unwrap()
        .id
        .expect("new user id");
    let employee_id = admin
        .user_action(&UserAction::CreateUser { username: "contract-employee".into(), employee_name: "Emp One".into(), password: "employee-password-1".into(), role: "employee".into(), parent_id: Some(lead_id), phone: None })
        .await
        .unwrap()
        .id
        .unwrap();

    // The server's rules come back as plain messages.
    let err = admin
        .user_action(&UserAction::CreateUser { username: "x".into(), employee_name: String::new(), password: "short".into(), role: "employee".into(), parent_id: None, phone: None })
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::Rejected { ref message } if message.contains("Username")), "{err:?}");
    let err = admin
        .user_action(&UserAction::CreateUser { username: "contract-bad-parent".into(), employee_name: String::new(), password: "password-1234".into(), role: "assistant_team_lead".into(), parent_id: Some(owner.id), phone: None })
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::Rejected { .. }) && !err.ends_session(), "{err:?}");

    let users = admin.users().await.unwrap();
    let employee = users.iter().find(|u| u.id == employee_id).expect("employee listed");
    assert_eq!(employee.parent_id, Some(lead_id));
    assert_eq!(employee.employee_name.as_deref(), Some("Emp One"));
    assert!(!employee.maintenance);

    // Profiles: create assigned to the employee, rename, re-assign, and a Discord account.
    let profile_id = admin.admin_action(&AdminAction::Profile { id: None, name: "Contract X".into(), user_ids: vec![employee_id] }).await.unwrap().id.unwrap();
    admin.admin_action(&AdminAction::Profile { id: Some(profile_id), name: "Contract X renamed".into(), user_ids: vec![] }).await.unwrap();
    admin.admin_action(&AdminAction::Assign { profile_id, user_ids: vec![employee_id, lead_id] }).await.unwrap();
    let discord_id = admin.admin_action(&AdminAction::DiscordAccount { user_id: employee_id, id: None, name: "Contract Discord".into() }).await.unwrap().id.unwrap();
    admin.admin_action(&AdminAction::DiscordAccount { user_id: employee_id, id: Some(discord_id), name: "Contract Discord 2".into() }).await.unwrap();

    let data = admin.admin_data().await.unwrap();
    let profile = data.profiles.iter().find(|p| p.id == profile_id).unwrap();
    assert_eq!(profile.name, "Contract X renamed");
    assert_eq!(profile.user_ids, vec![lead_id, employee_id]);
    assert!(data.discord_accounts.iter().any(|a| a.id == discord_id && a.name == "Contract Discord 2" && a.user_id == employee_id));
    assert!(data.users.iter().any(|u| u.id == lead_id && u.role == "team_lead"));

    // Another user's workspace, as their admin.
    let workspace = admin.workspace(Some(employee_id)).await.unwrap();
    assert_eq!(workspace.user_id, employee_id);
    assert_eq!(workspace.actor_role, "super_admin");
    assert_eq!(workspace.profiles.iter().map(|p| p.id).collect::<Vec<_>>(), vec![profile_id]);
    assert_eq!(workspace.discord_accounts.len(), 1);

    // Update, lock, reset password.
    admin
        .user_action(&UserAction::UpdateUser { user_id: employee_id, username: "contract-employee".into(), employee_name: "Emp Renamed".into(), role: "employee".into(), parent_id: Some(lead_id), phone: None })
        .await
        .unwrap();
    admin.user_action(&UserAction::Maintenance { user_id: employee_id, locked: true }).await.unwrap();
    admin.user_action(&UserAction::ResetPassword { user_id: employee_id, password: "employee-password-2".into(), current_password: None }).await.unwrap();
    let employee = admin.users().await.unwrap().into_iter().find(|u| u.id == employee_id).unwrap();
    assert!(employee.maintenance);
    assert_eq!(employee.employee_name.as_deref(), Some("Emp Renamed"));
    admin.user_action(&UserAction::Maintenance { user_id: employee_id, locked: false }).await.unwrap();

    // The team lead sees only their own team, and is not an admin.
    approve(&server.base, &device.id, "contract-lead").await;
    let mut lead = Client::new(&server.base).unwrap();
    lead.set_device_token(Some(device.token.clone()));
    lead.login("contract-lead", "lead-password-1").await.unwrap();
    let mut team: Vec<i64> = lead.users().await.unwrap().iter().map(|u| u.id).collect();
    team.sort();
    assert_eq!(team, vec![lead_id, employee_id]);
    assert!(matches!(lead.admin_data().await, Err(ApiError::Forbidden { .. })));
    assert!(matches!(lead.admin_action(&AdminAction::DeleteProfile { id: profile_id }).await, Err(ApiError::Forbidden { .. })));
    assert_eq!(lead.workspace(Some(employee_id)).await.unwrap().profiles.len(), 1);
    assert!(matches!(lead.workspace(Some(owner.id)).await, Err(ApiError::Forbidden { .. })));
    let err = lead
        .user_action(&UserAction::CreateUser { username: "contract-tl2".into(), employee_name: String::new(), password: "password-1234".into(), role: "team_lead".into(), parent_id: Some(lead_id), phone: None })
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::Rejected { .. }), "a team lead cannot create a team lead: {err:?}");

    // Following counter: the lead follows from a profile of their team; a repeat and a
    // profile outside it are not counted. The lead and the admin both see it.
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let follow = |target: &str, profile_id: i64| Follow { profile_id, target: target.into(), at };
    assert_eq!(lead.record_follows(&[follow("12345", profile_id), follow("12345", profile_id), follow("777", profile_id + 1000)]).await.unwrap(), 1);
    let counts = lead.follow_counts(300).await.unwrap();
    assert_eq!((counts.total, counts.today), (1, 1));
    assert_eq!(counts.members, vec![MemberFollows { user_id: lead_id, total: 1, today: 1 }]);
    assert_eq!(counts.days.iter().map(|d| d.count).sum::<i64>(), 1);
    assert_eq!(admin.follow_counts(-300).await.unwrap().today, 1);
    // The day's report: the lead, the ID the follow came from, and the work day it is filed under.
    let report = lead.follow_report(&counts.days[0].day, 300).await.unwrap();
    assert_eq!(report.total, 1);
    let row = report.members.iter().find(|m| m.user_id == lead_id).expect("lead in the report");
    assert_eq!((row.username.as_str(), row.team_lead_id, row.total), ("contract-lead", Some(lead_id), 1));
    assert_eq!(row.profiles.iter().map(|p| (p.profile_id, p.count)).collect::<Vec<_>>(), vec![(Some(profile_id), 1)]);
    assert!(matches!(lead.follow_report("not-a-date", 300).await, Err(ApiError::Rejected { .. })));

    // Clean-up actions.
    admin.admin_action(&AdminAction::DeleteDiscordAccount { user_id: employee_id, id: discord_id }).await.unwrap();
    admin.admin_action(&AdminAction::DeleteProfile { id: profile_id }).await.unwrap();
    admin.user_action(&UserAction::DeleteUser { user_id: employee_id }).await.unwrap();
    let data = admin.admin_data().await.unwrap();
    assert!(data.profiles.is_empty() && data.discord_accounts.is_empty());
    assert!(!data.users.iter().any(|u| u.id == employee_id));
}

/// Session transfer as the app does it: register this device's key, list recipients,
/// send an encrypted X and Discord session, and receive and decrypt them again.
#[tokio::test]
async fn session_transfer_round_trip() {
    let Some(server) = start_server() else { return };
    let mut admin = Client::new(&server.base).unwrap();
    wait_ready(&admin).await;
    let device = admin.register(&register_request("")).await.unwrap();
    approve(&server.base, &device.id, APP_USER).await;
    let owner = admin.login(APP_USER, APP_PASSWORD).await.unwrap().user;
    let lead = admin
        .user_action(&UserAction::CreateUser { username: "transfer-lead".into(), employee_name: "Lead".into(), password: "lead-password-1".into(), role: "team_lead".into(), parent_id: Some(owner.id), phone: None })
        .await
        .unwrap()
        .id
        .unwrap();
    let profile = admin.admin_action(&AdminAction::Profile { id: None, name: "Transfer X".into(), user_ids: vec![lead] }).await.unwrap().id.unwrap();

    // Without a registered key this device is not a recipient.
    assert!(admin.session_keys(lead, profile).await.unwrap().iter().all(|d| d.device_id != device.id));
    let key = DeviceKey::generate().unwrap();
    let pem = key.public_pem().unwrap();
    admin.register_session_key(&pem).await.unwrap();

    // X: the admin's device is a recipient for the team lead's profile (as their manager).
    let recipients = admin.session_keys(lead, profile).await.unwrap();
    let me = recipients.iter().find(|d| d.device_id == device.id).expect("this device is a recipient");
    let payload = serde_json::json!({ "cookies": [{ "name": "auth_token", "value": "secret-token", "domain": ".x.com", "path": "/", "secure": true, "httpOnly": true }], "created_at": 1 });
    let envelope = encrypt_for_device(&payload, &me.public_key, &Context::x(lead, profile, &device.id)).unwrap();
    let sent = admin.save_session_bundles(lead, profile, &[OutgoingBundle { device_id: device.id.clone(), envelope: serde_json::to_value(&envelope).unwrap() }]).await.unwrap();
    assert_eq!(sent, 1);
    let bundle = admin.session_bundle(profile, Some(lead)).await.unwrap();
    assert_eq!(bundle.device_id.as_deref(), Some(device.id.as_str()));
    assert!(bundle.updated_at.unwrap() > 0);
    let received: Envelope = serde_json::from_value(bundle.envelope.unwrap()).unwrap();
    let opened: serde_json::Value = key.decrypt(&received, &Context::x(lead, profile, &device.id)).unwrap();
    assert_eq!(opened["cookies"][0]["value"], "secret-token");
    // Bound to its profile: another context does not open it.
    assert!(key.decrypt::<serde_json::Value>(&received, &Context::x(lead, profile + 1, &device.id)).is_err());

    // Discord, default account (0).
    let recipients = admin.discord_session_keys(lead, 0).await.unwrap();
    let me = recipients.iter().find(|d| d.device_id == device.id).expect("Discord recipient");
    let payload = serde_json::json!({ "type": "discord-profile-v2", "token": "\"a-discord-token-of-enough-length\"", "cookies": [] });
    let envelope = encrypt_for_device(&payload, &me.public_key, &Context::discord(lead, 0, &device.id)).unwrap();
    let sent = admin.save_discord_session_bundles(lead, 0, &[OutgoingBundle { device_id: device.id.clone(), envelope: serde_json::to_value(&envelope).unwrap() }]).await.unwrap();
    assert_eq!(sent, 1);
    let bundle = admin.discord_session_bundle(lead, 0).await.unwrap();
    let received: Envelope = serde_json::from_value(bundle.envelope.unwrap()).unwrap();
    let opened: serde_json::Value = key.decrypt(&received, &Context::discord(lead, 0, &device.id)).unwrap();
    assert_eq!(opened["type"], "discord-profile-v2");

    // Reserve Accounts: the sign-in kept for admin PCs (owner 0) while nobody has the profile.
    let keys = admin.reserve_keys(profile).await.unwrap();
    let me = keys.iter().find(|d| d.device_id == device.id).expect("an admin device keeps reserve sign-ins");
    let payload = serde_json::json!({ "cookies": [{ "name": "auth_token", "value": "reserve-token", "domain": ".x.com", "path": "/", "secure": true, "httpOnly": true }], "created_at": 2 });
    let envelope = encrypt_for_device(&payload, &me.public_key, &Context::x(0, profile, &device.id)).unwrap();
    assert_eq!(admin.save_reserve_bundles(profile, &[OutgoingBundle { device_id: device.id.clone(), envelope: serde_json::to_value(&envelope).unwrap() }]).await.unwrap(), 1);
    admin.admin_action(&AdminAction::Assign { profile_id: profile, user_ids: vec![] }).await.unwrap();
    let kept = admin.reserve_bundle(profile).await.unwrap();
    let kept: Envelope = serde_json::from_value(kept.envelope.expect("the reserve copy")).unwrap();
    let opened: serde_json::Value = key.decrypt(&kept, &Context::x(0, profile, &device.id)).unwrap();
    assert_eq!(opened["cookies"][0]["value"], "reserve-token");
    // Assigned again and delivered: the reserve copy is retired.
    admin.admin_action(&AdminAction::Assign { profile_id: profile, user_ids: vec![lead] }).await.unwrap();
    let me = admin.session_keys(lead, profile).await.unwrap().into_iter().find(|d| d.device_id == device.id).unwrap();
    let envelope = encrypt_for_device(&opened, &me.public_key, &Context::x(lead, profile, &device.id)).unwrap();
    admin.save_session_bundles(lead, profile, &[OutgoingBundle { device_id: device.id.clone(), envelope: serde_json::to_value(&envelope).unwrap() }]).await.unwrap();
    assert!(admin.reserve_bundle(profile).await.unwrap().envelope.is_none());

    // Central account records: the login is kept encrypted on the server; the listing
    // only flags it; revealing it and moving the profile are recorded in its history.
    admin.save_account(profile, &serde_json::json!({ "x_username": "@transfer_x", "x_password": "x-pass-1", "totp_secret": "gezd gnbv gy3t qojq", "status": "Needs login" })).await.unwrap();
    assert!(matches!(admin.save_account(profile, &serde_json::json!({ "totp_secret": "123" })).await, Err(ApiError::Rejected { .. })));
    let view = admin.accounts().await.unwrap();
    assert!(view.can_edit);
    let record = view.accounts.iter().find(|a| a.profile_id == profile).expect("the profile's record");
    assert_eq!((record.x_username.as_str(), record.has_x_password, record.has_2fa, record.status.as_str(), record.kind.as_str()), ("transfer_x", true, true, "Needs login", "Active"));
    let secrets = admin.reveal_account(profile, "view").await.unwrap();
    assert_eq!((secrets.x_password.as_str(), secrets.totp_secret.as_str()), ("x-pass-1", "GEZDGNBVGY3TQOJQ"));
    let history = admin.account_history(profile).await.unwrap();
    assert!(history.iter().any(|e| e.action == "reserve") && history.iter().any(|e| e.action == "login") && history.iter().any(|e| e.action == "secrets"));
}
