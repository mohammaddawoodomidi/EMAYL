// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
use super::search::{test_expression, test_parse_date};
use super::*;
use crate::imap::{Folder, FolderRole, MessageFlags};

fn key() -> crate::vault::MasterKey {
    crate::vault::MasterKey::for_tests(3)
}

fn tmp() -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("emayl-store-{}", crate::fsutil::new_id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn folder(raw: &str, role: FolderRole) -> Folder {
    Folder {
        raw_name: raw.into(),
        display_name: raw.into(),
        delimiter: Some("/".into()),
        role,
        selectable: true,
    }
}

fn store_with_inbox() -> (Store, i64) {
    let s = Store::open_in_memory().unwrap();
    let f = s
        .upsert_folders(
            "a1",
            &[
                folder("INBOX", FolderRole::Inbox),
                folder("Sent", FolderRole::Sent),
            ],
            true,
        )
        .unwrap();
    let id = f.iter().find(|f| f.raw_name == "INBOX").unwrap().id;
    (s, id)
}

fn msg(uid: u32, subject: &str, from: &str, date: i64) -> NewMessage {
    NewMessage {
        uid,
        message_id: Some(format!("m{uid}@x")),
        subject: subject.into(),
        from_name: from.into(),
        from_addr: format!("{}@example.com", from.to_lowercase()),
        to: "Me <me@example.org>".into(),
        date,
        ..NewMessage::default()
    }
}

fn one(s: &Store, q: &str) -> Vec<SearchHit> {
    s.search(
        &SearchQuery::parse(q),
        &SearchScope::Everywhere,
        SearchSort::Newest,
        50,
    )
    .unwrap()
}

#[test]
fn sqlite_build_has_expected_features() {
    let s = Store::open_in_memory().unwrap();
    let opts: Vec<String> = s
        .with(|c| {
            let mut st = c.prepare("PRAGMA compile_options")?;
            Ok(st
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<_>>()?)
        })
        .unwrap();
    assert!(
        opts.iter().any(|o| o == "ENABLE_FTS5"),
        "FTS5 missing: {opts:?}"
    );
    assert!(
        !opts.iter().any(|o| o == "ENABLE_RTREE"),
        "R-Tree should be off: {opts:?}"
    );
    assert!(
        opts.iter().any(|o| o == "OMIT_LOAD_EXTENSION"),
        "extension loading should be off: {opts:?}"
    );
    let v = s.sqlite_version().unwrap();
    let nums: Vec<u32> = v.split('.').filter_map(|p| p.parse().ok()).collect();
    assert!(nums >= vec![3, 54, 1], "SQLite too old: {v}");
}

#[test]
fn double_quoted_strings_are_errors_not_literals() {
    // DQS=0: a mistyped column name must fail instead of silently becoming a string.
    let s = Store::open_in_memory().unwrap();
    let r = s.with(|c| Ok(c.query_row("SELECT \"nosuchcolumn\"", [], |r| r.get::<_, String>(0))?));
    assert!(r.is_err());
}

#[test]
fn pragmas_are_applied() {
    let dir = tmp();
    let s = Store::open(dir.as_path()).unwrap();
    s.with(|c| {
        let mode: String = c.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
        assert_eq!(mode, "wal");
        let sync: i64 = c.query_row("PRAGMA synchronous", [], |r| r.get(0))?;
        assert_eq!(sync, 2, "FULL");
        let fk: i64 = c.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
        assert_eq!(fk, 1);
        Ok(())
    })
    .unwrap();
    s.full_check().unwrap();
}

#[test]
fn the_notes_of_the_removed_open_notices_feature_are_dropped_from_old_databases() {
    let dir = tmp();
    {
        let s = Store::open(dir.as_path()).unwrap();
        // What an earlier version left behind.
        s.with(|c| {
            c.execute_batch(
                "CREATE TABLE tracking_relay (id INTEGER PRIMARY KEY, base BLOB, secret BLOB);
                 CREATE TABLE tracked (token TEXT PRIMARY KEY, account TEXT, msg_key TEXT);
                 CREATE INDEX tracked_by_message ON tracked (account, msg_key);
                 INSERT INTO tracked VALUES ('t', 'a1', 'k');",
            )?;
            Ok(())
        })
        .unwrap();
    }
    let s = Store::open(dir.as_path()).unwrap();
    let left: i64 = s
        .with(|c| {
            Ok(c.query_row(
                "SELECT count(*) FROM sqlite_master WHERE name IN ('tracked', 'tracking_relay', 'tracked_by_message')",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(left, 0);
    // And a new database never has them.
    let fresh = Store::open_in_memory().unwrap();
    let any: i64 = fresh
        .with(|c| {
            Ok(c.query_row(
                "SELECT count(*) FROM sqlite_master WHERE name LIKE 'track%'",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(any, 0);
}

#[test]
fn reopen_keeps_data_and_newer_version_is_refused() {
    let dir = tmp();
    {
        let s = Store::open(dir.as_path()).unwrap();
        s.unlock(&key()).unwrap();
        let f = s
            .upsert_folders("a1", &[folder("INBOX", FolderRole::Inbox)], true)
            .unwrap();
        s.insert_messages(f[0].id, &[msg(1, "hello", "Ann", 100)])
            .unwrap();
        s.maintain().unwrap();
    }
    let s = Store::open(dir.as_path()).unwrap();
    s.unlock(&key()).unwrap();
    assert_eq!(
        s.uids_in_folder(s.folders("a1").unwrap()[0].id).unwrap(),
        vec![1]
    );
    s.with(|c| {
        c.pragma_update(None, "user_version", 99)?;
        Ok(())
    })
    .unwrap();
    drop(s);
    let err = Store::open_or_recover(dir.as_path()).unwrap_err();
    assert!(err.to_string().contains("newer version"), "{err}");
    assert!(
        dir.as_path().join("mail.db").exists(),
        "newer database must be left alone"
    );
}

#[test]
fn damaged_database_is_set_aside_and_replaced() {
    let dir = tmp();
    std::fs::write(dir.as_path().join("mail.db"), vec![0xAB; 5000]).unwrap();
    let (s, rec) = Store::open_or_recover(dir.as_path()).unwrap();
    match rec {
        Recovery::Recreated { backup, .. } => assert!(backup.exists()),
        Recovery::None => panic!("expected recovery"),
    }
    s.upsert_folders("a1", &[folder("INBOX", FolderRole::Inbox)], true)
        .unwrap();
    assert_eq!(s.folders("a1").unwrap().len(), 1);
}

#[test]
fn folders_upsert_and_removal_rules() {
    let (s, inbox) = store_with_inbox();
    s.insert_messages(inbox, &[msg(1, "x", "Ann", 1)]).unwrap();
    // An empty list never deletes anything.
    s.upsert_folders("a1", &[], true).unwrap();
    assert_eq!(s.folders("a1").unwrap().len(), 2);
    // A list without "Sent" removes it; INBOX and its mail stay.
    let f = s
        .upsert_folders("a1", &[folder("INBOX", FolderRole::Inbox)], true)
        .unwrap();
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].total, 1);
    assert_eq!(f[0].unread, 1);
    // Removing INBOX removes its messages and search entries.
    s.upsert_folders("a1", &[folder("Other", FolderRole::Other)], true)
        .unwrap();
    assert!(one(&s, "x").is_empty());
    let orphans: i64 = s
        .with(|c| Ok(c.query_row("SELECT COUNT(*) FROM search", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(orphans, 0);
}

#[test]
fn insert_is_idempotent_and_indexed() {
    let (s, inbox) = store_with_inbox();
    assert_eq!(
        s.insert_messages(
            inbox,
            &[
                msg(1, "Quarterly report", "Ann", 10),
                msg(2, "Lunch", "Bob", 20)
            ]
        )
        .unwrap(),
        2
    );
    assert_eq!(
        s.insert_messages(inbox, &[msg(1, "Quarterly report", "Ann", 10)])
            .unwrap(),
        0
    );
    let hits = one(&s, "quart");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].message.uid, 1);
    assert_eq!(one(&s, "from:bob").len(), 1);
    assert_eq!(one(&s, "from:bob lunch").len(), 1);
    assert_eq!(one(&s, "from:ann lunch").len(), 0);
    assert_eq!(one(&s, "subject:lunch").len(), 1);
    assert_eq!(one(&s, "to:me").len(), 2);
}

#[test]
fn diacritics_and_case_are_ignored() {
    let (s, inbox) = store_with_inbox();
    s.insert_messages(inbox, &[msg(1, "Café Müller Straße", "Zoë", 10)])
        .unwrap();
    assert_eq!(one(&s, "cafe").len(), 1);
    assert_eq!(one(&s, "MULLER").len(), 1);
    assert_eq!(one(&s, "from:zoe").len(), 1);
}

#[test]
fn query_text_cannot_inject_fts_syntax() {
    let (s, inbox) = store_with_inbox();
    s.insert_messages(inbox, &[msg(1, "alpha beta", "Ann", 10)])
        .unwrap();
    for q in [
        "alpha OR beta",
        "alpha NOT beta",
        "NEAR(alpha beta)",
        "\"unbalanced",
        "alpha*",
        "{subject}: alpha",
        "^alpha",
        "alpha AND (",
        "a\"b\"\"c",
        "-alpha",
        ")(*&^%$#@!",
        "col:val:more",
        "from:",
        "in:nowhere",
        "before:2026-13-45",
        "\u{0}\u{1}\u{2}",
        "'; DROP TABLE messages; --",
    ] {
        let r = s.search(
            &SearchQuery::parse(q),
            &SearchScope::Everywhere,
            SearchSort::Relevance,
            10,
        );
        assert!(r.is_ok(), "query {q:?} failed: {:?}", r.err());
    }
    // "OR" is a plain word here, so it does not widen the search.
    assert_eq!(one(&s, "alpha OR gamma").len(), 0);
    let n: i64 = s
        .with(|c| Ok(c.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn expression_shape() {
    let q = SearchQuery::parse("hello \"big wolf\" from:ann wor");
    assert_eq!(
        test_expression(&q).unwrap(),
        "\"hello\" \"big wolf\" sender : \"ann\" \"wor\"*"
    );
    let q = SearchQuery::parse("hello \"big wolf\"");
    assert_eq!(
        test_expression(&q).unwrap(),
        "\"hello\" \"big wolf\"",
        "a quoted last term is not a prefix"
    );
    assert!(test_expression(&SearchQuery::parse("is:unread")).is_none());
    assert!(SearchQuery::parse("   ").is_empty());
    assert!(SearchQuery::parse("!!! ???").is_empty());
    let long = "a ".repeat(100);
    assert!(
        test_expression(&SearchQuery::parse(&long))
            .unwrap()
            .matches('"')
            .count()
            <= 2 * 20 + 2
    );
}

#[test]
fn filters_work_without_text() {
    let (s, inbox) = store_with_inbox();
    let mut a = msg(1, "one", "Ann", 1_794_873_600 - 10);
    a.flags = FLAG_SEEN;
    let mut b = msg(2, "two", "Bob", 1_794_873_600 + 10);
    b.maybe_attachments = true;
    s.insert_messages(inbox, &[a, b]).unwrap();
    assert_eq!(one(&s, "is:unread").len(), 1);
    assert_eq!(one(&s, "is:read")[0].message.uid, 1);
    assert_eq!(one(&s, "has:attachment")[0].message.uid, 2);
    assert_eq!(one(&s, "before:2026-11-17")[0].message.uid, 1);
    assert_eq!(one(&s, "after:2026-11-17")[0].message.uid, 2);
    assert_eq!(one(&s, "in:inbox").len(), 2);
    assert_eq!(one(&s, "in:sent").len(), 0);
}

#[test]
fn dates() {
    assert_eq!(test_parse_date("2026-11-17"), Some(1_794_873_600));
    assert_eq!(test_parse_date("1970-01-01"), Some(0));
    assert_eq!(test_parse_date("2024-02-29"), Some(1_709_164_800));
    assert_eq!(test_parse_date("2025-02-29"), None);
    assert_eq!(test_parse_date("2026-00-10"), None);
    assert_eq!(
        test_parse_date("2026-1-5"),
        Some(test_parse_date("2026-01-05").unwrap())
    );
    assert_eq!(test_parse_date("nonsense"), None);
    assert_eq!(test_parse_date("2026-11-17-3"), None);
}

#[test]
fn junk_and_trash_are_hidden_unless_asked() {
    let s = Store::open_in_memory().unwrap();
    let f = s
        .upsert_folders(
            "a1",
            &[
                folder("INBOX", FolderRole::Inbox),
                folder("Spam", FolderRole::Junk),
                folder("Bin", FolderRole::Trash),
            ],
            true,
        )
        .unwrap();
    for (i, fr) in f.iter().enumerate() {
        s.insert_messages(
            fr.id,
            &[msg(1, "needle", "Ann", 10 + i64::try_from(i).unwrap())],
        )
        .unwrap();
    }
    assert_eq!(one(&s, "needle").len(), 1);
    assert_eq!(one(&s, "needle in:junk").len(), 1);
    assert_eq!(one(&s, "needle in:trash").len(), 1);
    let trash = f.iter().find(|f| f.role == FolderRole::Trash).unwrap().id;
    let r = s
        .search(
            &SearchQuery::parse("needle"),
            &SearchScope::Folder(trash),
            SearchSort::Newest,
            10,
        )
        .unwrap();
    assert_eq!(r.len(), 1);
}

#[test]
fn deleting_leaves_no_search_orphans() {
    let (s, inbox) = store_with_inbox();
    s.insert_messages(
        inbox,
        &[msg(1, "alpha", "Ann", 1), msg(2, "beta", "Bob", 2)],
    )
    .unwrap();
    assert_eq!(s.delete_uids(inbox, &[1, 99]).unwrap(), 1);
    assert!(one(&s, "alpha").is_empty());
    assert_eq!(one(&s, "beta").len(), 1);
    s.full_check().unwrap();
    let (m, fts): (i64, i64) = s
        .with(|c| {
            Ok((
                c.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))?,
                c.query_row("SELECT COUNT(*) FROM search", [], |r| r.get(0))?,
            ))
        })
        .unwrap();
    assert_eq!(m, fts);
}

#[test]
fn body_is_stored_rendered_and_searchable() {
    let (s, inbox) = store_with_inbox();
    s.insert_messages(inbox, &[msg(1, "Plans", "Ann", 5)])
        .unwrap();
    let id = s.message_by_uid(inbox, 1).unwrap().unwrap().id;
    assert!(!s.message(id).unwrap().unwrap().has_body);
    let raw = b"From: Ann <ann@example.com>\r\nSubject: Plans\r\nContent-Type: text/plain\r\n\r\nWe meet near the lighthouse at   noon.\r\n";
    s.store_body(id, raw).unwrap();
    let m = s.message(id).unwrap().unwrap();
    assert!(m.has_body);
    assert_eq!(m.preview, "We meet near the lighthouse at noon.");
    assert_eq!(s.body(id).unwrap().unwrap(), raw);
    let hits = one(&s, "lighthouse");
    assert_eq!(hits.len(), 1);
    assert!(hits[0].snippet.text.contains("lighthouse"));
    assert!(!hits[0].snippet.highlights.is_empty());
    let h = &hits[0].snippet.highlights[0];
    assert!(
        hits[0].snippet.text[h.clone()]
            .to_lowercase()
            .starts_with("lighthouse")
    );
    // Trimming drops the raw bytes but keeps the search text.
    assert!(s.trim_bodies(0).unwrap() > 0);
    assert!(s.body(id).unwrap().is_none());
    assert!(!s.message(id).unwrap().unwrap().has_body);
    assert_eq!(one(&s, "lighthouse").len(), 1);
    // A full index rebuild keeps body text too.
    s.rebuild_search_index().unwrap();
    assert_eq!(one(&s, "lighthouse").len(), 1);
    assert_eq!(one(&s, "from:ann").len(), 1);
    s.full_check().unwrap();
}

#[test]
fn garbage_body_is_kept_without_crashing() {
    let (s, inbox) = store_with_inbox();
    s.insert_messages(inbox, &[msg(1, "x", "Ann", 5)]).unwrap();
    let id = s.message_by_uid(inbox, 1).unwrap().unwrap().id;
    s.store_body(id, &[0xFF, 0x00, 0xFE, b'\r', b'\n']).unwrap();
    assert!(s.body(id).unwrap().is_some());
    assert!(s.store_body(9999, b"x").is_err());
}

#[test]
fn threads_follow_replies_and_late_ancestors() {
    let (s, inbox) = store_with_inbox();
    let root = msg(1, "Topic", "Ann", 10);
    let mut reply = msg(2, "Re: Topic", "Bob", 20);
    reply.in_reply_to = Some("m1@x".into());
    reply.references = vec!["m1@x".into()];
    let mut third = msg(3, "Re: Topic", "Cy", 30);
    third.in_reply_to = Some("m2@x".into());
    third.references = vec!["m1@x".into(), "m2@x".into()];
    // Arrive out of order: the newest reply first, then root, then middle.
    s.insert_messages(inbox, &[third]).unwrap();
    s.insert_messages(inbox, &[root]).unwrap();
    s.insert_messages(inbox, &[reply]).unwrap();
    s.insert_messages(inbox, &[msg(4, "Other", "Dee", 40)])
        .unwrap();
    let threads = s
        .list_threads(&ListScope::Folder(inbox), false, None, 10)
        .unwrap();
    assert_eq!(threads.len(), 2);
    assert_eq!(threads[0].subject, "Other");
    assert_eq!(threads[1].count, 3);
    assert_eq!(threads[1].unread, 3);
    assert_eq!(threads[1].newest_date, 30);
    let all = s.thread_messages(&threads[1].thread_key).unwrap();
    assert_eq!(all.iter().map(|m| m.uid).collect::<Vec<_>>(), vec![1, 2, 3]);
}

#[test]
fn child_that_only_knows_its_parent_is_rejoined() {
    let (s, inbox) = store_with_inbox();
    // Y replies to X only; X replies to R. Y arrives before X.
    let mut y = msg(3, "Re: Re: T", "Cy", 30);
    y.in_reply_to = Some("m2@x".into());
    y.references = vec!["m2@x".into()];
    let mut x = msg(2, "Re: T", "Bob", 20);
    x.in_reply_to = Some("m1@x".into());
    x.references = vec!["m1@x".into()];
    s.insert_messages(inbox, &[y]).unwrap();
    s.insert_messages(inbox, &[x]).unwrap();
    let t = s
        .list_threads(&ListScope::Folder(inbox), false, None, 10)
        .unwrap();
    assert_eq!(t.len(), 1, "{t:?}");
    assert_eq!(t[0].count, 2);
}

#[test]
fn threads_do_not_cross_accounts() {
    let s = Store::open_in_memory().unwrap();
    let a = s
        .upsert_folders("a1", &[folder("INBOX", FolderRole::Inbox)], true)
        .unwrap()[0]
        .id;
    let b = s
        .upsert_folders("a2", &[folder("INBOX", FolderRole::Inbox)], true)
        .unwrap()[0]
        .id;
    let mut m1 = msg(1, "Same", "Ann", 1);
    m1.message_id = Some("shared@x".into());
    let mut m2 = m1.clone();
    m2.uid = 1;
    s.insert_messages(a, &[m1]).unwrap();
    s.insert_messages(b, &[m2]).unwrap();
    let all = s
        .list_threads(&ListScope::AllInboxes, false, None, 10)
        .unwrap();
    assert_eq!(all.len(), 2);
}

#[test]
fn message_list_pages_by_cursor() {
    let (s, inbox) = store_with_inbox();
    let batch: Vec<NewMessage> = (1..=25)
        .map(|i| msg(i, &format!("s{i}"), "Ann", i64::from(i / 5)))
        .collect();
    s.insert_messages(inbox, &batch).unwrap();
    let mut seen = Vec::new();
    let mut cursor = None;
    loop {
        let page = s
            .list_messages(&ListScope::Folder(inbox), false, cursor, 7)
            .unwrap();
        if page.is_empty() {
            break;
        }
        cursor = Some(page.last().unwrap().cursor());
        seen.extend(page.iter().map(|m| m.uid));
    }
    assert_eq!(seen.len(), 25, "ties on date must not skip or repeat rows");
    let mut sorted = seen.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), 25);
}

#[test]
fn thread_list_pages_by_cursor() {
    let (s, inbox) = store_with_inbox();
    let batch: Vec<NewMessage> = (1..=12)
        .map(|i| msg(i, &format!("s{i}"), "Ann", i64::from(i / 3)))
        .collect();
    s.insert_messages(inbox, &batch).unwrap();
    let mut n = 0;
    let mut cursor: Option<(i64, String)> = None;
    loop {
        let page = s
            .list_threads(&ListScope::Folder(inbox), false, cursor.clone(), 5)
            .unwrap();
        if page.is_empty() {
            break;
        }
        let l = page.last().unwrap();
        cursor = Some((l.newest_date, l.thread_key.clone()));
        n += page.len();
    }
    assert_eq!(n, 12);
}

#[test]
fn future_dates_are_not_believed() {
    use crate::imap::MessageSummary;
    let hdr = b"From: Spam <s@example.com>\r\nSubject: hi\r\nDate: Mon, 01 Jan 2035 00:00:00 +0000\r\nMessage-ID: <f@x>\r\n".to_vec();
    let sum = MessageSummary {
        uid: 1,
        flags: crate::imap::MessageFlags::default(),
        size: Some(10),
        internal_date: Some(1_794_873_600),
        header: hdr,
        header_truncated: false,
    };
    let m = NewMessage::from_summary(&sum);
    assert_eq!(m.date, 1_794_873_600);
    assert_eq!(m.message_id.as_deref(), Some("f@x"));
    assert_eq!(m.from_addr, "s@example.com");
}

#[test]
fn from_summary_handles_garbage_headers() {
    use crate::imap::MessageSummary;
    for h in [
        &b""[..],
        &b"\xff\xfe\x00garbage"[..],
        &b"Subject: \r\n"[..],
        &b"From: <<<>>>\r\nReferences: <a b> <c>\r\n"[..],
    ] {
        let sum = MessageSummary {
            uid: 7,
            flags: crate::imap::MessageFlags::default(),
            size: None,
            internal_date: None,
            header: h.to_vec(),
            header_truncated: false,
        };
        let m = NewMessage::from_summary(&sum);
        assert_eq!(m.uid, 7);
        assert_eq!(m.date, 0);
    }
}

#[test]
fn flag_updates_respect_waiting_local_changes() {
    let (s, inbox) = store_with_inbox();
    s.insert_messages(inbox, &[msg(1, "a", "Ann", 1), msg(2, "b", "Bob", 2)])
        .unwrap();
    s.queue_flag(inbox, 1, "\\Seen", true).unwrap();
    assert_eq!(
        s.message_by_uid(inbox, 1).unwrap().unwrap().flags & FLAG_SEEN,
        FLAG_SEEN
    );
    // The server still says "unread" for 1 (our change not sent yet) and "starred" for 2.
    let starred = MessageFlags {
        flagged: true,
        ..MessageFlags::default()
    };
    let changed = s
        .apply_flag_updates(inbox, &[(1, MessageFlags::default()), (2, starred)])
        .unwrap();
    assert_eq!(changed, 1);
    assert!(s.message_by_uid(inbox, 1).unwrap().unwrap().flags & FLAG_SEEN != 0);
    assert!(s.message_by_uid(inbox, 2).unwrap().unwrap().is_flagged());
}

#[test]
fn pending_ops_coalesce_and_validate() {
    let (s, inbox) = store_with_inbox();
    s.insert_messages(inbox, &[msg(1, "a", "Ann", 1)]).unwrap();
    s.queue_flag(inbox, 1, "\\Seen", true).unwrap();
    s.queue_flag(inbox, 1, "\\Seen", false).unwrap();
    s.queue_flag(inbox, 1, "\\Flagged", true).unwrap();
    let ops = s.pending_for_folder(inbox).unwrap();
    assert_eq!(ops.len(), 2);
    assert_eq!(ops[0].kind, OpKind::RemoveFlag);
    assert_eq!(ops[1].kind, OpKind::AddFlag);
    assert!(s.queue_flag(inbox, 1, "\\Bogus", true).is_err());
    assert!(s.queue_flag(inbox, 1, "bad flag", true).is_err());
    assert!(s.queue_flag(inbox, 1, "", true).is_err());
    assert!(s.queue_flag(inbox, 99, "\\Seen", true).is_err());
    assert!(s.queue_move(inbox, 1, "").is_err());
    assert_eq!(s.pending_count("a1").unwrap(), 2);
    assert_eq!(s.folders_with_pending("a1").unwrap(), vec![inbox]);
    s.complete_op(ops[0].id).unwrap();
    assert_eq!(s.pending_count("a1").unwrap(), 1);
}

#[test]
fn move_and_expunge_remove_locally_a_move_keeps_earlier_marks_and_an_expunge_drops_them() {
    let (s, inbox) = store_with_inbox();
    s.insert_messages(inbox, &[msg(1, "a", "Ann", 1), msg(2, "b", "Bob", 2)])
        .unwrap();
    s.queue_flag(inbox, 1, "\\Seen", true).unwrap();
    s.queue_move(inbox, 1, "Archive").unwrap();
    s.queue_expunge(inbox, 2).unwrap();
    assert!(s.uids_in_folder(inbox).unwrap().is_empty());
    assert!(one(&s, "a").is_empty());
    let ops = s.pending_for_folder(inbox).unwrap();
    assert_eq!(
        ops.iter().map(|o| o.kind).collect::<Vec<_>>(),
        // The mark set before the move is still sent (first, so the moved message arrives with
        // it); the message that is deleted for good has no marks left to send.
        vec![OpKind::AddFlag, OpKind::Move, OpKind::Expunge]
    );
    assert_eq!(ops[1].arg, "Archive");
}

#[test]
fn failing_ops_are_dropped_after_the_limit() {
    let (s, inbox) = store_with_inbox();
    s.insert_messages(inbox, &[msg(1, "a", "Ann", 1)]).unwrap();
    s.queue_flag(inbox, 1, "\\Seen", true).unwrap();
    let id = s.pending_for_folder(inbox).unwrap()[0].id;
    assert!(!s.fail_op(id, "boom", 3).unwrap());
    assert!(!s.fail_op(id, "boom", 3).unwrap());
    assert_eq!(s.pending_for_folder(inbox).unwrap()[0].attempts, 2);
    assert!(s.fail_op(id, "boom", 3).unwrap());
    assert!(s.pending_for_folder(inbox).unwrap().is_empty());
}

#[test]
fn reset_folder_clears_messages_and_pending() {
    let (s, inbox) = store_with_inbox();
    s.insert_messages(inbox, &[msg(1, "alpha", "Ann", 1)])
        .unwrap();
    s.queue_flag(inbox, 1, "\\Seen", true).unwrap();
    s.set_folder_state(
        inbox,
        FolderState {
            uid_validity: 5,
            uid_next: 2,
            highest_modseq: Some(9),
            floor_uid: 1,
            last_synced: 1,
        },
    )
    .unwrap();
    s.reset_folder(inbox).unwrap();
    let f = s.folder(inbox).unwrap().unwrap();
    assert_eq!((f.uid_validity, f.uid_next, f.total), (None, None, 0));
    assert!(s.pending_for_folder(inbox).unwrap().is_empty());
    assert!(one(&s, "alpha").is_empty());
}

#[test]
fn deleting_an_account_removes_everything_of_it() {
    let (s, inbox) = store_with_inbox();
    s.insert_messages(inbox, &[msg(1, "alpha", "Ann", 1)])
        .unwrap();
    s.queue_flag(inbox, 1, "\\Seen", true).unwrap();
    s.delete_account("a1").unwrap();
    assert!(s.folders("a1").unwrap().is_empty());
    let n: i64 = s.with(|c| Ok(c.query_row("SELECT (SELECT COUNT(*) FROM messages)+(SELECT COUNT(*) FROM search)+(SELECT COUNT(*) FROM pending_ops)+(SELECT COUNT(*) FROM bodies)", [], |r| r.get(0))?)).unwrap();
    assert_eq!(n, 0);
}

#[test]
fn very_long_fields_are_capped() {
    use crate::imap::MessageSummary;
    let long = "x".repeat(100_000);
    let hdr =
        format!("From: {long} <a@example.com>\r\nSubject: {long}\r\nTo: {long}@example.com\r\n")
            .into_bytes();
    let sum = MessageSummary {
        uid: 1,
        flags: crate::imap::MessageFlags::default(),
        size: None,
        internal_date: Some(5),
        header: hdr,
        header_truncated: false,
    };
    let m = NewMessage::from_summary(&sum);
    assert!(m.subject.chars().count() <= 500);
    assert!(m.from_name.chars().count() <= 500);
    assert!(m.to.chars().count() <= 2000);
}

#[test]
fn deleting_an_account_leaves_no_trace_in_the_rows_and_other_accounts_stay() {
    let s = Store::open_in_memory().unwrap();
    let folders = |acct: &str| {
        s.upsert_folders(acct, &[folder("INBOX", FolderRole::Inbox)], true)
            .unwrap()
    };
    let (a, b) = (folders("gone")[0].id, folders("kept")[0].id);
    s.insert_messages(a, &[msg(1, "private plans", "Ann", 10)])
        .unwrap();
    s.insert_messages(b, &[msg(1, "other plans", "Ben", 10)])
        .unwrap();
    s.delete_account("gone").unwrap();
    assert!(
        one(&s, "private").is_empty(),
        "search index must be empty too"
    );
    assert_eq!(one(&s, "other").len(), 1);
}

#[test]
fn start_up_cleanup_removes_only_accounts_that_no_longer_exist() {
    let s = Store::open_in_memory().unwrap();
    for (acct, word) in [("a", "alpha"), ("b", "bravo"), ("c", "charlie")] {
        let f = s
            .upsert_folders(acct, &[folder("INBOX", FolderRole::Inbox)], true)
            .unwrap();
        s.insert_messages(f[0].id, &[msg(1, &format!("note {word}"), "Ann", 10)])
            .unwrap();
    }
    assert_eq!(s.retain_accounts(&["a", "c"]).unwrap(), 1);
    assert!(one(&s, "bravo").is_empty());
    assert_eq!(one(&s, "alpha").len(), 1);
    assert_eq!(one(&s, "charlie").len(), 1);
    assert_eq!(s.retain_accounts(&["a", "c"]).unwrap(), 0);
}

#[test]
fn deleted_mail_is_overwritten_and_the_schema_is_not_trusted() {
    let s = Store::open_in_memory().unwrap();
    let pragma = |name: &str| -> i64 {
        s.with(|c| Ok(c.query_row(&format!("PRAGMA {name}"), [], |r| r.get(0))?))
            .unwrap()
    };
    assert_eq!(pragma("secure_delete"), 1, "ON, not FAST");
    assert_eq!(pragma("trusted_schema"), 0);
}

#[test]
fn the_text_of_a_deleted_account_is_not_left_in_the_database_files() {
    let dir = tmp();
    let s = Store::open(&dir).unwrap();
    s.unlock(&key()).unwrap();
    let f = s
        .upsert_folders("gone", &[folder("INBOX", FolderRole::Inbox)], true)
        .unwrap();
    let needle = "zebra-unique-marker-4711";
    s.insert_messages(f[0].id, &[msg(1, needle, "Ann", 10)])
        .unwrap();
    s.delete_account("gone").unwrap();
    // Look while the database is still open: closing it would fold the log in by itself
    // and hide the problem this test is about.
    for name in ["mail.db", "mail.db-wal"] {
        let bytes = std::fs::read(dir.join(name)).unwrap_or_default();
        assert!(
            !bytes.windows(needle.len()).any(|w| w == needle.as_bytes()),
            "{name} still contains deleted text"
        );
    }
}

#[cfg(unix)]
#[test]
fn database_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tmp();
    let s = Store::open(&dir).unwrap();
    s.unlock(&key()).unwrap();
    let f = s
        .upsert_folders("a", &[folder("INBOX", FolderRole::Inbox)], true)
        .unwrap();
    s.insert_messages(f[0].id, &[msg(1, "x", "Ann", 10)])
        .unwrap();
    let mode = |p: std::path::PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(dir.join("mail.db")), 0o600);
    for side in ["mail.db-wal", "mail.db-shm"] {
        let p = dir.join(side);
        if p.exists() {
            assert_eq!(mode(p), 0o600, "{side}");
        }
    }
}

#[test]
fn nothing_typed_into_the_search_box_can_break_the_search() {
    let (s, inbox) = store_with_inbox();
    s.insert_messages(
        inbox,
        &[msg(1, "alpha report", "Ann", 1), msg(2, "beta", "Bob", 2)],
    )
    .unwrap();
    let long = "word ".repeat(5000);
    let hostile: Vec<&str> = vec![
        "\"",
        "\"\"\"",
        "\"unclosed phrase",
        "alpha AND",
        "OR OR OR",
        "NOT",
        "NEAR(alpha beta, 2)",
        "alpha NEAR beta",
        "alpha*",
        "*",
        "^alpha",
        "-alpha",
        "(alpha",
        "alpha)",
        "{alpha}",
        "subject:",
        "from:",
        "from::",
        ":alpha",
        "search:alpha",
        "rank:alpha",
        "col1:alpha",
        "before:",
        "before:9999-99-99",
        "after:0000-00-00",
        "before:9999-12-31",
        "after:1970-01-01 before:1970-01-01",
        "in:",
        "in:nonexistent",
        "has:attachment",
        "is:unread is:read",
        "alpha'; DROP TABLE messages; --",
        "\0alpha",
        "al\0pha",
        "\u{202e}alpha",
        "\u{1F600}",
        "\u{0}\u{1}\u{2}",
        "%",
        "_",
        "\\",
        "alpha\r\nbeta",
        &long,
    ];
    for q in hostile {
        let parsed = SearchQuery::parse(q);
        let r = s.search(&parsed, &SearchScope::default(), SearchSort::default(), 50);
        assert!(r.is_ok(), "search for {q:?} failed: {:?}", r.err());
    }
    // The tables are all still there afterwards.
    assert_eq!(one(&s, "alpha").len(), 1);
    s.full_check().unwrap();
}

#[test]
fn messages_with_nul_and_control_characters_can_be_stored_and_found() {
    let (s, inbox) = store_with_inbox();
    let mut m = msg(1, "plans\0 for\u{7} lunch", "An\0n", 5);
    m.from_addr = "ann\0@example.com".into();
    s.insert_messages(inbox, &[m]).unwrap();
    let id = s.message_by_uid(inbox, 1).unwrap().unwrap().id;
    let raw = b"From: ann@example.com\r\nSubject: x\r\nContent-Type: text/plain\r\n\r\nmeet\0 at the\x07 lighthouse\r\n";
    s.store_body(id, raw).unwrap();
    assert_eq!(one(&s, "lighthouse").len(), 1);
    assert_eq!(one(&s, "lunch").len(), 1);
    s.full_check().unwrap();
}

#[test]
fn uncached_recent_lists_newest_small_messages_without_text() {
    let (s, inbox) = store_with_inbox();
    let mut big = msg(3, "Huge", "Cy", 30);
    big.size = Some(9_000_000);
    let mut small = msg(2, "Small", "Bob", 20);
    small.size = Some(4_000);
    s.insert_messages(
        inbox,
        &[
            msg(1, "Old", "Ann", 10),
            small,
            big,
            msg(4, "New", "Di", 40),
        ],
    )
    .unwrap();
    let id = |uid| s.message_by_uid(inbox, uid).unwrap().unwrap().id;
    // Newest first; the huge one is skipped; an unknown size is allowed.
    assert_eq!(
        s.uncached_recent(inbox, 1_000_000, 10).unwrap(),
        vec![id(4), id(2), id(1)]
    );
    // The limit applies after the filter.
    assert_eq!(
        s.uncached_recent(inbox, 1_000_000, 2).unwrap(),
        vec![id(4), id(2)]
    );
    // A message whose text is stored drops out of the list.
    let raw = b"From: a@example.com\r\nSubject: x\r\nContent-Type: text/plain\r\n\r\nhi\r\n";
    s.store_body(id(4), raw).unwrap();
    assert_eq!(
        s.uncached_recent(inbox, 1_000_000, 10).unwrap(),
        vec![id(2), id(1)]
    );
}

fn files_text(dir: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    ["mail.db", "mail.db-wal"]
        .iter()
        .map(|n| {
            (
                (*n).to_owned(),
                std::fs::read(dir.join(n)).unwrap_or_default(),
            )
        })
        .collect()
}

fn contains(bytes: &[u8], needle: &str) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

#[test]
fn mail_content_is_never_readable_in_the_database_files() {
    let dir = tmp();
    let s = Store::open(&dir).unwrap();
    s.unlock(&key()).unwrap();
    let f = s
        .upsert_folders("a1", &[folder("INBOX", FolderRole::Inbox)], true)
        .unwrap();
    let mut m = msg(1, "zebra-subject-4711", "Ann Sender", 100);
    m.from_addr = "ann.sender@zebra-domain.example".into();
    m.message_id = Some("<zebra-id-4711@zebra-host.example>".into());
    s.insert_messages(f[0].id, &[m]).unwrap();
    let id = s.message_by_uid(f[0].id, 1).unwrap().unwrap().id;
    let raw = b"From: ann.sender@zebra-domain.example\r\nSubject: zebra-subject-4711\r\n\
        Content-Type: text/plain\r\n\r\nThe zebra-body-4711 text.\r\n";
    s.store_body(id, raw).unwrap();
    // Look both before and after folding the log into the main file.
    let check = |when: &str| {
        for (name, bytes) in files_text(&dir) {
            for needle in [
                "zebra-subject",
                "zebra-body",
                "zebra-domain",
                "Ann Sender",
                "zebra-id",
                "zebra-host",
            ] {
                assert!(!contains(&bytes, needle), "{when}: {name} shows {needle}");
            }
        }
    };
    check("before");
    s.maintain().unwrap();
    check("after");
    // And yet everything reads back, and searching works.
    let back = s.message(id).unwrap().unwrap();
    assert_eq!(back.subject, "zebra-subject-4711");
    assert_eq!(back.from_addr, "ann.sender@zebra-domain.example");
    assert_eq!(s.body(id).unwrap().unwrap(), raw);
    let hits = s
        .search(
            &SearchQuery::parse("zebra-body"),
            &SearchScope::Everywhere,
            SearchSort::Newest,
            10,
        )
        .unwrap();
    assert_eq!(
        hits.len(),
        1,
        "body text is found through the in-memory index"
    );
}

#[test]
fn locking_stops_all_reading_and_empties_the_search_index() {
    let (s, inbox) = store_with_inbox();
    s.insert_messages(inbox, &[msg(1, "alpha report", "Ann", 5)])
        .unwrap();
    let q = SearchQuery::parse("alpha");
    assert_eq!(
        s.search(&q, &SearchScope::Everywhere, SearchSort::Newest, 10)
            .unwrap()
            .len(),
        1
    );
    s.lock();
    assert!(!s.is_unlocked());
    assert!(matches!(
        s.message_by_uid(inbox, 1),
        Err(crate::Error::Locked)
    ));
    assert!(matches!(
        s.list_threads(&ListScope::Folder(inbox), false, None, 10),
        Err(crate::Error::Locked)
    ));
    assert!(matches!(
        s.insert_messages(inbox, &[msg(2, "x", "Bob", 6)]),
        Err(crate::Error::Locked)
    ));
    // The in-memory index holds nothing now.
    let n: i64 = s
        .with(|c| Ok(c.query_row("SELECT count(*) FROM idx.search", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn unlocking_again_restores_reading_and_searching() {
    let dir = tmp();
    {
        let s = Store::open(&dir).unwrap();
        s.unlock(&key()).unwrap();
        let f = s
            .upsert_folders("a", &[folder("INBOX", FolderRole::Inbox)], true)
            .unwrap();
        s.insert_messages(f[0].id, &[msg(1, "quarterly numbers", "Ann", 5)])
            .unwrap();
        s.lock();
    }
    let s = Store::open(&dir).unwrap();
    assert!(!s.is_unlocked());
    s.unlock(&key()).unwrap();
    let hits = s
        .search(
            &SearchQuery::parse("quarterly"),
            &SearchScope::Everywhere,
            SearchSort::Newest,
            10,
        )
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].message.subject, "quarterly numbers");
}

#[test]
fn a_different_key_is_refused_instead_of_showing_unreadable_mail() {
    let dir = tmp();
    {
        let s = Store::open(&dir).unwrap();
        s.unlock(&key()).unwrap();
        let f = s
            .upsert_folders("a", &[folder("INBOX", FolderRole::Inbox)], true)
            .unwrap();
        s.insert_messages(f[0].id, &[msg(1, "private", "Ann", 5)])
            .unwrap();
    }
    let s = Store::open(&dir).unwrap();
    let err = s
        .unlock(&crate::vault::MasterKey::for_tests(4))
        .unwrap_err();
    assert!(err.to_string().contains("does not match"), "{err}");
    assert!(!s.is_unlocked(), "stays locked");
}

#[test]
fn a_damaged_item_shows_as_unreadable_and_a_damaged_body_is_fetched_again() {
    let (s, inbox) = store_with_inbox();
    s.insert_messages(
        inbox,
        &[msg(1, "fine subject", "Ann", 5), msg(2, "other", "Bob", 6)],
    )
    .unwrap();
    let id = s.message_by_uid(inbox, 1).unwrap().unwrap().id;
    s.store_body(id, b"Subject: x\r\n\r\nhello\r\n").unwrap();
    s.with(|c| {
        // Flip one byte inside the sealed subject, and inside the sealed body.
        c.execute("UPDATE messages SET subject = substr(subject,1,30) || CASE WHEN hex(substr(subject,31,1)) = '00' THEN x'01' ELSE x'00' END || substr(subject,32) WHERE id = ?1", [id])?;
        c.execute("UPDATE bodies SET raw = substr(raw,1,30) || CASE WHEN hex(substr(raw,31,1)) = '00' THEN x'01' ELSE x'00' END || substr(raw,32) WHERE message_rowid = ?1", [id])?;
        Ok(())
    })
    .unwrap();
    let m = s.message(id).unwrap().unwrap();
    assert_eq!(m.subject, "(unreadable)");
    assert_eq!(s.body(id).unwrap(), None, "treated as not downloaded");
    // The other message is unaffected.
    assert_eq!(
        s.message_by_uid(inbox, 2).unwrap().unwrap().subject,
        "other"
    );
}

#[test]
fn threads_still_group_with_sealed_ids() {
    let (s, inbox) = store_with_inbox();
    let mut a = msg(1, "Launch", "Ann", 10);
    a.message_id = Some("<a@x>".into());
    let mut b = msg(2, "Re: Launch", "Bob", 20);
    b.message_id = Some("<b@x>".into());
    b.in_reply_to = Some("<a@x>".into());
    b.references = vec!["<a@x>".into()];
    s.insert_messages(inbox, &[a, b]).unwrap();
    let t = s
        .list_threads(&ListScope::Folder(inbox), false, None, 10)
        .unwrap();
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].count, 2);
    assert!(
        !t[0].thread_key.contains("@x"),
        "the key does not show the message id"
    );
}

/// A database made by the version that kept everything readable.
fn old_readable_database(dir: &std::path::Path) {
    let conn = rusqlite::Connection::open(dir.join("mail.db")).unwrap();
    conn.execute_batch(super::SCHEMA_TABLES).unwrap();
    conn.execute_batch(super::SCHEMA_V1_SEARCH).unwrap();
    conn.execute_batch(
        "INSERT INTO folders (id, account, raw_name, display_name, role, selectable, floor_uid)
            VALUES (1, 'a1', 'INBOX', 'INBOX', 'inbox', 1, 1);
         INSERT INTO messages (id, folder_id, uid, message_id, in_reply_to, refs, thread_key, subject,
                from_name, from_addr, to_text, cc_text, date, flags, has_body, preview)
            VALUES (1, 1, 1, '<old-id@legacy-host>', NULL, '', 'a1:<old-id@legacy-host>', 'legacy-subject-9911',
                'Old Sender', 'old@legacy-domain.example', 'me@example.com', '', 100, 0, 1, 'legacy-preview-9911');
         INSERT INTO bodies (message_rowid, raw, text, fetched_at)
            VALUES (1, CAST('From: old@legacy-domain.example\r\nSubject: legacy-subject-9911\r\n\r\nlegacy-body-9911\r\n' AS BLOB), 'legacy-body-9911', 5);
         INSERT INTO search (rowid, subject, sender, recipients, body)
            VALUES (1, 'legacy-subject-9911', 'Old Sender old@legacy-domain.example', 'me@example.com', 'legacy-body-9911');
         PRAGMA user_version = 1;",
    )
    .unwrap();
}

#[test]
fn an_older_readable_database_is_sealed_on_first_unlock_and_leaves_nothing_behind() {
    let dir = tmp();
    old_readable_database(&dir);
    assert!(contains(
        &std::fs::read(dir.join("mail.db")).unwrap(),
        "legacy-subject-9911"
    ));
    let s = Store::open(&dir).unwrap();
    s.unlock(&key()).unwrap();
    // Everything still reads, searches and threads.
    let m = s.message(1).unwrap().unwrap();
    assert_eq!(m.subject, "legacy-subject-9911");
    assert_eq!(m.from_addr, "old@legacy-domain.example");
    assert_eq!(m.preview, "legacy-preview-9911");
    assert!(
        s.body(1)
            .unwrap()
            .unwrap()
            .starts_with(b"From: old@legacy-domain.example")
    );
    let hits = s
        .search(
            &SearchQuery::parse("legacy-body"),
            &SearchScope::Everywhere,
            SearchSort::Newest,
            10,
        )
        .unwrap();
    assert_eq!(hits.len(), 1);
    // A new reply to the old message joins its conversation.
    let mut r = msg(2, "Re: legacy", "Me", 200);
    r.in_reply_to = Some("<old-id@legacy-host>".into());
    s.insert_messages(1, &[r]).unwrap();
    assert_eq!(s.message(2).unwrap().unwrap().thread_key, m.thread_key);
    // Nothing readable is left in the files.
    for (name, bytes) in files_text(&dir) {
        for needle in [
            "legacy-subject",
            "legacy-body",
            "legacy-domain",
            "legacy-preview",
            "legacy-host",
            "Old Sender",
        ] {
            assert!(!contains(&bytes, needle), "{name} still shows {needle}");
        }
    }
    let version: i32 = s
        .with(|c| Ok(c.pragma_query_value(None, "user_version", |r| r.get(0))?))
        .unwrap();
    assert_eq!(version, 3);
    // Converting is done once: unlocking again changes nothing.
    s.lock();
    s.unlock(&key()).unwrap();
    assert_eq!(
        s.message(1).unwrap().unwrap().subject,
        "legacy-subject-9911"
    );
}

/// Cost of the sealing on a big mailbox. Run with:
/// `cargo test --release -p mailcore --lib -- --ignored --nocapture sealed_cost`
#[test]
#[ignore = "timing only"]
fn sealed_cost() {
    use std::time::Instant;
    let dir = tmp();
    let s = Store::open(&dir).unwrap();
    s.unlock(&key()).unwrap();
    let f = s
        .upsert_folders("a", &[folder("INBOX", FolderRole::Inbox)], true)
        .unwrap();
    let inbox = f[0].id;
    let n = 20_000_u32;
    let t = Instant::now();
    for chunk in (1..=n).collect::<Vec<_>>().chunks(500) {
        let msgs: Vec<_> = chunk
            .iter()
            .map(|&i| {
                msg(
                    i,
                    &format!("Subject number {i} about quarterly planning"),
                    "Ann Sender",
                    i64::from(i),
                )
            })
            .collect();
        s.insert_messages(inbox, &msgs).unwrap();
    }
    println!("insert {n} messages: {:?}", t.elapsed());
    let body = format!(
        "From: a@example.com\r\nSubject: x\r\nContent-Type: text/plain\r\n\r\n{}\r\n",
        "word ".repeat(2000)
    );
    let t = Instant::now();
    for uid in 1..=500_u32 {
        let id = s.message_by_uid(inbox, uid).unwrap().unwrap().id;
        s.store_body(id, body.as_bytes()).unwrap();
    }
    println!("store 500 bodies (10 KB each): {:?}", t.elapsed());
    let t = Instant::now();
    let rows = s
        .list_threads(&ListScope::Folder(inbox), false, None, 50)
        .unwrap();
    println!(
        "list 50 of {n} conversations: {:?} ({} rows)",
        t.elapsed(),
        rows.len()
    );
    let t = Instant::now();
    let id = s.message_by_uid(inbox, 7).unwrap().unwrap().id;
    let _ = s.body(id).unwrap();
    println!("read one message + body: {:?}", t.elapsed());
    let t = Instant::now();
    let hits = s
        .search(
            &SearchQuery::parse("planning"),
            &SearchScope::Everywhere,
            SearchSort::Newest,
            50,
        )
        .unwrap();
    println!("search ({} hits): {:?}", hits.len(), t.elapsed());
    s.lock();
    let t = Instant::now();
    s.unlock(&key()).unwrap();
    println!(
        "unlock + rebuild the in-memory search index for {n} messages: {:?}",
        t.elapsed()
    );
    let t = Instant::now();
    let d = std::env::temp_dir().join(format!("emayl-kdf-{}", crate::fsutil::new_id()));
    std::fs::create_dir_all(&d).unwrap();
    let secrets = crate::secrets::MemorySecretStore::new();
    crate::vault::setup_passcode(&d, "blue lamp seven tiger", &secrets).unwrap();
    println!(
        "passcode -> key (Argon2id, 64 MiB, 3 passes), incl. setup: {:?}",
        t.elapsed()
    );
    let t = Instant::now();
    crate::vault::unlock_passcode(&d, "blue lamp seven tiger", &secrets).unwrap();
    println!("passcode unlock: {:?}", t.elapsed());
}

// --- the same message under several folders (Gmail labels) ---------------------------------

#[test]
fn a_message_kept_under_several_folders_is_shown_once_in_the_reading_pane() {
    let s = Store::open_in_memory().unwrap();
    let f = s
        .upsert_folders(
            "a1",
            &[
                folder("INBOX", FolderRole::Inbox),
                folder("Sent", FolderRole::Sent),
                folder("Work", FolderRole::Other),
            ],
            true,
        )
        .unwrap();
    let id_of = |n: &str| f.iter().find(|f| f.raw_name == n).unwrap().id;
    let (inbox, sent, work) = (id_of("INBOX"), id_of("Sent"), id_of("Work"));
    let one_message = |uid: u32, date: i64| NewMessage {
        message_id: Some("same@x".into()),
        ..msg(uid, "Plan", "Maria", date)
    };
    // The same message in three folders, and once more in the inbox under a new number.
    s.insert_messages(inbox, &[one_message(1, 100), one_message(9, 100)])
        .unwrap();
    s.insert_messages(sent, &[one_message(5, 100)]).unwrap();
    s.insert_messages(work, &[one_message(7, 100)]).unwrap();
    // A different message in the same conversation.
    let reply = NewMessage {
        message_id: Some("reply@x".into()),
        in_reply_to: Some("same@x".into()),
        references: vec!["same@x".into()],
        ..msg(2, "Re: Plan", "Jonas", 200)
    };
    s.insert_messages(inbox, &[reply]).unwrap();

    let key = s.message_by_uid(inbox, 1).unwrap().unwrap().thread_key;
    assert_eq!(
        s.thread_messages(&key).unwrap().len(),
        5,
        "all copies exist"
    );

    // Viewed from the inbox: one copy each, and it is the inbox one.
    let view = s.thread_view(&key, |m| m.folder_id == inbox).unwrap();
    assert_eq!(view.len(), 2, "{view:?}");
    assert_eq!(view[0].folder_id, inbox);
    // (Stored message ids are scrambled; two different messages still differ.)
    assert_ne!(view[0].message_id, view[1].message_id);
    assert_eq!(view[0].subject, "Plan");
    assert_eq!(view[1].subject, "Re: Plan");
    // Viewed from another folder, that folder's copy is the one shown.
    let view = s.thread_view(&key, |m| m.folder_id == work).unwrap();
    assert_eq!(view.len(), 2);
    assert_eq!(view[0].folder_id, work);
    // With no preference at all, the choice is still stable and complete.
    let a = s.thread_view(&key, |_| false).unwrap();
    let b = s.thread_view(&key, |_| false).unwrap();
    assert_eq!(a, b);
    assert_eq!(a.len(), 2);

    // The inbox list counts the conversation's messages, not the copies.
    let rows = s
        .list_threads(&ListScope::Folder(inbox), false, None, 10)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].count, 2, "two messages, not three rows");
}

#[test]
fn a_copy_with_its_text_already_saved_is_preferred_over_one_without() {
    let s = Store::open_in_memory().unwrap();
    let f = s
        .upsert_folders(
            "a1",
            &[
                folder("INBOX", FolderRole::Inbox),
                folder("Work", FolderRole::Other),
            ],
            true,
        )
        .unwrap();
    let (inbox, work) = (f[0].id, f[1].id);
    let m = |uid| NewMessage {
        message_id: Some("same@x".into()),
        ..msg(uid, "Hello", "Maria", 10)
    };
    s.insert_messages(inbox, &[m(1)]).unwrap();
    s.insert_messages(work, &[m(2)]).unwrap();
    let work_row = s.message_by_uid(work, 2).unwrap().unwrap();
    s.store_body(work_row.id, b"From: a@b.c\r\nSubject: Hello\r\n\r\nhi\r\n")
        .unwrap();
    let key = work_row.thread_key.clone();
    let view = s.thread_view(&key, |_| false).unwrap();
    assert_eq!(view.len(), 1);
    assert_eq!(view[0].folder_id, work, "the copy that needs no download");
}

#[test]
fn messages_without_an_id_are_never_merged() {
    let s = Store::open_in_memory().unwrap();
    let f = s
        .upsert_folders("a1", &[folder("INBOX", FolderRole::Inbox)], true)
        .unwrap();
    let inbox = f[0].id;
    let bare = |uid, date| NewMessage {
        message_id: None,
        ..msg(uid, "Same subject", "Sam", date)
    };
    s.insert_messages(inbox, &[bare(1, 1), bare(2, 2)]).unwrap();
    let rows = s
        .list_messages(&ListScope::Folder(inbox), false, None, 10)
        .unwrap_or_default();
    let key = rows.first().map(|r| r.thread_key.clone());
    if let Some(key) = key {
        let all = s.thread_messages(&key).unwrap();
        let view = s.thread_view(&key, |_| false).unwrap();
        assert_eq!(all.len(), view.len());
    }
}

#[test]
fn gmails_important_folder_is_not_kept_and_old_copies_are_removed() {
    let s = Store::open_in_memory().unwrap();
    // An older version saw "Important" as an ordinary folder and downloaded it.
    let f = s
        .upsert_folders(
            "a1",
            &[
                folder("INBOX", FolderRole::Inbox),
                folder("[Gmail]/Important", FolderRole::Other),
            ],
            true,
        )
        .unwrap();
    let imp = f
        .iter()
        .find(|f| f.raw_name.contains("Important"))
        .unwrap()
        .id;
    s.insert_messages(imp, &[msg(1, "Copy", "Maria", 5)])
        .unwrap();
    assert_eq!(s.uids_in_folder(imp).unwrap(), vec![1]);
    // The server now says it is the Important folder.
    s.upsert_folders(
        "a1",
        &[
            folder("INBOX", FolderRole::Inbox),
            folder("[Gmail]/Important", FolderRole::Important),
        ],
        true,
    )
    .unwrap();
    assert!(
        s.uids_in_folder(imp).unwrap().is_empty(),
        "the repeated copies are gone"
    );
}

// ---- the address book -------------------------------------------------------------------

fn sent_msg(uid: u32, to: &str, cc: &str, date: i64) -> NewMessage {
    NewMessage {
        uid,
        message_id: Some(format!("s{uid}@x")),
        subject: "hello".into(),
        from_name: "Me".into(),
        from_addr: "me@example.org".into(),
        to: to.into(),
        cc: cc.into(),
        date,
        ..NewMessage::default()
    }
}

fn folder_id(s: &Store, account: &str, raw: &str) -> i64 {
    s.folders(account)
        .unwrap()
        .iter()
        .find(|f| f.raw_name == raw)
        .unwrap()
        .id
}

fn emails(list: &[Contact]) -> Vec<&str> {
    list.iter().map(|c| c.email.as_str()).collect()
}

#[test]
fn people_written_to_and_people_who_wrote_are_offered_best_matches_first() {
    let (s, inbox) = store_with_inbox();
    let sent = folder_id(&s, "a1", "Sent");
    s.insert_messages(
        sent,
        &[
            sent_msg(1, "Ann Lee <ann@example.org>", "", 10),
            sent_msg(2, "Ann Lee <ann@example.org>, annabel@example.org", "", 20),
        ],
    )
    .unwrap();
    s.insert_messages(
        inbox,
        &[
            msg(1, "hi", "Andy", 30),
            msg(2, "hi again", "Andy", 31),
            msg(3, "hi", "Bob", 32),
        ],
    )
    .unwrap();

    // Typing "an": names and addresses that start with it; written-to counts more than heard-from.
    let got = s.suggest_contacts(None, "an", 10).unwrap();
    assert_eq!(
        emails(&got),
        // annabel: written to once (3 points); andy: wrote twice (2 points).
        ["ann@example.org", "annabel@example.org", "andy@example.com"]
    );
    assert_eq!(got[0].name, "Ann Lee");
    assert_eq!((got[0].sent, got[0].received), (2, 0));
    // A word inside a name works, and so does an address part; nothing matches nonsense.
    assert_eq!(
        emails(&s.suggest_contacts(None, "lee", 10).unwrap()),
        ["ann@example.org"]
    );
    assert_eq!(
        emails(&s.suggest_contacts(None, "BOB@", 10).unwrap()),
        ["bob@example.com"]
    );
    assert!(s.suggest_contacts(None, "zzz", 10).unwrap().is_empty());
    assert!(s.suggest_contacts(None, "  ", 10).unwrap().is_empty());
    // The number asked for is respected.
    assert_eq!(s.suggest_contacts(None, "an", 1).unwrap().len(), 1);
}

#[test]
fn junk_trash_drafts_and_automatic_senders_are_not_learned() {
    let s = Store::open_in_memory().unwrap();
    let f = s
        .upsert_folders(
            "a1",
            &[
                folder("INBOX", FolderRole::Inbox),
                folder("Junk", FolderRole::Junk),
                folder("Trash", FolderRole::Trash),
                folder("Drafts", FolderRole::Drafts),
            ],
            true,
        )
        .unwrap();
    for (n, fo) in f.iter().enumerate() {
        let n = u32::try_from(n).unwrap();
        s.insert_messages(fo.id, &[msg(n + 1, "spam", "Spammer", 5)])
            .unwrap();
    }
    let inbox = f.iter().find(|f| f.raw_name == "INBOX").unwrap().id;
    let mut robot = msg(50, "your order", "Shop", 6);
    robot.from_addr = "no-reply@shop.example".into();
    s.insert_messages(inbox, &[robot]).unwrap();
    // Only the inbox message of "Spammer" counts once; the robot not at all.
    let got = s.suggest_contacts(None, "s", 10).unwrap();
    assert_eq!(emails(&got), ["spammer@example.com"]);
    assert_eq!(got[0].received, 1);
    assert!(s.suggest_contacts(None, "no-reply", 10).unwrap().is_empty());
}

#[test]
fn sent_mail_noted_directly_counts_and_a_removed_person_returns_when_written_to_again() {
    let (s, _) = store_with_inbox();
    let note = |sent| ContactNote {
        email: "Kim@Example.org".into(),
        name: "Kim".into(),
        sent,
        at: 7,
        times: 1,
    };
    s.note_contacts("a1", &[note(true)]).unwrap();
    // Capital letters do not make a second person.
    s.note_contacts(
        "a1",
        &[ContactNote {
            email: "kim@example.org".into(),
            name: String::new(),
            ..note(true)
        }],
    )
    .unwrap();
    let got = s.suggest_contacts(None, "kim", 10).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].sent, 2);
    assert_eq!(got[0].email, "Kim@Example.org");

    s.forget_contact("KIM@example.org").unwrap();
    assert!(s.suggest_contacts(None, "kim", 10).unwrap().is_empty());
    // Mail from them does not bring them back; writing to them later does.
    s.note_contacts("a1", &[note(false)]).unwrap();
    assert!(s.suggest_contacts(None, "kim", 10).unwrap().is_empty());
    s.note_contacts(
        "a1",
        &[ContactNote {
            at: 8,
            ..note(true)
        }],
    )
    .unwrap();
    assert_eq!(s.suggest_contacts(None, "kim", 10).unwrap().len(), 1);
}

#[test]
fn the_same_person_through_two_accounts_is_offered_once_and_goes_with_the_account() {
    let (s, _) = store_with_inbox();
    s.upsert_folders("a2", &[folder("INBOX", FolderRole::Inbox)], true)
        .unwrap();
    let n = ContactNote {
        email: "pat@example.org".into(),
        name: "Pat".into(),
        sent: true,
        at: 1,
        times: 1,
    };
    s.note_contacts("a1", std::slice::from_ref(&n)).unwrap();
    s.note_contacts("a2", std::slice::from_ref(&n)).unwrap();
    let got = s.suggest_contacts(None, "pat", 10).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].sent, 2);
    // Removing one account takes what was learned through it, and only that.
    s.delete_account("a1").unwrap();
    let got = s.suggest_contacts(None, "pat", 10).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].sent, 1);
    s.delete_account("a2").unwrap();
    assert!(s.suggest_contacts(None, "pat", 10).unwrap().is_empty());
}

