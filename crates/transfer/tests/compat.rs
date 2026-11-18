//! Compatibility with ARTIKA 1.3.14's session-transfer.js, in both directions.
//! fixtures/node-envelopes.json was produced by 1.3.14's own encryptForDevice.
//! fixtures/node-decrypt.cjs is 1.3.14's decryptFromDevice; it needs Node, and the
//! Rust → Node tests are skipped without it unless ARTIKA_CONTRACT_REQUIRED=1.

use artika_transfer::{encrypt_for_device, Context, DeviceKey, Envelope, TransferError};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Command;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn node_fixture() -> Value {
    serde_json::from_str(&std::fs::read_to_string(fixtures().join("node-envelopes.json")).unwrap()).unwrap()
}

fn envelope(v: &Value) -> Envelope {
    serde_json::from_value(v["envelope"].clone()).unwrap()
}

#[test]
fn decrypts_x_and_discord_bundles_made_by_1_3_14() {
    let f = node_fixture();
    let key = DeviceKey::from_private_pem(f["privateKeyPem"].as_str().unwrap()).unwrap();

    let x: Value = key.decrypt(&envelope(&f["x"]), &Context::x(42, 7, "artika-0badc0de")).unwrap();
    assert_eq!(x, f["x"]["payload"]);
    assert_eq!(x["cookies"][0]["name"], "auth_token");

    let discord: Value = key.decrypt(&envelope(&f["discord"]), &Context::discord(42, 3, "artika-0badc0de")).unwrap();
    assert_eq!(discord, f["discord"]["payload"]);
    assert_eq!(discord["type"], "discord-profile-v2");
}

#[test]
fn rejects_wrong_context_and_tampering() {
    let f = node_fixture();
    let key = DeviceKey::from_private_pem(f["privateKeyPem"].as_str().unwrap()).unwrap();
    let x = envelope(&f["x"]);
    for wrong in [
        Context::x(43, 7, "artika-0badc0de"),
        Context::x(42, 8, "artika-0badc0de"),
        Context::x(42, 7, "artika-deadbeef"),
        Context::discord(42, 7, "artika-0badc0de"),
    ] {
        assert!(matches!(key.decrypt_bytes(&x, &wrong), Err(TransferError::Rejected)), "{wrong:?}");
    }
    let mut tampered = x.clone();
    let mut bytes = base64_decode(&tampered.ciphertext);
    bytes[0] ^= 1;
    tampered.ciphertext = base64_encode(&bytes);
    assert!(matches!(key.decrypt_bytes(&tampered, &Context::x(42, 7, "artika-0badc0de")), Err(TransferError::Rejected)));
    let mut future = x;
    future.version = 2;
    assert!(matches!(key.decrypt_bytes(&future, &Context::x(42, 7, "artika-0badc0de")), Err(TransferError::UnsupportedVersion)));
}

#[test]
fn round_trip_with_a_new_device_key() {
    let key = DeviceKey::generate().unwrap();
    let public = key.public_pem().unwrap();
    assert!(public.starts_with("-----BEGIN PUBLIC KEY-----"), "server accepts only SPKI PEM");
    assert!(key.private_pem().unwrap().starts_with("-----BEGIN PRIVATE KEY-----"));
    let payload = json!({ "cookies": [{ "name": "auth_token", "value": "v" }], "created_at": 1 });
    let ctx = Context::x(1, 2, "artika-12345678");
    let sealed = encrypt_for_device(&payload, &public, &ctx).unwrap();
    let opened: Value = key.decrypt(&sealed, &ctx).unwrap();
    assert_eq!(opened, payload);
    let reloaded = DeviceKey::from_private_pem(&key.private_pem().unwrap()).unwrap();
    assert_eq!(reloaded.decrypt::<Value>(&sealed, &ctx).unwrap(), payload);
}

fn node_available() -> bool {
    let ok = Command::new("node").arg("--version").output().map(|o| o.status.success()).unwrap_or(false);
    if !ok && std::env::var("ARTIKA_CONTRACT_REQUIRED").as_deref() == Ok("1") {
        panic!("Node is required for the 1.3.14 compatibility test (ARTIKA_CONTRACT_REQUIRED=1)");
    }
    if !ok {
        eprintln!("SKIPPED: node not found");
    }
    ok
}

fn node_decrypt(private_pem: &str, envelope: &Envelope, context: Value) -> Value {
    let path = std::env::temp_dir().join(format!("artika-transfer-{}-{}.json", std::process::id(), rand_suffix()));
    std::fs::write(&path, serde_json::to_vec(&json!({ "privateKeyPem": private_pem, "envelope": envelope, "context": context })).unwrap()).unwrap();
    let output = Command::new("node").arg(fixtures().join("node-decrypt.cjs")).arg(&path).output().unwrap();
    let _ = std::fs::remove_file(&path);
    assert!(output.status.success(), "node: {}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn bundles_made_here_open_in_1_3_14() {
    if !node_available() {
        return;
    }
    let f = node_fixture();
    let private = f["privateKeyPem"].as_str().unwrap();
    let public = f["publicKeyPem"].as_str().unwrap();

    let x_payload = json!({ "cookies": [{ "name": "auth_token", "value": "from-rust" }], "created_at": 2 });
    let sealed = encrypt_for_device(&x_payload, public, &Context::x(42, 7, "artika-0badc0de")).unwrap();
    assert_eq!(node_decrypt(private, &sealed, json!({ "userId": 42, "profileId": 7, "deviceId": "artika-0badc0de" })), x_payload);

    let d_payload = json!({ "type": "discord-profile-v2", "token": "t", "cookies": [], "created_at": 3 });
    let sealed = encrypt_for_device(&d_payload, public, &Context::discord(42, 3, "artika-0badc0de")).unwrap();
    assert_eq!(
        node_decrypt(private, &sealed, json!({ "userId": 42, "profileId": "discord-profile-v2:3", "deviceId": "artika-0badc0de" })),
        d_payload
    );

    // A key generated here works in Node too (PKCS#8 / SPKI PEM interop).
    let key = DeviceKey::generate().unwrap();
    let sealed = encrypt_for_device(&x_payload, &key.public_pem().unwrap(), &Context::x(5, 6, "artika-aaaaaaaa")).unwrap();
    assert_eq!(node_decrypt(&key.private_pem().unwrap(), &sealed, json!({ "userId": 5, "profileId": 6, "deviceId": "artika-aaaaaaaa" })), x_payload);
}

fn rand_suffix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64
}

fn base64_decode(s: &str) -> Vec<u8> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.decode(s).unwrap()
}
fn base64_encode(b: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(b)
}
