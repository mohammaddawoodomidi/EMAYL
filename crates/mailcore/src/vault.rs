// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Protection of the mail kept on this computer.
//!
//! * One random 256-bit **master key** protects everything. It is never stored as it is:
//!   * with a **passcode**, it is stored encrypted ("wrapped") under a key made from the
//!     passcode with Argon2id (a deliberately slow, memory-hungry function);
//!   * without a passcode, it is kept in the system's secret store (Windows Credential
//!     Manager, Linux Secret Service), so the mail files are useless when copied off this
//!     computer or user account.
//! * Two working keys are made from the master key (one to encrypt, one to build lookup
//!   values), so that no key is used for two purposes.
//! * Every item is sealed with XChaCha20-Poly1305 (a fresh random 24-byte nonce each time),
//!   which also detects any change to the stored bytes. The name of the column or file is
//!   bound in, so a value cannot be moved to another place unnoticed.
//! * Keys live only in memory while unlocked and are overwritten when the vault is locked.

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hmac::{Hmac, Mac};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

use crate::account::AccountId;
use crate::secrets::{SecretKind, SecretStore};
use crate::{Error, Result};

const FILE: &str = "vault.json";
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
const SEALED_VERSION: u8 = 1;
/// The fixed "account" under which the master key is kept in the system secret store.
const VAULT_ACCOUNT: &str = "00000000-0000-4000-8000-000000000e51";
/// The fixed "account" under which the extra secret of a PIN is kept in the system secret store.
const PEPPER_ACCOUNT: &str = "00000000-0000-4000-8000-000000000e52";

/// Argon2id settings for new passcodes: 64 MiB of memory, 3 passes, 1 lane. This is well
/// above the 19 MiB / 2 passes minimum that OWASP gives, and takes a few tenths of a second
/// on an ordinary computer. The settings are stored with the key, so they can be raised later.
const KDF_MEMORY_KIB: u32 = 64 * 1024;
const KDF_PASSES: u32 = 3;
const KDF_LANES: u32 = 1;
/// Settings read from a file are limited, so that a damaged or hostile file cannot make the
/// program allocate gigabytes.
const KDF_MAX_MEMORY_KIB: u32 = 1024 * 1024;
const KDF_MAX_PASSES: u32 = 16;

pub const MIN_PASSCODE_CHARS: usize = 8;
/// A PIN has this many digits at least and at most.
pub const PIN_DIGITS: std::ops::RangeInclusive<usize> = 4..=6;

/// Whether this is a PIN: only digits, 4 to 6 of them. A PIN has too few possibilities to
/// stand alone (anyone holding a copy of the files could try them all in minutes), so it is
/// always combined with a random secret that lives in this computer's secret store and never
/// in the files; see [`pepper`].
pub fn is_pin(p: &str) -> bool {
    PIN_DIGITS.contains(&p.chars().count()) && p.chars().all(|c| c.is_ascii_digit())
}

/// The key that everything else is derived from. Overwritten when dropped.
#[derive(Clone)]
pub struct MasterKey(Zeroizing<[u8; 32]>);

impl MasterKey {
    pub(crate) fn random() -> Result<Self> {
        let mut k = Zeroizing::new([0_u8; 32]);
        getrandom::fill(&mut k[..]).map_err(|e| Error::Vault(format!("no random numbers: {e}")))?;
        Ok(Self(k))
    }
    #[cfg(test)]
    pub(crate) fn for_tests(b: u8) -> Self {
        Self(Zeroizing::new([b; 32]))
    }
}

impl std::fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MasterKey(…)")
    }
}

/// What is set up on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setup {
    /// Nothing yet (first start).
    None,
    /// Protected by the system secret store only.
    Device,
    /// Protected by a passcode.
    Passcode,
}

#[derive(Serialize, Deserialize, Debug)]
struct VaultFile {
    version: u32,
    mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    kdf: Option<KdfParams>,
    /// The master key sealed under the passcode key (base64).
    #[serde(skip_serializing_if = "Option::is_none")]
    wrapped: Option<String>,
    /// The key was also made with the secret from the secret store (a PIN).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    bound: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct KdfParams {
    alg: String,
    memory_kib: u32,
    passes: u32,
    lanes: u32,
    salt: String,
}

fn file_path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

fn read_file(dir: &Path) -> Result<Option<VaultFile>> {
    let path = file_path(dir);
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(crate::fsutil::io_err(&path, e)),
    };
    if bytes.len() > 16 * 1024 {
        return Err(Error::Vault("the key file is too large".into()));
    }
    let f: VaultFile = serde_json::from_slice(&bytes)
        .map_err(|e| Error::Vault(format!("the key file is not valid: {e}")))?;
    if f.version != 1 {
        return Err(Error::Vault(format!(
            "the key file has an unknown version ({})",
            f.version
        )));
    }
    Ok(Some(f))
}

fn write_file(dir: &Path, f: &VaultFile) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(f).map_err(|e| Error::Vault(e.to_string()))?;
    crate::fsutil::write_atomic(&file_path(dir), &bytes)
}

/// What is set up in `dir`.
pub fn setup(dir: &Path) -> Result<Setup> {
    Ok(match read_file(dir)? {
        None => Setup::None,
        Some(f) if f.mode == "passcode" => Setup::Passcode,
        Some(f) if f.mode == "device" => Setup::Device,
        Some(f) => {
            return Err(Error::Vault(format!(
                "unknown protection mode {:?}",
                f.mode
            )));
        }
    })
}

fn vault_account() -> Result<AccountId> {
    AccountId::parse(VAULT_ACCOUNT)
}

