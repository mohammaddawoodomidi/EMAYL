// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! The licence and the copyright notices must not get lost: every source file of this program
//! starts with them, and the files they point to are present.

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn every_source_file_carries_the_licence_and_copyright_lines() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    rust_files(&root, &mut files);
    assert!(files.len() > 100, "the source files were not found");
    let mut bad = Vec::new();
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap_or_default();
        let mut lines = text.lines();
        let ok = lines.next() == Some("// SPDX-License-Identifier: GPL-3.0-only")
            && lines
                .next()
                .is_some_and(|l| l.starts_with("// Copyright (C) 2026 MDO and Claude"));
        if !ok {
            bad.push(f.display().to_string());
        }
    }
    assert!(bad.is_empty(), "files without the header: {bad:?}");
}

/// Reads a text file; a missing file is reported by name in the failure.
fn read_text(path: &Path) -> String {
    let bytes = std::fs::read(path);
    assert!(
        bytes.is_ok(),
        "{} cannot be read: {bytes:?}",
        path.display()
    );
    String::from_utf8_lossy(&bytes.unwrap_or_default()).into_owned()
}

#[test]
fn the_licence_files_are_present_and_agree() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let licence = read_text(&root.join("LICENSE"));
    assert!(licence.contains("GNU GENERAL PUBLIC LICENSE") && licence.contains("Version 3"));
    let notice = read_text(&root.join("NOTICE"));
    assert!(
        notice.contains("MDO") && notice.contains("Claude"),
        "NOTICE does not name its owners; it starts: {:?}",
        notice.chars().take(80).collect::<String>()
    );
    let manifest = read_text(&root.join("Cargo.toml"));
    assert!(manifest.contains("license = \"GPL-3.0-only\""));
    assert!(root.join("THIRD-PARTY-LICENSES.txt").is_file());
}
