// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Removing everything the program keeps on this computer: saved passwords and keys (also those
//! of the program's old name), the mail database, the settings, the address book and anything
//! left in the temporary folder. Run by the Windows uninstaller (`emayl --purge-data`) and by
//! Settings > "Delete all EMAYL data". Mail on the mail servers is never touched.

use std::path::{Path, PathBuf};

use mailcore::account::AccountId;
use mailcore::secrets::{SecretKind, SecretStore};

/// What was removed, and what could not be.
#[derive(Debug, Default)]
pub struct Report {
    pub secrets: usize,
    pub folders: usize,
    pub temp_items: usize,
    /// In words, without any account name or address.
    pub problems: Vec<String>,
}

/// What to remove.
#[derive(Debug, Default, Clone)]
pub struct Plan {
    pub accounts: Vec<AccountId>,
    /// Folders of the program (config, data, cache, ...). Only folders that have the program's
    /// name in their path are ever deleted.
    pub folders: Vec<PathBuf>,
    pub temp: PathBuf,
}

/// A folder is only deleted when its path names the program: a wrong guess about a platform's
/// folders must never reach the person's own files.
fn is_ours(p: &Path) -> bool {
    p.components().any(|c| {
        let c = c.as_os_str().to_string_lossy().to_lowercase();
        c == "emayl" || c == "rustmail"
    })
}

/// Runs the plan: the files first (the mail copy matters most, and must go even if the system's
/// password store is slow or waiting for the person to unlock it), then the saved passwords.
/// Nothing here stops at the first problem: everything that can be removed is.
pub fn run(plan: &Plan, stores: &[&dyn SecretStore]) -> Report {
    let mut r = remove_files(plan);
    let s = remove_secrets(plan, stores);
    r.secrets = s.secrets;
    r.problems.extend(s.problems);
    r
}

/// The folders and temporary leftovers.
pub fn remove_files(plan: &Plan) -> Report {
    let mut r = Report::default();
    for dir in &plan.folders {
        if !is_ours(dir) {
            r.problems
                .push("A folder was skipped because it does not look like ours.".to_owned());
            continue;
        }
        match std::fs::remove_dir_all(dir) {
            Ok(()) => r.folders += 1,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => r
                .problems
                .push("A folder of the program could not be removed.".to_owned()),
        }
        // The company-level folder above it (…\emayl) goes too, if nothing else is in it.
        for parent in dir.ancestors().skip(1).take(2) {
            if is_ours(parent) {
                let _ = std::fs::remove_dir(parent);
            }
        }
    }
    r.temp_items = sweep_temp(&plan.temp, None);
    r
}

/// The saved passwords, sign-ins and keys in the system's password store.
pub fn remove_secrets(plan: &Plan, stores: &[&dyn SecretStore]) -> Report {
    let mut r = Report::default();
    for store in stores {
        for id in &plan.accounts {
            for kind in [
                SecretKind::Password,
                SecretKind::OAuthRefreshToken,
                SecretKind::VaultKey,
            ] {
                match store.delete(id, kind) {
                    Ok(()) => r.secrets += 1,
                    Err(_) => r
                        .problems
                        .push("A saved password could not be removed from the system.".to_owned()),
                }
            }
        }
        if mailcore::vault::forget_device_key(*store).is_err() {
            r.problems
                .push("The key for the saved mail could not be removed.".to_owned());
        }
    }
    // The system's store may not be there at all (no desktop password store): one note is enough.
    r.problems.sort();
    r.problems.dedup();
    r
}

/// Removes the program's leftovers in the temporary folder (`emayl-…`). With `keep_pid`, the
/// ones that belong to that running copy stay.
pub fn sweep_temp(temp: &Path, keep_pid: Option<u32>) -> usize {
    let Ok(rd) = std::fs::read_dir(temp) else {
        return 0;
    };
    let mut n = 0;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.starts_with("emayl-") {
            continue;
        }
        if keep_pid.is_some_and(|pid| name.ends_with(&format!("-{pid}"))) {
            continue;
        }
        let path = e.path();
        let ok = match e.file_type() {
            Ok(t) if t.is_dir() => std::fs::remove_dir_all(&path).is_ok(),
            Ok(_) => std::fs::remove_file(&path).is_ok(),
            Err(_) => false,
        };
        if ok {
            n += 1;
        }
    }
    n
}

/// Everything this program has on this computer, under its current and its old name.
pub fn platform_plan() -> Plan {
    let mut plan = Plan {
        temp: std::env::temp_dir(),
        ..Plan::default()
    };
    for (qualifier, org, app) in [("dev", "emayl", "EMAYL"), ("dev", "rustmail", "Rustmail")] {
        let Some(d) = directories::ProjectDirs::from(qualifier, org, app) else {
            continue;
        };
        if let Ok(reg) =
            mailcore::registry::AccountRegistry::open(d.config_dir().join("accounts.toml"))
        {
            plan.accounts
                .extend(reg.accounts().iter().map(|a| a.id.clone()));
        }
        let mut dirs = vec![
            d.config_dir().to_owned(),
            d.data_dir().to_owned(),
            d.data_local_dir().to_owned(),
            d.cache_dir().to_owned(),
        ];
        dirs.extend(d.state_dir().map(Path::to_owned));
        dirs.extend(d.runtime_dir().map(Path::to_owned));
        for dir in dirs {
            if !plan.folders.contains(&dir) {
                plan.folders.push(dir);
            }
        }
    }
    plan.accounts.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    plan.accounts.dedup_by(|a, b| a.as_str() == b.as_str());
    plan
}

