// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Secret storage. Passwords and OAuth refresh tokens go to the OS credential
//! store. Because such stores sometimes lose entries by themselves (profile
//! changes, clean-up tools, roaming rules), [`BackedStore`] also keeps a second
//! copy that is *sealed with the key of the local mail* in the program's own data
//! folder, and puts it back when the system store has lost it. Nothing is ever
//! kept readable.
//!
//! * Windows: Credential Manager. Linux: Secret Service (GNOME Keyring, KWallet,
//!   KeePassXC). If no store is available the call **fails**; there is no
//!   plaintext fallback.
//! * The calls are blocking; the Secret Service can take tens to hundreds of
//!   milliseconds per call, so async callers should use `spawn_blocking`.
//! * Windows Credential Manager does not guarantee call ordering across threads,
//!   so [`KeyringStore`] serialises its calls behind one process-wide lock.

use std::collections::HashMap;
use std::sync::Mutex;

use secrecy::{ExposeSecret, SecretString};

use crate::Result;
use crate::account::AccountId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecretKind {
    Password,
    OAuthRefreshToken,
    /// The key that protects the local mail (when no passcode is used).
    VaultKey,
}

impl SecretKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::OAuthRefreshToken => "oauth-refresh-token",
            Self::VaultKey => "vault-key",
        }
    }
}

pub trait SecretStore: Send + Sync {
    fn set(&self, account: &AccountId, kind: SecretKind, value: &SecretString) -> Result<()>;
    /// `Ok(None)` means "no such secret"; `Err` means the store itself failed.
    fn get(&self, account: &AccountId, kind: SecretKind) -> Result<Option<SecretString>>;
    /// Deleting a secret that does not exist is not an error.
    fn delete(&self, account: &AccountId, kind: SecretKind) -> Result<()>;
}

/// In-memory store for tests and the CLI harness only. **Not secure persistence**:
/// contents vanish on exit (values are zeroised on drop by `secrecy`).
#[derive(Debug, Default)]
pub struct MemorySecretStore {
    inner: Mutex<HashMap<(AccountId, SecretKind), SecretString>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<(AccountId, SecretKind), SecretString>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl SecretStore for MemorySecretStore {
    fn set(&self, account: &AccountId, kind: SecretKind, value: &SecretString) -> Result<()> {
        let copy = SecretString::from(value.expose_secret().to_owned());
        self.lock().insert((account.clone(), kind), copy);
        Ok(())
    }

    fn get(&self, account: &AccountId, kind: SecretKind) -> Result<Option<SecretString>> {
        Ok(self
            .lock()
            .get(&(account.clone(), kind))
            .map(|s| SecretString::from(s.expose_secret().to_owned())))
    }

    fn delete(&self, account: &AccountId, kind: SecretKind) -> Result<()> {
        self.lock().remove(&(account.clone(), kind));
        Ok(())
    }
}

#[cfg(any(windows, target_os = "linux"))]
pub use os::KeyringStore;

#[cfg(any(windows, target_os = "linux"))]
mod os {
    use std::sync::Mutex;

    use secrecy::{ExposeSecret, SecretString};

    use super::{SecretKind, SecretStore};
    use crate::account::AccountId;
    use crate::{Error, Result};

    static KEYRING_LOCK: Mutex<()> = Mutex::new(());

    /// OS credential store backed by the `keyring` crate.
    #[derive(Debug, Clone)]
    pub struct KeyringStore {
        service: String,
    }

    impl KeyringStore {
        pub fn new(service: &str) -> Self {
            Self {
                service: service.to_owned(),
            }
        }

