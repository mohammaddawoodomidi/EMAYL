// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Slows down passcode guessing made through the program itself.
//!
//! The passcode already makes every guess expensive (see `vault`). This adds a waiting time
//! after repeated wrong entries, so a script that types guesses into the window or into the
//! unlock call cannot try thousands of them. The count is kept in a small file in the data
//! folder, so closing and reopening the program does not start it over.
//!
//! What this does not do: someone who can already change files in the data folder can reset
//! the count, but such a person can copy the encrypted files and guess elsewhere anyway; there
//! only the cost of each guess helps.

use std::path::{Path, PathBuf};

/// Wrong entries that cost no waiting (typing mistakes).
const FREE_TRIES: u32 = 4;
/// The longest wait, in seconds.
const MAX_WAIT: u64 = 3600;
const FILE: &str = "unlock-attempts";

/// Seconds to wait after `fails` wrong entries in a row.
pub fn delay_for(fails: u32) -> u64 {
    match fails {
        0..=FREE_TRIES => 0,
        5 => 30,
        6 => 60,
        7 => 300,
        8 => 900,
        _ => MAX_WAIT,
    }
}

fn path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

/// (wrong entries in a row, unix time when the next try is allowed). A missing or damaged
/// file means no waiting.
fn read(dir: &Path) -> (u32, i64) {
    let Ok(text) = std::fs::read_to_string(path(dir)) else {
        return (0, 0);
    };
    let mut parts = text.split_whitespace();
    let fails = parts.next().and_then(|s| s.parse().ok());
    let until = parts.next().and_then(|s| s.parse().ok());
    match (fails, until) {
        (Some(f), Some(u)) => (f, u),
        _ => (0, 0),
    }
}

/// Seconds still to wait before a passcode may be tried (0 = now).
pub fn wait_left(dir: &Path, now: i64) -> u64 {
    let (_, until) = read(dir);
    // A file that asks for more than the longest wait was edited or the clock was moved.
    let until = until.min(now.saturating_add(MAX_WAIT as i64));
    u64::try_from(until.saturating_sub(now)).unwrap_or(0)
}

/// Notes a wrong entry.
pub fn record_failure(dir: &Path, now: i64) {
    let (fails, _) = read(dir);
    let fails = fails.saturating_add(1);
    let until = now.saturating_add(i64::try_from(delay_for(fails)).unwrap_or(0));
    let file = path(dir);
    let _ = std::fs::write(&file, format!("{fails} {until}\n"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600));
    }
}

/// Notes a right entry: the count starts over.
pub fn record_success(dir: &Path) {
    let _ = std::fs::remove_file(path(dir));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("emayl-guess-{}", crate::fsutil::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_waits_grow_and_stop_at_an_hour() {
        let all: Vec<u64> = (0..12).map(delay_for).collect();
        assert_eq!(all[..5], [0, 0, 0, 0, 0]);
        assert!(all.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(all[11], 3600);
        assert_eq!(delay_for(u32::MAX), 3600);
    }

    #[test]
    fn typing_mistakes_are_free_then_the_waiting_starts_and_a_right_entry_resets() {
        let d = tmp();
        let now = 1_000_000;
        for _ in 0..4 {
            record_failure(&d, now);
            assert_eq!(wait_left(&d, now), 0);
        }
        record_failure(&d, now);
        assert_eq!(wait_left(&d, now), 30);
        assert_eq!(wait_left(&d, now + 10), 20);
        assert_eq!(wait_left(&d, now + 31), 0);
        record_failure(&d, now + 31);
        assert_eq!(wait_left(&d, now + 31), 60);
        record_success(&d);
        assert_eq!(wait_left(&d, now + 31), 0);
        record_failure(&d, now + 31);
        assert_eq!(wait_left(&d, now + 31), 0, "the count started over");
    }

    #[test]
    fn the_count_survives_a_restart_and_odd_files_mean_no_waiting() {
        let d = tmp();
        for _ in 0..5 {
            record_failure(&d, 100);
        }
        // "Restart": nothing is kept in memory, only the file.
        assert_eq!(wait_left(&d, 100), 30);
        std::fs::write(path(&d), "garbage").unwrap();
        assert_eq!(wait_left(&d, 100), 0);
        std::fs::write(path(&d), "9 99999999999999").unwrap();
        assert_eq!(
            wait_left(&d, 100),
            3600,
            "a made-up far date is cut to the longest wait"
        );
        assert_eq!(wait_left(&d.join("missing"), 100), 0);
    }
}