fn keystore_get(secrets: &dyn SecretStore) -> Result<Option<MasterKey>> {
    let Some(v) = secrets.get(&vault_account()?, SecretKind::VaultKey)? else {
        return Ok(None);
    };
    let mut raw = B64
        .decode(v.expose_secret())
        .map_err(|_| Error::Vault("the stored key is damaged".into()))?;
    let ok = raw.len() == 32;
    let key = if ok {
        let mut k = Zeroizing::new([0_u8; 32]);
        k.copy_from_slice(&raw);
        Some(MasterKey(k))
    } else {
        None
    };
    raw.zeroize();
    key.map(Some)
        .ok_or_else(|| Error::Vault("the stored key has the wrong length".into()))
}

fn keystore_put(secrets: &dyn SecretStore, key: &MasterKey) -> Result<()> {
    let enc = SecretString::from(B64.encode(&key.0[..]));
    secrets.set(&vault_account()?, SecretKind::VaultKey, &enc)
}

/// Removes the key of the local mail from the system's password store (used when everything the
/// program keeps on this computer is deleted).
pub fn forget_device_key(secrets: &dyn SecretStore) -> Result<()> {
    pepper_delete_store(secrets);
    keystore_delete(secrets)
}

fn keystore_delete(secrets: &dyn SecretStore) -> Result<()> {
    secrets.delete(&vault_account()?, SecretKind::VaultKey)
}

// ---- the secret that goes with a PIN -----------------------------------------------

type Pepper = Zeroizing<[u8; 32]>;

fn pepper_account() -> Result<AccountId> {
    AccountId::parse(PEPPER_ACCOUNT)
}

/// The file that keeps a second copy of the PIN's secret, next to the key file. Password stores
/// of some systems lose entries by themselves (after a restart, a profile change, a clean-up
/// tool); without this copy the PIN could then never open the mail again. The copy is sealed
/// with a key made from this computer's and this user's identity, so the files copied to another
/// computer are still not enough, but it is no protection against someone who has this whole
/// computer and this user's login (they could read the password store as well).
const KEEPER_FILE: &str = "pin-secret.json";

fn keeper_path(dir: &Path) -> PathBuf {
    dir.join(KEEPER_FILE)
}

#[cfg(test)]
thread_local! {
    static TEST_MACHINE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// What tells this computer and this user apart from others (not secret, only different).
fn machine_label() -> String {
    #[cfg(test)]
    if let Some(l) = TEST_MACHINE.with(|m| m.borrow().clone()) {
        return l;
    }
    let mut parts: Vec<String> = Vec::new();
    for f in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
        if let Ok(t) = std::fs::read_to_string(f) {
            let t = t.trim();
            if !t.is_empty() && t.len() <= 128 {
                parts.push(t.to_owned());
                break;
            }
        }
    }
    for v in [
        "COMPUTERNAME",
        "HOSTNAME",
        "USERDOMAIN",
        "USERNAME",
        "USER",
        "LOGNAME",
    ] {
        if let Ok(x) = std::env::var(v) {
            parts.push(format!("{v}={x}"));
        }
    }
    if let Some(h) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        parts.push(format!("home={}", h.to_string_lossy()));
    }
    parts.join("\u{1f}")
}

fn keeper_key() -> Zeroizing<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"emayl pin keeper v1\0");
    h.update(machine_label().as_bytes());
    let out = h.finalize();
    let mut k = Zeroizing::new([0_u8; 32]);
    k.copy_from_slice(&out);
    k
}

const KEEPER_AAD: &[u8] = b"emayl pin keeper v1";

fn keeper_read(dir: &Path) -> Option<Pepper> {
    use std::io::Read as _;
    let f = std::fs::File::open(keeper_path(dir)).ok()?;
    let mut buf = Vec::new();
    f.take(4096).read_to_end(&mut buf).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&buf).ok()?;
    if v.get("version")?.as_u64()? != 1 {
        return None;
    }
    let sealed = B64.decode(v.get("sealed")?.as_str()?).ok()?;
    let mut raw = open_raw(&keeper_key(), KEEPER_AAD, &sealed).ok()?;
    let out = (raw.len() == 32).then(|| {
        let mut k = Zeroizing::new([0_u8; 32]);
        k.copy_from_slice(&raw);
        k
    });
    raw.zeroize();
    out
}

fn keeper_write(dir: &Path, p: &Pepper) -> Result<()> {
    let sealed = seal_raw(&keeper_key(), KEEPER_AAD, &p[..])?;
    let bytes = serde_json::to_vec(&serde_json::json!({
        "version": 1,
        "sealed": B64.encode(sealed),
    }))
    .map_err(|e| Error::Vault(e.to_string()))?;
    crate::fsutil::write_atomic(&keeper_path(dir), &bytes)
}

fn store_get(secrets: &dyn SecretStore) -> Result<Option<Pepper>> {
    let Some(v) = secrets.get(&pepper_account()?, SecretKind::VaultKey)? else {
        return Ok(None);
    };
    let mut raw = B64
        .decode(v.expose_secret())
        .map_err(|_| Error::Vault("the stored PIN secret is damaged".into()))?;
    let out = (raw.len() == 32).then(|| {
        let mut k = Zeroizing::new([0_u8; 32]);
        k.copy_from_slice(&raw);
        k
    });
    raw.zeroize();
    Ok(out)
}

fn store_put(secrets: &dyn SecretStore, p: &Pepper) -> Result<()> {
    let enc = SecretString::from(B64.encode(&p[..]));
    secrets.set(&pepper_account()?, SecretKind::VaultKey, &enc)?;
    match store_get(secrets) {
        Ok(Some(back)) if back[..] == p[..] => Ok(()),
        _ => Err(Error::SecretStore("the PIN secret was not kept".into())),
    }
}

