//! Session-transfer envelopes, compatible with ARTIKA 1.3.14
//! (`desktop/src/main/session-transfer.js`: `encryptForDevice` / `decryptFromDevice`).
//!
//! An admin encrypts a profile's cookies (and for Discord, its token) separately for every
//! recipient device. The server only stores and relays the ciphertext.
//!
//! - content: AES-256-GCM, random 32-byte key, 12-byte nonce, payload = JSON text
//! - associated data: `artika-session-v1:<userId>:<profile>:<deviceId>`
//!   where `<profile>` is the X profile id, or `discord-profile-v2:<id>` for Discord
//! - content key: RSA-OAEP with SHA-256 (and MGF1-SHA-256) to the device's RSA-3072 key
//! - envelope JSON: `{version: 1, nonce, tag, encryptedKey, ciphertext}`, standard base64

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use rand::rngs::OsRng;
use rand::RngCore;
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey, LineEnding};
use rsa::{Oaep, RsaPrivateKey, RsaPublicKey};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::Sha256;

pub const KEY_BITS: usize = 3072;
pub const DISCORD_CONTEXT: &str = "discord-profile-v2";
const TAG_LEN: usize = 16;
const NONCE_LEN: usize = 12;

#[derive(Debug, thiserror::Error)]
pub enum TransferError {
    #[error("unsupported session bundle")]
    UnsupportedVersion,
    #[error("session bundle is malformed: {0}")]
    Malformed(String),
    #[error("session bundle was not made for this device, user and profile, or was altered")]
    Rejected,
    #[error("invalid key: {0}")]
    Key(String),
}

pub type Result<T> = std::result::Result<T, TransferError>;

/// Who and what an envelope is bound to. Decryption fails if any part differs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context {
    pub user_id: i64,
    pub profile: String,
    pub device_id: String,
}

