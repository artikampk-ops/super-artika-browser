//! Contract test: runs the real ARTIKA server (a pinned copy of artika-control-plane
//! server/artika_admin.py in tests/server/, standard-library Python only) on loopback
//! with a temporary database, and drives the full device + sign-in flow through this crate.
//!
//! Needs Python 3. Without it the test is skipped, unless ARTIKA_CONTRACT_REQUIRED=1
//! (set in CI), in which case it fails.

use artika_api::{ApiError, Client, RegisterRequest};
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
    let deadline = Instant::now() + Duration::from_secs(20);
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