/// The secret of the PIN. Two keepers hold it, and either one is enough: the system's password
/// store and the sealed copy in `dir`. Whichever is missing is put back from the other, so a
/// loss in one place is repaired the next time the PIN is used.
fn pepper_get(dir: &Path, secrets: &dyn SecretStore) -> Result<Option<Pepper>> {
    let from_store = store_get(secrets);
    let from_file = keeper_read(dir);
    match (from_store, from_file) {
        (Ok(Some(p)), file) => {
            if file.as_ref().is_none_or(|f| f[..] != p[..]) {
                let _ = keeper_write(dir, &p);
            }
            Ok(Some(p))
        }
        (_, Some(f)) => {
            // The password store lost it (or could not be read): refill it, quietly.
            let _ = store_put(secrets, &f);
            Ok(Some(f))
        }
        (Ok(None), None) => Ok(None),
        (Err(e), None) => Err(e),
    }
}

/// The secret of the PIN: the existing one, or a new random one kept in both places (read back
/// from the store first). A PIN is refused (with the reason in plain words) only when neither
/// place can keep it.
fn pepper_for_new_pin(dir: &Path, secrets: &dyn SecretStore) -> Result<Pepper> {
    const NEEDS_STORE: &str =
        "A PIN could not be kept safely on this computer. Use at least 8 characters instead.";
    if let Ok(Some(p)) = pepper_get(dir, secrets) {
        return Ok(p);
    }
    let mut fresh = Zeroizing::new([0_u8; 32]);
    getrandom::fill(&mut fresh[..]).map_err(|e| Error::Vault(format!("no random numbers: {e}")))?;
    let in_store = store_put(secrets, &fresh).is_ok();
    let in_file =
        keeper_write(dir, &fresh).is_ok() && keeper_read(dir).is_some_and(|b| b[..] == fresh[..]);
    if in_store || in_file {
        Ok(fresh)
    } else {
        Err(Error::Vault(NEEDS_STORE.into()))
    }
}

/// Removes the secret of a PIN from both places.
fn pepper_delete(dir: &Path, secrets: &dyn SecretStore) {
    pepper_delete_store(secrets);
    let _ = std::fs::remove_file(keeper_path(dir));
}

fn pepper_delete_store(secrets: &dyn SecretStore) {
    if let Ok(account) = pepper_account() {
        let _ = secrets.delete(&account, SecretKind::VaultKey);
    }
}

// ---- passcode → key ------------------------------------------------------------------

fn derive_kek(
    passcode: &str,
    p: &KdfParams,
    pepper: Option<&Pepper>,
) -> Result<Zeroizing<[u8; 32]>> {
    if p.alg != "argon2id" {
        return Err(Error::Vault("unknown key derivation".into()));
    }
    if p.memory_kib > KDF_MAX_MEMORY_KIB
        || p.memory_kib < 8
        || p.passes == 0
        || p.passes > KDF_MAX_PASSES
        || p.lanes == 0
        || p.lanes > 16
    {
        return Err(Error::Vault("the key settings are out of range".into()));
    }
    let salt = B64
        .decode(&p.salt)
        .map_err(|_| Error::Vault("the key salt is damaged".into()))?;
    let params = argon2::Params::new(p.memory_kib, p.passes, p.lanes, Some(32))
        .map_err(|e| Error::Vault(format!("key settings: {e}")))?;
    let a = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut out = Zeroizing::new([0_u8; 32]);
    a.hash_password_into(passcode.as_bytes(), &salt, &mut out[..])
        .map_err(|e| Error::Vault(format!("key derivation: {e}")))?;
    let Some(pepper) = pepper else {
        return Ok(out);
    };
    // With a PIN the result is also keyed with the secret from the secret store.
    let mut mac = <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(&pepper[..])
        .map_err(|_| Error::Vault("key derivation failed".into()))?;
    mac.update(&out[..]);
    out.copy_from_slice(&mac.finalize().into_bytes());
    Ok(out)
}

fn new_params() -> Result<KdfParams> {
    let mut salt = [0_u8; 16];
    getrandom::fill(&mut salt).map_err(|e| Error::Vault(format!("no random numbers: {e}")))?;
    Ok(KdfParams {
        alg: "argon2id".into(),
        memory_kib: KDF_MEMORY_KIB,
        passes: KDF_PASSES,
        lanes: KDF_LANES,
        salt: B64.encode(salt),
    })
}

fn params_aad(p: &KdfParams, bound: bool) -> Vec<u8> {
    format!(
        "emayl-wrap-v1|{}|{}|{}|{}|{}{}",
        p.alg,
        p.memory_kib,
        p.passes,
        p.lanes,
        p.salt,
        if bound { "|pepper" } else { "" }
    )
    .into_bytes()
}