#[test]
fn the_address_book_is_unreadable_while_locked_and_not_in_the_file() {
    let dir = tmp();
    let s = Store::open(&dir).unwrap();
    s.unlock(&key()).unwrap();
    s.note_contacts(
        "a1",
        &[ContactNote {
            email: "secret-person-4417@contacts.example".into(),
            name: "Secret Person 4417".into(),
            sent: true,
            at: 1,
            times: 1,
        }],
    )
    .unwrap();
    assert_eq!(s.suggest_contacts(None, "secret", 5).unwrap().len(), 1);
    s.lock();
    assert!(s.suggest_contacts(None, "secret", 5).is_err());
    drop(s);
    for name in ["mail.db", "mail.db-wal"] {
        if let Ok(bytes) = std::fs::read(dir.join(name)) {
            assert!(!contains(&bytes, "secret-person-4417"), "{name}");
            assert!(!contains(&bytes, "Secret Person 4417"), "{name}");
        }
    }
}

#[test]
fn an_older_database_learns_its_address_book_once_when_first_unlocked() {
    // Version 1 (readable) and version 2 (sealed, no address book) both end up with one.
    let dir = tmp();
    old_readable_database(&dir);
    let s = Store::open(&dir).unwrap();
    s.unlock(&key()).unwrap();
    assert_eq!(
        emails(&s.suggest_contacts(None, "old", 5).unwrap()),
        ["old@legacy-domain.example"]
    );
    drop(s);

    // Make it a version 2 database: no address book yet.
    {
        let c = rusqlite::Connection::open(dir.join("mail.db")).unwrap();
        c.execute_batch("DROP TABLE contacts; DROP TABLE meta; PRAGMA user_version = 2;")
            .unwrap();
    }
    let s = Store::open(&dir).unwrap();
    let v: i32 = s
        .with(|c| Ok(c.pragma_query_value(None, "user_version", |r| r.get(0))?))
        .unwrap();
    assert_eq!(v, 3);
    s.unlock(&key()).unwrap();
    assert_eq!(s.suggest_contacts(None, "old", 5).unwrap().len(), 1);
    // Unlocking again does not count the same mail twice.
    s.lock();
    s.unlock(&key()).unwrap();
    assert_eq!(s.suggest_contacts(None, "old", 5).unwrap()[0].received, 1);
}