        fn entry(&self, account: &AccountId, kind: SecretKind) -> Result<keyring_core::Entry> {
            // The first call also starts the system's store (and reports why it cannot).
            start_store()?;
            let user = format!("{}:{}", account.as_str(), kind.as_str());
            // Windows keeps "enterprise" credentials in a way that may be dropped or
            // synchronised by account rules; a mail password belongs to this computer only.
            #[cfg(windows)]
            let mods = std::collections::HashMap::from([("persistence", "Local")]);
            #[cfg(not(windows))]
            let mods = std::collections::HashMap::new();
            keyring_core::Entry::new_with_modifiers(&self.service, &user, &mods).map_err(map_err)
        }
    }

    /// Starts the system's credential store once (Windows Credential Manager, or the Secret
    /// Service over D-Bus on Linux); the same answer is given on every later call.
    fn start_store() -> Result<()> {
        use std::sync::LazyLock;

        static STATUS: LazyLock<std::result::Result<(), String>> = LazyLock::new(|| {
            #[cfg(windows)]
            let store = windows_native_keyring_store::Store::new().map_err(|e| e.to_string())?;
            #[cfg(target_os = "linux")]
            let store =
                zbus_secret_service_keyring_store::Store::new().map_err(|e| e.to_string())?;
            keyring_core::set_default_store(store);
            Ok(())
        });
        STATUS.clone().map_err(Error::SecretStore)
    }

    fn map_err(e: keyring_core::Error) -> Error {
        Error::SecretStore(e.to_string())
    }

    impl SecretStore for KeyringStore {
        fn set(&self, account: &AccountId, kind: SecretKind, value: &SecretString) -> Result<()> {
            let _guard = KEYRING_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let entry = self.entry(account, kind)?;
            entry.set_password(value.expose_secret()).map_err(map_err)?;
            // Read it straight back: a store that accepts a value and then does not have
            // it must be noticed now, not hours later.
            match entry.get_password() {
                Ok(p) if p == value.expose_secret() => Ok(()),
                _ => Err(Error::SecretStore(
                    "the system's password store did not keep the value".into(),
                )),
            }
        }

        fn get(&self, account: &AccountId, kind: SecretKind) -> Result<Option<SecretString>> {
            let _guard = KEYRING_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let entry = self.entry(account, kind)?;
            match entry.get_password() {
                Ok(p) => {
                    #[cfg(windows)]
                    {
                        // Entries written by earlier versions have the default
                        // persistence; writing the same value again applies "Local".
                        let local = entry
                            .get_attributes()
                            .ok()
                            .and_then(|a| a.get("persistence").cloned())
                            .is_none_or(|v| v.eq_ignore_ascii_case("local"));
                        if !local {
                            let _ = entry.set_password(&p);
                        }
                    }
                    Ok(Some(SecretString::from(p)))
                }
                Err(keyring_core::Error::NoEntry) => Ok(None),
                Err(e) => Err(map_err(e)),
            }
        }

        fn delete(&self, account: &AccountId, kind: SecretKind) -> Result<()> {
            let _guard = KEYRING_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            match self.entry(account, kind)?.delete_credential() {
                Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
                Err(e) => Err(map_err(e)),
            }
        }
    }
}

/// Reads from the current store first and, when a secret is only found in the
/// old one (the store of a previous name of this program), moves it across.
/// Used once after the program was renamed so nobody has to sign in again.
/// A secret is removed from the old store only after the new store has it.
pub struct MigratingStore {
    current: std::sync::Arc<dyn SecretStore>,
    legacy: std::sync::Arc<dyn SecretStore>,
}

impl std::fmt::Debug for MigratingStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MigratingStore")
    }
}

impl MigratingStore {
    pub fn new(
        current: std::sync::Arc<dyn SecretStore>,
        legacy: std::sync::Arc<dyn SecretStore>,
    ) -> Self {
        Self { current, legacy }
    }
}

impl SecretStore for MigratingStore {
    fn set(&self, account: &AccountId, kind: SecretKind, value: &SecretString) -> Result<()> {
        self.current.set(account, kind, value)?;
        // No stale copy may linger in the old store.
        let _ = self.legacy.delete(account, kind);
        Ok(())
    }