fn seal_raw(key: &[u8; 32], aad: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut nonce = [0_u8; NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(|e| Error::Vault(format!("no random numbers: {e}")))?;
    let ct = cipher
        .encrypt(&XNonce::from(nonce), Payload { msg: plain, aad })
        .map_err(|_| Error::Vault("encryption failed".into()))?;
    let mut out = Vec::with_capacity(1 + NONCE_LEN + ct.len());
    out.push(SEALED_VERSION);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Ok(out)
}

fn open_raw(key: &[u8; 32], aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>> {
    if sealed.len() < 1 + NONCE_LEN + TAG_LEN || sealed[0] != SEALED_VERSION {
        return Err(Error::Vault(
            "stored item is not in the expected form".into(),
        ));
    }
    let cipher = XChaCha20Poly1305::new(key.into());
    let nonce = XNonce::try_from(&sealed[1..=NONCE_LEN])
        .map_err(|_| Error::Vault("stored item is not in the expected form".into()))?;
    cipher
        .decrypt(
            &nonce,
            Payload {
                msg: &sealed[1 + NONCE_LEN..],
                aad,
            },
        )
        .map_err(|_| Error::Vault("stored item failed its integrity check".into()))
}

fn wrap(master: &MasterKey, passcode: &str, pepper: Option<&Pepper>) -> Result<VaultFile> {
    let params = new_params()?;
    let kek = derive_kek(passcode, &params, pepper)?;
    let bound = pepper.is_some();
    let sealed = seal_raw(&kek, &params_aad(&params, bound), &master.0[..])?;
    Ok(VaultFile {
        version: 1,
        mode: "passcode".into(),
        kdf: Some(params),
        wrapped: Some(B64.encode(sealed)),
        bound,
    })
}

/// The secret a file needs besides the passcode (only a PIN has one).
fn pepper_of(dir: &Path, f: &VaultFile, secrets: &dyn SecretStore) -> Result<Option<Pepper>> {
    if !f.bound {
        return Ok(None);
    }
    pepper_get(dir, secrets)?.map(Some).ok_or_else(|| {
        Error::Vault(
            "This PIN cannot open the saved mail any more: it was made on another computer or user account, or the system lost its hidden part. To start over, use “Delete everything and start over”: it removes everything EMAYL keeps on this computer. Mail on your servers is not affected."
                .into(),
        )
    })
}

fn unwrap_with(f: &VaultFile, passcode: &str, pepper: Option<&Pepper>) -> Result<MasterKey> {
    let (Some(params), Some(wrapped)) = (f.kdf.as_ref(), f.wrapped.as_ref()) else {
        return Err(Error::Vault("the key file is incomplete".into()));
    };
    let sealed = B64
        .decode(wrapped)
        .map_err(|_| Error::Vault("the key file is damaged".into()))?;
    let kek = derive_kek(passcode, params, pepper)?;
    let mut raw =
        open_raw(&kek, &params_aad(params, f.bound), &sealed).map_err(|_| Error::WrongPasscode)?;
    let ok = raw.len() == 32;
    let key = if ok {
        let mut k = Zeroizing::new([0_u8; 32]);
        k.copy_from_slice(&raw);
        Some(MasterKey(k))
    } else {
        None
    };
    raw.zeroize();
    key.ok_or_else(|| Error::Vault("the key has the wrong length".into()))
}

/// Why a passcode is not accepted for a *new* passcode, in plain words.
pub fn check_new_passcode(p: &str) -> std::result::Result<(), &'static str> {
    if is_pin(p) {
        return check_new_pin(p);
    }
    let n = p.chars().count();
    if n < MIN_PASSCODE_CHARS {
        return Err(
            "Use a PIN of 4 to 6 digits, or at least 8 characters (a few random words make a strong, easy passcode).",
        );
    }
    let mut chars = p.chars();
    if let Some(first) = chars.next()
        && p.chars().all(|c| c == first)
    {
        return Err("That passcode repeats one character. Choose something less guessable.");
    }
    let lower = p.to_lowercase();
    const COMMON: [&str; 12] = [
        "password",
        "12345678",
        "123456789",
        "1234567890",
        "qwertyui",
        "qwerty123",
        "iloveyou",
        "11111111",
        "00000000",
        "abcd1234",
        "password1",
        "letmein1",
    ];
    if COMMON.iter().any(|c| lower == *c) {
        return Err("That passcode is one of the most commonly used. Choose another.");
    }
    Ok(())
}

/// A PIN that is easy to guess is refused: one digit repeated, a run of digits up or down,
/// and the most used ones.
fn check_new_pin(p: &str) -> std::result::Result<(), &'static str> {
    let d: Vec<i32> = p
        .chars()
        .filter_map(|c| c.to_digit(10))
        .map(|v| v as i32)
        .collect();
    let step = d[1] - d[0];
    let run = d.windows(2).all(|w| w[1] - w[0] == step);
    if run && step.abs() <= 1 {
        return Err("That PIN is too easy to guess (repeated or counting digits). Choose another.");
    }
    const COMMON: [&str; 24] = [
        "1212", "2121", "1122", "1004", "2000", "2001", "1010", "2580", "6969", "1313", "7777",
        "1230", "0852", "1357", "2468", "1478", "1999", "2002", "1991", "1990", "121212", "112233",
        "654321", "159753",
    ];
    if COMMON.contains(&p) {
        return Err("That PIN is one of the most commonly used. Choose another.");
    }
    Ok(())
}

// ---- setting up and changing --------------------------------------------------------

/// First start: makes a new master key and keeps it in the system secret store.
/// Fails (and sets nothing up) when the secret store is not available.
pub fn setup_device(dir: &Path, secrets: &dyn SecretStore) -> Result<MasterKey> {
    let key = MasterKey::random()?;
    keystore_put(secrets, &key)?;
    // Check that it can be read back before relying on it.
    match keystore_get(secrets)? {
        Some(back) if back.0[..] == key.0[..] => {}
        _ => return Err(Error::SecretStore("the key could not be read back".into())),
    }
    write_file(
        dir,
        &VaultFile {
            version: 1,
            mode: "device".into(),
            kdf: None,
            wrapped: None,
            bound: false,
        },
    )?;
    Ok(key)
}

/// First start, with a passcode from the beginning.
pub fn setup_passcode(dir: &Path, passcode: &str, secrets: &dyn SecretStore) -> Result<MasterKey> {
    check_new_passcode(passcode).map_err(|m| Error::Vault(m.into()))?;
    let pepper = is_pin(passcode)
        .then(|| pepper_for_new_pin(dir, secrets))
        .transpose()?;
    let key = MasterKey::random()?;
    write_file(dir, &wrap(&key, passcode, pepper.as_ref())?)?;
    Ok(key)
}

/// Opens a vault that uses the system secret store.
pub fn load_device(dir: &Path, secrets: &dyn SecretStore) -> Result<MasterKey> {
    match read_file(dir)? {
        Some(f) if f.mode == "device" => keystore_get(secrets)?.ok_or_else(|| {
            Error::Vault(
                "the key that protects the local mail is missing from the system secret store"
                    .into(),
            )
        }),
        _ => Err(Error::InvalidState(
            "the vault does not use the secret store",
        )),
    }
}