/// Timing check, not a pass/fail test: `cargo test -p mailcore --release -- --ignored
/// first_start_scan --nocapture`. Shows how long the one-time address-book scan takes on a
/// large mailbox (50,000 messages, 3,000 different correspondents).
#[test]
#[ignore = "timing measurement"]
fn first_start_scan_of_a_large_mailbox_is_timed() {
    let (s, inbox) = store_with_inbox();
    let total = 50_000_u32;
    let mut uid = 1;
    while uid <= total {
        let batch: Vec<NewMessage> = (uid..(uid + 1000).min(total + 1))
            .map(|u| {
                let mut m = msg(u, "Hello", &format!("Person{}", u % 3000), i64::from(u));
                m.to = format!(
                    "Me <me@example.org>, Friend{} <f{}@example.com>",
                    u % 500,
                    u % 500
                );
                m
            })
            .collect();
        s.insert_messages(inbox, &batch).unwrap();
        uid += 1000;
    }
    s.with(|c| {
        c.execute_batch("DELETE FROM contacts; DELETE FROM meta WHERE key = 'contacts_rules';")?;
        Ok(())
    })
    .unwrap();
    let t = std::time::Instant::now();
    s.rebuild_contacts_if_stale().unwrap();
    let took = t.elapsed();
    let people = s.suggest_contacts(None, "person", 1000).unwrap().len();
    println!("address-book scan of {total} messages: {took:?} ({people}+ people found)");
}

