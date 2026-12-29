// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Linux and other Unix systems: plays a WAV file with the first of the usual sound players that
//! is installed. The players are started from their fixed places (not found through `PATH`, which
//! another program could have changed), with nothing but the file's name as an argument.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::PlayError;

/// Where the players live, and what each one is told. PipeWire first, then PulseAudio, then ALSA
/// itself; the last is for macOS.
const FOLDERS: [&str; 4] = [
    "/usr/bin",
    "/bin",
    "/usr/local/bin",
    "/run/current-system/sw/bin",
];
const PLAYERS: [(&str, &[&str]); 4] = [
    ("pw-play", &[]),
    ("paplay", &[]),
    ("aplay", &["-q"]),
    ("afplay", &[]),
];

/// The longest a player may take. The sounds are about a second long.
const LIMIT: Duration = Duration::from_secs(6);

/// A sound file only this user can read, removed when it is no longer needed.
struct TempSound {
    path: PathBuf,
}

impl TempSound {
    fn create(wav: &[u8]) -> Option<Self> {
        // The user's private runtime folder when there is one (it is only open to this user).
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|d| d.is_absolute() && d.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let path = dir.join(format!("emayl-tone-{}-{nanos}.wav", std::process::id()));
        let mut file: File = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .ok()?;
        if file.write_all(wav).and_then(|()| file.flush()).is_err() {
            let _ = std::fs::remove_file(&path);
            return None;
        }
        Some(Self { path })
    }
}

impl Drop for TempSound {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn find(player: &str) -> Option<PathBuf> {
    FOLDERS
        .iter()
        .map(|f| Path::new(f).join(player))
        .find(|p| p.is_file())
}

/// Runs one player to the end; true if it said it played the file.
fn run(player: &Path, args: &[&str], file: &Path) -> bool {
    let Ok(mut child) = Command::new(player)
        .args(args)
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if started.elapsed() < LIMIT => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

pub fn play_blocking(wav: &[u8]) -> Result<(), PlayError> {
    let Some(file) = TempSound::create(wav) else {
        return Err(PlayError::NoDevice);
    };
    let mut found = false;
    for (name, args) in PLAYERS {
        let Some(path) = find(name) else {
            continue;
        };
        found = true;
        if run(&path, args, &file.path) {
            return Ok(());
        }
    }
    Err(if found {
        PlayError::NoDevice
    } else {
        PlayError::NoPlayer
    })
}