/// Opens a vault that uses a passcode.
pub fn unlock_passcode(dir: &Path, passcode: &str, secrets: &dyn SecretStore) -> Result<MasterKey> {
    match read_file(dir)? {
        Some(f) if f.mode == "passcode" => {
            let pepper = pepper_of(dir, &f, secrets)?;
            unwrap_with(&f, passcode, pepper.as_ref())
        }
        _ => Err(Error::InvalidState("the vault does not use a passcode")),
    }
}

/// Starts asking for a passcode (the master key stays the same, so nothing has to be
/// re-encrypted).
pub fn to_passcode(
    dir: &Path,
    master: &MasterKey,
    passcode: &str,
    secrets: &dyn SecretStore,
) -> Result<()> {
    check_new_passcode(passcode).map_err(|m| Error::Vault(m.into()))?;
    let pin = is_pin(passcode);
    let pepper = pin.then(|| pepper_for_new_pin(dir, secrets)).transpose()?;
    write_file(dir, &wrap(master, passcode, pepper.as_ref())?)?;
    // The key is no longer kept in the secret store.
    keystore_delete(secrets)
}

/// Stops asking for a passcode: the key goes back to the system secret store.
pub fn to_device(dir: &Path, master: &MasterKey, secrets: &dyn SecretStore) -> Result<()> {
    keystore_put(secrets, master)?;
    write_file(
        dir,
        &VaultFile {
            version: 1,
            mode: "device".into(),
            kdf: None,
            wrapped: None,
            bound: false,
        },
    )?;
    pepper_delete(dir, secrets);
    Ok(())
}

/// Changes the passcode. The old one must be right.
pub fn change_passcode(dir: &Path, old: &str, new: &str, secrets: &dyn SecretStore) -> Result<()> {
    check_new_passcode(new).map_err(|m| Error::Vault(m.into()))?;
    let Some(f) = read_file(dir)? else {
        return Err(Error::InvalidState("no passcode is set"));
    };
    let old_pepper = pepper_of(dir, &f, secrets)?;
    let master = unwrap_with(&f, old, old_pepper.as_ref())?;
    let pin = is_pin(new);
    let pepper = pin.then(|| pepper_for_new_pin(dir, secrets)).transpose()?;
    write_file(dir, &wrap(&master, new, pepper.as_ref())?)?;
    if !pin {
        pepper_delete(dir, secrets);
    }
    Ok(())
}

/// Forgets the key for good (used when the passcode is lost or the key has gone missing):
/// the protected mail copies on this computer can no longer be read and must be deleted.
pub fn reset(dir: &Path, secrets: &dyn SecretStore) -> Result<()> {
    let _ = keystore_delete(secrets);
    pepper_delete(dir, secrets);
    match std::fs::remove_file(file_path(dir)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(crate::fsutil::io_err(&file_path(dir), e)),
    }
}

// ---- working with the keys ----------------------------------------------------------

struct Keys {
    enc: Zeroizing<[u8; 32]>,
    index: Zeroizing<[u8; 32]>,
}

/// HKDF-Expand (RFC 5869) with SHA-256 for one 32-byte block; the master key is already a
/// uniformly random key, which is what that step requires.
fn expand(master: &[u8; 32], info: &str) -> Result<Zeroizing<[u8; 32]>> {
    let mut mac = <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(master)
        .map_err(|_| Error::Vault("key length".into()))?;
    mac.update(info.as_bytes());
    mac.update(&[1]);
    let out = mac.finalize().into_bytes();
    let mut k = Zeroizing::new([0_u8; 32]);
    k.copy_from_slice(&out);
    Ok(k)
}

/// The keys in use while the program is unlocked. Cheap to clone and share; locking
/// overwrites them for every holder.
#[derive(Clone, Default)]
pub struct Vault {
    keys: Arc<RwLock<Option<Arc<Keys>>>>,
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vault")
            .field("unlocked", &self.is_unlocked())
            .finish()
    }
}

impl Vault {
    /// A locked vault.
    pub fn locked() -> Self {
        Self::default()
    }

    /// A vault that is already open (tests).
    #[cfg(test)]
    pub(crate) fn open_for_tests() -> Self {
        let v = Self::locked();
        let _ = v.unlock(&MasterKey::for_tests(7));
        v
    }