#[test]
fn account_totals_count_each_email_once_and_skip_trash_spam_and_drafts() {
    let s = Store::open_in_memory().unwrap();
    let rows = s
        .upsert_folders(
            "a1",
            &[
                folder("INBOX", FolderRole::Inbox),
                folder("All", FolderRole::All),
                folder("Trash", FolderRole::Trash),
                folder("Spam", FolderRole::Junk),
                folder("Drafts", FolderRole::Drafts),
            ],
            true,
        )
        .unwrap();
    let id = |raw: &str| rows.iter().find(|f| f.raw_name == raw).unwrap().id;
    s.upsert_folders("a2", &[folder("INBOX", FolderRole::Inbox)], true)
        .unwrap();
    let other = folder_id(&s, "a2", "INBOX");
    s.insert_messages(
        id("INBOX"),
        &[msg(1, "one", "Ann", 1), msg(2, "two", "Ann", 2)],
    )
    .unwrap();
    // The same two messages also appear under a label folder: they count once.
    s.insert_messages(
        id("All"),
        &[msg(1, "one", "Ann", 1), msg(2, "two", "Ann", 2)],
    )
    .unwrap();
    s.insert_messages(id("All"), &[msg(3, "three", "Ann", 3)])
        .unwrap();
    s.insert_messages(id("Trash"), &[msg(4, "gone", "Ann", 4)])
        .unwrap();
    s.insert_messages(id("Spam"), &[msg(5, "spam", "Ann", 5)])
        .unwrap();
    s.insert_messages(id("Drafts"), &[msg(6, "draft", "Ann", 6)])
        .unwrap();
    s.insert_messages(other, &[msg(1, "elsewhere", "Bob", 1)])
        .unwrap();
    let totals = s.account_totals().unwrap();
    assert_eq!(totals.get("a1"), Some(&3));
    assert_eq!(totals.get("a2"), Some(&1));
    assert_eq!(totals.get("nobody"), None);
}