    fn get(&self, account: &AccountId, kind: SecretKind) -> Result<Option<SecretString>> {
        if let Some(v) = self.current.get(account, kind)? {
            return Ok(Some(v));
        }
        match self.legacy.get(account, kind) {
            Ok(Some(v)) => {
                // Only forget the old copy once the new one is safely stored.
                if self.current.set(account, kind, &v).is_ok() {
                    let _ = self.legacy.delete(account, kind);
                }
                Ok(Some(v))
            }
            // An old store that is missing or locked must not break the new one.
            Ok(None) | Err(_) => Ok(None),
        }
    }

    fn delete(&self, account: &AccountId, kind: SecretKind) -> Result<()> {
        self.current.delete(account, kind)?;
        let _ = self.legacy.delete(account, kind);
        Ok(())
    }
}

/// The system store plus a sealed second copy of passwords and sign-in tokens.
///
/// * `set` writes the system store first, then the copy.
/// * `get` asks the system store. If it has lost the secret (or cannot be read) and the
///   copy has it, the copy is returned and the system store is refilled. If the system
///   store has the secret and the copy does not (older installs), the copy is made.
/// * The key of the local mail itself is never copied (it would be sealed with itself).
/// * While the mail is locked the copy cannot be read or written; the system store alone is
///   used then, exactly as before.
pub struct BackedStore {
    primary: std::sync::Arc<dyn SecretStore>,
    path: std::path::PathBuf,
    vault: crate::vault::Vault,
    file: Mutex<()>,
}

impl std::fmt::Debug for BackedStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BackedStore")
    }
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct BackupFile {
    version: u32,
    /// `"<account>:<kind>"` → sealed value (base64).
    items: std::collections::BTreeMap<String, String>,
}

const BACKUP_MAX_BYTES: u64 = 1 << 20;

impl BackedStore {
    pub fn new(
        primary: std::sync::Arc<dyn SecretStore>,
        path: std::path::PathBuf,
        vault: crate::vault::Vault,
    ) -> Self {
        Self {
            primary,
            path,
            vault,
            file: Mutex::new(()),
        }
    }

    fn backed(kind: SecretKind) -> bool {
        matches!(kind, SecretKind::Password | SecretKind::OAuthRefreshToken)
    }

    fn slot(account: &AccountId, kind: SecretKind) -> String {
        format!("{}:{}", account.as_str(), kind.as_str())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.file.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn read(&self) -> BackupFile {
        use std::io::Read as _;
        let Ok(f) = std::fs::File::open(&self.path) else {
            return BackupFile::default();
        };
        let mut buf = Vec::new();
        if f.take(BACKUP_MAX_BYTES).read_to_end(&mut buf).is_err() {
            return BackupFile::default();
        }
        serde_json::from_slice(&buf)
            .ok()
            .filter(|b: &BackupFile| b.version == 1)
            .unwrap_or_default()
    }

    fn write(&self, f: &BackupFile) -> Result<()> {
        let bytes = serde_json::to_vec(f).map_err(|e| crate::Error::Vault(e.to_string()))?;
        crate::fsutil::write_atomic(&self.path, &bytes)
    }

    fn backup_get(&self, account: &AccountId, kind: SecretKind) -> Option<SecretString> {
        use base64::Engine as _;
        use base64::engine::general_purpose::STANDARD as B64;
        if !Self::backed(kind) || !self.vault.is_unlocked() {
            return None;
        }
        let slot = Self::slot(account, kind);
        let _g = self.lock();
        let sealed = B64.decode(self.read().items.get(&slot)?).ok()?;
        // Wrong key, damaged or moved bytes: simply "no copy".
        let plain = self.vault.open(&format!("secret:{slot}"), &sealed).ok()?;
        String::from_utf8(plain).ok().map(SecretString::from)
    }

    fn backup_put(&self, account: &AccountId, kind: SecretKind, value: &SecretString) {
        use base64::Engine as _;
        use base64::engine::general_purpose::STANDARD as B64;
        if !Self::backed(kind) {
            return;
        }
        let slot = Self::slot(account, kind);
        let Ok(sealed) = self
            .vault
            .seal(&format!("secret:{slot}"), value.expose_secret().as_bytes())
        else {
            return; // locked: the system store alone, as before
        };
        let _g = self.lock();
        let mut file = self.read();
        file.version = 1;
        file.items.insert(slot, B64.encode(sealed));
        if self.write(&file).is_err() {
            tracing::warn!("the backup copy of a saved sign-in could not be written");
        }
    }

    fn backup_remove(&self, account: &AccountId, kind: SecretKind) {
        if !Self::backed(kind) {
            return;
        }
        let _g = self.lock();
        let mut file = self.read();
        if file.items.remove(&Self::slot(account, kind)).is_some() {
            let _ = self.write(&file);
        }
    }
}

impl SecretStore for BackedStore {
    fn set(&self, account: &AccountId, kind: SecretKind, value: &SecretString) -> Result<()> {
        self.primary.set(account, kind, value)?;
        self.backup_put(account, kind, value);
        Ok(())
    }