    pub fn unlock(&self, master: &MasterKey) -> Result<()> {
        let keys = Keys {
            enc: expand(&master.0, "emayl/v1/seal")?,
            index: expand(&master.0, "emayl/v1/index")?,
        };
        *self
            .keys
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(keys));
        Ok(())
    }

    /// Forgets the keys. Anything still holding a copy of the `Arc` for an operation in
    /// progress finishes with it; nothing new can start.
    pub fn lock(&self) {
        *self
            .keys
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    pub fn is_unlocked(&self) -> bool {
        self.keys
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    }

    fn current(&self) -> Result<Arc<Keys>> {
        self.keys
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .ok_or(Error::Locked)
    }

    /// Seals `plain` for the place called `label` (for example `"subject"`).
    pub fn seal(&self, label: &str, plain: &[u8]) -> Result<Vec<u8>> {
        let k = self.current()?;
        seal_raw(&k.enc, label.as_bytes(), plain)
    }

    /// Opens something sealed for `label`. Any change to the bytes is an error.
    pub fn open(&self, label: &str, sealed: &[u8]) -> Result<Vec<u8>> {
        let k = self.current()?;
        open_raw(&k.enc, label.as_bytes(), sealed)
    }

    /// A value that is the same for the same input under this key, and reveals nothing
    /// about the input: used to look things up (message ids) without storing them.
    pub fn index(&self, label: &str, value: &str) -> Result<String> {
        let k = self.current()?;
        let mut mac = <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(&k.index[..])
            .map_err(|_| Error::Vault("key length".into()))?;
        mac.update(label.as_bytes());
        mac.update(&[0]);
        mac.update(value.as_bytes());
        let tag = mac.finalize().into_bytes();
        let mut s = String::with_capacity(32);
        for b in &tag[..16] {
            s.push_str(&format!("{b:02x}"));
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemorySecretStore;

    /// A secret store that cannot keep anything (a locked-down or broken desktop).
    struct BrokenSecretStore;
    impl SecretStore for BrokenSecretStore {
        fn set(&self, _: &AccountId, _: SecretKind, _: &SecretString) -> Result<()> {
            Err(Error::SecretStore("no store".into()))
        }
        fn get(&self, _: &AccountId, _: SecretKind) -> Result<Option<SecretString>> {
            Err(Error::SecretStore("no store".into()))
        }
        fn delete(&self, _: &AccountId, _: SecretKind) -> Result<()> {
            Ok(())
        }
    }

    fn dir() -> tempdir::Dir {
        tempdir::Dir::new()
    }

    /// A small temporary folder that removes itself.
    mod tempdir {
        use std::path::{Path, PathBuf};
        pub struct Dir(PathBuf);
        impl Dir {
            pub fn new() -> Self {
                let p = std::env::temp_dir().join(format!("emayl-vault-{}", uuid::Uuid::new_v4()));
                std::fs::create_dir_all(&p).unwrap();
                Self(p)
            }
            pub fn path(&self) -> &Path {
                &self.0
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    #[test]
    fn seal_and_open_round_trip_and_are_bound_to_their_place() {
        let v = Vault::open_for_tests();
        let sealed = v.seal("subject", b"Quarterly numbers").unwrap();
        assert_ne!(&sealed[..], b"Quarterly numbers");
        assert!(!String::from_utf8_lossy(&sealed).contains("Quarterly"));
        assert_eq!(v.open("subject", &sealed).unwrap(), b"Quarterly numbers");
        // Moved to another column: refused.
        assert!(v.open("preview", &sealed).is_err());
        // Two seals of the same text differ (fresh nonce each time).
        assert_ne!(sealed, v.seal("subject", b"Quarterly numbers").unwrap());
        // Empty text works.
        let e = v.seal("subject", b"").unwrap();
        assert_eq!(v.open("subject", &e).unwrap(), b"");
    }

    #[test]
    fn any_change_to_a_sealed_item_is_noticed() {
        let v = Vault::open_for_tests();
        let sealed = v.seal("body", b"some text").unwrap();
        for i in 0..sealed.len() {
            let mut bad = sealed.clone();
            bad[i] ^= 0x01;
            assert!(v.open("body", &bad).is_err(), "byte {i}");
        }
        assert!(v.open("body", &sealed[..sealed.len() - 1]).is_err());
        assert!(v.open("body", &[]).is_err());
    }

    #[test]
    fn a_locked_vault_refuses_everything_and_locking_forgets_the_keys() {
        let v = Vault::open_for_tests();
        let sealed = v.seal("x", b"abc").unwrap();
        let copy = v.clone();
        v.lock();
        assert!(
            !v.is_unlocked() && !copy.is_unlocked(),
            "all holders are locked"
        );
        assert!(matches!(v.open("x", &sealed), Err(Error::Locked)));
        assert!(matches!(v.seal("x", b"a"), Err(Error::Locked)));
        assert!(matches!(v.index("x", "a"), Err(Error::Locked)));
        // A different key cannot read it.
        let other = Vault::locked();
        other.unlock(&MasterKey::for_tests(9)).unwrap();
        assert!(other.open("x", &sealed).is_err());
    }

    #[test]
    fn lookup_values_are_stable_secret_and_separate_per_label() {
        let v = Vault::open_for_tests();
        let a = v.index("message-id", "<abc@example.com>").unwrap();
        assert_eq!(a, v.index("message-id", "<abc@example.com>").unwrap());
        assert_ne!(a, v.index("message-id", "<abd@example.com>").unwrap());
        assert_ne!(a, v.index("thread", "<abc@example.com>").unwrap());
        assert_eq!(a.len(), 32);
        assert!(!a.contains("example"));
        let other = Vault::locked();
        other.unlock(&MasterKey::for_tests(9)).unwrap();
        assert_ne!(a, other.index("message-id", "<abc@example.com>").unwrap());
    }

    #[test]
    fn a_passcode_unlocks_and_a_wrong_one_does_not() {
        let d = dir();
        assert_eq!(setup(d.path()).unwrap(), Setup::None);
        let secrets = MemorySecretStore::new();
        let key = setup_passcode(d.path(), "correct horse battery", &secrets).unwrap();
        assert_eq!(setup(d.path()).unwrap(), Setup::Passcode);
        let again = unlock_passcode(d.path(), "correct horse battery", &secrets).unwrap();
        assert_eq!(key.0[..], again.0[..]);
        assert!(matches!(
            unlock_passcode(d.path(), "correct horse batterY", &secrets),
            Err(Error::WrongPasscode)
        ));
        // The file does not contain the key or the passcode.
        let text = std::fs::read_to_string(file_path(d.path())).unwrap();
        assert!(!text.contains("correct horse"));
        assert!(text.contains("argon2id"));
    }

    #[test]
    fn changing_the_passcode_keeps_the_same_key() {
        let d = dir();
        let secrets = MemorySecretStore::new();
        let key = setup_passcode(d.path(), "first passcode here", &secrets).unwrap();
        change_passcode(
            d.path(),
            "first passcode here",
            "second passcode there",
            &secrets,
        )
        .unwrap();
        assert!(matches!(
            unlock_passcode(d.path(), "first passcode here", &secrets),
            Err(Error::WrongPasscode)
        ));
        let k = unlock_passcode(d.path(), "second passcode there", &secrets).unwrap();
        assert_eq!(key.0[..], k.0[..]);
        // A wrong old passcode changes nothing.
        assert!(
            change_passcode(d.path(), "nope nope nope", "third passcode now", &secrets).is_err()
        );
        assert!(unlock_passcode(d.path(), "second passcode there", &secrets).is_ok());
    }

    #[test]
    fn moving_between_device_and_passcode_keeps_the_key() {
        let d = dir();
        let secrets = MemorySecretStore::new();
        let key = setup_device(d.path(), &secrets).unwrap();
        assert_eq!(setup(d.path()).unwrap(), Setup::Device);
        assert_eq!(load_device(d.path(), &secrets).unwrap().0[..], key.0[..]);
        to_passcode(d.path(), &key, "a long passcode here", &secrets).unwrap();
        assert_eq!(setup(d.path()).unwrap(), Setup::Passcode);
        assert!(
            keystore_get(&secrets).unwrap().is_none(),
            "no longer kept in the secret store"
        );
        let back = unlock_passcode(d.path(), "a long passcode here", &secrets).unwrap();
        assert_eq!(back.0[..], key.0[..]);
        to_device(d.path(), &back, &secrets).unwrap();
        assert_eq!(setup(d.path()).unwrap(), Setup::Device);
        assert_eq!(load_device(d.path(), &secrets).unwrap().0[..], key.0[..]);
    }

    #[test]
    fn a_missing_device_key_is_reported_and_reset_clears_everything() {
        let d = dir();
        let secrets = MemorySecretStore::new();
        let _ = setup_device(d.path(), &secrets).unwrap();
        keystore_delete(&secrets).unwrap();
        let e = load_device(d.path(), &secrets).unwrap_err();
        assert!(e.to_string().contains("missing"), "{e}");
        reset(d.path(), &secrets).unwrap();
        assert_eq!(setup(d.path()).unwrap(), Setup::None);
        // Resetting twice is fine.
        reset(d.path(), &secrets).unwrap();
    }

    #[test]
    fn new_passcodes_must_be_long_enough_and_not_trivial() {
        assert!(check_new_passcode("short").is_err());
        assert!(check_new_passcode("aaaaaaaaaa").is_err());
        assert!(check_new_passcode("Password").is_err());
        assert!(check_new_passcode("12345678").is_err());
        assert!(check_new_passcode("blue lamp seven tiger").is_ok());
        assert!(check_new_passcode("ünïcödé-pässwörd").is_ok());
        assert!(setup_passcode(dir().path(), "short", &MemorySecretStore::new()).is_err());
    }

    #[test]
    fn damaged_or_hostile_key_files_are_refused_without_a_crash() {
        let d = dir();
        let p = file_path(d.path());
        for bad in [
            "".to_owned(),
            "{".to_owned(),
            r#"{"version":2,"mode":"device"}"#.to_owned(),
            r#"{"version":1,"mode":"banana"}"#.to_owned(),
            r#"{"version":1,"mode":"passcode"}"#.to_owned(),
            // Settings that would use many gigabytes of memory.
            r#"{"version":1,"mode":"passcode","kdf":{"alg":"argon2id","memory_kib":4000000000,"passes":3,"lanes":1,"salt":"AAAAAAAAAAAAAAAAAAAAAA=="},"wrapped":"AAAA"}"#.to_owned(),
            r#"{"version":1,"mode":"passcode","kdf":{"alg":"argon2id","memory_kib":65536,"passes":0,"lanes":1,"salt":"AAAAAAAAAAAAAAAAAAAAAA=="},"wrapped":"AAAA"}"#.to_owned(),
            "x".repeat(40_000),
        ] {
            std::fs::write(&p, &bad).unwrap();
            let r = setup(d.path()).and_then(|s| match s {
                Setup::Passcode => {
                    unlock_passcode(d.path(), "whatever it is", &MemorySecretStore::new())
                        .map(|_| ())
                }
                _ => Ok(()),
            });
            assert!(
                r.is_err() || setup(d.path()).is_ok_and(|s| s != Setup::Passcode),
                "{}",
                &bad[..bad.len().min(40)]
            );
        }
    }

    #[test]
    fn a_pin_is_accepted_when_it_is_not_easy_to_guess() {
        for ok in ["4829", "0731", "905213", "7391"] {
            assert!(check_new_passcode(ok).is_ok(), "{ok}");
        }
        for bad in [
            "0000", "1111", "1234", "4321", "9876", "1212", "2580", "123456", "654321", "112233",
        ] {
            assert!(check_new_passcode(bad).is_err(), "{bad}");
        }
        // Too short, too long for a PIN (and then judged as a passcode), or not only digits.
        for bad in ["482", "48", "", "4829x", "48 29"] {
            assert!(check_new_passcode(bad).is_err(), "{bad:?}");
        }
        assert!(
            check_new_passcode("4829157").is_err(),
            "7 digits: neither a PIN nor 8 characters"
        );
        assert!(check_new_passcode("48291576").is_ok());
        assert!(is_pin("4829") && is_pin("48291") && is_pin("482915"));
        assert!(!is_pin("４８２９"), "only ASCII digits");
    }

    #[test]
    fn a_pin_needs_the_secret_of_this_computer_so_copied_files_are_not_enough() {
        let d = dir();
        let secrets = MemorySecretStore::new();
        let key = setup_passcode(d.path(), "4829", &secrets).unwrap();
        assert_eq!(setup(d.path()).unwrap(), Setup::Passcode);
        let text = std::fs::read_to_string(file_path(d.path())).unwrap();
        assert!(
            text.contains("\"bound\": true") && !text.contains("4829"),
            "{text}"
        );

        // The right PIN on this computer.
        let again = unlock_passcode(d.path(), "4829", &secrets).unwrap();
        assert_eq!(key.0[..], again.0[..]);
        assert!(matches!(
            unlock_passcode(d.path(), "4830", &secrets),
            Err(Error::WrongPasscode)
        ));

        // The same files with the right PIN on a computer without the secret: no way in, and the
        // reason is told (it is not counted as a wrong PIN).
        let elsewhere = MemorySecretStore::new();
        TEST_MACHINE.with(|m| *m.borrow_mut() = Some("another computer".into()));
        match unlock_passcode(d.path(), "4829", &elsewhere) {
            Err(Error::Vault(why)) => assert!(why.contains("another computer"), "{why}"),
            other => panic!("{other:?}"),
        }
        // Trying every PIN with a made-up secret finds nothing either.
        let fake = MemorySecretStore::new();
        let other = dir();
        let _ = pepper_for_new_pin(other.path(), &fake).unwrap();
        for pin in ["0731", "4829", "1357"] {
            assert!(unlock_passcode(d.path(), pin, &fake).is_err());
        }
        TEST_MACHINE.with(|m| *m.borrow_mut() = None);
    }

    #[test]
    fn a_pin_still_opens_the_mail_when_the_password_store_lost_its_part() {
        let d = dir();
        let secrets = MemorySecretStore::new();
        let key = setup_passcode(d.path(), "4829", &secrets).unwrap();
        // The system forgets its part (what happened after a restart): the sealed copy is used
        // and the system's store is filled again.
        pepper_delete_store(&secrets);
        assert!(store_get(&secrets).unwrap().is_none());
        let back = unlock_passcode(d.path(), "4829", &secrets).unwrap();
        assert_eq!(key.0[..], back.0[..]);
        assert!(store_get(&secrets).unwrap().is_some(), "put back");
        // The sealed copy is lost instead: the store's part is used and the copy is made again.
        std::fs::remove_file(keeper_path(d.path())).unwrap();
        assert_eq!(
            unlock_passcode(d.path(), "4829", &secrets).unwrap().0[..],
            key.0[..]
        );
        assert!(keeper_read(d.path()).is_some(), "made again");
        // The store cannot even be read (locked, not started yet): the copy carries on.
        assert_eq!(
            unlock_passcode(d.path(), "4829", &BrokenSecretStore)
                .unwrap()
                .0[..],
            key.0[..]
        );
        // A wrong PIN is still just a wrong PIN.
        pepper_delete_store(&secrets);
        assert!(matches!(
            unlock_passcode(d.path(), "4830", &secrets),
            Err(Error::WrongPasscode)
        ));
        // Both gone: the reason is told in words, and the way out.
        pepper_delete(d.path(), &secrets);
        match unlock_passcode(d.path(), "4829", &secrets) {
            Err(Error::Vault(why)) => {
                assert!(why.contains("start over"), "{why}");
                assert!(!why.contains("password store"), "{why}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_sealed_copy_is_damage_proof_and_hides_the_secret() {
        let d = dir();
        let secrets = MemorySecretStore::new();
        let key = setup_passcode(d.path(), "4829", &secrets).unwrap();
        let secret = store_get(&secrets).unwrap().unwrap();
        let text = std::fs::read(keeper_path(d.path())).unwrap();
        let plain_b64 = B64.encode(&secret[..]);
        assert!(!String::from_utf8_lossy(&text).contains(&plain_b64));
        // Garbage, a huge file, or a wrong version is "no copy", never a crash.
        for junk in [
            &b"not json"[..],
            &[0xff; 9000][..],
            br#"{"version":2,"sealed":"AAAA"}"#,
        ] {
            std::fs::write(keeper_path(d.path()), junk).unwrap();
            assert!(keeper_read(d.path()).is_none());
            assert_eq!(
                unlock_passcode(d.path(), "4829", &secrets).unwrap().0[..],
                key.0[..],
                "the store's part is enough"
            );
        }
    }

    #[test]
    fn a_pin_works_without_a_password_store_and_is_refused_only_when_nothing_can_keep_it() {
        let d = dir();
        let broken = BrokenSecretStore;
        // No password store at all: the sealed copy keeps the PIN's secret.
        let key = setup_passcode(d.path(), "4829", &broken).unwrap();
        assert_eq!(
            unlock_passcode(d.path(), "4829", &broken).unwrap().0[..],
            key.0[..]
        );
        // Neither place can keep it (no store, and the folder cannot be written): refused.
        let nowhere = d.path().join("missing").join("deeper");
        let err = setup_passcode(&nowhere, "4829", &broken)
            .unwrap_err()
            .to_string();
        assert!(err.contains("8 characters"), "{err}");
        assert_eq!(setup(&nowhere).unwrap(), Setup::None, "nothing was set up");
        // A long passcode needs neither the store nor the copy.
        assert!(setup_passcode(d.path(), "blue lamp seven tiger", &broken).is_ok());
    }

    #[test]
    fn changing_between_a_pin_and_a_long_passcode_keeps_the_key_and_the_secret_follows() {
        let d = dir();
        let secrets = MemorySecretStore::new();
        let key = setup_passcode(d.path(), "blue lamp seven tiger", &secrets).unwrap();
        assert!(pepper_get(d.path(), &secrets).unwrap().is_none());
        change_passcode(d.path(), "blue lamp seven tiger", "4829", &secrets).unwrap();
        assert!(pepper_get(d.path(), &secrets).unwrap().is_some());
        assert_eq!(
            unlock_passcode(d.path(), "4829", &secrets).unwrap().0[..],
            key.0[..]
        );
        change_passcode(d.path(), "4829", "905213", &secrets).unwrap();
        assert_eq!(
            unlock_passcode(d.path(), "905213", &secrets).unwrap().0[..],
            key.0[..]
        );
        change_passcode(d.path(), "905213", "green door eleven fox", &secrets).unwrap();
        assert!(
            pepper_get(d.path(), &secrets).unwrap().is_none(),
            "no longer needed"
        );
        assert_eq!(
            unlock_passcode(d.path(), "green door eleven fox", &secrets)
                .unwrap()
                .0[..],
            key.0[..]
        );
        // Back to the device key: the secret of a PIN is gone as well.
        change_passcode(d.path(), "green door eleven fox", "7391", &secrets).unwrap();
        to_device(d.path(), &key, &secrets).unwrap();
        assert!(pepper_get(d.path(), &secrets).unwrap().is_none());
        assert_eq!(setup(d.path()).unwrap(), Setup::Device);
    }
}
