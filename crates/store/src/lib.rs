//! Encrypted local state ("vault") for Super ARTIKA.
//!
//! Each record is a JSON value sealed with AES-256-GCM in `<dir>/<name>.vault`, with the
//! record name as associated data, so files can't be swapped between names. The 32-byte
//! vault key is stored in `<dir>/vault.key`:
//! - Windows: protected with DPAPI for the current Windows user (like Electron's safeStorage),
//! - Linux: a file readable only by the user (0600), the same fallback 1.3.14 uses when no
//!   keyring is available.

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("vault file error: {0}")]
    Io(#[from] std::io::Error),
    #[error("vault key could not be protected or unlocked: {0}")]
    Key(String),
    #[error("record {0:?} is damaged or was not written by this user on this PC")]
    Damaged(String),
    #[error("invalid record name {0:?}")]
    BadName(String),
    #[error("record encoding: {0}")]
    Encoding(String),
}

pub type Result<T> = std::result::Result<T, VaultError>;

#[derive(Serialize, Deserialize)]
struct Sealed {
    v: u32,
    nonce: String,
    data: String,
}

pub struct Vault {
    dir: PathBuf,
    key: [u8; 32],
}

impl Vault {
    /// Opens the vault in `dir`, creating the folder and key on first use.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        let key_path = dir.join("vault.key");
        let key = if key_path.exists() {
            let stored = B64.decode(fs::read_to_string(&key_path)?.trim()).map_err(|e| VaultError::Key(e.to_string()))?;
            let raw = protect::unprotect(&stored)?;
            raw.try_into().map_err(|_| VaultError::Key("wrong key length".into()))?
        } else {
            let mut key = [0u8; 32];
            OsRng.fill_bytes(&mut key);
            write_private(&key_path, B64.encode(protect::protect(&key)?).as_bytes())?;
            key
        };
        Ok(Self { dir, key })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, name: &str) -> Result<PathBuf> {
        let ok = !name.is_empty() && name.len() <= 64 && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !ok {
            return Err(VaultError::BadName(name.into()));
        }
        Ok(self.dir.join(format!("{name}.vault")))
    }

    fn cipher(&self) -> Aes256Gcm {
        Aes256Gcm::new_from_slice(&self.key).expect("32-byte key")
    }

    pub fn put<T: Serialize>(&self, name: &str, value: &T) -> Result<()> {
        let path = self.path(name)?;
        let plain = serde_json::to_vec(value).map_err(|e| VaultError::Encoding(e.to_string()))?;
        let mut nonce = [0u8; 12];
        OsRng.fill_bytes(&mut nonce);
        let data = self
            .cipher()
            .encrypt(Nonce::from_slice(&nonce), Payload { msg: &plain, aad: name.as_bytes() })
            .map_err(|_| VaultError::Encoding("encryption failed".into()))?;
        let sealed = Sealed { v: 1, nonce: B64.encode(nonce), data: B64.encode(data) };
        let tmp = path.with_extension("vault.tmp");
        write_private(&tmp, &serde_json::to_vec(&sealed).map_err(|e| VaultError::Encoding(e.to_string()))?)?;
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// `Ok(None)` when the record doesn't exist; `Err(Damaged)` when it can't be opened.
    pub fn get<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        let path = self.path(name)?;
        let text = match fs::read(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let damaged = || VaultError::Damaged(name.into());
        let sealed: Sealed = serde_json::from_slice(&text).map_err(|_| damaged())?;
        if sealed.v != 1 {
            return Err(damaged());
        }
        let nonce = B64.decode(&sealed.nonce).map_err(|_| damaged())?;
        let data = B64.decode(&sealed.data).map_err(|_| damaged())?;
        if nonce.len() != 12 {
            return Err(damaged());
        }
        let plain = self
            .cipher()
            .decrypt(Nonce::from_slice(&nonce), Payload { msg: &data, aad: name.as_bytes() })
            .map_err(|_| damaged())?;
        serde_json::from_slice(&plain).map(Some).map_err(|_| damaged())
    }

    pub fn remove(&self, name: &str) -> Result<()> {
        match fs::remove_file(self.path(name)?) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new().create(true).write(true).truncate(true).mode(0o600).open(path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, bytes)?;
        Ok(())
    }
}

/// Unlocks a value protected for this OS user with `entropy` as its label (DPAPI on
/// Windows; on Linux the value is stored as is in an owner-only file). Used for the
/// hand-over key written by ARTIKA 1.3.15.
pub fn os_unprotect(stored: &[u8], entropy: &[u8]) -> Result<Vec<u8>> {
    protect::call_with(stored, false, entropy)
}

/// The counterpart of [`os_unprotect`].
pub fn os_protect(raw: &[u8], entropy: &[u8]) -> Result<Vec<u8>> {
    protect::call_with(raw, true, entropy)
}

#[cfg(windows)]
mod protect {
    //! DPAPI, current-user scope.
    use super::{Result, VaultError};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    const ENTROPY: &[u8] = b"super-artika-vault-v1";

    fn call(input: &[u8], protect: bool) -> Result<Vec<u8>> {
        call_with(input, protect, ENTROPY)
    }