impl Context {
    /// An X profile's session.
    pub fn x(user_id: i64, profile_id: i64, device_id: impl Into<String>) -> Self {
        Self { user_id, profile: profile_id.to_string(), device_id: device_id.into() }
    }
    /// A Discord account's session (`profile_id` 0 is the user's default Discord account).
    pub fn discord(user_id: i64, profile_id: i64, device_id: impl Into<String>) -> Self {
        Self { user_id, profile: format!("{DISCORD_CONTEXT}:{profile_id}"), device_id: device_id.into() }
    }
    pub fn aad(&self) -> String {
        format!("artika-session-v1:{}:{}:{}", self.user_id, self.profile, self.device_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub version: u32,
    pub nonce: String,
    pub tag: String,
    #[serde(rename = "encryptedKey")]
    pub encrypted_key: String,
    pub ciphertext: String,
}

/// A device's transfer key pair.
pub struct DeviceKey {
    private: RsaPrivateKey,
}

impl DeviceKey {
    pub fn generate() -> Result<Self> {
        let private = RsaPrivateKey::new(&mut OsRng, KEY_BITS).map_err(|e| TransferError::Key(e.to_string()))?;
        Ok(Self { private })
    }
    /// PKCS#8 PEM, as 1.3.14 stores it (before its own at-rest wrapping).
    pub fn from_private_pem(pem: &str) -> Result<Self> {
        let private = RsaPrivateKey::from_pkcs8_pem(pem).map_err(|e| TransferError::Key(e.to_string()))?;
        Ok(Self { private })
    }
    pub fn private_pem(&self) -> Result<String> {
        self.private
            .to_pkcs8_pem(LineEnding::LF)
            .map(|pem| pem.to_string())
            .map_err(|e| TransferError::Key(e.to_string()))
    }
    /// SPKI PEM, the format the server accepts at /api/client/session-key.
    pub fn public_pem(&self) -> Result<String> {
        self.private.to_public_key().to_public_key_pem(LineEnding::LF).map_err(|e| TransferError::Key(e.to_string()))
    }
    pub fn decrypt<T: DeserializeOwned>(&self, envelope: &Envelope, context: &Context) -> Result<T> {
        let bytes = self.decrypt_bytes(envelope, context)?;
        serde_json::from_slice(&bytes).map_err(|e| TransferError::Malformed(e.to_string()))
    }
    pub fn decrypt_bytes(&self, envelope: &Envelope, context: &Context) -> Result<Vec<u8>> {
        if envelope.version != 1 {
            return Err(TransferError::UnsupportedVersion);
        }
        let decode = |field: &str, value: &str| B64.decode(value).map_err(|e| TransferError::Malformed(format!("{field}: {e}")));
        let nonce = decode("nonce", &envelope.nonce)?;
        let tag = decode("tag", &envelope.tag)?;
        let wrapped = decode("encryptedKey", &envelope.encrypted_key)?;
        let mut ciphertext = decode("ciphertext", &envelope.ciphertext)?;
        if nonce.len() != NONCE_LEN || tag.len() != TAG_LEN {
            return Err(TransferError::Malformed("nonce or tag length".into()));
        }
        let key = self.private.decrypt(Oaep::new::<Sha256>(), &wrapped).map_err(|_| TransferError::Rejected)?;
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| TransferError::Rejected)?;
        ciphertext.extend_from_slice(&tag);
        let aad = context.aad();
        cipher
            .decrypt(Nonce::from_slice(&nonce), Payload { msg: &ciphertext, aad: aad.as_bytes() })
            .map_err(|_| TransferError::Rejected)
    }
}

/// A device's SPKI public key as the server keeps it. ARTIKA 1.3.x (Node) writes standard
/// PEM with 64-character lines; the Android app writes the whole key on one line, which
/// strict PEM parsing rejects. Node accepts both, and so does this.
pub fn parse_public_key(text: &str) -> Result<RsaPublicKey> {
    if let Ok(key) = RsaPublicKey::from_public_key_pem(text) {
        return Ok(key);
    }
    let body: String = text.lines().filter(|l| !l.trim_start().starts_with("-----")).flat_map(|l| l.chars()).filter(|c| !c.is_whitespace()).collect();
    let der = B64.decode(body.as_bytes()).map_err(|e| TransferError::Key(format!("unreadable public key: {e}")))?;
    RsaPublicKey::from_public_key_der(&der).map_err(|e| TransferError::Key(e.to_string()))
}

/// Encrypts `payload` (serialised as JSON) for one recipient device's SPKI PEM public key.
pub fn encrypt_for_device<T: Serialize>(payload: &T, public_key_pem: &str, context: &Context) -> Result<Envelope> {
    let public = parse_public_key(public_key_pem)?;
    let plaintext = serde_json::to_vec(payload).map_err(|e| TransferError::Malformed(e.to_string()))?;
    let mut key = [0u8; 32];
    let mut nonce = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut key);
    OsRng.fill_bytes(&mut nonce);
    let cipher = Aes256Gcm::new_from_slice(&key).expect("32-byte key");
    let aad = context.aad();
    let mut sealed = cipher
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: &plaintext, aad: aad.as_bytes() })
        .map_err(|_| TransferError::Malformed("encryption failed".into()))?;
    let tag = sealed.split_off(sealed.len() - TAG_LEN);
    let wrapped = public.encrypt(&mut OsRng, Oaep::new::<Sha256>(), &key).map_err(|e| TransferError::Key(e.to_string()))?;
    Ok(Envelope {
        version: 1,
        nonce: B64.encode(nonce),
        tag: B64.encode(tag),
        encrypted_key: B64.encode(wrapped),
        ciphertext: B64.encode(sealed),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_one_line_android_public_keys() {
        let device = DeviceKey::generate().unwrap();
        let standard = device.public_pem().unwrap();
        let der = parse_public_key(&standard).unwrap().to_public_key_der().unwrap();
        // As ArtikaApi.java writes it: Base64.NO_WRAP between the PEM lines.
        let android = format!("-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n", B64.encode(der.as_bytes()));
        assert!(RsaPublicKey::from_public_key_pem(&android).is_err(), "strict PEM parsing rejects it");
        let context = Context::x(1, 2, "artika-phone");
        let envelope = encrypt_for_device(&serde_json::json!({ "ok": true }), &android, &context).unwrap();
        let opened: serde_json::Value = device.decrypt(&envelope, &context).unwrap();
        assert_eq!(opened["ok"], true);
        let crlf = standard.replace('\n', "\r\n");
        assert!(parse_public_key(&crlf).is_ok());
        assert!(parse_public_key("-----BEGIN PUBLIC KEY-----\nnot base64!\n-----END PUBLIC KEY-----").is_err());
    }

    use super::*;

    #[test]
    fn context_strings_match_1_3_14() {
        assert_eq!(Context::x(42, 7, "artika-0badc0de").aad(), "artika-session-v1:42:7:artika-0badc0de");
        assert_eq!(Context::discord(42, 3, "artika-0badc0de").aad(), "artika-session-v1:42:discord-profile-v2:3:artika-0badc0de");
    }

    #[test]
    fn envelope_json_uses_the_js_field_names() {
        let envelope = Envelope { version: 1, nonce: "n".into(), tag: "t".into(), encrypted_key: "k".into(), ciphertext: "c".into() };
        let json = serde_json::to_value(&envelope).unwrap();
        assert_eq!(json, serde_json::json!({ "version": 1, "nonce": "n", "tag": "t", "encryptedKey": "k", "ciphertext": "c" }));
    }
}