#[test]
fn statistics_count_each_message_once_and_split_sent_from_received() {
    const NOW: i64 = 1_800_000_000;
    let day = |n: i64| NOW - n * 86_400;
    let s = Store::open_in_memory().unwrap();
    let rows = s
        .upsert_folders(
            "a1",
            &[
                folder("INBOX", FolderRole::Inbox),
                folder("Sent", FolderRole::Sent),
                folder("All", FolderRole::All),
                folder("Trash", FolderRole::Trash),
                folder("Spam", FolderRole::Junk),
                folder("Drafts", FolderRole::Drafts),
            ],
            true,
        )
        .unwrap();
    let id = |raw: &str| rows.iter().find(|f| f.raw_name == raw).unwrap().id;
    let with = |uid: u32, who: &str, date: i64, flags: u32, mid: &str| {
        let mut m = msg(uid, "s", who, date);
        m.flags = flags;
        m.message_id = Some(mid.into());
        m
    };
    let mut attach = with(3, "Bob", day(2), 4, "m3@x");
    attach.maybe_attachments = true;
    let mut own = with(5, "Me", day(5), 1, "m5@x");
    own.from_addr = "me@example.org".into();
    s.insert_messages(
        id("INBOX"),
        &[
            with(1, "Alice", day(0), 0, "m1@x"),
            with(2, "Alice", day(1), 1, "m2@x"),
            attach,
            own,
            with(9, "Zed", day(1), 8, "deleted@x"),
        ],
    )
    .unwrap();
    s.insert_messages(
        id("Sent"),
        &[
            with(1, "Me", day(3), 1, "s1@x"),
            with(2, "Me", day(0), 1, "s2@x"),
        ],
    )
    .unwrap();
    // The same messages again under the "All" label, and the sent one as well.
    s.insert_messages(
        id("All"),
        &[
            with(11, "Alice", day(0), 0, "m1@x"),
            with(12, "Me", day(3), 1, "s1@x"),
        ],
    )
    .unwrap();
    s.insert_messages(id("Trash"), &[with(1, "Old", day(4), 1, "t@x")])
        .unwrap();
    s.insert_messages(id("Spam"), &[with(1, "Spammer", day(1), 0, "sp@x")])
        .unwrap();
    s.insert_messages(id("Drafts"), &[with(1, "Me", day(1), 1, "d@x")])
        .unwrap();

    let stats = s
        .statistics(
            &["a1".into(), "empty".into()],
            &["me@example.org".into()],
            NOW,
            0,
        )
        .unwrap();
    assert_eq!(
        stats.accounts.len(),
        1,
        "an account without mail is left out"
    );
    let a = &stats.accounts[0];
    assert_eq!(
        a.messages, 6,
        "m1 m2 m3 m5 and two sent, deleted/trash/spam/drafts not"
    );
    assert_eq!(
        a.unread, 2,
        "m1 and m3; seen mail and sent mail are not unread"
    );
    assert_eq!(a.starred, 1);
    assert_eq!(a.with_attachments, 1);
    assert_eq!(a.sent, 2);
    assert_eq!((a.spam, a.trash), (1, 1));
    assert_eq!(a.newest, Some(day(0)));
    assert_eq!(a.oldest, Some(day(5)));
    let last = |v: &Vec<u32>, ago: usize| v[ACTIVITY_DAYS - 1 - ago];
    assert_eq!(stats.received_per_day.len(), ACTIVITY_DAYS);
    assert_eq!(last(&stats.received_per_day, 0), 1);
    assert_eq!(last(&stats.received_per_day, 1), 1);
    assert_eq!(last(&stats.received_per_day, 2), 1);
    assert_eq!(
        last(&stats.received_per_day, 3),
        0,
        "my sent copy under All is not received mail"
    );
    assert_eq!(last(&stats.received_per_day, 5), 1);
    assert_eq!(last(&stats.sent_per_day, 0), 1);
    assert_eq!(last(&stats.sent_per_day, 3), 1);
    assert_eq!(stats.received_per_day.iter().sum::<u32>(), 4);
    assert_eq!(stats.sent_per_day.iter().sum::<u32>(), 2);
    let names: Vec<(&str, u64)> = stats
        .top_senders
        .iter()
        .map(|t| (t.address.as_str(), t.messages))
        .collect();
    assert_eq!(
        names,
        vec![("alice@example.com", 2), ("bob@example.com", 1)]
    );
    assert_eq!(stats.totals().messages, 6);
    // An hour east of Greenwich moves "today" and nothing else breaks.
    assert!(s.statistics(&["a1".into()], &[], NOW, 3600).is_ok());
}