    pub fn call_with(input: &[u8], protect: bool, entropy: &[u8]) -> Result<Vec<u8>> {
        let data_in = CRYPT_INTEGER_BLOB { cbData: input.len() as u32, pbData: input.as_ptr() as *mut u8 };
        let entropy = CRYPT_INTEGER_BLOB { cbData: entropy.len() as u32, pbData: entropy.as_ptr() as *mut u8 };
        // No entropy at all (not an empty one) when none is given, as Chromium protects its key.
        let entropy_ptr: *const CRYPT_INTEGER_BLOB = if entropy.cbData == 0 { std::ptr::null() } else { &entropy };
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: all pointers are valid for the duration of the call; the output buffer is
        // allocated by DPAPI and released with LocalFree below.
        let ok = unsafe {
            if protect {
                CryptProtectData(&data_in, std::ptr::null(), entropy_ptr, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            } else {
                CryptUnprotectData(&data_in, std::ptr::null_mut(), entropy_ptr, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            }
        };
        if ok == 0 || out.pbData.is_null() {
            return Err(VaultError::Key(format!("DPAPI {} failed: {}", if protect { "protect" } else { "unprotect" }, std::io::Error::last_os_error())));
        }
        // SAFETY: DPAPI returned a buffer of cbData bytes.
        let bytes = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
        unsafe { LocalFree(out.pbData as _) };
        Ok(bytes)
    }

    pub fn protect(raw: &[u8]) -> Result<Vec<u8>> {
        call(raw, true)
    }
    pub fn unprotect(stored: &[u8]) -> Result<Vec<u8>> {
        call(stored, false)
    }
}

#[cfg(not(windows))]
mod protect {
    //! The key file itself is the protection (0600), as in 1.3.14's Linux fallback.
    use super::Result;
    pub fn call_with(input: &[u8], _protect: bool, _entropy: &[u8]) -> Result<Vec<u8>> {
        Ok(input.to_vec())
    }
    pub fn protect(raw: &[u8]) -> Result<Vec<u8>> {
        Ok(raw.to_vec())
    }
    pub fn unprotect(stored: &[u8]) -> Result<Vec<u8>> {
        Ok(stored.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp() -> PathBuf {
        let mut n = [0u8; 8];
        OsRng.fill_bytes(&mut n);
        std::env::temp_dir().join(format!("artika-vault-test-{}", u64::from_le_bytes(n)))
    }

    #[test]
    fn labelled_os_protection_round_trips_only_with_its_label() {
        let stored = os_protect(b"handover-key", b"label-a").unwrap();
        assert_eq!(os_unprotect(&stored, b"label-a").unwrap(), b"handover-key");
        if cfg!(windows) {
            assert_ne!(stored, b"handover-key");
            assert!(os_unprotect(&stored, b"label-b").is_err());
        }
    }

    #[test]
    fn round_trip_and_reopen() {
        let dir = temp();
        let vault = Vault::open(&dir).unwrap();
        assert_eq!(vault.get::<serde_json::Value>("device").unwrap(), None);
        vault.put("device", &json!({ "id": "artika-1", "token": "secret" })).unwrap();
        let again = Vault::open(&dir).unwrap();
        assert_eq!(again.get::<serde_json::Value>("device").unwrap(), Some(json!({ "id": "artika-1", "token": "secret" })));
        let on_disk = fs::read_to_string(dir.join("device.vault")).unwrap();
        assert!(!on_disk.contains("secret"), "plain text must not be on disk");
        again.remove("device").unwrap();
        again.remove("device").unwrap();
        assert_eq!(again.get::<serde_json::Value>("device").unwrap(), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn swapped_or_altered_records_are_rejected() {
        let dir = temp();
        let vault = Vault::open(&dir).unwrap();
        vault.put("session", &json!("token-a")).unwrap();
        fs::copy(dir.join("session.vault"), dir.join("device.vault")).unwrap();
        assert!(matches!(vault.get::<serde_json::Value>("device"), Err(VaultError::Damaged(_))));
        let mut text = fs::read_to_string(dir.join("session.vault")).unwrap();
        text = text.replacen("\"data\":\"", "\"data\":\"AAAA", 1);
        fs::write(dir.join("session.vault"), text).unwrap();
        assert!(matches!(vault.get::<serde_json::Value>("session"), Err(VaultError::Damaged(_))));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn another_key_cannot_open_records() {
        let dir = temp();
        Vault::open(&dir).unwrap().put("session", &json!(1)).unwrap();
        fs::remove_file(dir.join("vault.key")).unwrap();
        let fresh = Vault::open(&dir).unwrap();
        assert!(matches!(fresh.get::<serde_json::Value>("session"), Err(VaultError::Damaged(_))));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn names_are_restricted() {
        let vault = Vault::open(temp()).unwrap();
        for bad in ["", "../x", "Device", "a b", &"x".repeat(65)] {
            assert!(matches!(vault.put(bad, &1), Err(VaultError::BadName(_))), "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn key_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp();
        Vault::open(&dir).unwrap();
        assert_eq!(fs::metadata(dir.join("vault.key")).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = fs::remove_dir_all(dir);
    }
}
