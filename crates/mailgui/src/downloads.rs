// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Saving a received attachment where the person chooses.
//!
//! There is no default folder: every save opens the system "Save as" window. The file name
//! offered there comes from a stranger, so it is cleaned first (Windows device names,
//! trailing dots). The person picks the place and the name, and the system window asks
//! before replacing a file. On Windows the file is marked as coming from the internet so
//! that SmartScreen and Office protected view treat it with suspicion, as they do for
//! browser downloads.

use std::io::Write;
use std::path::Path;

use mailcore::compose::sanitize_filename;

const RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// A name that is safe on Windows and Linux alike.
pub fn safe_local_name(name: &str) -> String {
    let n = sanitize_filename(name);
    let n = n.trim_end_matches(['.', ' ']).to_owned();
    let n = if n.is_empty() {
        "attachment".to_owned()
    } else {
        n
    };
    // Windows ignores spaces before the extension ("CON .txt" is still the console) and also
    // reserves the superscript forms (COM¹, LPT²...), so compare on a cleaned-up stem.
    let stem: String = n
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_lowercase()
        .chars()
        .map(|c| match c {
            '\u{b9}' => '1',
            '\u{b2}' => '2',
            '\u{b3}' => '3',
            other => other,
        })
        .collect();
    if RESERVED.contains(&stem.as_str()) {
        format!("_{n}")
    } else {
        n
    }
}

/// Writes `data` to the file the person chose. The system window has already asked about
/// replacing an existing file, so the file is replaced here. Never executable.
pub fn save_to(path: &Path, data: &[u8]) -> Result<(), String> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Never executable, whatever the file claims to be.
        o.mode(0o644);
    }
    let mut f = o
        .open(path)
        .map_err(|e| format!("Could not save the file ({e}). Check that the disk is not full."))?;
    let written = f.write_all(data).and_then(|()| f.flush());
    if let Err(e) = written {
        return Err(format!(
            "Could not save the file ({e}). Check that the disk is not full."
        ));
    }
    drop(f);
    mark_from_internet(path);
    Ok(())
}

#[cfg(windows)]
fn mark_from_internet(path: &Path) {
    // The "Mark of the Web": an alternate data stream that Windows reads.
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
}

#[cfg(not(windows))]
fn mark_from_internet(_path: &Path) {}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("emayl-dl-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn names_are_made_safe() {
        assert_eq!(safe_local_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_local_name("C:\\x\\evil.exe"), "evil.exe");
        assert_eq!(safe_local_name("con.txt"), "_con.txt");
        assert_eq!(safe_local_name("NUL"), "_NUL");
        assert_eq!(safe_local_name("CON .txt"), "_CON .txt");
        assert_eq!(safe_local_name("COM\u{b9}.txt"), "_COM\u{b9}.txt");
        assert_eq!(safe_local_name("lpt\u{b3}"), "_lpt\u{b3}");
        assert_eq!(safe_local_name("console.txt"), "console.txt");
        assert_eq!(safe_local_name("report. . "), "report");
        assert_eq!(safe_local_name("..."), "attachment");
        assert_eq!(safe_local_name(""), "attachment");
        assert!(safe_local_name(&"a".repeat(500)).chars().count() <= 120);
    }

    #[test]
    fn the_file_goes_exactly_where_the_person_chose() {
        let d = tmp("chosen");
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("mine.pdf");
        save_to(&p, b"one").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"one");
        // Choosing the same file again (after the system window asked) replaces it.
        save_to(&p, b"two!").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"two!");
        // A folder that is not there is an honest error, not a silent success.
        assert!(save_to(&d.join("missing").join("x.pdf"), b"x").is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn saved_files_are_never_executable() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("mode");
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("run.sh");
        save_to(&p, b"#!/bin/sh\n").unwrap();
        let mode = std::fs::metadata(p).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0);
        std::fs::remove_dir_all(d).unwrap();
    }
}