#[test]
fn statistics_of_an_empty_store_are_empty_not_an_error() {
    let s = Store::open_in_memory().unwrap();
    let stats = s.statistics(&["a".into()], &[], 1_800_000_000, 0).unwrap();
    assert!(stats.accounts.is_empty());
    assert!(stats.top_senders.is_empty());
    assert_eq!(stats.received_per_day, vec![0; ACTIVITY_DAYS]);
    assert_eq!(stats.totals(), AccountStats::default());
}

/// Timing check, not a pass/fail test: `cargo test -p mailcore --release -- --ignored
/// statistics_of_a_large --nocapture`.
#[test]
#[ignore = "timing measurement"]
fn statistics_of_a_large_mailbox_are_timed() {
    let (s, inbox) = store_with_inbox();
    let total = 50_000_u32;
    let mut uid = 1;
    while uid <= total {
        let batch: Vec<NewMessage> = (uid..(uid + 1000).min(total + 1))
            .map(|u| {
                msg(
                    u,
                    "Hello",
                    &format!("Person{}", u % 3000),
                    1_799_000_000 + i64::from(u),
                )
            })
            .collect();
        s.insert_messages(inbox, &batch).unwrap();
        uid += 1000;
    }
    let acct = vec!["a1".to_owned()];
    let t = std::time::Instant::now();
    let stats = s.statistics(&acct, &[], 1_800_000_000, 0).unwrap();
    println!(
        "statistics of {total} messages: {:?} ({} counted)",
        t.elapsed(),
        stats.totals().messages
    );
}

/// The query plans that keep the common reads from walking a whole folder (found by timing a
/// mailbox of 50,000 messages: the conversation list took over a second before this).
#[test]
fn the_busy_reads_use_the_narrow_indexes() {
    let (s, _inbox) = store_with_inbox();
    let plan = |sql: &str, n: usize| -> String {
        s.with(|c| {
            let mut st = c.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
            let args: Vec<rusqlite::types::Value> = (0..n)
                .map(|i| rusqlite::types::Value::Text(format!("{}", i + 1)))
                .collect();
            let rows = st.query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(3))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?.join(" | "))
        })
        .unwrap()
    };
    // The messages of one conversation inside one folder: by the conversation, already in order.
    let detail = plan(
        "SELECT m.id FROM messages m JOIN folders f ON f.id = m.folder_id WHERE +m.folder_id = ?1 AND (m.flags & 8) = 0 AND m.thread_key = ?2 ORDER BY m.date DESC, m.id DESC LIMIT 20",
        2,
    );
    assert!(detail.contains("messages_by_thread"), "{detail}");
    assert!(!detail.contains("TEMP B-TREE"), "{detail}");
    // Unread counts beside the folders.
    let unread = plan(
        "SELECT COUNT(*) FROM messages m WHERE m.folder_id = ?1 AND (m.flags & 1) = 0",
        1,
    );
    assert!(unread.contains("messages_unread"), "{unread}");
}

#[test]
#[ignore = "timing measurement"]
fn everyday_reads_of_a_large_mailbox_are_timed() {
    let (s, inbox) = store_with_inbox();
    let total = 50_000_u32;
    let mut uid = 1;
    while uid <= total {
        let batch: Vec<NewMessage> = (uid..(uid + 1000).min(total + 1))
            .map(|u| {
                let mut m = msg(
                    u,
                    &format!("Topic {} about invoices", u % 7000),
                    &format!("Person{}", u % 3000),
                    1_799_000_000 + i64::from(u),
                );
                if u % 3 == 0 {
                    m.flags = 1;
                }
                m
            })
            .collect();
        s.insert_messages(inbox, &batch).unwrap();
        uid += 1000;
    }
    let time = |label: &str, f: &dyn Fn()| {
        let t = std::time::Instant::now();
        for _ in 0..5 {
            f();
        }
        println!("{label}: {:?} each", t.elapsed() / 5);
    };
    time("folder list with counts", &|| {
        let _ = s.folders("a1").unwrap();
    });
    time("first page of conversations", &|| {
        let _ = s
            .list_threads(&ListScope::Folder(inbox), false, None, 50)
            .unwrap();
    });
    time("first page, unread only", &|| {
        let _ = s
            .list_threads(&ListScope::Folder(inbox), true, None, 50)
            .unwrap();
    });
    time("all inboxes", &|| {
        let _ = s
            .list_threads(&ListScope::AllInboxes, false, None, 50)
            .unwrap();
    });
    time("search for a word", &|| {
        let q = SearchQuery::parse("invoices");
        let _ = s
            .search(&q, &SearchScope::Everywhere, SearchSort::Newest, 100)
            .unwrap();
    });
    time("search for a sender", &|| {
        let q = SearchQuery::parse("Person17");
        let _ = s
            .search(&q, &SearchScope::Everywhere, SearchSort::Newest, 100)
            .unwrap();
    });
}

#[test]
fn the_notes_of_the_removed_read_receipt_feature_are_dropped_from_old_databases() {
    let dir = tmp();
    {
        let s = Store::open(dir.as_path()).unwrap();
        s.with(|c| {
            c.execute_batch(
                "INSERT INTO meta (key, value) VALUES ('receipt:a1:m@x', '1');
                 INSERT INTO meta (key, value) VALUES ('keep-me', '1');",
            )?;
            Ok(())
        })
        .unwrap();
    }
    let s = Store::open(dir.as_path()).unwrap();
    let (receipts, kept): (i64, i64) = s
        .with(|c| {
            Ok((
                c.query_row(
                    "SELECT COUNT(*) FROM meta WHERE key LIKE 'receipt:%'",
                    [],
                    |r| r.get(0),
                )?,
                c.query_row("SELECT COUNT(*) FROM meta WHERE key = 'keep-me'", [], |r| {
                    r.get(0)
                })?,
            ))
        })
        .unwrap();
    assert_eq!(receipts, 0);
    assert_eq!(kept, 1, "other notes stay");
}

#[test]
fn a_wrong_address_in_the_address_book_can_be_corrected() {
    let (s, _) = store_with_inbox();
    let note = |email: &str, sent: bool, times: u32| ContactNote {
        email: email.into(),
        name: "Jon Smith".into(),
        sent,
        at: 9,
        times,
    };
    // A typo that was learned from a message that was sent.
    s.note_contacts("a1", &[note("jon@exmaple.com", true, 2)])
        .unwrap();
    assert_eq!(s.suggest_contacts(None, "jon", 10).unwrap().len(), 1);

    let fixed = s
        .correct_contact("JON@exmaple.com", " jon@example.com ", "Jon Smith-Lee")
        .unwrap();
    assert_eq!(fixed, "jon@example.com");
    let got = s.suggest_contacts(None, "jon", 10).unwrap();
    assert_eq!(got.len(), 1, "only the corrected address is offered");
    assert_eq!(got[0].email, "jon@example.com");
    assert_eq!(got[0].name, "Jon Smith-Lee");
    assert_eq!(got[0].sent, 2, "the counts moved with it");

    // Mail that arrives from the wrong address does not bring it back.
    s.note_contacts("a1", &[note("jon@exmaple.com", false, 1)])
        .unwrap();
    assert_eq!(s.suggest_contacts(None, "jon", 10).unwrap().len(), 1);

    // Correcting into an address that is already known merges the two.
    s.note_contacts("a1", &[note("jon@example.com", false, 5)])
        .unwrap();
    s.note_contacts("a1", &[note("jon.s@example.net", true, 1)])
        .unwrap();
    s.correct_contact("jon.s@example.net", "jon@example.com", "")
        .unwrap();
    let got = s.suggest_contacts(None, "jon", 10).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].sent, got[0].received), (3, 5));

    // A name can be fixed on its own, and a removed person returns when corrected.
    s.forget_contact("jon@example.com").unwrap();
    assert!(s.suggest_contacts(None, "jon", 10).unwrap().is_empty());
    s.correct_contact("jon@example.com", "jon@example.com", "Jonathan")
        .unwrap();
    assert_eq!(
        s.suggest_contacts(None, "jon", 10).unwrap()[0].name,
        "Jonathan"
    );

    // Nonsense is refused and changes nothing; so is a person who is not in the book.
    for bad in [
        "",
        "no-at-sign",
        "a b@example.com",
        "x@y.com, z@y.com",
        "<x@y.com>",
    ] {
        assert!(
            s.correct_contact("jon@example.com", bad, "").is_err(),
            "{bad:?}"
        );
    }
    assert!(
        s.correct_contact("nobody@example.com", "x@example.com", "")
            .is_err()
    );
    assert_eq!(s.suggest_contacts(None, "jon", 10).unwrap().len(), 1);
}

#[test]
fn a_new_store_knows_nothing_about_anyone() {
    // Nothing about any account, sender, domain or provider is built in: a fresh installation
    // starts with no rules, no remembered people and no mail, and learns only from use.
    let s = Store::open_in_memory().unwrap();
    assert!(s.rules().is_empty());
    assert!(s.suggest_contacts(None, "a", 20).unwrap().is_empty());
    assert!(s.suggest_contacts(None, "example", 20).unwrap().is_empty());
}

#[test]
fn a_slip_in_typing_still_finds_the_person_and_a_corrected_address_is_offered() {
    let (s, _) = store_with_inbox();
    let note = |email: &str, sent: bool| ContactNote {
        email: email.into(),
        name: String::new(),
        sent,
        at: 9,
        times: 1,
    };
    s.note_contacts("a1", &[note("sam.rivera@example.com", true)])
        .unwrap();
    // The usual ways of slipping are all found; unrelated text and too-short text are not.
    for typed in [
        "sam.rivra",
        "sam.riivera",
        "sam.rievra",
        "sam.rivwra",
        "sam rivera",
    ] {
        let got = s.suggest_contacts(None, typed, 5).unwrap();
        assert_eq!(got.len(), 1, "{typed} should find the person");
    }
    assert!(s.suggest_contacts(None, "sum", 5).unwrap().is_empty());
    assert!(s.suggest_contacts(None, "kim.lee", 5).unwrap().is_empty());

    // A mistyped address that was sent to and then corrected: typing it the same wrong way
    // again offers the corrected address, and only that one.
    s.note_contacts("a1", &[note("sam.rivra@example.com", true)])
        .unwrap();
    s.correct_contact("sam.rivra@example.com", "sam.rivera@example.com", "")
        .unwrap();
    for typed in ["sam.rivra", "sam.riv", "rivera"] {
        let got: Vec<_> = s
            .suggest_contacts(None, typed, 5)
            .unwrap()
            .into_iter()
            .map(|c| c.email)
            .collect();
        assert_eq!(got, ["sam.rivera@example.com"], "typed {typed}");
    }
}

/// The straightforward way to list conversations (group everything, then cut the page): slow
/// with a lot of mail, but obviously right. The fast version must give the same pages.
fn threads_by_grouping_everything(
    s: &Store,
    scope: &ListScope,
    unread_only: bool,
    before: Option<(i64, String)>,
    limit: i64,
) -> Vec<(String, i64, i64, i64, bool, bool)> {
    let (cond, arg) = scope.sql();
    let sql = format!(
        "SELECT m.thread_key, MAX(m.date) AS newest, COUNT(DISTINCT COALESCE(m.message_id, 'row' || m.id)), SUM((m.flags & 1) = 0), MAX(m.flags & 4),
                MAX(m.maybe_attachments)
         FROM messages m JOIN folders f ON f.id = m.folder_id
         WHERE {cond}
         GROUP BY m.thread_key
         HAVING (?2 = 0 OR SUM((m.flags & 1) = 0) > 0)
            AND (?3 IS NULL OR newest < ?3 OR (newest = ?3 AND m.thread_key < ?4))
         ORDER BY newest DESC, m.thread_key DESC LIMIT ?5"
    );
    s.with(|c| {
        use rusqlite::params;
        let mut st = c.prepare(&sql)?;
        Ok(st
            .query_map(
                params![
                    arg,
                    i64::from(unread_only),
                    before.as_ref().map(|b| b.0),
                    before.as_ref().map_or("", |b| b.1.as_str()),
                    limit
                ],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get::<_, i64>(4)? != 0,
                        r.get::<_, i64>(5)? != 0,
                    ))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    })
    .unwrap()
}

#[test]
fn conversation_pages_match_the_plain_way_of_building_them() {
    for seed in [
        0x2545_F491_4F6C_DD1D,
        0x9E37_79B9_7F4A_7C15,
        0xD1B5_4A32_D192_ED03,
    ] {
        check_conversation_pages(seed);
    }
}