/// The system's password store, under the current and the old name.
pub fn platform_stores() -> Vec<mailcore::secrets::KeyringStore> {
    ["dev.emayl.EMAYL", "dev.rustmail.Rustmail"]
        .iter()
        .map(|s| mailcore::secrets::KeyringStore::new(s))
        .collect()
}

/// `emayl --purge-data [--wait-for-exit]`: removes everything, without opening a window. With
/// the second word it first waits (up to 30 s) until the running copy has closed, so that its
/// files are not in use.
pub fn run_cli(wait: bool, restart: bool) -> std::process::ExitCode {
    let plan = platform_plan();
    if wait {
        let dir = crate::services::Paths::platform_default().map(|p| p.data);
        for _ in 0..120 {
            if dir
                .as_deref()
                .is_none_or(|d| !mailcore::instance::is_running(d))
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
    let files = remove_files(&plan);
    for p in &files.problems {
        eprintln!("{p}");
    }
    // The system's password store may wait for the person to unlock it (or for a prompt nobody
    // sees): give it a while, then end anyway; the files are already gone.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let stores = platform_stores();
        let refs: Vec<&dyn SecretStore> = stores.iter().map(|s| s as &dyn SecretStore).collect();
        let _ = tx.send(remove_secrets(&plan, &refs));
    });
    match rx.recv_timeout(std::time::Duration::from_secs(20)) {
        Ok(r) => {
            for p in &r.problems {
                eprintln!("{p}");
            }
        }
        Err(_) => {
            eprintln!("The password store did not answer; saved passwords may remain.")
        }
    }
    if restart {
        // Everything is gone: the program starts again as if it had just been installed.
        let _ = spawn_detached(&[]);
    }
    std::process::ExitCode::SUCCESS
}

/// Starts this program again as a separate process, without a console and not tied to this one.
fn spawn_detached(args: &[&str]) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // No console window, and not tied to this program's own window.
        cmd.creation_flags(0x0800_0000 | 0x0000_0008);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .is_ok()
}

/// Starts the removal as a separate program and returns; the caller then closes the window, and
/// the removal waits for that. With `restart`, the program is started again, empty, when the
/// removal is done.
pub fn start_after_exit(restart: bool) -> bool {
    if restart {
        spawn_detached(&["--purge-data", "--wait-for-exit", "--then-start"])
    } else {
        spawn_detached(&["--purge-data", "--wait-for-exit"])
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use mailcore::secrets::MemorySecretStore;
    use secrecy::SecretString;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("emayl-purge-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn everything_of_the_program_goes_and_nothing_else() {
        let root = tmp("all");
        let org = root.join("emayl");
        let data = org.join("EMAYL").join("data");
        let cfg = org.join("EMAYL").join("config");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(data.join("mail.db"), b"x").unwrap();
        std::fs::write(cfg.join("accounts.toml"), b"x").unwrap();
        let other = root.join("Documents");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("mine.txt"), b"keep").unwrap();
        // Leftovers in the temporary folder, and a stranger's file there.
        let temp = root.join("temp");
        std::fs::create_dir_all(temp.join("emayl-old-1")).unwrap();
        std::fs::write(temp.join("emayl-old-1").join("a"), b"x").unwrap();
        std::fs::write(temp.join("emayl-x"), b"x").unwrap();
        std::fs::write(temp.join("other.txt"), b"keep").unwrap();

        let id = AccountId::generate();
        let store = MemorySecretStore::new();
        store
            .set(
                &id,
                SecretKind::Password,
                &SecretString::from("pw".to_owned()),
            )
            .unwrap();
        store
            .set(
                &id,
                SecretKind::VaultKey,
                &SecretString::from("k".to_owned()),
            )
            .unwrap();

        let plan = Plan {
            accounts: vec![id.clone()],
            folders: vec![data.clone(), cfg.clone(), root.join("Documents")],
            temp: temp.clone(),
        };
        let r = run(&plan, &[&store]);
        assert!(store.get(&id, SecretKind::Password).unwrap().is_none());
        assert!(store.get(&id, SecretKind::VaultKey).unwrap().is_none());
        assert!(!data.exists() && !cfg.exists());
        assert!(!org.exists(), "the empty folder above goes as well");
        assert_eq!(r.folders, 2);
        assert_eq!(r.temp_items, 2);
        assert!(!temp.join("emayl-old-1").exists() && !temp.join("emayl-x").exists());
        // A folder that is not ours is refused, even when it is in the plan.
        assert!(other.join("mine.txt").exists());
        assert!(
            r.problems
                .iter()
                .any(|p| p.contains("does not look like ours"))
        );
        assert!(temp.join("other.txt").exists());
        // Running it again on nothing is quiet.
        let again = run(&plan, &[&store]);
        assert_eq!(again.folders, 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_running_copys_own_temporary_files_can_be_kept() {
        let temp = tmp("keep");
        std::fs::write(temp.join("emayl-att-42"), b"x").unwrap();
        std::fs::write(temp.join("emayl-att-7"), b"x").unwrap();
        assert_eq!(sweep_temp(&temp, Some(42)), 1);
        assert!(temp.join("emayl-att-42").exists());
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn the_plan_for_this_platform_only_names_the_programs_own_folders() {
        let plan = platform_plan();
        assert!(!plan.folders.is_empty());
        for f in &plan.folders {
            assert!(is_ours(f), "{f:?}");
        }
    }
}