    fn get(&self, account: &AccountId, kind: SecretKind) -> Result<Option<SecretString>> {
        match self.primary.get(account, kind) {
            Ok(Some(v)) => {
                // Older installs have no copy yet; make it once.
                if Self::backed(kind)
                    && self
                        .backup_get(account, kind)
                        .is_none_or(|b| b.expose_secret() != v.expose_secret())
                {
                    self.backup_put(account, kind, &v);
                }
                Ok(Some(v))
            }
            Ok(None) => {
                let Some(v) = self.backup_get(account, kind) else {
                    return Ok(None);
                };
                tracing::warn!("a saved sign-in was missing from the system store; restoring it");
                let _ = self.primary.set(account, kind, &v);
                Ok(Some(v))
            }
            // The system store itself is not working: the copy keeps the account usable.
            Err(e) => self.backup_get(account, kind).map(Some).ok_or(e),
        }
    }

    fn delete(&self, account: &AccountId, kind: SecretKind) -> Result<()> {
        let r = self.primary.delete(account, kind);
        self.backup_remove(account, kind);
        r
    }
}

/// Removes every secret belonging to an account (call after deleting it).
pub fn purge_account(store: &dyn SecretStore, account: &AccountId) -> Result<()> {
    store.delete(account, SecretKind::Password)?;
    store.delete(account, SecretKind::OAuthRefreshToken)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_from_the_old_name_is_moved_to_the_new_store_once() {
        use std::sync::Arc;
        let old = Arc::new(MemorySecretStore::new());
        let new = Arc::new(MemorySecretStore::new());
        let id = AccountId::generate();
        old.set(
            &id,
            SecretKind::Password,
            &SecretString::from("pw".to_owned()),
        )
        .unwrap();
        let both = MigratingStore::new(new.clone(), old.clone());
        let got = both.get(&id, SecretKind::Password).unwrap().unwrap();
        assert_eq!(got.expose_secret(), "pw");
        assert!(new.get(&id, SecretKind::Password).unwrap().is_some());
        assert!(old.get(&id, SecretKind::Password).unwrap().is_none());
        // Nothing found anywhere stays nothing.
        assert!(
            both.get(&id, SecretKind::OAuthRefreshToken)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn new_secrets_go_to_the_new_store_and_clear_stale_old_ones() {
        use std::sync::Arc;
        let old = Arc::new(MemorySecretStore::new());
        let new = Arc::new(MemorySecretStore::new());
        let id = AccountId::generate();
        old.set(
            &id,
            SecretKind::Password,
            &SecretString::from("stale".to_owned()),
        )
        .unwrap();
        let both = MigratingStore::new(new.clone(), old.clone());
        both.set(
            &id,
            SecretKind::Password,
            &SecretString::from("fresh".to_owned()),
        )
        .unwrap();
        assert_eq!(
            new.get(&id, SecretKind::Password)
                .unwrap()
                .unwrap()
                .expose_secret(),
            "fresh"
        );
        assert!(old.get(&id, SecretKind::Password).unwrap().is_none());
        both.delete(&id, SecretKind::Password).unwrap();
        assert!(both.get(&id, SecretKind::Password).unwrap().is_none());
    }

    #[test]
    fn memory_store_round_trip_and_purge() {
        let store = MemorySecretStore::new();
        let id = AccountId::generate();
        assert!(store.get(&id, SecretKind::Password).unwrap().is_none());

        store
            .set(
                &id,
                SecretKind::Password,
                &SecretString::from("hunter2".to_owned()),
            )
            .unwrap();
        store
            .set(
                &id,
                SecretKind::OAuthRefreshToken,
                &SecretString::from("tok".to_owned()),
            )
            .unwrap();
        let got = store.get(&id, SecretKind::Password).unwrap().unwrap();
        assert_eq!(got.expose_secret(), "hunter2");

        purge_account(&store, &id).unwrap();
        assert!(store.get(&id, SecretKind::Password).unwrap().is_none());
        assert!(
            store
                .get(&id, SecretKind::OAuthRefreshToken)
                .unwrap()
                .is_none()
        );
        // Deleting again is fine.
        purge_account(&store, &id).unwrap();
    }

    #[test]
    fn secrets_are_per_account_and_per_kind() {
        let store = MemorySecretStore::new();
        let (a, b) = (AccountId::generate(), AccountId::generate());
        store
            .set(
                &a,
                SecretKind::Password,
                &SecretString::from("pa".to_owned()),
            )
            .unwrap();
        assert!(store.get(&b, SecretKind::Password).unwrap().is_none());
        assert!(
            store
                .get(&a, SecretKind::OAuthRefreshToken)
                .unwrap()
                .is_none()
        );
    }

    /// A system store that can be made to forget, or to fail, on demand.
    #[derive(Default)]
    struct Forgetful {
        inner: MemorySecretStore,
        broken: std::sync::atomic::AtomicBool,
    }

    impl Forgetful {
        fn forget_everything(&self, ids: &[&AccountId]) {
            for id in ids {
                for k in [SecretKind::Password, SecretKind::OAuthRefreshToken] {
                    self.inner.delete(id, k).unwrap();
                }
            }
        }
        fn set_broken(&self, b: bool) {
            self.broken.store(b, std::sync::atomic::Ordering::SeqCst);
        }
        fn is_broken(&self) -> bool {
            self.broken.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl SecretStore for Forgetful {
        fn set(&self, a: &AccountId, k: SecretKind, v: &SecretString) -> Result<()> {
            if self.is_broken() {
                return Err(crate::Error::SecretStore("down".into()));
            }
            self.inner.set(a, k, v)
        }
        fn get(&self, a: &AccountId, k: SecretKind) -> Result<Option<SecretString>> {
            if self.is_broken() {
                return Err(crate::Error::SecretStore("down".into()));
            }
            self.inner.get(a, k)
        }
        fn delete(&self, a: &AccountId, k: SecretKind) -> Result<()> {
            self.inner.delete(a, k)
        }
    }

    fn pw(s: &str) -> SecretString {
        SecretString::from(s.to_owned())
    }

    fn backed() -> (
        std::sync::Arc<Forgetful>,
        BackedStore,
        std::path::PathBuf,
        crate::vault::Vault,
    ) {
        let dir =
            std::env::temp_dir().join(format!("emayl-secrets-{}", AccountId::generate().as_str()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sign-ins.sealed");
        let primary = std::sync::Arc::new(Forgetful::default());
        let vault = crate::vault::Vault::open_for_tests();
        let b = BackedStore::new(primary.clone(), path.clone(), vault.clone());
        (primary, b, path, vault)
    }

    #[test]
    fn a_password_the_system_store_forgot_comes_back_from_the_sealed_copy() {
        let (sys, b, _path, _v) = backed();
        let id = AccountId::generate();
        b.set(&id, SecretKind::Password, &pw("app-password"))
            .unwrap();
        b.set(&id, SecretKind::OAuthRefreshToken, &pw("refresh"))
            .unwrap();

        sys.forget_everything(&[&id]);
        assert!(sys.inner.get(&id, SecretKind::Password).unwrap().is_none());

        let got = b.get(&id, SecretKind::Password).unwrap().unwrap();
        assert_eq!(got.expose_secret(), "app-password");
        // ... and the system store has it again, so the next read does not need the copy.
        assert_eq!(
            sys.inner
                .get(&id, SecretKind::Password)
                .unwrap()
                .unwrap()
                .expose_secret(),
            "app-password"
        );
        let t = b.get(&id, SecretKind::OAuthRefreshToken).unwrap().unwrap();
        assert_eq!(t.expose_secret(), "refresh");
    }

    #[test]
    fn the_sealed_copy_is_not_readable_and_not_the_password() {
        let (_sys, b, path, _v) = backed();
        let id = AccountId::generate();
        b.set(&id, SecretKind::Password, &pw("very-secret-value-123"))
            .unwrap();
        let raw = std::fs::read(&path).unwrap();
        let text = String::from_utf8_lossy(&raw);
        assert!(!text.contains("very-secret-value-123"));
        assert!(!text.contains("very-secret"), "not even in part");
    }

    #[test]
    fn an_install_from_before_the_copy_existed_gets_one_when_the_password_is_next_read() {
        let (sys, b, path, _v) = backed();
        let id = AccountId::generate();
        // An older version wrote only to the system store.
        sys.inner
            .set(&id, SecretKind::Password, &pw("old-install"))
            .unwrap();
        assert!(!path.exists());
        assert_eq!(
            b.get(&id, SecretKind::Password)
                .unwrap()
                .unwrap()
                .expose_secret(),
            "old-install"
        );
        assert!(path.exists(), "the copy is made on first read");
        sys.forget_everything(&[&id]);
        assert_eq!(
            b.get(&id, SecretKind::Password)
                .unwrap()
                .unwrap()
                .expose_secret(),
            "old-install"
        );
    }

    #[test]
    fn a_changed_password_replaces_the_copy_and_the_system_store_wins_when_they_differ() {
        let (sys, b, _p, _v) = backed();
        let id = AccountId::generate();
        b.set(&id, SecretKind::Password, &pw("first")).unwrap();
        b.set(&id, SecretKind::Password, &pw("second")).unwrap();
        sys.forget_everything(&[&id]);
        assert_eq!(
            b.get(&id, SecretKind::Password)
                .unwrap()
                .unwrap()
                .expose_secret(),
            "second"
        );
        // Someone changed it in the system store directly: that is the newer truth.
        sys.inner
            .set(&id, SecretKind::Password, &pw("third"))
            .unwrap();
        assert_eq!(
            b.get(&id, SecretKind::Password)
                .unwrap()
                .unwrap()
                .expose_secret(),
            "third"
        );
        sys.forget_everything(&[&id]);
        assert_eq!(
            b.get(&id, SecretKind::Password)
                .unwrap()
                .unwrap()
                .expose_secret(),
            "third"
        );
    }

    #[test]
    fn removing_an_account_removes_both_copies() {
        let (sys, b, _p, _v) = backed();
        let id = AccountId::generate();
        let other = AccountId::generate();
        b.set(&id, SecretKind::Password, &pw("a")).unwrap();
        b.set(&other, SecretKind::Password, &pw("b")).unwrap();
        purge_account(&b, &id).unwrap();
        assert!(b.get(&id, SecretKind::Password).unwrap().is_none());
        sys.forget_everything(&[&other]);
        assert_eq!(
            b.get(&other, SecretKind::Password)
                .unwrap()
                .unwrap()
                .expose_secret(),
            "b"
        );
        assert!(
            b.get(&id, SecretKind::Password).unwrap().is_none(),
            "no copy lingers"
        );
    }

    #[test]
    fn an_unavailable_system_store_does_not_stop_a_known_account_and_missing_stays_missing() {
        let (sys, b, _p, _v) = backed();
        let id = AccountId::generate();
        b.set(&id, SecretKind::Password, &pw("kept")).unwrap();
        sys.set_broken(true);
        assert_eq!(
            b.get(&id, SecretKind::Password)
                .unwrap()
                .unwrap()
                .expose_secret(),
            "kept"
        );
        // Nothing known: the store's own error is reported, not hidden.
        assert!(b.get(&AccountId::generate(), SecretKind::Password).is_err());
        // A new password cannot be saved while the store is down; that is reported.
        assert!(b.set(&id, SecretKind::Password, &pw("x")).is_err());
        sys.set_broken(false);
        assert!(
            b.get(&AccountId::generate(), SecretKind::Password)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn while_locked_or_under_another_key_the_copy_is_simply_absent() {
        let (sys, b, path, vault) = backed();
        let id = AccountId::generate();
        b.set(&id, SecretKind::Password, &pw("p")).unwrap();
        sys.forget_everything(&[&id]);
        vault.lock();
        assert!(
            b.get(&id, SecretKind::Password).unwrap().is_none(),
            "locked"
        );
        // A different key (the local mail was reset): the old copy cannot be opened.
        vault
            .unlock(&crate::vault::MasterKey::for_tests(9))
            .unwrap();
        assert!(b.get(&id, SecretKind::Password).unwrap().is_none());
        // A damaged file is no copy either, and does not break anything.
        std::fs::write(&path, b"{ not json").unwrap();
        assert!(b.get(&id, SecretKind::Password).unwrap().is_none());
        b.set(&id, SecretKind::Password, &pw("again")).unwrap();
        sys.forget_everything(&[&id]);
        assert_eq!(
            b.get(&id, SecretKind::Password)
                .unwrap()
                .unwrap()
                .expose_secret(),
            "again"
        );
    }

    #[test]
    fn the_key_of_the_local_mail_is_never_copied() {
        let (_sys, b, path, _v) = backed();
        let id = AccountId::generate();
        b.set(&id, SecretKind::VaultKey, &pw("key")).unwrap();
        assert!(!path.exists());
        assert_eq!(
            b.get(&id, SecretKind::VaultKey)
                .unwrap()
                .unwrap()
                .expose_secret(),
            "key"
        );
        assert!(!path.exists());
    }

    #[test]
    fn debug_output_never_contains_the_secret() {
        let s = SecretString::from("topsecret-value".to_owned());
        assert!(!format!("{s:?}").contains("topsecret-value"));
    }

    /// Needs a running Secret Service / Credential Manager, so it is opt-in:
    /// `cargo test -p mailcore -- --ignored os_keyring`
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    #[ignore = "requires an OS credential store"]
    fn os_keyring_round_trip() {
        let store = KeyringStore::new("emayl-test");
        let id = AccountId::generate();
        store
            .set(
                &id,
                SecretKind::Password,
                &SecretString::from("pw".to_owned()),
            )
            .unwrap();
        assert_eq!(
            store
                .get(&id, SecretKind::Password)
                .unwrap()
                .unwrap()
                .expose_secret(),
            "pw"
        );
        store.delete(&id, SecretKind::Password).unwrap();
        assert!(store.get(&id, SecretKind::Password).unwrap().is_none());
    }
}