fn check_conversation_pages(seed: u64) {
    let s = Store::open_in_memory().unwrap();
    let mut folders = Vec::new();
    for acct in ["a1", "a2", "a3"] {
        let f = s
            .upsert_folders(
                acct,
                &[
                    folder("INBOX", FolderRole::Inbox),
                    folder("Sent", FolderRole::Sent),
                ],
                true,
            )
            .unwrap();
        folders.push((acct, f[0].id, f[1].id));
    }
    // A small deterministic generator: dates repeat a lot (ties), threads of various lengths,
    // read, flagged and deleted messages mixed in.
    let mut seed: u64 = seed;
    let mut next = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    for (acct, inbox, sent) in &folders {
        let mut ids: Vec<String> = Vec::new();
        for folder_id in [*inbox, *sent] {
            let mut batch = Vec::new();
            let count = 90;
            for i in 0..count {
                let uid = u32::try_from(i + 1).unwrap();
                let mut m = msg(
                    uid,
                    &format!("S{i}"),
                    "Ann",
                    i64::try_from(next(40)).unwrap(),
                );
                let id = format!("{acct}-{folder_id}-{uid}@x");
                m.message_id = Some(id.clone());
                if !ids.is_empty() && next(3) == 0 {
                    let parent = ids[usize::try_from(next(ids.len() as u64)).unwrap()].clone();
                    m.in_reply_to = Some(parent.clone());
                    m.references = vec![parent];
                }
                m.flags = u32::try_from(
                    (if next(3) == 0 { 0 } else { 1 })
                        | (if next(6) == 0 { 4 } else { 0 })
                        | (if next(15) == 0 { 8 } else { 0 }),
                )
                .unwrap();
                m.maybe_attachments = next(4) == 0;
                ids.push(id);
                batch.push(m);
            }
            s.insert_messages(folder_id, &batch).unwrap();
        }
    }
    let inbox = folders[0].1;
    let sent = folders[1].2;
    let mut checked = 0;
    for scope in [
        ListScope::Folder(inbox),
        ListScope::Folder(sent),
        ListScope::AllInboxes,
    ] {
        for unread_only in [false, true] {
            for limit in [1_i64, 2, 5, 7, 30, 500] {
                let mut cursor: Option<(i64, String)> = None;
                loop {
                    let want = threads_by_grouping_everything(
                        &s,
                        &scope,
                        unread_only,
                        cursor.clone(),
                        limit,
                    );
                    let got = s
                        .list_threads(
                            &scope,
                            unread_only,
                            cursor.clone(),
                            usize::try_from(limit).unwrap(),
                        )
                        .unwrap();
                    let got_heads: Vec<_> = got
                        .iter()
                        .map(|t| {
                            (
                                t.thread_key.clone(),
                                t.newest_date,
                                i64::from(t.count),
                                i64::from(t.unread),
                                t.flagged,
                                t.maybe_attachments,
                            )
                        })
                        .collect();
                    assert_eq!(
                        got_heads, want,
                        "scope {scope:?}, unread {unread_only}, limit {limit}, after {cursor:?}"
                    );
                    checked += 1;
                    let Some(last) = got.last() else { break };
                    cursor = Some((last.newest_date, last.thread_key.clone()));
                }
            }
        }
    }
    assert!(checked > 100, "{checked}");
}

#[test]
fn what_one_account_learned_is_not_offered_in_another() {
    let s = Store::open_in_memory().unwrap();
    let note = |email: &str, sent: bool| ContactNote {
        email: email.into(),
        name: String::new(),
        sent,
        at: 100,
        times: 1,
    };
    s.note_contacts("work", &[note("boss@firm.example", true)])
        .unwrap();
    s.note_contacts("home", &[note("mum@family.example", true)])
        .unwrap();
    s.note_contacts("home", &[note("boss@firm.example", false)])
        .unwrap();
    // Writing from "home": only its own people, even when the typed start matches both.
    let home = s.suggest_contacts(Some("home"), "m", 10).unwrap();
    assert_eq!(emails(&home), vec!["mum@family.example"]);
    assert!(
        s.suggest_contacts(Some("home"), "zz", 10)
            .unwrap()
            .is_empty()
    );
    let work = s.suggest_contacts(Some("work"), "m", 10).unwrap();
    assert!(work.is_empty(), "{work:?}");
    assert_eq!(
        emails(&s.suggest_contacts(Some("work"), "boss", 10).unwrap()),
        vec!["boss@firm.example"]
    );
    // The mistyped-address check looks only at people who wrote to that account.
    assert_eq!(
        s.known_senders(Some("home"), 100).unwrap(),
        vec!["boss@firm.example"]
    );
    assert!(s.known_senders(Some("work"), 100).unwrap().is_empty());
    // Taking someone off one list leaves the other lists alone.
    s.forget_contact_in(Some("home"), "boss@firm.example")
        .unwrap();
    assert!(
        s.suggest_contacts(Some("home"), "boss", 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        emails(&s.suggest_contacts(Some("work"), "boss", 10).unwrap()),
        vec!["boss@firm.example"]
    );
}

#[test]
fn the_same_mail_in_many_accounts_stays_apart() {
    let s = Store::open_in_memory().unwrap();
    let mut inboxes = Vec::new();
    for i in 0..6 {
        let f = s
            .upsert_folders(
                &format!("acct{i}"),
                &[folder("INBOX", FolderRole::Inbox)],
                true,
            )
            .unwrap();
        inboxes.push(f[0].id);
        // The very same message (id, subject, sender) arrives in every account; each also
        // gets a reply to it that exists nowhere else.
        let mut m = msg(1, "Offer", "Ann", 10);
        m.message_id = Some("same@x".into());
        let mut reply = msg(2, "Re: Offer", "Ann", 20);
        reply.message_id = Some(format!("reply{i}@x"));
        reply.in_reply_to = Some("same@x".into());
        reply.references = vec!["same@x".into()];
        s.insert_messages(f[0].id, &[m, reply]).unwrap();
    }
    let mut keys = std::collections::HashSet::new();
    for id in &inboxes {
        let t = s
            .list_threads(&ListScope::Folder(*id), false, None, 10)
            .unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].count, 2, "its own two messages, nobody else's");
        keys.insert(t[0].thread_key.clone());
    }
    assert_eq!(keys.len(), 6, "no conversation is shared between accounts");
    assert_eq!(
        s.list_threads(&ListScope::AllInboxes, false, None, 50)
            .unwrap()
            .len(),
        6
    );
}

#[test]
fn a_message_in_inbox_and_all_mail_is_one_result_listing_both() {
    let s = Store::open_in_memory().unwrap();
    let mut ids = Vec::new();
    for acct in ["gmail-a", "gmail-b"] {
        let f = s
            .upsert_folders(
                acct,
                &[
                    folder("INBOX", FolderRole::Inbox),
                    folder("[Gmail]/All Mail", FolderRole::All),
                    folder("Sent", FolderRole::Sent),
                ],
                true,
            )
            .unwrap();
        // The same message sits in the Inbox and in All Mail (same Message-ID), and the same
        // message was also sent to the other account (same ID again).
        let mut in_all = msg(7, "Invoice March", "Ann", 100);
        in_all.message_id = Some("shared@x".into());
        let mut in_inbox = msg(1, "Invoice March", "Ann", 100);
        in_inbox.message_id = Some("shared@x".into());
        // All Mail first, so the shown copy must be chosen by folder, not by order.
        s.insert_messages(f[1].id, &[in_all]).unwrap();
        s.insert_messages(f[0].id, &[in_inbox]).unwrap();
        ids.push((f[0].id, f[1].id));
    }
    // A different message that only sits in All Mail.
    let mut other = msg(9, "Invoice April", "Bob", 90);
    other.message_id = Some("other@x".into());
    s.insert_messages(ids[0].1, &[other]).unwrap();

    let hits = one(&s, "invoice");
    // Two accounts' copies stay apart; the two copies inside one account are one result.
    assert_eq!(hits.len(), 3, "{hits:#?}");
    for acct in ["gmail-a", "gmail-b"] {
        let h = hits
            .iter()
            .find(|h| h.message.account == acct && h.message.subject == "Invoice March")
            .unwrap();
        assert_eq!(h.role, "inbox", "the Inbox copy is the one shown");
        assert_eq!(h.places.len(), 2);
        assert_eq!(h.places[0], h.message.folder_id, "the shown folder leads");
    }
    let april = hits
        .iter()
        .find(|h| h.message.subject == "Invoice April")
        .unwrap();
    assert_eq!(april.places, vec![ids[0].1]);
    // The words found are marked in the subject and in the sender.
    let h = hits
        .iter()
        .find(|h| h.message.subject == "Invoice March")
        .unwrap();
    let marked: Vec<&str> = h
        .subject_marks
        .highlights
        .iter()
        .map(|r| &h.subject_marks.text[r.clone()])
        .collect();
    assert_eq!(marked, vec!["Invoice"]);
    let hits = one(&s, "ann");
    let marked: Vec<&str> = hits[0]
        .sender_marks
        .highlights
        .iter()
        .map(|r| &hits[0].sender_marks.text[r.clone()])
        .collect();
    assert!(marked.contains(&"Ann"), "{marked:?}");
    // Mail without an ID is never merged.
    let mut a = msg(20, "No id", "Cy", 50);
    a.message_id = None;
    let mut b = msg(21, "No id", "Cy", 50);
    b.message_id = None;
    s.insert_messages(ids[0].0, &[a]).unwrap();
    s.insert_messages(ids[0].1, &[b]).unwrap();
    assert_eq!(one(&s, "\"no id\"").len(), 2);
}

#[test]
fn words_found_on_a_server_are_marked_where_they_begin_a_word() {
    use crate::store::mark_ascii;
    let m = mark_ascii("Re: Invoice for the invoices, uninvoiced", &["invoice"]);
    let got: Vec<&str> = m.highlights.iter().map(|r| &m.text[r.clone()]).collect();
    assert_eq!(got, vec!["Invoice", "invoices"]);
    assert!(mark_ascii("nothing here", &["zzz"]).highlights.is_empty());
    assert!(
        mark_ascii("Ünïcode", &["ünï"]).highlights.is_empty(),
        "only plain ASCII words"
    );
}

#[test]
fn all_starred_lists_each_starred_message_once_across_accounts() {
    const STARRED: u32 = 4;
    let s = Store::open_in_memory().unwrap();
    let a = s
        .upsert_folders(
            "a1",
            &[
                folder("INBOX", FolderRole::Inbox),
                folder("All", FolderRole::All),
                folder("Trash", FolderRole::Trash),
            ],
            true,
        )
        .unwrap();
    let id = |name: &str| a.iter().find(|f| f.raw_name == name).unwrap().id;
    let b = s
        .upsert_folders("a2", &[folder("INBOX", FolderRole::Inbox)], true)
        .unwrap()[0]
        .id;
    let starred = |uid, subject: &str, date| {
        let mut m = msg(uid, subject, "Ann", date);
        m.flags = STARRED;
        m
    };
    // The same starred message lives in two folders of the first account.
    s.insert_messages(id("INBOX"), &[starred(1, "Both folders", 10)])
        .unwrap();
    s.insert_messages(id("All"), &[starred(1, "Both folders", 10)])
        .unwrap();
    // A plain one, one in the other account, one in the Trash.
    s.insert_messages(id("INBOX"), &[msg(2, "Not starred", "Ann", 20)])
        .unwrap();
    s.insert_messages(b, &[starred(3, "Other account", 30)])
        .unwrap();
    s.insert_messages(id("Trash"), &[starred(4, "In the trash", 40)])
        .unwrap();

    let list = |s: &Store| {
        s.list_threads(&ListScope::AllStarred, false, None, 50)
            .unwrap()
            .into_iter()
            .map(|t| t.subject)
            .collect::<Vec<_>>()
    };
    assert_eq!(list(&s), ["Other account", "Both folders"]);

    // Removing the star in the inbox copy changes the list at once: it is the same mail.
    let inbox = id("INBOX");
    s.apply_flag_updates(inbox, &[(1, MessageFlags::default())])
        .unwrap();
    s.apply_flag_updates(id("All"), &[(1, MessageFlags::default())])
        .unwrap();
    assert_eq!(list(&s), ["Other account"]);
}

#[test]
fn the_starred_scan_uses_its_small_index() {
    let (s, _) = store_with_inbox();
    let plan: String = s
        .with(|c| {
            let mut st = c.prepare(
                "EXPLAIN QUERY PLAN SELECT m.date, m.id, m.thread_key FROM messages m
                 WHERE m.folder_id = ?1 AND (m.flags & 8) = 0 AND (m.flags & 4) != 0 AND (?2 IS NULL OR m.date <= ?2)
                 ORDER BY m.date DESC, m.id DESC",
            )?;
            let rows = st.query_map([1i64, 0], |r| r.get::<_, String>(3))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?.join(" | "))
        })
        .unwrap();
    assert!(plan.contains("messages_starred"), "{plan}");
}

#[test]
fn a_word_inside_chinese_or_japanese_text_is_found() {
    use super::search::{GAP, spread};
    assert_eq!(spread("hello world"), "hello world");
    assert_eq!(spread("日本語"), format!("日{GAP}本{GAP}語"));
    assert_eq!(spread("ABC日本!"), format!("ABC{GAP}日{GAP}本!"));
    assert_eq!(
        spread("안녕하세요 친구"),
        "안녕하세요 친구",
        "Korean has spaces and is left alone"
    );

    let (s, inbox) = store_with_inbox();
    let mut m = msg(1, "週末の予定", "田中", 10);
    m.message_id = Some("jp1@x".into());
    s.insert_messages(inbox, &[m]).unwrap();
    let id = s
        .list_threads(&ListScope::Folder(inbox), false, None, 10)
        .unwrap()[0]
        .newest_id;
    let raw = "From: t@example.com\r\nSubject: x\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n今度の週末は東京で日本語の勉強会があります。\r\n";
    s.store_body(id, raw.as_bytes()).unwrap();

    let find = |q: &str| one(&s, q);
    assert_eq!(find("日本語").len(), 1, "the whole word");
    assert_eq!(find("本語").len(), 1, "the middle of a sentence");
    assert_eq!(find("勉強会").len(), 1);
    assert_eq!(find("予定").len(), 1, "in the subject");
    assert_eq!(find("田中").len(), 1, "in the sender's name");
    assert_eq!(
        find("語日").len(),
        0,
        "the characters have to be neighbours, in order"
    );
    assert_eq!(find("大阪").len(), 0);

    // The text shown with the hit has no invisible separators in it.
    let hit = &find("勉強会")[0];
    assert!(
        !hit.snippet.text.contains(GAP) && hit.snippet.text.contains("勉強会"),
        "{:?}",
        hit.snippet
    );
    assert!(!hit.snippet.highlights.is_empty());

    // After a restart the index is rebuilt from the stored text and finds the same.
    s.rebuild_search_index().unwrap();
    assert_eq!(find("本語").len(), 1);
}

// ---- The address book holds only what the mail says (0.4.0) -------------------------------

/// A file-backed, unlocked store with an inbox and a Sent folder for account `a1`.
fn unlocked_file_store() -> (Store, std::path::PathBuf) {
    let dir = tmp();
    let s = Store::open(&dir).unwrap();
    s.unlock(&key()).unwrap();
    s.upsert_folders(
        "a1",
        &[
            folder("INBOX", FolderRole::Inbox),
            folder("Sent", FolderRole::Sent),
        ],
        true,
    )
    .unwrap();
    (s, dir)
}

fn note(email: &str, sent: bool, at: i64) -> ContactNote {
    ContactNote {
        email: email.into(),
        name: String::new(),
        sent,
        at,
        times: 1,
    }
}

#[test]
fn a_book_made_by_an_older_version_is_thrown_away_and_worked_out_again_from_the_mail() {
    let (s, dir) = unlocked_file_store();
    let sent = folder_id(&s, "a1", "Sent");
    s.insert_messages(sent, &[sent_msg(1, "Ann Lee <ann@example.org>", "", 10)])
        .unwrap();
    // What an older version carried: a person no mail mentions, a person who is only in
    // mail of an account that was removed long ago, and one the user took off the list.
    s.note_contacts("a1", &[note("ghost@carried-over.example", true, 5)])
        .unwrap();
    s.note_contacts("removed", &[note("stale@carried-over.example", true, 5)])
        .unwrap();
    s.insert_messages(sent, &[sent_msg(2, "typo@exmaple.org", "", 11)])
        .unwrap();
    s.forget_contact_in(Some("a1"), "typo@exmaple.org").unwrap();
    // The stamp of the rules is what tells the book is older than this version.
    s.with(|c| {
        c.execute("DELETE FROM meta WHERE key = 'contacts_rules'", [])?;
        Ok(())
    })
    .unwrap();
    s.lock();
    s.unlock(&key()).unwrap();

    assert_eq!(
        emails(&s.suggest_contacts(None, "ann", 10).unwrap()),
        ["ann@example.org"]
    );
    assert!(s.suggest_contacts(None, "ghost", 10).unwrap().is_empty());
    assert!(s.suggest_contacts(None, "stale", 10).unwrap().is_empty());
    // The choice to stop offering someone is kept, also against the old mail that names them.
    assert!(s.suggest_contacts(None, "typo", 10).unwrap().is_empty());
    let stamp: String = s
        .with(|c| {
            Ok(c.query_row(
                "SELECT value FROM meta WHERE key = 'contacts_rules'",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(stamp, contacts::RULES);

    // Unlocking again with a current book changes nothing and counts nothing twice.
    s.lock();
    s.unlock(&key()).unwrap();
    assert_eq!(s.suggest_contacts(None, "ann", 10).unwrap()[0].sent, 1);
    drop(s);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn nothing_is_shipped_in_a_new_database() {
    let s = Store::open_in_memory().unwrap();
    let n: i64 = s
        .with(|c| Ok(c.query_row("SELECT COUNT(*) FROM contacts", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(n, 0);
    assert!(s.suggest_contacts(None, "a", 10).unwrap().is_empty());
    assert!(s.suggest_contacts(None, "e", 10).unwrap().is_empty());
}

#[test]
fn people_met_through_an_account_that_is_gone_are_removed_even_without_any_mail() {
    let (s, _) = store_with_inbox();
    s.note_contacts("a1", &[note("keep@example.org", true, 1)])
        .unwrap();
    // A crash while removing an account can leave people behind with no folder left.
    s.note_contacts("gone", &[note("orphan@example.org", true, 1)])
        .unwrap();
    s.retain_accounts(&["a1"]).unwrap();
    assert_eq!(
        emails(&s.suggest_contacts(None, "keep", 10).unwrap()),
        ["keep@example.org"]
    );
    assert!(s.suggest_contacts(None, "orphan", 10).unwrap().is_empty());
    // Nothing is kept for anyone when no account is.
    s.retain_accounts(&[]).unwrap();
    assert!(s.suggest_contacts(None, "keep", 10).unwrap().is_empty());
}

#[test]
fn people_just_written_to_are_held_in_memory_only() {
    let (s, _) = store_with_inbox();
    s.note_recent_contacts("a1", "msg-1", &[note("new.person@example.org", true, 50)]);
    let got = s.suggest_contacts(Some("a1"), "new", 10).unwrap();
    assert_eq!(emails(&got), ["new.person@example.org"]);
    // Not offered while writing from another account, and nothing reached the table.
    assert!(
        s.suggest_contacts(Some("a2"), "new", 10)
            .unwrap()
            .is_empty()
    );
    let rows: i64 = s
        .with(|c| Ok(c.query_row("SELECT COUNT(*) FROM contacts", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(rows, 0);

    // A cancelled message takes them out; one refused address takes only that one out.
    s.note_recent_contacts(
        "a1",
        "msg-2",
        &[
            note("cancelled@example.org", true, 51),
            note("refused@example.org", true, 51),
        ],
    );
    s.drop_recent_contact("msg-2", "REFUSED@example.org");
    assert_eq!(
        emails(&s.suggest_contacts(Some("a1"), "cancel", 10).unwrap()),
        ["cancelled@example.org"]
    );
    assert!(
        s.suggest_contacts(Some("a1"), "refused", 10)
            .unwrap()
            .is_empty()
    );
    s.drop_recent_contacts("msg-2");
    assert!(
        s.suggest_contacts(Some("a1"), "cancel", 10)
            .unwrap()
            .is_empty()
    );

    // Taking someone off the list, removing the account, and locking all clear them too.
    s.note_recent_contacts("a1", "msg-3", &[note("off@example.org", true, 52)]);
    s.forget_contact_in(Some("a1"), "off@example.org").unwrap();
    assert!(
        s.suggest_contacts(Some("a1"), "off", 10)
            .unwrap()
            .is_empty()
    );
    s.note_recent_contacts("a1", "msg-4", &[note("acct@example.org", true, 53)]);
    s.delete_account("a1").unwrap();
    assert!(s.suggest_contacts(None, "acct", 10).unwrap().is_empty());
    s.note_recent_contacts("a1", "msg-5", &[note("locked@example.org", true, 54)]);
    s.lock();
    // Locked, nothing is offered (an error or an empty list, never the person).
    let shown = s.suggest_contacts(None, "locked", 10).unwrap_or_default();
    assert!(shown.is_empty());
    s.unlock(&key()).unwrap();
    assert!(s.suggest_contacts(None, "locked", 10).unwrap().is_empty());
}

#[test]
fn only_a_bounded_number_of_people_are_held_in_memory() {
    let (s, _) = store_with_inbox();
    for i in 0..500 {
        s.note_recent_contacts("a1", "m", &[note(&format!("p{i}@example.org"), true, i)]);
    }
    assert!(s.suggest_contacts(None, "p4", 20).unwrap().len() <= 20);
    // The oldest were dropped, the newest kept.
    assert!(s.suggest_contacts(None, "p0@", 20).unwrap().is_empty());
    assert_eq!(
        s.suggest_contacts(None, "p499@", 20).unwrap()[0].email,
        "p499@example.org"
    );
}

#[test]
fn odd_addresses_and_names_are_not_kept() {
    let (s, _) = store_with_inbox();
    let long_local = format!("{}@example.org", "x".repeat(70));
    let long_all = format!("a@{}.org", "d".repeat(260));
    for bad in [
        "no-at-sign",
        "a b@example.org",
        "ctrl\u{7}@example.org",
        "zero\u{200B}width@example.org",
        "@example.org",
        "who@",
        long_local.as_str(),
        long_all.as_str(),
    ] {
        s.note_contacts("a1", &[note(bad, true, 1)]).unwrap();
    }
    s.note_recent_contacts("a1", "m", &[note("x y@example.org", true, 1)]);
    assert!(s.suggest_contacts(None, "x", 20).unwrap().is_empty());
    assert!(s.suggest_contacts(None, "who", 20).unwrap().is_empty());
    assert!(s.suggest_contacts(None, "zero", 20).unwrap().is_empty());

    // A name that is an address in disguise, or that hides text with direction marks, is cleaned.
    s.note_contacts(
        "a1",
        &[
            ContactNote {
                name: "boss@real.example".into(),
                ..note("fake@evil.example", true, 1)
            },
            ContactNote {
                name: "Ann\u{202E}Lee\u{7}  Park".into(),
                ..note("ann@example.org", true, 1)
            },
        ],
    )
    .unwrap();
    let fake = s.suggest_contacts(None, "fake", 5).unwrap();
    assert_eq!(fake[0].name, "");
    assert!(s.suggest_contacts(None, "boss", 5).unwrap().is_empty());
    let ann = s.suggest_contacts(None, "ann", 5).unwrap();
    assert_eq!(ann[0].name, "AnnLee Park");
}

#[test]
fn machines_and_hosts_without_a_domain_are_not_offered() {
    let (s, inbox) = store_with_inbox();
    let mut cron = msg(1, "cron", "Cron", 5);
    cron.from_addr = "root@localhost".into();
    let mut bounce = msg(2, "x", "List", 6);
    bounce.from_addr = "bounces+12345@lists.example.org".into();
    let mut real = msg(3, "hi", "Rita", 7);
    real.from_addr = "rita@example.org".into();
    s.insert_messages(inbox, &[cron, bounce, real]).unwrap();
    assert!(s.suggest_contacts(None, "root", 5).unwrap().is_empty());
    assert!(s.suggest_contacts(None, "bounces", 5).unwrap().is_empty());
    assert_eq!(
        emails(&s.suggest_contacts(None, "rita", 5).unwrap()),
        ["rita@example.org"]
    );
}

#[test]
fn capitals_and_accents_are_ignored_while_typing() {
    let (s, _) = store_with_inbox();
    s.note_contacts(
        "a1",
        &[
            ContactNote {
                name: "José Müller-Łukasiewicz".into(),
                ..note("jm@example.org", true, 1)
            },
            ContactNote {
                name: "Zoë Ångström".into(),
                ..note("zoe@example.org", true, 1)
            },
        ],
    )
    .unwrap();
    for typed in [
        "jose",
        "JOSÉ",
        "Jose",
        "muller",
        "MÜLLER",
        "lukasiewicz",
        "jos\u{65}\u{301}",
    ] {
        assert_eq!(
            emails(&s.suggest_contacts(None, typed, 5).unwrap()),
            ["jm@example.org"],
            "{typed}"
        );
    }
    for typed in ["zoe", "angstrom", "ÅNGSTRÖM"] {
        assert_eq!(
            emails(&s.suggest_contacts(None, typed, 5).unwrap()),
            ["zoe@example.org"],
            "{typed}"
        );
    }
}

#[test]
fn mail_read_again_does_not_bring_back_someone_taken_off_the_list_but_a_new_message_does() {
    let (s, _) = store_with_inbox();
    let sent = folder_id(&s, "a1", "Sent");
    s.insert_messages(sent, &[sent_msg(1, "old@example.org", "", 100)])
        .unwrap();
    s.forget_contact_in(Some("a1"), "old@example.org").unwrap();
    // The same old message arrives again (a folder read again from the start).
    s.note_contacts("a1", &[note("old@example.org", true, 100)])
        .unwrap();
    assert!(s.suggest_contacts(None, "old", 5).unwrap().is_empty());
    // A message written later is a new choice to write to them.
    s.insert_messages(sent, &[sent_msg(2, "old@example.org", "", 200)])
        .unwrap();
    assert_eq!(s.suggest_contacts(None, "old", 5).unwrap().len(), 1);
}

#[test]
fn the_book_is_cut_down_to_the_most_used_people_per_account() {
    let (s, dir) = {
        let (s, d) = unlocked_file_store();
        (s, d)
    };
    let sent = folder_id(&s, "a1", "Sent");
    let batch: Vec<NewMessage> = (1..=100)
        .map(|i| sent_msg(i, &format!("p{i}@example.org"), "", i64::from(i)))
        .collect();
    s.insert_messages(sent, &batch).unwrap();
    // Person 100 is written to again and again, so is certain to stay.
    let more: Vec<NewMessage> = (101..=105)
        .map(|i| sent_msg(i, "p100@example.org", "", i64::from(i)))
        .collect();
    s.insert_messages(sent, &more).unwrap();
    s.with(|c| {
        c.execute("DELETE FROM meta WHERE key = 'contacts_rules'", [])?;
        Ok(())
    })
    .unwrap();
    s.lock();
    s.unlock(&key()).unwrap();
    let kept: i64 = s
        .with(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM contacts WHERE account = 'a1'",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(kept, 40);
    assert_eq!(s.suggest_contacts(None, "p100@", 5).unwrap().len(), 1);
    drop(s);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_lookup_with_nothing_sensible_typed_finds_nobody() {
    let (s, _) = store_with_inbox();
    s.note_contacts("a1", &[note("a@example.org", true, 1)])
        .unwrap();
    assert!(s.suggest_contacts(None, "", 5).unwrap().is_empty());
    assert!(s.suggest_contacts(None, "   ", 5).unwrap().is_empty());
    assert!(
        s.suggest_contacts(None, &"a".repeat(1000), 5)
            .unwrap()
            .is_empty()
    );
    // Characters that mean something to a database are only text.
    for typed in ["%", "_", "'; DROP TABLE contacts; --", "\\", "\u{0}"] {
        assert!(
            s.suggest_contacts(None, typed, 5).unwrap().is_empty(),
            "{typed:?}"
        );
    }
    assert_eq!(s.suggest_contacts(None, "a", 0).unwrap().len(), 1);
}
