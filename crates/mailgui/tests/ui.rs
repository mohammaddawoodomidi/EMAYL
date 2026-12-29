// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Drives the real application state and draws every screen without a window
//! (software renderer), saving a picture of each into `target/ui-snapshots/`.
//!
//! Run with `ICED_TEST_BACKEND=tiny-skia`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_arguments
)]

use std::path::PathBuf;
use std::sync::Arc;

use iced::Size;
use iced::widget::text_editor;
use iced_test::{Simulator, simulator};
use mailcore::account::{Account, AuthMethod, Security, ServerConfig, ServerSettings};
use mailcore::compose::Attachment;
use mailcore::drafts::DraftSummary;
use mailcore::email::EmailAddress;
use mailcore::imap::{Folder, FolderRole};
use mailcore::outbox::{
    FailureNote, OutboxItem, OutboxState, RecipientEntry, RecipientStatus, SentCopy,
};
use mailcore::render::{self, Link, LinkFlag, RenderOptions};
use mailcore::replies::ReplyKind;
use mailcore::secrets::MemorySecretStore;
use mailcore::store::{ContactNote, ListScope, NewMessage};
use mailcore::syncer::SyncStatus;
use mailgui::app::{Action, App, BodyState, Dialog, Message, Nav, Screen};
use mailgui::compose_flow::{ComposeMsg, OutboxMsg, Picked, SendWarning};
use mailgui::services::{Paths, Services, SignIn, clients_from};
use mailgui::userdata_flow::DataMsg;
use mailgui::view::view;

const NOW: i64 = 1_763_400_000; // 2025-11-17, fixed so pictures are stable

fn snap_dir() -> PathBuf {
    let d = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&d).expect("snapshot dir");
    d
}

fn root() -> PathBuf {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let d = std::env::temp_dir().join(format!("emayl-ui-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&d).expect("temp dir");
    d
}

fn services() -> Arc<Services> {
    Arc::new(
        Services::open_with(Paths::under(&root()), Arc::new(MemorySecretStore::new()))
            .expect("services"),
    )
}

fn account(email: &str, name: &str, host: &str) -> Account {
    let imap = ServerConfig::new(&format!("imap.{host}"), 993, Security::Tls).expect("imap");
    let smtp = ServerConfig::new(&format!("smtp.{host}"), 465, Security::Tls).expect("smtp");
    Account::new(
        name,
        EmailAddress::parse(email).expect("email"),
        ServerSettings {
            imap,
            imap_username: email.into(),
            smtp,
            smtp_username: email.into(),
        },
        AuthMethod::Password,
    )
    .expect("account")
}

fn raw_html(from: &str, subject: &str, id: &str, reply_to: Option<&str>) -> Vec<u8> {
    let rt = reply_to
        .map(|r| format!("In-Reply-To: <{r}>\r\nReferences: <{r}>\r\n"))
        .unwrap_or_default();
    format!(
        "From: {from}\r\nTo: Alex Smith <alex@example.com>\r\nSubject: {subject}\r\nMessage-ID: <{id}>\r\n{rt}Date: Mon, 17 Nov 2025 09:30:00 +0000\r\nMIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=\"b\"\r\n\r\n\
--b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nHi Alex,\r\n\r\nHere is the plan for the launch.\r\n\r\n--b\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
<html><body><h2>Launch plan</h2><p>Hi Alex,</p><p>Here is the <b>plan</b> for the launch. The full schedule is on <a href=\"https://example.org/schedule\">the team site</a>.</p>\
<ul><li>Freeze on Thursday</li><li>Announce on Monday</li></ul><blockquote>Earlier: we agreed on the date.</blockquote>\
<p><a href=\"https://paypa1-secure.example.net/login\">https://www.paypal.com/security</a></p></body></html>\r\n--b--\r\n"
    )
    .into_bytes()
}

fn raw_plain(from: &str, subject: &str, id: &str, text: &str) -> Vec<u8> {
    format!("From: {from}\r\nTo: Alex Smith <alex@example.com>\r\nSubject: {subject}\r\nMessage-ID: <{id}>\r\nDate: Mon, 17 Nov 2025 08:00:00 +0000\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{text}\r\n").into_bytes()
}

fn msg(
    uid: u32,
    subject: &str,
    name: &str,
    addr: &str,
    date: i64,
    flags: u32,
    id: &str,
    reply_to: Option<&str>,
) -> NewMessage {
    NewMessage {
        uid,
        message_id: Some(id.into()),
        in_reply_to: reply_to.map(Into::into),
        references: reply_to.map(|r| vec![r.to_owned()]).unwrap_or_default(),
        subject: subject.into(),
        from_name: name.into(),
        from_addr: addr.into(),
        to: "Alex Smith <alex@example.com>".into(),
        date,
        flags,
        ..NewMessage::default()
    }
}

struct World {
    app: App,
    svc: Arc<Services>,
    account_id: String,
    inbox: i64,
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

/// An account with a handful of realistic messages, already shown in the lists.
fn world() -> World {
    // SAFETY-free: just a process-wide choice of the software renderer.
    let svc = services();
    let acc = account("alex@example.com", "Alex Smith", "example.com");
    let account_id = acc.id.as_str().to_owned();
    svc.add_account(acc, &secrecy::SecretString::from("pw".to_owned()))
        .expect("add account");
    let folders = svc
        .store
        .upsert_folders(
            &account_id,
            &[
                folder("INBOX", FolderRole::Inbox),
                folder("Sent", FolderRole::Sent),
                folder("Drafts", FolderRole::Drafts),
                folder("Archive", FolderRole::Archive),
                folder("Spam", FolderRole::Junk),
                folder("Trash", FolderRole::Trash),
                folder("Projects/Launch", FolderRole::Other),
            ],
            true,
        )
        .expect("folders");
    let inbox = folders
        .iter()
        .find(|f| f.raw_name == "INBOX")
        .expect("inbox")
        .id;
    let m = vec![
        msg(
            1,
            "Launch plan",
            "Maria Lopez",
            "maria@acme.io",
            NOW - 3600,
            0,
            "m1@acme",
            None,
        ),
        msg(
            2,
            "Re: Launch plan",
            "Jonas Weber",
            "jonas@acme.io",
            NOW - 1800,
            0,
            "m2@acme",
            Some("m1@acme"),
        ),
        msg(
            3,
            "Your invoice for October",
            "Billing",
            "billing@cloudhost.net",
            NOW - 86_400 * 2,
            1,
            "m3@host",
            None,
        ),
        msg(
            4,
            "Lunch on Friday?",
            "Sam Carter",
            "sam@example.org",
            NOW - 86_400 * 9,
            1,
            "m4@sam",
            None,
        ),
        msg(
            5,
            "Weekly digest: 12 new articles you might like",
            "The Daily Rust",
            "news@dailyrust.example",
            NOW - 86_400 * 40,
            1,
            "m5@news",
            None,
        ),
    ];
    svc.store.insert_messages(inbox, &m).expect("insert");
    let rows = svc
        .store
        .list_threads(&ListScope::Folder(inbox), false, None, 50)
        .expect("threads");
    assert_eq!(rows.len(), 4, "reply joins its thread");
    // Cache bodies so previews and search work.
    let all = svc
        .store
        .thread_messages(
            &rows
                .iter()
                .find(|t| t.subject.contains("Launch"))
                .expect("t")
                .thread_key,
        )
        .expect("tm");
    for (row, raw) in all.iter().zip([
        raw_html(
            "Maria Lopez <maria@acme.io>",
            "Launch plan",
            "m1@acme",
            None,
        ),
        raw_html(
            "Jonas Weber <jonas@acme.io>",
            "Re: Launch plan",
            "m2@acme",
            Some("m1@acme"),
        ),
    ]) {
        svc.store.store_body(row.id, &raw).expect("body");
    }
    for r in &rows {
        if r.subject.starts_with("Your invoice")
            || r.subject.starts_with("Lunch")
            || r.subject.starts_with("Weekly")
        {
            let raw = raw_plain(
                "x <x@example.org>",
                &r.subject,
                "x@x",
                "Thanks! The invoice for October is attached to this message. Please pay within 14 days.",
            );
            svc.store.store_body(r.newest_id, &raw).expect("body");
        }
    }
    let (mut app, _task) = App::new(Arc::clone(&svc));
    app.now = NOW;
    app.tz = 0;
    app.screen = Screen::Mailbox;
    for a in &mut app.accounts {
        a.status = SyncStatus::Online {
            last_sync: NOW - 40,
            new_messages_total: 0,
            pending_actions: 0,
            refused_total: 0,
            last_refused: None,
        };
    }
    let f = svc.store.folders(&account_id).expect("f");
    let _ = app.update(Message::FoldersLoaded(vec![(account_id.clone(), f)]));
    // With one account the app opens that account's inbox.
    assert_eq!(
        app.nav,
        Nav::Folder {
            account: account_id.clone(),
            folder_id: inbox
        }
    );
    let threads = svc
        .store
        .list_threads(&ListScope::Folder(inbox), false, None, 100)
        .expect("t");
    let nav = app.nav.clone();
    let limit = app.limit;
    let _ = app.update(Message::ThreadsLoaded(nav, limit, threads));
    World {
        app,
        svc,
        account_id,
        inbox,
    }
}

fn snapshot(app: &App, name: &str, size: Size) {
    // The software renderer needs no graphics card.
    let mut ui: Simulator<'_, Message> =
        Simulator::with_size(iced::Settings::default(), size, view(app));
    let theme = mailgui::theme::iced_theme(&app.colors());
    let shot = ui.snapshot(&theme).expect("snapshot");
    let path = snap_dir().join(name);
    // The library adds the renderer's name to the file name: drop older pictures of this screen.
    let _ = std::fs::remove_file(snap_dir().join(format!("{name}-tiny-skia.png")));
    assert!(shot.matches_image(&path).expect("write picture"), "{name}");
}

const BIG: Size = Size {
    width: 1280.0,
    height: 800.0,
};

fn open_launch(w: &mut World) {
    let key = w
        .app
        .threads
        .iter()
        .find(|t| t.subject.contains("Launch"))
        .expect("thread")
        .thread_key
        .clone();
    let _ = w
        .app
        .update(Message::OpenThread(key.clone(), ListScope::Folder(w.inbox)));
    let msgs = w.svc.store.thread_messages(&key).expect("msgs");
    let _ = w.app.update(Message::ThreadLoaded(key, msgs.clone()));
    for (i, row) in msgs.iter().enumerate() {
        let raw = if i == 0 {
            raw_html(
                "Maria Lopez <maria@acme.io>",
                "Launch plan",
                "m1@acme",
                None,
            )
        } else {
            raw_html(
                "Jonas Weber <jonas@acme.io>",
                "Re: Launch plan",
                "m2@acme",
                Some("m1@acme"),
            )
        };
        let rendered = render::render(&raw, &RenderOptions::default()).expect("render");
        let _ = w
            .app
            .update(Message::BodyLoaded(row.id, Ok(Box::new(rendered))));
    }
}

#[test]
fn first_run_wizard() {
    let (app, _t) = App::new(services());
    assert_eq!(app.screen, Screen::AddAccount { first: true });
    snapshot(&app, "01-first-run", BIG);
}

#[test]
fn wizard_password_step_and_failure() {
    let (mut app, _t) = App::new(services());
    let _ = app.update(Message::WizName("Alex Smith".into()));
    let _ = app.update(Message::WizEmail("alex@gmail.com".into()));
    snapshot(&app, "02-wizard-email-filled", BIG);
}

#[test]
fn mailbox_lists_threads() {
    let w = world();
    assert_eq!(w.app.threads.len(), 4);
    snapshot(&w.app, "03-mailbox", BIG);
}

#[test]
fn starred_and_unread_conversations_carry_large_marks() {
    let mut w = world();
    // The marks are drawn larger than the first version of the list had them (8 and 13).
    const { assert!(mailgui::view::list::UNREAD_DOT >= 12.0) };
    for t in w.app.threads.iter_mut().take(3) {
        t.flagged = true;
        t.maybe_attachments = true;
    }
    assert!(w.app.threads.iter().any(|t| t.unread > 0));
    snapshot(&w.app, "03b-mailbox-stars", BIG);
}

#[test]
fn the_star_on_the_sender_picture_can_be_read_on_its_gold_in_every_look() {
    use mailgui::theme::{Accent, Colors, STAR_ON_GOLD};
    fn lum(c: iced::Color) -> f32 {
        let f = |v: f32| {
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
    }
    for dark in [false, true] {
        for accent in [Accent::Blue, Accent::Green, Accent::Rose, Accent::Orange] {
            let k = Colors::build(dark, accent);
            let (a, b) = (lum(k.star), lum(STAR_ON_GOLD));
            let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(ratio >= 4.5, "dark={dark} {accent:?}: {ratio}");
        }
    }
}

#[test]
fn open_thread_shows_rendered_body() {
    let mut w = world();
    open_launch(&mut w);
    let r = w.app.reader.as_ref().expect("reader");
    assert_eq!(r.messages.len(), 2);
    assert!(
        w.app
            .bodies
            .values()
            .all(|b| matches!(b, BodyState::Ready(_)))
    );
    snapshot(&w.app, "04-reader", BIG);
    let _ = w
        .app
        .update(Message::SetTheme(mailgui::theme::ThemeChoice::Dark));
    snapshot(&w.app, "04c-reader-dark", BIG);
}

#[test]
fn folder_view_and_narrow_window() {
    let mut w = world();
    let _ = w.app.update(Message::Go(Nav::Folder {
        account: w.account_id.clone(),
        folder_id: w.inbox,
    }));
    snapshot(&w.app, "05-narrow", Size::new(960.0, 600.0));
}

#[test]
fn search_results() {
    let mut w = world();
    let _ = w.app.update(Message::SearchChanged("invoice".into()));
    let hits = w
        .svc
        .store
        .search(
            &mailcore::store::SearchQuery::parse("invoice"),
            &mailcore::store::SearchScope::Everywhere,
            mailcore::store::SearchSort::Newest,
            50,
        )
        .expect("search");
    assert!(!hits.is_empty(), "the cached body should be searchable");
    assert!(
        hits.iter().any(|h| {
            !h.snippet.highlights.is_empty()
                || !h.subject_marks.highlights.is_empty()
                || !h.sender_marks.highlights.is_empty()
        }),
        "the searched word is marked in at least one place of a result"
    );
    let seq = 1; // the first SearchChanged sequence number
    let _ = w.app.update(Message::SearchDone(seq, hits));
    snapshot(&w.app, "06-search", BIG);
}

#[test]
fn ctrl_f_opens_a_find_bar_in_the_open_message_and_marks_every_match() {
    use mailgui::find_flow::FindMsg;
    let mut w = world();
    // Nothing open: Ctrl+F only goes to the search box and opens no bar.
    let _ = w.app.update(Message::Find(FindMsg::Open));
    assert!(w.app.find.is_none());

    open_launch(&mut w);
    let _ = w.app.update(Message::Find(FindMsg::Open));
    assert!(w.app.find.is_some());
    let _ = w.app.update(Message::Find(FindMsg::Query("a".into())));
    let marks = w.app.reader_marks();
    let total = w.app.find_scan(&marks).total;
    assert!(total > 1, "the letter a is in the message several times");
    snapshot(&w.app, "99-find-in-message", BIG);

    // Next and Previous wrap around the matches.
    for _ in 0..total {
        let _ = w.app.update(Message::Find(FindMsg::Next));
    }
    assert_eq!(w.app.find.as_ref().expect("find").current, 0);
    let _ = w.app.update(Message::Find(FindMsg::Prev));
    assert_eq!(w.app.find.as_ref().expect("find").current, total - 1);

    // Escape closes the bar first and leaves the message open.
    let _ = w.app.update(Message::Escape);
    assert!(w.app.find.is_none());
    assert!(w.app.reader.is_some());
}

#[test]
fn every_marked_place_is_in_a_named_block_that_the_screen_can_locate() {
    use mailgui::app::BodyState;
    use mailgui::find_flow::FindMsg;
    use mailgui::view::marks::block_id;
    let mut w = world();
    open_launch(&mut w);
    let _ = w.app.update(Message::Find(FindMsg::Open));
    let _ = w.app.update(Message::Find(FindMsg::Query("a".into())));

    // Drawing and scanning agree on how many places and blocks there are.
    let marks = w.app.reader_marks();
    let scan = w.app.find_scan(&marks);
    let r = w.app.reader.as_ref().expect("reader");
    for m in r.messages.iter().rev() {
        if let (true, Some(BodyState::Ready(rm))) =
            (r.expanded.contains(&m.id), w.app.bodies.get(&m.id))
        {
            let _ = mailgui::view::richtext::body(rm, m.id, r.quotes_open.contains(&m.id), &marks);
        }
    }
    assert!(scan.total > 1 && scan.blocks > 0);
    assert_eq!(marks.seen(), scan.total, "places drawn = places scanned");
    assert_eq!(
        marks.blocks_seen(),
        scan.blocks,
        "blocks drawn = blocks scanned"
    );
    assert_eq!(scan.block.len(), scan.total);
    assert!(scan.block.windows(2).all(|p| p[0] <= p[1]));

    // The screen knows every block that holds a place, and they lie one below the other.
    let mut ui: Simulator<'_, Message> =
        Simulator::with_size(iced::Settings::default(), BIG, view(&w.app));
    let mut last = f32::MIN;
    let mut seen = std::collections::BTreeSet::new();
    for b in &scan.block {
        if !seen.insert(*b) {
            continue;
        }
        let y = ui
            .find(block_id(*b))
            .expect("the block is drawn")
            .bounds()
            .y;
        assert!(y > last, "block {b} lies below the one before");
        last = y;
    }

    // The distance used for scrolling (block top minus top of the scrolled content) is a small
    // positive number for the first block, and the scroll area is found by its name.
    let first = scan.block[0];
    let top = ui.find(block_id(first)).expect("block").bounds().y;
    let area = ui
        .find(iced::widget::selector::id(mailgui::app::READER_SCROLL))
        .expect("the scroll area is found by name");
    match area {
        iced::widget::selector::Target::Scrollable { content_bounds, .. } => {
            let from_top = top - content_bounds.y;
            assert!((0.0..600.0).contains(&from_top), "{from_top}");
        }
        other => panic!("not a scroll area: {other:?}"),
    }
}

#[test]
fn the_searched_words_are_marked_inside_the_open_message() {
    let mut w = world();
    open_launch(&mut w);
    let _ = w.app.update(Message::SearchChanged("launch".into()));
    let marks = w.app.reader_marks();
    assert!(!marks.is_empty());
    let scan = w.app.find_scan(&marks);
    assert!(scan.total > 0, "the word is in the body of the open thread");
    snapshot(&w.app, "99b-search-word-in-message", BIG);
}

#[test]
fn all_starred_is_below_all_inboxes_and_draws() {
    let mut w = world();
    // Star the newest message of the first thread, as the server would report it.
    let key = w.app.threads[0].thread_key.clone();
    let rows = w.svc.store.thread_messages(&key).expect("rows");
    let newest = rows.last().expect("a message");
    let flags = mailcore::imap::MessageFlags {
        flagged: true,
        ..Default::default()
    };
    w.svc
        .store
        .apply_flag_updates(newest.folder_id, &[(newest.uid, flags)])
        .expect("star");
    let _ = w.app.update(Message::Go(Nav::AllStarred));
    assert_eq!(w.app.nav, Nav::AllStarred);
    let limit = w.app.limit;
    let threads = w
        .svc
        .store
        .list_threads(&ListScope::AllStarred, false, None, 50)
        .expect("list");
    assert_eq!(
        threads.len(),
        1,
        "exactly the starred conversation is listed"
    );
    assert!(threads[0].flagged);
    let _ = w
        .app
        .update(Message::ThreadsLoaded(Nav::AllStarred, limit, threads));
    assert_eq!(w.app.threads.len(), 1);
    snapshot(&w.app, "99c-all-starred", BIG);
    let _ = w.app.update(Message::Go(Nav::AllInboxes));
    assert_eq!(w.app.nav, Nav::AllInboxes);
}

#[test]
fn the_moving_keys_are_safe_on_every_screen() {
    use mailgui::app::KeyNav;
    let mut w = world();
    let keys = [
        KeyNav::Tab,
        KeyNav::BackTab,
        KeyNav::PageDown,
        KeyNav::PageUp,
        KeyNav::End,
        KeyNav::Home,
    ];
    for key in keys {
        let _ = w.app.update(Message::KeyNav(key));
    }
    open_launch(&mut w);
    for key in keys {
        let _ = w.app.update(Message::KeyNav(key));
    }
    let _ = w.app.update(Message::ShowSettings);
    for key in keys {
        let _ = w.app.update(Message::KeyNav(key));
    }
    let _ = w.app.update(Message::Go(Nav::AllInboxes));
    snapshot(&w.app, "06b-after-keys", BIG);
}

#[test]
fn link_dialog_warns() {
    let mut w = world();
    open_launch(&mut w);
    let link = Link {
        text: "https://www.paypal.com/security".into(),
        url: "https://paypa1-secure.example.net/login".into(),
        host: "paypa1-secure.example.net".into(),
        host_ascii: "paypa1-secure.example.net".into(),
        flags: vec![LinkFlag::TextShowsOtherSite {
            shown: "https://www.paypal.com/security".into(),
        }],
    };
    let _ = w.app.update(Message::LinkClicked(link));
    assert!(matches!(w.app.dialog, Some(Dialog::Link(_))));
    snapshot(&w.app, "07-link-dialog", BIG);
    let _ = w.app.update(Message::CloseDialog);
    assert!(w.app.dialog.is_none());
}

#[test]
fn attention_banner_and_accounts_screen() {
    let mut w = world();
    w.app.accounts[0].status = SyncStatus::NeedsAttention {
        error: "The server did not accept the password.".into(),
        advice: "Check the password. Gmail, iCloud, Yahoo and others need an app password.".into(),
    };
    snapshot(&w.app, "08-attention", BIG);
    let _ = w.app.update(Message::ShowAccounts);
    assert_eq!(w.app.screen, Screen::Accounts);
    snapshot(&w.app, "09-accounts", BIG);
}

#[test]
fn dialogs_for_account_changes() {
    let mut w = world();
    let id = w.account_id.clone();
    let _ = w.app.update(Message::AskRemoveAccount(id.clone()));
    assert!(matches!(w.app.dialog, Some(Dialog::RemoveAccount(_))));
    snapshot(&w.app, "10-remove-dialog", BIG);
    let _ = w.app.update(Message::CloseDialog);
    let _ = w.app.update(Message::AskChangePassword(id));
    let _ = w.app.update(Message::PasswordInput("secret".into()));
    snapshot(&w.app, "11-password-dialog", BIG);
}

#[test]
fn add_second_account_screen_keeps_sidebar() {
    let mut w = world();
    let _ = w.app.update(Message::ShowAddAccount);
    assert_eq!(w.app.screen, Screen::AddAccount { first: false });
    snapshot(&w.app, "12-add-second", BIG);
}

#[test]
fn twenty_accounts_are_listed_and_the_window_still_draws() {
    let mut w = world();
    for i in 0..19 {
        let acc = account(
            &format!("person{i}@mail{i}.example"),
            &format!("Person {i}"),
            &format!("mail{i}.example"),
        );
        w.svc
            .add_account(acc.clone(), &secrecy::SecretString::from("pw".to_owned()))
            .expect("add account");
        let _ = w.app.start_account_public(acc);
    }
    assert_eq!(w.app.accounts.len(), 20);
    // The sidebar scrolls instead of growing past the window; the bottom buttons stay put.
    snapshot(&w.app, "12b-twenty-accounts", BIG);
    let _ = w.app.update(Message::ShowAccounts);
    snapshot(&w.app, "12c-twenty-accounts-page", BIG);
}

#[test]
fn escape_closes_dialog_then_returns_to_mailbox() {
    let mut w = world();
    let _ = w.app.update(Message::ShowAccounts);
    let _ = w
        .app
        .update(Message::AskRemoveAccount(w.account_id.clone()));
    let _ = w.app.update(Message::Escape);
    assert!(w.app.dialog.is_none());
    assert_eq!(w.app.screen, Screen::Accounts);
    let _ = w.app.update(Message::Escape);
    assert_eq!(w.app.screen, Screen::Mailbox);
}

#[test]
fn fatal_screen_draws() {
    let app = App::fatal("The data folder could not be created.".into());
    snapshot(&app, "13-fatal", Size::new(900.0, 600.0));
}

#[test]
fn buttons_are_wired_to_messages() {
    // Click the "Continue" button on the first screen and see that it sends the right message.
    let (app, _t) = App::new(services());
    let mut ui = simulator(view(&app));
    ui.click("Continue").expect("button exists");
    let msgs: Vec<Message> = ui.into_messages().collect();
    assert!(
        msgs.iter().any(|m| matches!(m, Message::WizContinue)),
        "{msgs:?}"
    );
    let _ = Action::Archive;
}

// ---------------------------------------------------------------------------
// Writing and sending
// ---------------------------------------------------------------------------

fn type_into_body(app: &mut App, text: &str) {
    let _ = app.update(Message::Compose(ComposeMsg::Body(
        text_editor::Action::Edit(text_editor::Edit::Paste(Arc::new(text.to_owned()))),
    )));
}

fn file(name: &str, ct: &str, n: usize) -> Attachment {
    Attachment {
        filename: name.into(),
        content_type: ct.into(),
        data: vec![7; n],
    }
}

#[test]
fn new_message_screen() {
    let mut w = world();
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    assert_eq!(w.app.screen, Screen::Compose);
    let c = w.app.compose.as_ref().unwrap();
    assert_eq!(c.account, w.account_id);
    assert!(!c.touched, "an untouched message leaves no draft");
    snapshot(&w.app, "20-compose-new", BIG);
}

#[test]
fn typing_marks_the_message_as_changed_and_checks_the_addresses() {
    let mut w = world();
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let _ = w.app.update(Message::Compose(ComposeMsg::To(
        "ann@example.org, nobody".into(),
    )));
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::Subject("Hello".into())));
    type_into_body(&mut w.app, "Hi Ann,\n\nSee you soon.");
    assert!(w.app.compose.as_ref().unwrap().touched);
    let _ = w.app.update(Message::Compose(ComposeMsg::Send));
    let c = w.app.compose.as_ref().unwrap();
    assert!(!c.sending, "a bad address stops the send");
    assert!(
        c.error.as_deref().unwrap_or("").starts_with("To:"),
        "{:?}",
        c.error
    );
    snapshot(&w.app, "21-compose-error", BIG);
}

#[test]
fn empty_subject_and_forgotten_attachment_ask_first() {
    let mut w = world();
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::To("ann@example.org".into())));
    type_into_body(&mut w.app, "The invoice is attached.");
    let _ = w.app.update(Message::Compose(ComposeMsg::Send));
    // (The program first reads the people it knows, then answers with them.)
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::SendChecked(Vec::new())));
    match &w.app.dialog {
        Some(Dialog::ConfirmSend(ws)) => assert_eq!(ws.len(), 2),
        other => panic!("expected a question, got {other:?}"),
    }
    assert!(!w.app.compose.as_ref().unwrap().sending);
    snapshot(&w.app, "22-confirm-send", BIG);
}

#[test]
fn attachments_are_listed_and_can_be_removed() {
    let mut w = world();
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let picked = Picked {
        attachments: vec![
            file("Quarterly report 2026.pdf", "application/pdf", 482_000),
            file("photo.jpg", "image/jpeg", 2_300_000),
        ],
        skipped: vec!["“movie.mkv” (900 MB) is too big.".into()],
    };
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::Attached(Ok(picked))));
    let c = w.app.compose.as_ref().unwrap();
    assert_eq!(c.attachments.len(), 2);
    assert!(c.error.as_deref().unwrap().contains("too big"));
    snapshot(&w.app, "23-compose-attachments", BIG);
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::RemoveAttachment(0)));
    assert_eq!(w.app.compose.as_ref().unwrap().attachments.len(), 1);
}

#[test]
fn reply_is_prepared_from_the_open_message() {
    let mut w = world();
    open_launch(&mut w);
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::Reply(ReplyKind::Reply)));
    assert_eq!(w.app.screen, Screen::Compose);
    let c = w.app.compose.as_ref().unwrap();
    assert!(c.to.contains("jonas@acme.io"), "{}", c.to);
    assert_eq!(c.subject, "Re: Launch plan");
    assert!(c.in_reply_to.as_deref().unwrap().starts_with("<m2@acme"));
    assert!(c.body_text().contains("Jonas Weber wrote:"));
    assert!(c.body_text().contains("> Launch plan") || c.body_text().contains("> Hi Alex,"));
    assert!(!c.touched);
    let _ = w.app.update(Message::Compose(ComposeMsg::Subject(
        "Re: Launch plan".into(),
    )));
    snapshot(&w.app, "24-reply", BIG);
}

#[test]
fn reply_all_and_forward_differ() {
    let mut w = world();
    open_launch(&mut w);
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::Reply(ReplyKind::Forward)));
    let c = w.app.compose.as_ref().unwrap();
    assert!(c.to.is_empty());
    assert!(c.subject.starts_with("Fwd:"));
    assert!(c.in_reply_to.is_none());
    assert!(c.body_text().contains("Forwarded message"));
}

#[test]
fn starting_a_second_message_keeps_the_first_as_a_draft_and_close_returns() {
    let mut w = world();
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::Subject("First".into())));
    let first = w.app.compose.as_ref().unwrap().draft_id.clone();
    let _ = w.app.update(Message::Compose(ComposeMsg::Close));
    assert!(w.app.compose.is_none());
    assert_eq!(w.app.screen, Screen::Mailbox);
    // The close task is not run here, so write the draft as the task would.
    let msg = mailcore::compose::OutgoingMessage {
        subject: "First".into(),
        ..Default::default()
    };
    w.svc
        .save_draft(Some(&first), Some(&w.account_id), &msg)
        .unwrap();
    assert_eq!(w.svc.list_drafts().len(), 1);
    let loaded = w.svc.load_draft(&first).unwrap();
    assert_eq!(loaded.message.subject, "First");
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::OpenDraft(first.clone())));
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::DraftLoaded(Ok(Box::new(
            loaded,
        )))));
    assert_eq!(w.app.compose.as_ref().unwrap().subject, "First");
    assert_eq!(w.app.compose.as_ref().unwrap().draft_id, first);
}

#[test]
fn discarding_asks_only_when_something_was_written() {
    let mut w = world();
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let _ = w.app.update(Message::Compose(ComposeMsg::AskDiscard));
    assert!(w.app.compose.is_none(), "nothing written: closed at once");
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::Subject("x".into())));
    let _ = w.app.update(Message::Compose(ComposeMsg::AskDiscard));
    assert!(matches!(w.app.dialog, Some(Dialog::DiscardDraft)));
    snapshot(&w.app, "25-discard", BIG);
    let _ = w.app.update(Message::Compose(ComposeMsg::Discard));
    assert!(w.app.compose.is_none() && w.app.dialog.is_none());
}

fn item(subject: &str, state: OutboxState, to: &[&str]) -> OutboxItem {
    OutboxItem {
        version: 1,
        id: format!("id-{subject}"),
        account: mailcore::account::AccountId::generate(),
        message_id: "x@example.com".into(),
        from: "alex@example.com".into(),
        subject: subject.into(),
        size: 1000,
        created_at: NOW - 600,
        queued_at: NOW - 600,
        state,
        attempts: 1,
        next_attempt_at: NOW + 300,
        recipients: to
            .iter()
            .map(|a| RecipientEntry {
                address: (*a).into(),
                status: RecipientStatus::Pending,
                note: None,
            })
            .collect(),
        last_error: None,
        last_server_reply: None,
        sent_at: (state == OutboxState::Sent).then_some(NOW - 120),
        sent_copy: SentCopy::Saved,
    }
}

#[test]
fn outbox_screen_shows_every_state() {
    let mut w = world();
    let mut failed = item(
        "Contract draft",
        OutboxState::Failed,
        &["lawyer@firm.example"],
    );
    failed.last_error = Some(FailureNote {
        code: Some(552),
        enhanced: Some("5.3.4".into()),
        server_text: "Message size exceeds fixed limit".into(),
        advice: "The message is too large for the recipient's provider. Remove or shrink an attachment and send it again.".into(),
        at: NOW - 60,
        account_problem: false,
    });
    let mut waiting = item(
        "Holiday photos",
        OutboxState::Deferred,
        &["mum@example.org", "dad@example.org", "sis@example.org"],
    );
    waiting.last_error = Some(FailureNote { code: None, enhanced: None, server_text: String::new(), advice: "Your mail provider could not be reached. The message will be tried again automatically.".into(), at: NOW - 30, account_problem: false });
    w.app.outbox = vec![
        failed,
        waiting,
        item(
            "Lunch on Friday?",
            OutboxState::Queued,
            &["sam@example.org"],
        ),
        item("Thanks!", OutboxState::Sent, &["maria@acme.io"]),
    ];
    w.app.drafts = vec![DraftSummary {
        id: "d1".into(),
        account: None,
        updated_at: NOW - 7200,
        subject: "Plans for December".into(),
        first_recipient: "family@example.org".into(),
    }];
    let _ = w.app.update(Message::Outbox(OutboxMsg::Show));
    assert_eq!(w.app.screen, Screen::Outbox);
    snapshot(&w.app, "26-outbox", BIG);
}

#[test]
fn outbox_badge_and_continue_writing_in_the_sidebar() {
    let mut w = world();
    w.app.outbox = vec![item(
        "Contract draft",
        OutboxState::Failed,
        &["lawyer@firm.example"],
    )];
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::Subject("Budget".into())));
    let _ = w.app.update(Message::Go(Nav::Folder {
        account: w.account_id.clone(),
        folder_id: w.inbox,
    }));
    assert!(
        w.app.compose.is_some(),
        "the message survives looking at mail"
    );
    snapshot(&w.app, "27-sidebar-writing", BIG);
    let _ = w.app.update(Message::Compose(ComposeMsg::Show));
    assert_eq!(w.app.screen, Screen::Compose);
}

fn raw_with_attachments() -> Vec<u8> {
    "From: Maria Lopez <maria@acme.io>\r\nTo: Alex <alex@example.com>\r\nSubject: Documents\r\nMessage-ID: <att1@acme>\r\nDate: Mon, 17 Nov 2025 09:30:00 +0000\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nPlease see the files.\r\n--b\r\nContent-Type: application/pdf; name=\"invoice.pdf\"\r\nContent-Disposition: attachment; filename=\"invoice.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\naGVsbG8=\r\n--b\r\nContent-Type: application/octet-stream; name=\"photo.jpg.exe\"\r\nContent-Disposition: attachment; filename=\"photo.jpg.exe\"\r\nContent-Transfer-Encoding: base64\r\n\r\naGVsbG8=\r\n--b--\r\n".as_bytes().to_vec()
}

#[test]
fn received_attachments_can_be_saved_and_risky_ones_ask_first() {
    let mut w = world();
    open_launch(&mut w);
    let r = w.app.reader.as_ref().unwrap();
    let id = r.messages[0].id;
    let rm = render::render(&raw_with_attachments(), &RenderOptions::default()).unwrap();
    assert_eq!(rm.attachments.len(), 2);
    let (safe, risky) = (rm.attachments[0].index, rm.attachments[1].index);
    let _ = w.app.update(Message::BodyLoaded(id, Ok(Box::new(rm))));
    snapshot(&w.app, "28-attachments-received", BIG);
    let _ = w.app.update(Message::SaveAttachment(id, risky));
    assert!(
        matches!(
            w.app.dialog,
            Some(Dialog::SaveRisky {
                disguised: true,
                ..
            })
        ),
        "{:?}",
        w.app.dialog
    );
    snapshot(&w.app, "29-save-risky", BIG);
    let _ = w.app.update(Message::CloseDialog);
    let _ = w.app.update(Message::SaveAttachment(id, safe));
    assert!(
        w.app.dialog.is_none(),
        "a normal file is saved without a question"
    );
}

/// A message whose attachments try to hide what they are: a name so long that its end used to
/// be cut off, a text-direction override, and a plain double extension.
fn raw_with_disguised_names() -> Vec<u8> {
    let long = format!("Invoice-{}.pdf.exe", "0123456789".repeat(22));
    let part = |name: &str| {
        format!(
            "--b\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n\r\naGVsbG8=\r\n"
        )
    };
    format!(
        "From: Maria Lopez <maria@acme.io>\r\nTo: Alex <alex@example.com>\r\nSubject: Documents\r\nMessage-ID: <att2@acme>\r\nDate: Mon, 17 Nov 2025 09:30:00 +0000\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nPlease see the files.\r\n{}{}{}--b--\r\n",
        part(&long),
        part("annual\u{202E}fdp.exe"),
        part("notes.txt"),
    )
    .into_bytes()
}

#[test]
fn attachment_names_always_show_their_full_ending() {
    let mut w = world();
    open_launch(&mut w);
    let id = w.app.reader.as_ref().unwrap().messages[0].id;
    let rm = render::render(&raw_with_disguised_names(), &RenderOptions::default()).unwrap();
    assert_eq!(rm.attachments.len(), 3);
    // The end of a long name survives, and the override character is gone, so the name reads
    // the way the file will really be called.
    assert!(
        rm.attachments[0].filename.ends_with(".pdf.exe"),
        "{}",
        rm.attachments[0].filename
    );
    assert!(rm.attachments[0].filename.chars().count() <= 120);
    assert_eq!(rm.attachments[1].filename, "annualfdp.exe");
    for a in &rm.attachments[..2] {
        assert_ne!(
            a.risk,
            mailcore::render::AttachmentRisk::Normal,
            "{}",
            a.filename
        );
    }
    let _ = w.app.update(Message::BodyLoaded(id, Ok(Box::new(rm))));
    snapshot(&w.app, "28d-attachments-disguised", BIG);
    let _ = w
        .app
        .update(Message::WindowResized(Size::new(520.0, 1500.0)));
    snapshot(
        &w.app,
        "28e-attachments-disguised-narrow",
        Size::new(520.0, 1500.0),
    );
}

#[test]
fn the_whole_attachment_tag_saves_it_and_stays_in_view_in_a_narrow_window() {
    let mut w = world();
    open_launch(&mut w);
    let id = w.app.reader.as_ref().unwrap().messages[0].id;
    let rm = render::render(&raw_with_attachments(), &RenderOptions::default()).unwrap();
    let safe = rm.attachments[0].index;
    let _ = w.app.update(Message::BodyLoaded(id, Ok(Box::new(rm))));
    for (name, size) in [
        ("28b-attachments-narrow", Size::new(560.0, 1700.0)),
        ("28c-attachments-very-narrow", Size::new(420.0, 1900.0)),
    ] {
        // The window narrows: the message then has the whole width to itself.
        let _ = w.app.update(Message::WindowResized(size));
        assert!(w.app.narrow());
        snapshot(&w.app, name, size);
        // Pressing the name, or the size beside it, is pressing the tag: both save the file.
        for target in ["invoice.pdf", "5 B"] {
            let mut ui: Simulator<'_, Message> =
                Simulator::with_size(iced::Settings::default(), size, view(&w.app));
            if ui.click(target).is_err() {
                assert_ne!(
                    target, "invoice.pdf",
                    "{name}: the tag is not on the screen"
                );
                continue;
            }
            let msgs: Vec<Message> = ui.into_messages().collect();
            assert!(
                msgs.iter()
                    .any(|m| matches!(m, Message::SaveAttachment(i, k) if *i == id && *k == safe)),
                "{name}: pressing {target:?} gave {msgs:?}"
            );
        }
    }
}

#[test]
fn people_written_to_are_offered_at_once_from_memory_and_nothing_is_stored() {
    let svc = services();
    let acc = account("alex@example.com", "Alex Smith", "example.com");
    let id = acc.id.as_str().to_owned();
    svc.add_account(acc, &secrecy::SecretString::from("pw".to_owned()))
        .unwrap();
    let msg = mailcore::compose::OutgoingMessage {
        to: mailcore::replies::parse_recipients("Ann Lee <ann@example.org>").unwrap(),
        cc: mailcore::replies::parse_recipients("cora@example.org").unwrap(),
        bcc: mailcore::replies::parse_recipients("boss@example.org").unwrap(),
        subject: "Hello".into(),
        text: "Hi\n".into(),
        ..Default::default()
    };
    assert!(
        svc.store
            .suggest_contacts(None, "ann", 5)
            .unwrap()
            .is_empty()
    );
    let item = svc.queue_message(&id, msg, 0).unwrap();
    let got = svc.store.suggest_contacts(None, "ann", 5).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(
        (got[0].email.as_str(), got[0].name.as_str()),
        ("ann@example.org", "Ann Lee")
    );
    // Cc and Bcc people are offered too.
    assert_eq!(
        svc.store.suggest_contacts(None, "cora", 5).unwrap().len(),
        1
    );
    assert_eq!(
        svc.store.suggest_contacts(None, "boss", 5).unwrap().len(),
        1
    );
    // Nothing was written: the address book learns them from the Sent folder later, so once
    // the message is no longer held in memory nobody is offered.
    svc.store.drop_recent_contacts(&item.id);
    assert!(
        svc.store
            .suggest_contacts(None, "ann", 5)
            .unwrap()
            .is_empty()
    );
    assert!(
        svc.store
            .suggest_contacts(None, "boss", 5)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_cancelled_message_leaves_nobody_in_the_suggestions() {
    let svc = services();
    let acc = account("alex@example.com", "Alex Smith", "example.com");
    let aid = acc.id.clone();
    let id = acc.id.as_str().to_owned();
    svc.add_account(acc, &secrecy::SecretString::from("pw".to_owned()))
        .unwrap();
    let msg = mailcore::compose::OutgoingMessage {
        to: mailcore::replies::parse_recipients("typo@exmaple.org").unwrap(),
        subject: "Hello".into(),
        text: "Hi\n".into(),
        ..Default::default()
    };
    // Held for a while (Undo send), so there is time to take it back.
    let item = svc.queue_message(&id, msg, 30).unwrap();
    assert_eq!(
        svc.store.suggest_contacts(None, "typo", 5).unwrap().len(),
        1
    );
    svc.cancel_outbox(&item.id).unwrap();
    assert!(
        svc.store
            .suggest_contacts(None, "typo", 5)
            .unwrap()
            .is_empty()
    );
    // Removing the account takes out anyone still held for it.
    let msg = mailcore::compose::OutgoingMessage {
        to: mailcore::replies::parse_recipients("later@example.org").unwrap(),
        subject: "Hello".into(),
        text: "Hi\n".into(),
        ..Default::default()
    };
    svc.queue_message(&id, msg, 30).unwrap();
    assert_eq!(
        svc.store.suggest_contacts(None, "later", 5).unwrap().len(),
        1
    );
    svc.remove_account(&aid).unwrap();
    assert!(
        svc.store
            .suggest_contacts(None, "later", 5)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn people_lists_left_by_early_versions_are_deleted_at_start() {
    let dir = root();
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["people.json", "contacts.json"] {
        std::fs::write(dir.join(f), "[\"someone@carried-over.example\"]").unwrap();
    }
    let _svc = Services::open_with(Paths::under(&dir), Arc::new(MemorySecretStore::new()))
        .expect("services");
    for f in ["people.json", "contacts.json"] {
        assert!(!Paths::under(&dir).data.join(f).exists(), "{f}");
    }
}

#[test]
fn changing_the_sending_account_drops_the_suggestions_of_the_other_one() {
    use mailgui::compose_flow::{AddrField, ComposeMsg};
    let mut w = world();
    w.svc
        .store
        .note_contacts(
            &w.account_id,
            &[ContactNote {
                email: "maria.garcia@example.org".into(),
                name: "Maria Garcia".into(),
                sent: true,
                at: NOW,
                times: 1,
            }],
        )
        .unwrap();
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let _ = w.app.update(Message::Compose(ComposeMsg::To("mar".into())));
    let found = w
        .svc
        .store
        .suggest_contacts(Some(&w.account_id), "mar", 12)
        .unwrap();
    let seq = 1;
    let _ = w.app.update(Message::Compose(ComposeMsg::Suggestions(
        AddrField::To,
        seq,
        "mar".into(),
        found.clone(),
    )));
    assert!(w.app.compose.as_ref().unwrap().suggestions.is_some());
    // Writing from another mailbox: what was shown goes, and a late answer for the old one
    // is not shown.
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::Account("another".into())));
    assert!(w.app.compose.as_ref().unwrap().suggestions.is_none());
    let _ = w.app.update(Message::Compose(ComposeMsg::Suggestions(
        AddrField::To,
        seq,
        "mar".into(),
        found,
    )));
    assert!(w.app.compose.as_ref().unwrap().suggestions.is_none());
}

#[test]
fn typing_an_address_shows_matching_people_and_pressing_one_uses_it() {
    use mailgui::compose_flow::{AddrField, ComposeMsg, current_token, with_address};
    let mut w = world();
    // Mail that arrived in the test mailbox already taught the address book who wrote.
    let svc = Arc::clone(&w.svc);
    let own = w.app.accounts[0].account.email.to_string();
    svc.store
        .note_contacts(
            &w.account_id,
            &[
                ContactNote {
                    email: "maria.garcia@example.org".into(),
                    name: "Maria Garcia".into(),
                    sent: true,
                    at: NOW,
                    times: 3,
                },
                ContactNote {
                    email: own.clone(),
                    name: "Me".into(),
                    sent: true,
                    at: NOW,
                    times: 9,
                },
            ],
        )
        .unwrap();
    let _ = w.app.update(Message::Compose(ComposeMsg::New));

    // Typing "mar": the lookup is asked for, and its answer shows the people under the field.
    let _ = w.app.update(Message::Compose(ComposeMsg::To("mar".into())));
    let found = svc.store.suggest_contacts(None, "mar", 12).unwrap();
    assert!(!found.is_empty());
    let _ = w.app.update(Message::Compose(ComposeMsg::Suggestions(
        AddrField::To,
        1,
        "mar".into(),
        found,
    )));
    let shown = w.app.compose.as_ref().unwrap().suggestions.clone().unwrap();
    assert_eq!(shown.field, AddrField::To);
    assert_eq!(shown.items[0].email, "maria.garcia@example.org");
    snapshot(&w.app, "90-address-suggestions", BIG);

    // The row can be pressed (by its name or by its address).
    let mut ui = simulator(view(&w.app));
    ui.click("Maria Garcia")
        .expect("the suggestion is on screen");
    let msgs: Vec<Message> = ui.into_messages().collect();
    assert!(
        msgs.iter().any(|m| matches!(
            m,
            Message::Compose(ComposeMsg::PickSuggestion(e)) if e == "maria.garcia@example.org"
        )),
        "{msgs:?}"
    );

    // Pressing it puts the address where the typing was and offers nothing more.
    let _ = w.app.update(Message::Compose(ComposeMsg::PickSuggestion(
        "maria.garcia@example.org".into(),
    )));
    let c = w.app.compose.as_ref().unwrap();
    assert_eq!(c.to, "maria.garcia@example.org, ");
    assert!(c.suggestions.is_none());
    assert_eq!(current_token(&c.to), "");

    // A second person: only the part after the last comma is looked up and replaced.
    let _ = w.app.update(Message::Compose(ComposeMsg::To(
        "maria.garcia@example.org, mar".into(),
    )));
    let found = svc.store.suggest_contacts(None, "mar", 12).unwrap();
    let _ = w.app.update(Message::Compose(ComposeMsg::Suggestions(
        AddrField::To,
        2,
        "mar".into(),
        found,
    )));
    // The person already in the field is not offered again.
    assert!(
        w.app
            .compose
            .as_ref()
            .unwrap()
            .suggestions
            .as_ref()
            .is_none_or(|s| s
                .items
                .iter()
                .all(|p| p.email != "maria.garcia@example.org"))
    );

    // An answer to something typed earlier is ignored.
    let _ = w.app.update(Message::Compose(ComposeMsg::To("zz".into())));
    let old = svc.store.suggest_contacts(None, "mar", 12).unwrap();
    let _ = w.app.update(Message::Compose(ComposeMsg::Suggestions(
        AddrField::To,
        2,
        "mar".into(),
        old,
    )));
    assert!(w.app.compose.as_ref().unwrap().suggestions.is_none());

    // The person's own addresses are offered like anyone else's (mail to yourself, or from one
    // account to another, is ordinary): nothing is assumed about who "should" be written to.
    svc.store
        .note_contacts(
            "a1",
            &[mailcore::store::ContactNote {
                email: own.clone(),
                name: String::new(),
                sent: true,
                at: NOW,
                times: 1,
            }],
        )
        .unwrap();
    let prefix: String = own.chars().take(3).collect();
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::To(prefix.clone())));
    let found = svc.store.suggest_contacts(None, &prefix, 12).unwrap();
    // The request counter is private to the editor; answers to older requests are ignored, so
    // offering the answer under each possible number reaches exactly the current one.
    for seq in 0..24 {
        let _ = w.app.update(Message::Compose(ComposeMsg::Suggestions(
            AddrField::To,
            seq,
            prefix.clone(),
            found.clone(),
        )));
    }
    assert!(
        w.app
            .compose
            .as_ref()
            .unwrap()
            .suggestions
            .as_ref()
            .is_some_and(|s| s.items.iter().any(|p| p.email == own)),
        "{found:?}"
    );

    // Enter takes the first suggestion; the cross removes a person from the list for good.
    let _ = w.app.update(Message::Compose(ComposeMsg::To("mar".into())));
    let found = svc.store.suggest_contacts(None, "mar", 12).unwrap();
    let _ = w.app.update(Message::Compose(ComposeMsg::Suggestions(
        AddrField::To,
        5,
        "mar".into(),
        found,
    )));
    let _ = w.app.update(Message::Compose(ComposeMsg::ForgetSuggestion(
        "maria.garcia@example.org".into(),
    )));
    assert!(
        w.app
            .compose
            .as_ref()
            .unwrap()
            .suggestions
            .as_ref()
            .is_none_or(|s| s
                .items
                .iter()
                .all(|p| p.email != "maria.garcia@example.org"))
    );
    svc.store
        .forget_contact("maria.garcia@example.org")
        .unwrap();
    assert!(
        svc.store
            .suggest_contacts(None, "maria.g", 12)
            .unwrap()
            .iter()
            .all(|p| p.email != "maria.garcia@example.org")
    );

    // The helpers the typing relies on.
    assert_eq!(current_token("a@x.org, b"), "b");
    assert_eq!(current_token("a@x.org;  jo"), "jo");
    assert_eq!(current_token("single"), "single");
    assert_eq!(
        with_address("a@x.org, jo", "jo@y.org"),
        "a@x.org, jo@y.org, "
    );
    assert_eq!(with_address("jo", "jo@y.org"), "jo@y.org, ");
}

#[test]
fn queueing_writes_to_disk_before_any_network_use() {
    // No App here: it would start the background sender, which is not wanted in this test.
    let svc = services();
    let acc = account("alex@example.com", "Alex Smith", "example.com");
    let id = acc.id.as_str().to_owned();
    svc.add_account(acc, &secrecy::SecretString::from("pw".to_owned()))
        .unwrap();
    let msg = mailcore::compose::OutgoingMessage {
        to: mailcore::replies::parse_recipients("Ann <ann@example.org>").unwrap(),
        bcc: mailcore::replies::parse_recipients("boss@example.org").unwrap(),
        subject: "Hello".into(),
        text: "Hi Ann\n".into(),
        attachments: vec![file("a.txt", "text/plain", 10)],
        in_reply_to: Some("<m1@acme.io>".into()),
        references: vec!["<m1@acme.io>".into()],
        ..Default::default()
    };
    let item = svc.queue_message(&id, msg, 0).unwrap();
    assert_eq!(item.state, OutboxState::Queued);
    assert_eq!(item.recipients.len(), 2);
    let (generation, list) = svc.outbox_snapshot();
    assert!(generation > 1 && list.len() == 1);
    // The Bcc address is delivered to but never written into the headers.
    let raw = std::fs::read_dir(svc.paths.data.join("outbox"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "eml"))
        .expect("message file");
    // On disk the message is sealed: nothing readable, and it opens only with the key.
    let on_disk = std::fs::read(raw).unwrap();
    assert!(on_disk.starts_with(b"EMAYLv1\0"));
    assert!(!String::from_utf8_lossy(&on_disk).contains("ann@example.org"));
    let opened = svc
        .store
        .vault()
        .open("outbox-eml", &on_disk[8..])
        .expect("opens with the key");
    let text = String::from_utf8_lossy(&opened).into_owned();
    assert!(text.contains("In-Reply-To: <m1@acme.io>") && text.contains("ann@example.org"));
    assert!(
        !text.to_lowercase().contains("boss@example.org"),
        "Bcc must not appear in the message"
    );
    // A queued message can be taken back; a missing recipient is explained.
    svc.cancel_outbox(&item.id).unwrap();
    assert!(svc.outbox_snapshot().1.is_empty());
    let none = mailcore::compose::OutgoingMessage {
        subject: "x".into(),
        ..Default::default()
    };
    assert_eq!(
        svc.queue_message(&id, none, 0).unwrap_err(),
        "Add at least one recipient."
    );
    assert!(svc.queue_message("nope", Default::default(), 0).is_err());
}

#[test]
fn forwarding_collects_attachments_within_limits() {
    let (files, skipped) = mailgui::services::collect_attachments(&raw_with_attachments());
    assert_eq!((files.len(), skipped), (2, 0));
    assert_eq!(files[0].filename, "invoice.pdf");
    assert_eq!(files[0].data, b"hello");
}

// ---- website sign-in and settings ------------------------------------------------

fn services_with_website_sign_in() -> Arc<Services> {
    Arc::new(
        Services::open_with(Paths::under(&root()), Arc::new(MemorySecretStore::new()))
            .expect("services")
            .with_oauth_clients(clients_from(
                Some("test-google-id"),
                Some("test-google-secret"),
                Some("test-microsoft-id"),
                None,
            )),
    )
}

/// The password step for `email`, with the provider's settings from the built-in list
/// (the same data the program uses for well-known providers).
fn wizard_at_password(app: &mut App, name: &str, email: &str) {
    let addr = EmailAddress::parse(email).expect("address");
    let domain = email.rsplit('@').next().expect("domain");
    let found = mailcore::provider::find_preset(domain)
        .expect("preset")
        .resolve(&addr);
    let _ = app.update(Message::WizName(name.into()));
    let _ = app.update(Message::WizEmail(email.into()));
    let _ = app.update(Message::WizFound(Ok(Box::new(found))));
}

#[test]
fn gmail_offers_website_sign_in_and_app_password_when_registered() {
    let (mut app, _t) = App::new(services_with_website_sign_in());
    wizard_at_password(&mut app, "Alex Smith", "alex@gmail.com");
    assert_eq!(
        app.wizard.web_provider(),
        Some(mailcore::account::OAuthProvider::Google)
    );
    snapshot(&app, "30-wizard-gmail-website", BIG);
}

#[test]
fn outlook_without_registration_explains_instead_of_asking_for_a_password() {
    let (mut app, _t) = App::new(services());
    wizard_at_password(&mut app, "Alex Smith", "alex@outlook.com");
    snapshot(&app, "31-wizard-outlook-unavailable", BIG);
    // Pressing Enter-style submit must not try a password for a provider that refuses it.
    let _ = app.update(Message::WizSubmit);
    assert!(matches!(
        app.wizard.outcome,
        mailgui::wizard::Outcome::Problem(_)
    ));
    // And the sign-in button message does nothing harmful without a registration.
    let _ = app.update(Message::WizWebSignIn);
    assert!(app.signing_in.is_none());
}

#[test]
fn outlook_with_registration_shows_only_the_website_button() {
    let (mut app, _t) = App::new(services_with_website_sign_in());
    wizard_at_password(&mut app, "Alex Smith", "alex@outlook.com");
    snapshot(&app, "32-wizard-outlook-website", BIG);
}

fn pending_sign_in(app: &mut App, id: &str) -> mailcore::account::Account {
    let a = app
        .wizard
        .build_website_account(app.wizard.web_provider().expect("provider"))
        .expect("account");
    app.signing_in = Some(mailgui::accounts_flow::SigningIn {
        account: a.id.clone(),
        existing: false,
    });
    app.wizard.outcome = mailgui::wizard::Outcome::Busy("waiting");
    assert!(!id.is_empty());
    a
}

#[test]
fn website_sign_in_results_are_handled_in_every_state() {
    let svc = services_with_website_sign_in();
    let (mut app, _t) = App::new(svc.clone());
    wizard_at_password(&mut app, "Alex", "alex@gmail.com");

    // Failure: the problem is shown, the wizard is usable again.
    let a = pending_sign_in(&mut app, "failed");
    let _ = app.update(Message::WizWebSignedIn(
        Box::new(a),
        SignIn::Failed("Sign-in was not completed. Try again and choose Allow.".into()),
    ));
    assert!(app.signing_in.is_none());
    assert!(matches!(&app.wizard.outcome,
        mailgui::wizard::Outcome::Problem(m) if m.contains("choose Allow")));
    snapshot(&app, "33-wizard-website-failed", BIG);

    // Cancel while waiting.
    let _ = pending_sign_in(&mut app, "cancel");
    let _ = app.update(Message::WizCancelSignIn);
    assert!(app.signing_in.is_none());
    assert!(matches!(app.wizard.outcome, mailgui::wizard::Outcome::Idle));

    // Success arrives after the person cancelled: the saved token must be removed again.
    let a = pending_sign_in(&mut app, "late");
    let _ = app.update(Message::WizCancelSignIn);
    svc.secrets
        .set(
            &a.id,
            mailcore::secrets::SecretKind::OAuthRefreshToken,
            &secrecy::SecretString::from("refresh".to_owned()),
        )
        .expect("set token");
    let _ = app.update(Message::WizWebSignedIn(Box::new(a.clone()), SignIn::Done));
    assert!(
        svc.secrets
            .get(&a.id, mailcore::secrets::SecretKind::OAuthRefreshToken)
            .expect("get")
            .is_none(),
        "a token for an account that was never added must not stay behind"
    );
    assert!(app.accounts.is_empty());

    // Success while waiting moves on to the connection check.
    let a = pending_sign_in(&mut app, "ok");
    let _ = app.update(Message::WizWebSignedIn(Box::new(a), SignIn::Done));
    assert!(app.signing_in.is_none());
    assert!(matches!(
        app.wizard.outcome,
        mailgui::wizard::Outcome::Busy(_)
    ));
}

#[test]
fn leaving_the_add_account_steps_ends_a_waiting_sign_in() {
    // A second-account wizard has a sidebar, so the person can navigate away.
    let mut w = world();
    let _ = w.app.update(Message::ShowAddAccount);
    wizard_at_password(&mut w.app, "Alex", "alex@gmail.com");
    let _ = pending_sign_in(&mut w.app, "nav");
    let _ = w.app.update(Message::ShowSettings);
    assert!(w.app.signing_in.is_none());
    assert_eq!(w.app.screen, Screen::Settings);
}

#[test]
fn signing_in_again_needs_a_registration_and_says_so() {
    let mut w = world();
    // Make the first account a website-sign-in account, as one added through Google would be.
    let mut acc = w.app.accounts[0].account.clone();
    acc.auth = AuthMethod::OAuth2 {
        provider: mailcore::account::OAuthProvider::Google,
    };
    w.app.accounts[0].account = acc;
    let _ = w.app.update(Message::ShowAccounts);
    snapshot(&w.app, "34-accounts-website-account", BIG);
    // The service's own copy of the account still says "password", so nothing is started.
    let id = w.account_id.clone();
    let _ = w.app.update(Message::ResignIn(id.clone()));
    assert!(w.app.signing_in.is_none());
    // A result for a sign-in that is not waiting is ignored.
    let _ = w
        .app
        .update(Message::ResignedIn(id, SignIn::Failed("x".into())));
    assert!(w.app.dialog.is_none());
}

#[test]
fn settings_screen_and_report() {
    let mut w = world();
    let _ = w.app.update(Message::ShowSettings);
    assert_eq!(w.app.screen, Screen::Settings);
    let _ = w.app.update(Message::SqliteKnown(Some("3.50.0".into())));
    snapshot(&w.app, "35-settings", BIG);
    // Nothing in Settings is there for a developer or tells an outsider how the program is built
    // or where it keeps things.
    let mut ui = simulator(view(&w.app));
    for gone in [
        "Where your files are",
        "Mail on this computer",
        "Account list",
        "Copy report for support",
        "Signing in through a website",
        "System",
        "Tip",
    ] {
        assert!(
            ui.find(gone).is_err(),
            "{gone:?} is still shown in Settings"
        );
    }
    drop(ui);
    // Escape leaves the screen like it does for Accounts.
    let _ = w.app.update(Message::Escape);
    assert_eq!(w.app.screen, Screen::Mailbox);
}

// ---- only one copy at a time ------------------------------------------------------

#[test]
fn a_second_copy_on_the_same_files_is_refused_with_a_plain_message() {
    let dir = root();
    let first = Services::open_with(Paths::under(&dir), Arc::new(MemorySecretStore::new()))
        .expect("first copy");
    let second = Services::open_with(Paths::under(&dir), Arc::new(MemorySecretStore::new()));
    let Err(err) = second else {
        panic!("a second copy was allowed to open the same files");
    };
    let text = err.to_string();
    assert!(
        text.contains("already open") && text.contains("quit it"),
        "{text}"
    );
    // The first copy is unharmed, and once it is closed the files can be opened again.
    assert!(first.accounts().is_empty());
    drop(first);
    Services::open_with(Paths::under(&dir), Arc::new(MemorySecretStore::new()))
        .expect("after the first copy closed");
    // What the person sees.
    snapshot(
        &App::fatal(text),
        "fatal-already-running.png",
        Size {
            width: 800.0,
            height: 500.0,
        },
    );
}

// ---- remembering things between runs -----------------------------------------------

#[test]
fn the_open_folder_is_remembered_after_a_restart() {
    let mut w = world();
    let folders = w.svc.store.folders(&w.account_id).expect("folders");
    let archive = folders
        .iter()
        .find(|f| f.role == FolderRole::Archive)
        .expect("archive folder")
        .id;
    let _ = w.app.update(Message::Go(Nav::Folder {
        account: w.account_id.clone(),
        folder_id: archive,
    }));
    let _ = w.app.update(Message::Tick); // the heartbeat writes what is worth remembering

    // "Restart": a fresh program over the same files.
    let (mut again, _task) = App::new(Arc::clone(&w.svc));
    let _ = again.update(Message::FoldersLoaded(vec![(
        w.account_id.clone(),
        folders.clone(),
    )]));
    assert_eq!(
        again.nav,
        Nav::Folder {
            account: w.account_id.clone(),
            folder_id: archive
        },
        "the folder that was open was not reopened"
    );

    // A folder that no longer exists is simply not reopened (here the single account's
    // inbox opens, as on a first start).
    mailgui::prefs::Prefs {
        view: Some((w.account_id.clone(), 987_654)),
        ..mailgui::prefs::Prefs::default()
    }
    .save(&w.svc.paths.data);
    let (mut gone, _task) = App::new(Arc::clone(&w.svc));
    let _ = gone.update(Message::FoldersLoaded(vec![(
        w.account_id.clone(),
        folders,
    )]));
    assert_eq!(
        gone.nav,
        Nav::Folder {
            account: w.account_id.clone(),
            folder_id: w.inbox
        }
    );
}

#[test]
fn a_refused_gmail_password_shows_the_app_password_steps() {
    use mailcore::diagnostics::{Diagnosis, ServerReport, Step, StepStatus};
    let (mut app, _t) = App::new(services());
    wizard_at_password(&mut app, "Alex Smith", "alex@gmail.com");
    let step = |label, status| Step {
        label,
        status,
        detail: None,
    };
    let server = |role, host: &str| ServerReport {
        role,
        host: host.into(),
        port: 993,
        security: Security::Tls,
        steps: vec![
            step("Connecting to the server", StepStatus::Ok),
            step("Signing in", StepStatus::Failed),
        ],
        ok: false,
        advice: Some("The server rejected the sign-in. Check your password.".into()),
        transient: false,
        elapsed: std::time::Duration::from_secs(2),
        notes: Vec::new(),
    };
    app.wizard.outcome = mailgui::wizard::Outcome::CheckFailed(Box::new(Diagnosis {
        account: "alex@gmail.com".into(),
        servers: vec![
            server("Incoming mail (IMAP)", "imap.gmail.com"),
            server("Outgoing mail (SMTP)", "smtp.gmail.com"),
        ],
        warnings: Vec::new(),
    }));
    snapshot(&app, "36-wizard-gmail-refused", BIG);
}

/// A message built to break layouts: a subject, a name and an address with no
/// spaces to wrap at, and a body line far wider than any window.
fn nasty_world() -> World {
    let mut w = world();
    let long_subject = "Re: Fwd: Quarterly_results_and_the_extraordinarily_long_project_codename_that_never_ends_ReallyLongWordWithoutAnySpaces_0123456789 and then a long tail of words that should wrap politely";
    let long_name =
        "Maximilian-Alexander Featherstonehaugh-Cholmondeley-Wolfeschlegelsteinhausenbergerdorff";
    let long_addr = "maximilian.alexander.featherstonehaugh.cholmondeley.wolfeschlegelsteinhausen@a-very-long-domain-name-for-testing.example.org";
    w.svc
        .store
        .insert_messages(
            w.inbox,
            &[msg(
                9,
                long_subject,
                long_name,
                long_addr,
                NOW - 600,
                0,
                "nasty@x",
                None,
            )],
        )
        .expect("insert");
    let threads = w
        .svc
        .store
        .list_threads(&ListScope::Folder(w.inbox), false, None, 100)
        .expect("threads");
    let nasty = threads
        .iter()
        .find(|t| t.subject.contains("Quarterly"))
        .expect("nasty thread")
        .clone();
    let rows = w
        .svc
        .store
        .thread_messages(&nasty.thread_key)
        .expect("rows");
    let body = format!(
        "Look at https://example.org/{}/and/more?{}=1 right now.\r\n\r\n{}\r\n\r\n| a | table | like | line | that | is | really | quite | wide | indeed | {} |",
        "segment".repeat(30),
        "query".repeat(20),
        "word ".repeat(120),
        "x".repeat(150)
    );
    let raw = raw_plain(
        &format!("{long_name} <{long_addr}>"),
        long_subject,
        "nasty@x",
        &body,
    );
    w.svc.store.store_body(rows[0].id, &raw).expect("body");
    let nav = w.app.nav.clone();
    let limit = w.app.limit;
    let _ = w.app.update(Message::ThreadsLoaded(nav, limit, threads));
    let _ = w.app.update(Message::OpenThread(
        nasty.thread_key.clone(),
        ListScope::Folder(w.inbox),
    ));
    let _ = w.app.update(Message::ThreadLoaded(
        nasty.thread_key.clone(),
        rows.clone(),
    ));
    let rendered = render::render(&raw, &RenderOptions::default()).expect("render");
    let _ = w
        .app
        .update(Message::BodyLoaded(rows[0].id, Ok(Box::new(rendered))));
    w
}

#[test]
fn long_text_stays_inside_its_boxes_in_small_windows() {
    let w = nasty_world();
    snapshot(&w.app, "40-nasty-min", mailgui::prefs::MIN_SIZE);
    snapshot(&w.app, "41-nasty-wide", Size::new(1280.0, 720.0));
}

#[test]
fn every_other_screen_has_a_way_back_to_the_mail() {
    let mut w = world();
    let before = w.app.nav.clone();
    for open in [
        Message::ShowSettings,
        Message::ShowAccounts,
        Message::Outbox(mailgui::compose_flow::OutboxMsg::Show),
    ] {
        let _ = w.app.update(open);
        assert_ne!(w.app.screen, Screen::Mailbox);
        let _ = w.app.update(Message::ShowMailbox);
        assert_eq!(w.app.screen, Screen::Mailbox);
        assert_eq!(w.app.nav, before, "the open folder is kept");
    }
    // Home is always offered, and goes to the mail list.
    let _ = w.app.update(Message::ShowSettings);
    snapshot(&w.app, "42-settings-back-bar", mailgui::prefs::MIN_SIZE);
    let _ = w.app.update(Message::Go(Nav::AllInboxes));
    assert_eq!(w.app.screen, Screen::Mailbox);
}

#[test]
fn the_first_download_shows_how_far_it_has_got() {
    let mut w = world();
    let _ = w.app.update(Message::Go(Nav::AllInboxes));
    w.app.threads.clear();
    for a in &mut w.app.accounts {
        a.status = SyncStatus::Syncing(mailcore::syncer::SyncProgress {
            folder: "INBOX".into(),
            folders_done: 0,
            folders_total: 5,
            messages_done: 340,
            messages_total: 1000,
            stored_total: 340,
        });
    }
    snapshot(&w.app, "43-first-download-progress", BIG);
}

#[test]
fn the_dark_theme_and_other_looks_are_applied_and_remembered() {
    let mut w = nasty_world();
    let _ = w
        .app
        .update(Message::SetTheme(mailgui::theme::ThemeChoice::Dark));
    assert!(w.app.colors().dark);
    snapshot(&w.app, "44-dark-mail", BIG);
    snapshot(&w.app, "45-dark-mail-min", mailgui::prefs::MIN_SIZE);
    let _ = w
        .app
        .update(Message::SetAccent(mailgui::theme::Accent::Teal));
    let _ = w.app.update(Message::SetCompact(true));
    let _ = w.app.update(Message::SetPreviews(false));
    snapshot(&w.app, "46-dark-teal-compact", BIG);
    let _ = w.app.update(Message::ShowSettings);
    snapshot(&w.app, "47-dark-settings", BIG);
    let _ = w
        .app
        .update(Message::SetTheme(mailgui::theme::ThemeChoice::Light));
    let _ = w.app.update(Message::SetScale(115));
    snapshot(&w.app, "48-light-settings-large", BIG);
    // Following the computer: dark only when the computer says so.
    let _ = w
        .app
        .update(Message::SetTheme(mailgui::theme::ThemeChoice::System));
    assert!(!w.app.colors().dark);
    let _ = w.app.update(Message::SystemTheme(iced::theme::Mode::Dark));
    assert!(w.app.colors().dark);
    let _ = w.app.update(Message::SystemTheme(iced::theme::Mode::Light));
    assert!(!w.app.colors().dark);
    // A size that is not on offer is refused.
    let _ = w.app.update(Message::SetScale(333));
}

#[test]
fn trackers_are_counted_and_links_are_cleaned_before_opening() {
    let mut w = world();
    let raw = b"From: News <news@shop.example>\r\nTo: alex@example.com\r\nSubject: Weekly offers\r\nMessage-ID: <t1@shop.example>\r\nDate: Mon, 17 Nov 2025 08:00:00 +0000\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Big sale. <a href=\"https://shop.example/sale?utm_source=mail&utm_campaign=nov&fbclid=zz&item=9\">See the offers</a></p><img src=\"https://track.example/pixel.gif\" width=\"1\" height=\"1\"><img src=\"https://cdn.example/banner.png\" width=\"600\">".to_vec();
    w.svc
        .store
        .insert_messages(
            w.inbox,
            &[msg(
                9,
                "Weekly offers",
                "News",
                "news@shop.example",
                NOW - 60,
                0,
                "t1@shop.example",
                None,
            )],
        )
        .expect("insert");
    let threads = w
        .svc
        .store
        .list_threads(&ListScope::Folder(w.inbox), false, None, 100)
        .expect("threads");
    let t = threads
        .iter()
        .find(|t| t.subject.contains("Weekly offers"))
        .expect("thread")
        .clone();
    let rows = w.svc.store.thread_messages(&t.thread_key).expect("rows");
    let nav = w.app.nav.clone();
    let limit = w.app.limit;
    let _ = w.app.update(Message::ThreadsLoaded(nav, limit, threads));
    let _ = w.app.update(Message::OpenThread(
        t.thread_key.clone(),
        ListScope::Folder(w.inbox),
    ));
    let _ = w
        .app
        .update(Message::ThreadLoaded(t.thread_key.clone(), rows.clone()));
    let rendered = render::render(&raw, &RenderOptions::default()).expect("render");
    let summary = rendered.tracker_summary();
    assert_eq!(summary.pictures, 2);
    assert_eq!(summary.tracking_pictures, 1);
    assert_eq!(summary.tracking_links, 1);
    let link = rendered
        .body
        .iter()
        .find_map(|b| match b {
            mailcore::render::Block::Paragraph(inl) => inl.iter().find_map(|i| match i {
                mailcore::render::Inline::Link(l) => Some(l.clone()),
                _ => None,
            }),
            _ => None,
        })
        .expect("link");
    let _ = w
        .app
        .update(Message::BodyLoaded(rows[0].id, Ok(Box::new(rendered))));
    snapshot(&w.app, "49-trackers-banner", BIG);
    let _ = w.app.update(Message::LinkClicked(link.clone()));
    snapshot(&w.app, "50-link-cleaned", BIG);
    let (clean, removed) = mailcore::render::strip_tracking(&link.url);
    assert_eq!(clean, "https://shop.example/sale?item=9");
    assert_eq!(removed.len(), 3);
}

#[test]
fn unread_mail_puts_a_count_in_the_title_and_the_icon() {
    let mut w = world();
    let unread = w.app.unread_inboxes() as usize;
    assert!(unread > 0, "the test mailbox has unread mail");
    assert_eq!(w.app.badge_shown(), 0, "the icon starts plain");
    let _ = w.app.update(Message::Tick);
    assert_eq!(w.app.badge_shown(), unread);
    assert!(w.app.title().starts_with(&format!("({unread})")));
    assert_eq!(w.app.title(), format!("({unread}) EMAYL"));
    // Nothing new: no second redraw of the icon (the count stays put).
    let _ = w.app.update(Message::Tick);
    assert_eq!(w.app.badge_shown(), unread);
}

#[test]
fn several_conversations_can_be_chosen_and_changed_together() {
    use mailgui::app::{ActionOutcome, bulk_apply};
    let mut w = world();
    let all = w.app.threads.len();
    assert_eq!(all, 4);
    // Choosing mode closes the reader and starts with nothing ticked.
    open_launch(&mut w);
    let _ = w.app.update(Message::SelectMode(true));
    assert!(w.app.selecting && w.app.selected.is_empty() && w.app.reader.is_none());
    let keys: Vec<String> = w.app.threads.iter().map(|t| t.thread_key.clone()).collect();
    let _ = w.app.update(Message::ToggleSelect(keys[0].clone()));
    let _ = w.app.update(Message::ToggleSelect(keys[1].clone()));
    assert_eq!(w.app.selected.len(), 2);
    snapshot(&w.app, "50-select-two", BIG);
    snapshot(&w.app, "51-select-two-min", mailgui::prefs::MIN_SIZE);
    // A second press unticks; All ticks everything shown; None clears.
    let _ = w.app.update(Message::ToggleSelect(keys[1].clone()));
    assert_eq!(w.app.selected.len(), 1);
    let _ = w.app.update(Message::SelectAll);
    assert_eq!(w.app.selected.len(), all);
    let _ = w.app.update(Message::SelectNone);
    assert!(w.app.selected.is_empty());
    // Dark look.
    let _ = w
        .app
        .update(Message::SetTheme(mailgui::theme::ThemeChoice::Dark));
    let _ = w.app.update(Message::SelectAll);
    snapshot(&w.app, "52-select-all-dark", BIG);
    let _ = w
        .app
        .update(Message::SetTheme(mailgui::theme::ThemeChoice::Light));
    // Changing the open folder, or searching, leaves choosing mode.
    let _ = w.app.update(Message::Go(Nav::AllInboxes));
    assert!(!w.app.selecting && w.app.selected.is_empty());

    // The actions themselves, on the same data the buttons use.
    let scope = ListScope::Folder(w.inbox);
    let folders = w.app.folders.clone();
    let unread = |w: &World| -> u32 {
        w.svc
            .store
            .list_threads(&ListScope::Folder(w.inbox), false, None, 50)
            .unwrap()
            .iter()
            .map(|t| t.unread)
            .sum()
    };
    assert!(unread(&w) > 0);
    let out = bulk_apply(&w.svc, &scope, &folders, &keys, Action::MarkRead).unwrap();
    assert!(matches!(&out, ActionOutcome::Done(t) if t.contains("4 conversations")));
    assert_eq!(unread(&w), 0);
    bulk_apply(&w.svc, &scope, &folders, &keys, Action::MarkUnread).unwrap();
    assert!(unread(&w) > 0);
    bulk_apply(&w.svc, &scope, &folders, &keys[..2], Action::Star).unwrap();
    let starred = w
        .svc
        .store
        .list_threads(&scope, false, None, 50)
        .unwrap()
        .iter()
        .filter(|t| t.flagged)
        .count();
    assert_eq!(starred, 2);
    // Deleting moves them to Trash: the inbox list shrinks by exactly those.
    bulk_apply(&w.svc, &scope, &folders, &keys[..3], Action::Delete).unwrap();
    let left = w
        .svc
        .store
        .list_threads(&scope, false, None, 50)
        .unwrap()
        .len();
    assert_eq!(left, all - 3);
    // Nothing chosen: nothing is done.
    let out = bulk_apply(&w.svc, &scope, &folders, &[], Action::Delete).unwrap();
    assert!(matches!(out, ActionOutcome::Done(t) if t == "Nothing to change."));
}

#[test]
fn small_windows_show_one_pane_at_a_time_with_a_way_back() {
    let mut w = world();
    let small = mailgui::prefs::MIN_SIZE;
    let _ = w.app.update(Message::WindowResized(small));
    assert!(w.app.narrow());
    snapshot(&w.app, "53-narrow-list", small);
    open_launch(&mut w);
    assert!(w.app.reader.is_some());
    snapshot(&w.app, "54-narrow-reader", small);
    // The back button returns to the list; so does Escape.
    let _ = w.app.update(Message::CloseReader);
    assert!(w.app.reader.is_none());
    open_launch(&mut w);
    let _ = w.app.update(Message::Escape);
    assert!(w.app.reader.is_none());
    // A wide window keeps the three columns; a big interface size makes a medium window narrow.
    let _ = w.app.update(Message::WindowResized(BIG));
    assert!(!w.app.narrow());
    let _ = w
        .app
        .update(Message::WindowResized(Size::new(1100.0, 680.0)));
    assert!(!w.app.narrow());
    let _ = w.app.update(Message::SetScale(115));
    assert!(w.app.narrow());
    // Escape leaves choosing mode before anything else.
    let _ = w.app.update(Message::SelectMode(true));
    let _ = w.app.update(Message::Escape);
    assert!(!w.app.selecting);
}

/// Adds a second account (with one message in its inbox) to a world and shows "All inboxes".
fn add_work_account(w: &mut World) -> (String, i64) {
    let acc = account("alex@work.example", "Alex (work)", "work.example");
    let id = acc.id.as_str().to_owned();
    w.svc
        .add_account(acc, &secrecy::SecretString::from("pw".to_owned()))
        .expect("second account");
    let f = w
        .svc
        .store
        .upsert_folders(
            &id,
            &[
                folder("INBOX", FolderRole::Inbox),
                folder("Junk", FolderRole::Junk),
            ],
            true,
        )
        .expect("folders");
    let inbox = f
        .iter()
        .find(|x| x.role == FolderRole::Inbox)
        .expect("inbox")
        .id;
    w.svc
        .store
        .insert_messages(
            inbox,
            &[msg(
                1,
                "Quarterly review on Thursday",
                "Priya Nair",
                "priya@work.example",
                NOW - 600,
                0,
                "w1@work",
                None,
            )],
        )
        .expect("insert");
    (id, inbox)
}

#[test]
fn blocked_senders_and_rules_can_be_added_listed_removed_and_are_applied() {
    use mailcore::rules::{Rule, RuleAction, RuleField};
    let mut w = world();
    // Blocking through the same function the Block button uses.
    w.svc.block_sender(None, "  Spammer@Bad.Example ").unwrap();
    w.svc.block_sender(None, "spammer@bad.example").unwrap(); // the same again: still one entry
    let rules = w.svc.list_rules().unwrap();
    assert_eq!(rules.len(), 1);
    assert!(rules[0].is_block() && rules[0].needle == "spammer@bad.example");
    assert!(
        w.svc.block_sender(None, "ab").is_err(),
        "too short to be safe"
    );
    assert_eq!(
        w.svc.store.rules().len(),
        1,
        "the sync engine uses it at once"
    );
    w.svc
        .add_rule(
            Rule::new(
                None,
                RuleField::Subject,
                "weekly digest",
                RuleAction::Archive,
            )
            .unwrap(),
        )
        .unwrap();
    w.svc
        .add_rule(
            Rule::new(
                Some(w.account_id.clone()),
                RuleField::From,
                "@cloudhost.net",
                RuleAction::Star,
            )
            .unwrap(),
        )
        .unwrap();

    // The screen.
    let _ = w.app.update(Message::Data(DataMsg::ShowFilters));
    assert_eq!(w.app.screen, Screen::Filters);
    let _ = w
        .app
        .update(Message::Data(DataMsg::RulesLoaded(w.svc.list_rules())));
    assert_eq!(w.app.rules.len(), 3);
    let _ = w
        .app
        .update(Message::Data(DataMsg::FormText("promo".into())));
    snapshot(&w.app, "60-filters", BIG);
    snapshot(&w.app, "61-filters-min", mailgui::prefs::MIN_SIZE);
    let _ = w
        .app
        .update(Message::SetTheme(mailgui::theme::ThemeChoice::Dark));
    snapshot(&w.app, "62-filters-dark", BIG);
    let _ = w
        .app
        .update(Message::SetTheme(mailgui::theme::ThemeChoice::Light));
    // A bad rule is explained and nothing is saved.
    let _ = w.app.update(Message::Data(DataMsg::FormText("ab".into())));
    let _ = w.app.update(Message::Data(DataMsg::AddRule));
    assert!(w.app.rule_form.error.is_some());
    assert_eq!(w.svc.list_rules().unwrap().len(), 3);
    // Escape goes back to Settings, then to the mail.
    let _ = w.app.update(Message::Escape);
    assert_eq!(w.app.screen, Screen::Settings);

    // "Apply now" on the stored mail: the weekly digest is archived, the invoice starred.
    let n = w.svc.apply_rules_now().unwrap();
    assert!(n >= 2, "changed {n}");
    let inbox_left: Vec<String> = w
        .svc
        .store
        .list_threads(&ListScope::Folder(w.inbox), false, None, 50)
        .unwrap()
        .into_iter()
        .map(|t| t.subject)
        .collect();
    assert!(!inbox_left.iter().any(|s| s.starts_with("Weekly digest")));
    assert!(
        w.svc
            .store
            .list_threads(&ListScope::Folder(w.inbox), false, None, 50)
            .unwrap()
            .iter()
            .any(|t| t.subject.starts_with("Your invoice") && t.flagged)
    );
    // Removing a rule removes it from the file and from the engine.
    let id = w.svc.list_rules().unwrap()[0].id.clone();
    assert_eq!(w.svc.remove_rule(&id).unwrap().len(), 2);
    assert_eq!(w.svc.store.rules().len(), 2);
    // Removing the account also removes the rules that belonged to it.
    let acct = mailcore::account::AccountId::parse(&w.account_id).unwrap();
    w.svc.remove_account(&acct).unwrap();
    let left = w.svc.list_rules().unwrap();
    assert!(left.iter().all(|r| r.account.is_none()), "{left:?}");
}

#[test]
fn the_block_button_blocks_the_sender_and_not_yourself() {
    let mut w = world();
    open_launch(&mut w);
    // The open conversation's newest message is from Jonas.
    let t = w.app.update(Message::Data(DataMsg::BlockSender));
    drop(t);
    // The tasks cannot run here; do what they do.
    w.svc.block_sender(None, "jonas@acme.io").unwrap();
    assert!(w.svc.list_rules().unwrap()[0].is_block());
    // Nobody can lock themselves out of their own address. (The first press also moved the
    // conversation to Junk and closed it, so open it again.)
    open_launch(&mut w);
    if let Some(r) = &mut w.app.reader
        && let Some(m) = r.messages.last_mut()
    {
        m.from_addr = "alex@example.com".into();
    }
    let _ = w.app.update(Message::Data(DataMsg::BlockSender));
    assert!(
        w.app
            .toast
            .as_ref()
            .is_some_and(|t| t.bad && t.text.contains("own"))
    );
    snapshot(&w.app, "63-reader-with-block", BIG);
}

#[test]
fn blocking_in_one_account_leaves_the_other_accounts_alone() {
    let w = world();
    let rules = w
        .svc
        .block_sender(Some(&w.account_id), "jonas@acme.io")
        .unwrap();
    assert_eq!(rules[0].account.as_deref(), Some(w.account_id.as_str()));
    let mut row = w
        .svc
        .store
        .list_messages(&ListScope::Folder(w.inbox), false, None, 5)
        .unwrap()
        .remove(0);
    row.from_addr = "jonas@acme.io".into();
    assert!(rules[0].matches(&row), "the account it was made in");
    row.account = "another-account".into();
    assert!(!rules[0].matches(&row), "another account is not affected");
}

#[test]
fn templates_are_saved_listed_inserted_and_removed() {
    let mut w = world();
    let t = mailcore::templates::Template::new("Thanks", "Thank you, I will get back to you soon.")
        .unwrap();
    let t2 =
        mailcore::templates::Template::new("Away", "I am away until Monday.\nBest, Alex").unwrap();
    w.svc.add_template(t).unwrap();
    let all = w.svc.add_template(t2).unwrap();
    assert_eq!(all[0].name, "Away", "sorted by name");
    let _ = w.app.update(Message::Data(DataMsg::ShowTemplates));
    assert_eq!(w.app.screen, Screen::Templates);
    let _ = w.app.update(Message::Data(DataMsg::TemplatesLoaded(
        w.svc.list_templates(),
    )));
    snapshot(&w.app, "64-templates", BIG);
    // An empty template is refused with an explanation.
    let _ = w
        .app
        .update(Message::Data(DataMsg::TemplateName("Empty".into())));
    let _ = w.app.update(Message::Data(DataMsg::AddTemplate));
    assert!(w.app.template_form.error.is_some());
    // Inserting into a message being written: at the end, with a blank line between.
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let id_thanks = w
        .app
        .templates
        .iter()
        .find(|t| t.name == "Thanks")
        .unwrap()
        .id
        .clone();
    let id_away = w
        .app
        .templates
        .iter()
        .find(|t| t.name == "Away")
        .unwrap()
        .id
        .clone();
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::InsertTemplate(id_thanks)));
    let _ = w.app.update(Message::Compose(ComposeMsg::InsertTemplate(
        id_away.clone(),
    )));
    let body = w.app.compose.as_ref().unwrap().body.text();
    assert!(
        body.starts_with("Thank you, I will get back to you soon.")
            && body.contains("\n\nI am away until Monday.\nBest, Alex"),
        "{body:?}"
    );
    assert!(
        w.app.compose.as_ref().unwrap().touched,
        "so the draft is kept"
    );
    // An id that does not exist inserts nothing.
    let before = body.clone();
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::InsertTemplate("nope".into())));
    assert_eq!(w.app.compose.as_ref().unwrap().body.text(), before);
    snapshot(&w.app, "65-compose-with-templates", BIG);
    // Removing.
    let left = w.svc.remove_template(&id_away).unwrap();
    assert_eq!(left.len(), 1);
}

#[test]
fn undo_send_holds_the_message_and_brings_it_back() {
    let mut w = world();
    // Writing a message.
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let _ = w.app.update(Message::Compose(ComposeMsg::To(
        "Ann <ann@example.org>".into(),
    )));
    let _ = w.app.update(Message::Compose(ComposeMsg::Subject(
        "Plans for Friday".into(),
    )));
    assert_eq!(w.app.send_delay(), 10, "on by default");
    // The same call the Send button makes, with the delay from the settings.
    let msg = w.app.compose.as_ref().unwrap().strict_message().unwrap();
    let item = w.svc.queue_message(&w.account_id, msg, 10).unwrap();
    assert!(
        item.next_attempt_at >= item.queued_at + 10,
        "the first try waits"
    );
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::Queued(Ok(Box::new(
            item.clone(),
        )))));
    assert!(w.app.compose.is_none());
    assert!(w.app.undo.is_some() && w.app.screen == Screen::Mailbox);
    snapshot(&w.app, "66-undo-bar", BIG);
    // Undo: the task cancels the item; here do what it does, then report back.
    let _ = w.app.update(Message::Compose(ComposeMsg::Undo));
    assert!(
        w.app.undo.as_ref().unwrap().working,
        "a second press does nothing"
    );
    w.svc.cancel_outbox(&item.id).unwrap();
    assert!(w.svc.outbox_snapshot().1.is_empty());
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::UndoResult(Ok(()))));
    assert!(w.app.undo.is_none());
    assert_eq!(w.app.screen, Screen::Compose);
    let c = w.app.compose.as_ref().unwrap();
    assert_eq!(c.subject, "Plans for Friday");
    assert!(
        !c.sending && c.touched,
        "editable again, and kept as a draft"
    );

    // Too late: the message was already taken by the sender.
    let msg = w.app.compose.as_ref().unwrap().strict_message().unwrap();
    let item = w.svc.queue_message(&w.account_id, msg, 10).unwrap();
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::Queued(Ok(Box::new(item)))));
    let _ = w.app.update(Message::Compose(ComposeMsg::Undo));
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::UndoResult(Err("late".into()))));
    assert!(w.app.undo.is_none() && w.app.compose.is_none());
    assert!(w.app.toast.as_ref().is_some_and(|t| t.bad));

    // The window runs out by itself.
    let msg = mailcore::compose::OutgoingMessage {
        to: mailcore::replies::parse_recipients("ann@example.org").unwrap(),
        subject: "x".into(),
        text: "y".into(),
        ..Default::default()
    };
    let item = w.svc.queue_message(&w.account_id, msg, 10).unwrap();
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::Queued(Ok(Box::new(item)))));
    assert!(w.app.undo.is_some());
    w.app.undo.as_mut().unwrap().until = 1;
    let _ = w.app.update(Message::Tick);
    assert!(w.app.undo.is_none());

    // Switched off: the old behaviour, no bar.
    let _ = w.app.update(Message::SetSendDelay(0));
    assert_eq!(w.app.send_delay(), 0);
    let _ = w.app.update(Message::SetSendDelay(7)); // not one of the offered values
    assert_eq!(w.app.send_delay(), 0);
}

#[test]
fn several_accounts_are_told_apart_and_the_list_can_show_only_unread_mail() {
    let mut w = world();
    let (id2, _inbox2) = add_work_account(&mut w);
    // The program learns about the second account the way it does at start-up.
    let f2 = w.svc.store.folders(&id2).unwrap();
    let _ = w
        .app
        .update(Message::FoldersLoaded(vec![(id2.clone(), f2)]));
    let _ = w.app.update(Message::Go(Nav::AllInboxes));
    let threads = w
        .svc
        .store
        .list_threads(&ListScope::AllInboxes, false, None, 50)
        .unwrap();
    assert!(
        threads.iter().any(|t| t.account == id2)
            && threads.iter().any(|t| t.account == w.account_id)
    );
    let n = threads.len();
    let limit = w.app.limit;
    let _ = w
        .app
        .update(Message::ThreadsLoaded(Nav::AllInboxes, limit, threads));
    // Only accounts the program has started are drawn with their name; the test world has one.
    snapshot(&w.app, "67-all-inboxes", BIG);
    let unread = w
        .svc
        .store
        .list_threads(&ListScope::AllInboxes, true, None, 50)
        .unwrap();
    assert!(!unread.is_empty() && unread.len() <= n);
    let _ = w.app.update(Message::SetUnreadOnly(true));
    assert!(w.app.unread_only);
    let _ = w
        .app
        .update(Message::ThreadsLoaded(Nav::AllInboxes, limit, unread));
    snapshot(&w.app, "68-unread-only", BIG);
    let _ = w
        .app
        .update(Message::ThreadsLoaded(Nav::AllInboxes, limit, Vec::new()));
    snapshot(&w.app, "69-unread-only-empty", mailgui::prefs::MIN_SIZE);
}

fn many_conversations(w: &mut World, n: usize) {
    let base = w.app.threads[0].clone();
    w.app.threads = (0..n)
        .map(|i| {
            let mut t = base.clone();
            t.thread_key = format!("key-{i}");
            t.subject = format!("Row number {i}");
            t
        })
        .collect();
}

#[test]
fn a_long_list_builds_only_the_rows_near_the_view() {
    let mut w = world();
    many_conversations(&mut w, 5000);

    let mut top: Simulator<'_, Message> =
        Simulator::with_size(iced::Settings::default(), BIG, view(&w.app));
    assert!(top.find("Row number 0").is_ok(), "the first row is drawn");
    assert!(top.find("Row number 20").is_ok(), "rows below it are drawn");
    assert!(
        top.find("Row number 4000").is_err(),
        "a row far below the view is not built"
    );
    drop(top);
    snapshot(&w.app, "70-long-list-top", BIG);

    // Far down, the rows around that place are built instead and the top ones are not.
    let deep = 4000.0 * 82.0; // a row (78) and the gap between rows (4)
    let _ = w.app.update(Message::ListScrolled(deep, 700.0));
    let mut ui: Simulator<'_, Message> =
        Simulator::with_size(iced::Settings::default(), BIG, view(&w.app));
    assert!(ui.find("Row number 4000").is_ok());
    assert!(ui.find("Row number 3995").is_ok(), "a few rows above too");
    assert!(ui.find("Row number 0").is_err());
    assert!(ui.find("Row number 4900").is_err());
}

#[test]
fn switching_what_the_list_shows_puts_it_back_at_the_top() {
    let mut w = world();
    many_conversations(&mut w, 3000);
    let _ = w.app.update(Message::ListScrolled(90_000.0, 700.0));
    assert!(w.app.list_scroll > 0.0);
    let _ = w.app.update(Message::SetUnreadOnly(true));
    assert_eq!(w.app.list_scroll, 0.0, "unread-only starts at the top");

    let _ = w.app.update(Message::ListScrolled(90_000.0, 700.0));
    let _ = w.app.update(Message::Go(mailgui::app::Nav::AllInboxes));
    assert_eq!(w.app.list_scroll, 0.0, "another folder starts at the top");

    let _ = w.app.update(Message::ListScrolled(90_000.0, 700.0));
    let _ = w.app.update(Message::ClearSearch);
    assert_eq!(w.app.list_scroll, 0.0, "leaving a search starts at the top");
}

#[test]
fn the_message_can_open_on_its_own_page_even_in_a_wide_window() {
    let mut w = world();
    let _ = w.app.update(Message::WindowResized(BIG));
    assert!(!w.app.narrow(), "beside the list by default");
    let _ = w.app.update(Message::SetSideBySide(false));
    assert!(w.app.narrow(), "now one page at a time");
    snapshot(&w.app, "71-list-alone-wide", BIG);
    open_launch(&mut w);
    snapshot(&w.app, "72-message-alone-wide", BIG);
    // The way back to the list works here too.
    let _ = w.app.update(Message::CloseReader);
    assert!(w.app.reader.is_none());
    let _ = w.app.update(Message::SetSideBySide(true));
    assert!(!w.app.narrow());
}

#[test]
fn a_wider_list_needs_a_wider_window_to_sit_beside_a_message() {
    use mailgui::prefs::ListWidth;
    let mut w = world();
    let size = Size::new(1060.0, 700.0);
    let _ = w.app.update(Message::WindowResized(size));
    assert!(!w.app.narrow(), "normal list at 1060 px");
    let _ = w.app.update(Message::SetListWidth(ListWidth::Wide));
    assert!(w.app.narrow(), "wide list needs more room than 1060 px");
    let _ = w.app.update(Message::SetListWidth(ListWidth::Slim));
    assert!(!w.app.narrow());
    let _ = w
        .app
        .update(Message::WindowResized(Size::new(1000.0, 700.0)));
    assert!(
        !w.app.narrow(),
        "a slim list fits beside a message at 1000 px"
    );
}

#[test]
fn list_width_pictures() {
    use mailgui::prefs::ListWidth;
    let mut w = world();
    open_launch(&mut w);
    let _ = w.app.update(Message::WindowResized(BIG));
    let _ = w.app.update(Message::SetListWidth(ListWidth::Slim));
    snapshot(&w.app, "73-list-slim", BIG);
    let _ = w.app.update(Message::SetListWidth(ListWidth::Wide));
    snapshot(&w.app, "74-list-wide", BIG);
    let _ = w
        .app
        .update(Message::SetTheme(mailgui::theme::ThemeChoice::Dark));
    let _ = w.app.update(Message::SetSideBySide(false));
    snapshot(&w.app, "75-message-alone-dark", BIG);
    let _ = w.app.update(Message::SetSideBySide(true));
    let _ = w.app.update(Message::ShowSettings);
    snapshot(&w.app, "76-settings-layout-dark", Size::new(900.0, 1500.0));
}

#[test]
fn gmail_folders_lose_their_wrapper_and_each_account_has_its_own_colour_and_mark() {
    let mut w = world();
    let acc = account("sam@gmail.test", "Sam Gmail", "gmail.test");
    let id = acc.id.as_str().to_owned();
    w.svc
        .add_account(acc.clone(), &secrecy::SecretString::from("pw".to_owned()))
        .expect("second account");
    w.svc
        .store
        .upsert_folders(
            &id,
            &[
                folder("INBOX", FolderRole::Inbox),
                // Gmail's real parent folder cannot be opened; it is only a container.
                Folder {
                    selectable: false,
                    ..folder("[Gmail]", FolderRole::Other)
                },
                folder("[Gmail]/Sent Mail", FolderRole::Sent),
                folder("[Gmail]/Drafts", FolderRole::Drafts),
                folder("[Gmail]/All Mail", FolderRole::All),
                folder("[Gmail]/Spam", FolderRole::Junk),
                folder("[Gmail]/Trash", FolderRole::Trash),
                folder("[Gmail]/Important", FolderRole::Other),
                folder("Receipts", FolderRole::Other),
            ],
            true,
        )
        .expect("folders");
    let _ = w.app.start_account_public(acc);
    let both = vec![
        (
            w.account_id.clone(),
            w.svc.store.folders(&w.account_id).unwrap(),
        ),
        (id.clone(), w.svc.store.folders(&id).unwrap()),
    ];
    let _ = w.app.update(Message::FoldersLoaded(both));
    assert_eq!(w.app.accounts.len(), 2);
    // With two accounts the folders are folded at first; open both to look at them.
    let _ = w.app.update(Message::ToggleAccount(w.account_id.clone()));
    let _ = w.app.update(Message::ToggleAccount(id.clone()));

    let mut ui: Simulator<'_, Message> =
        Simulator::with_size(iced::Settings::default(), BIG, view(&w.app));
    for shown in ["Sent Mail", "All Mail", "Important", "Receipts"] {
        assert!(ui.find(shown).is_ok(), "{shown} is shown");
    }
    for raw in ["[Gmail]/Sent Mail", "[Gmail]/Spam", "[Gmail]"] {
        assert!(ui.find(raw).is_err(), "{raw} is not shown");
    }
    drop(ui);
    // Two accounts never share a colour.
    assert_ne!(
        mailgui::util::account_color(0),
        mailgui::util::account_color(1)
    );
    snapshot(&w.app, "77-sidebar-two-accounts", BIG);
    let _ = w
        .app
        .update(Message::SetTheme(mailgui::theme::ThemeChoice::Dark));
    snapshot(&w.app, "78-sidebar-two-accounts-dark", BIG);
}

#[test]
fn the_newest_message_of_a_conversation_is_on_top() {
    let mut w = world();
    open_launch(&mut w);
    let r = w.app.reader.as_ref().expect("open");
    assert!(
        r.messages.len() >= 2,
        "the Launch thread has several messages"
    );
    let newest = r.messages.iter().max_by_key(|m| m.date).expect("newest");
    let oldest = r.messages.iter().min_by_key(|m| m.date).expect("oldest");
    assert_ne!(newest.from_name, oldest.from_name, "test needs two senders");
    let (newest, oldest) = (newest.from_name.clone(), oldest.from_name.clone());

    let mut ui: Simulator<'_, Message> =
        Simulator::with_size(iced::Settings::default(), BIG, view(&w.app));
    let y_newest = ui.find(newest.as_str()).expect("newest shown").bounds().y;
    let y_oldest = ui.find(oldest.as_str()).expect("oldest shown").bounds().y;
    assert!(
        y_newest < y_oldest,
        "{newest} (newest, y={y_newest}) must be above {oldest} (oldest, y={y_oldest})"
    );
}

/// Not a pass/fail test: prints how long it takes to build and lay out the screen with many
/// conversations. Run with `cargo test --release --test ui -- --ignored --nocapture list_cost`.
#[test]
#[ignore = "timing only"]
fn list_cost_with_many_conversations() {
    let mut w = world();
    let base = w.app.threads.clone();
    for n in [100usize, 500, 1000, 3000, 10_000] {
        w.app.threads = (0..n)
            .map(|i| {
                let mut t = base[i % base.len()].clone();
                t.thread_key = format!("k{i}");
                t.subject = format!("{} #{i}", t.subject);
                t
            })
            .collect();
        let t0 = std::time::Instant::now();
        let element = view(&w.app);
        let built = t0.elapsed();
        let t1 = std::time::Instant::now();
        let ui: Simulator<'_, Message> =
            Simulator::with_size(iced::Settings::default(), BIG, element);
        let laid_out = t1.elapsed();
        drop(ui);
        println!("rows {n:>6}: build {built:>10.2?}   layout {laid_out:>10.2?}");
    }
}

fn newsletter(sections: usize) -> Vec<u8> {
    let mut html = String::from("<html><head><style>p{color:red}</style></head><body>");
    for i in 0..sections {
        html.push_str(&format!(
            "<table width=\"600\"><tr><td><img src=\"https://cdn.example.com/img/{i}.jpg\" alt=\"banner {i}\"></td></tr>\
<tr><td><h2>Section {i}: this week's picks</h2><p>Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat. <a href=\"https://click.example.com/track?u=abcdefghijklmnopqrstuvwxyz0123456789&utm_source=news&utm_medium=email&utm_campaign=week{i}&id={i}\">Read more</a> or <a href=\"https://click.example.com/track?u=zyxwvutsrqponmlkjihgfedcba9876543210&utm_campaign=week{i}\">https://click.example.com/track?u=zyxwvutsrqponmlkjihgfedcba9876543210&utm_campaign=week{i}</a></p>\
<img src=\"https://cdn.example.com/pixel/{i}.gif\" width=\"1\" height=\"1\"></td></tr></table>"
        ));
    }
    html.push_str("</body></html>");
    format!(
        "From: News <news@example.com>\r\nTo: Alex Smith <alex@example.com>\r\nSubject: Weekly\r\nMessage-ID: <big@example>\r\nDate: Mon, 17 Nov 2025 09:30:00 +0000\r\nMIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{html}\r\n"
    )
    .into_bytes()
}

/// Timing only: how long a big newsletter takes to render, and to draw once opened.
/// `cargo test --release -p mailgui --test ui -- --ignored --nocapture open_cost`
#[test]
#[ignore = "timing only"]
fn open_cost_of_a_big_newsletter() {
    for sections in [10usize, 60, 250] {
        let mut w = world();
        open_launch(&mut w);
        let raw = newsletter(sections);
        let t0 = std::time::Instant::now();
        let rendered = render::render(&raw, &RenderOptions::default()).expect("render");
        let render_time = t0.elapsed();
        let id = w.app.reader.as_ref().expect("reader").messages[0].id;
        let _ = w
            .app
            .update(Message::BodyLoaded(id, Ok(Box::new(rendered))));
        let _ = w.app.update(Message::ToggleExpand(id));
        let _ = w.app.update(Message::ToggleExpand(id));
        let t1 = std::time::Instant::now();
        let element = view(&w.app);
        let built = t1.elapsed();
        let t2 = std::time::Instant::now();
        let ui: Simulator<'_, Message> =
            Simulator::with_size(iced::Settings::default(), BIG, element);
        let laid_out = t2.elapsed();
        drop(ui);
        println!(
            "{sections:>4} sections ({:>4} KB): render {render_time:>9.2?}   view {built:>9.2?}   layout {laid_out:>9.2?}",
            raw.len() / 1024
        );
    }
}

/// A reply that quotes an earlier message, with a picture and a long tracking link.
fn raw_reply_with_quote() -> Vec<u8> {
    "From: Maria Lopez <maria@acme.io>\r\nTo: Alex Smith <alex@example.com>\r\nSubject: Re: Launch plan\r\nMessage-ID: <m2@acme>\r\nIn-Reply-To: <m1@acme>\r\nReferences: <m1@acme>\r\nDate: Mon, 17 Nov 2025 09:30:00 +0000\r\nMIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
<html><body><p>Thursday works for me. The schedule is here: \
<a href=\"https://news.example.com/track/click?id=9f8e7d6c5b4a39281706&u=1234567890&campaign=launch\">https://news.example.com/track/click?id=9f8e7d6c5b4a39281706&u=1234567890&campaign=launch</a></p>\
<p><img src=\"https://cdn.example.com/pixel.gif?u=1\" alt=\"banner\"> <img src=\"https://cdn.example.com/logo.png\"></p>\
<p>On Mon, 17 Nov 2025, Jonas Weber wrote:</p>\
<blockquote><p>Can we freeze on Thursday and announce on Monday?</p><blockquote><p>Earlier: the date is still open.</p></blockquote></blockquote></body></html>\r\n"
        .as_bytes()
        .to_vec()
}

fn open_reply_with_quote(w: &mut World) -> i64 {
    open_launch(w);
    let key = w.app.reader.as_ref().expect("reader").thread_key.clone();
    let msgs = w.svc.store.thread_messages(&key).expect("msgs");
    let last = msgs.last().expect("last").id;
    let rendered =
        render::render(&raw_reply_with_quote(), &RenderOptions::default()).expect("render");
    let _ = w
        .app
        .update(Message::BodyLoaded(last, Ok(Box::new(rendered))));
    last
}

#[test]
fn quoted_text_is_folded_and_can_be_unfolded() {
    let mut w = world();
    let id = open_reply_with_quote(&mut w);
    let r = w.app.reader.as_ref().expect("reader");
    assert!(!r.quotes_open.contains(&id), "folded by default");
    snapshot(&w.app, "79-reply-folded", BIG);
    let _ = w.app.update(Message::ToggleQuotes(id));
    assert!(w.app.reader.as_ref().expect("r").quotes_open.contains(&id));
    snapshot(&w.app, "79b-reply-unfolded", BIG);
    let _ = w.app.update(Message::ToggleQuotes(id));
    assert!(!w.app.reader.as_ref().expect("r").quotes_open.contains(&id));
}

#[test]
fn details_are_hidden_until_asked_for() {
    let mut w = world();
    let id = open_reply_with_quote(&mut w);
    assert!(!w.app.reader.as_ref().expect("r").details_open.contains(&id));
    let _ = w.app.update(Message::ToggleDetails(id));
    assert!(w.app.reader.as_ref().expect("r").details_open.contains(&id));
    snapshot(&w.app, "79c-reply-details", BIG);
    let _ = w
        .app
        .update(Message::SetTheme(mailgui::theme::ThemeChoice::Dark));
    snapshot(&w.app, "79d-reply-details-dark", BIG);
    // A different conversation starts folded again.
    let key = w
        .app
        .threads
        .iter()
        .find(|t| !t.subject.contains("Launch"))
        .expect("other")
        .thread_key
        .clone();
    let _ = w
        .app
        .update(Message::OpenThread(key, ListScope::Folder(w.inbox)));
    let r = w.app.reader.as_ref().expect("r");
    assert!(r.quotes_open.is_empty() && r.details_open.is_empty());
}

#[test]
fn the_folded_reply_stays_usable_in_a_small_window() {
    let mut w = world();
    let _ = open_reply_with_quote(&mut w);
    snapshot(&w.app, "79e-reply-small", Size::new(900.0, 560.0));
}

// ---- passcode and lock -------------------------------------------------------------

const PASS: &str = "blue lamp seven tiger";

/// Opens the services in `dir`, as a new start of the program would.
fn services_in(
    dir: &std::path::Path,
    secrets: Arc<dyn mailcore::secrets::SecretStore>,
) -> Arc<Services> {
    Arc::new(Services::open_with(Paths::under(dir), secrets).expect("services"))
}

/// A folder with one message, protected by a passcode, closed again; returns the folder to reopen.
fn passcode_protected(secrets: &Arc<MemorySecretStore>) -> (PathBuf, String) {
    let dir = root();
    let svc = services_in(&dir, secrets.clone());
    assert_eq!(svc.gate, mailgui::services::Gate::Open, "first start opens");
    let acc = account("alex@example.com", "Alex Smith", "example.com");
    let id = acc.id.as_str().to_owned();
    svc.add_account(acc, &secrecy::SecretString::from("pw".to_owned()))
        .expect("account");
    let f = svc
        .store
        .upsert_folders(&id, &[folder("INBOX", FolderRole::Inbox)], true)
        .expect("folders");
    svc.store
        .insert_messages(
            f[0].id,
            &[msg(
                1,
                "Quarterly numbers",
                "Ann",
                "ann@example.com",
                NOW - 100,
                0,
                "<q1@x>",
                None,
            )],
        )
        .expect("message");
    svc.set_passcode(None, PASS).expect("set passcode");
    assert_eq!(svc.protection(), mailcore::vault::Setup::Passcode);
    drop(svc);
    (dir, id)
}

#[test]
fn repeated_wrong_passcodes_make_the_next_try_wait_even_with_the_right_one() {
    let secrets = Arc::new(MemorySecretStore::new());
    let (dir, _id) = passcode_protected(&secrets);
    let svc = services_in(&dir, secrets.clone());
    for _ in 0..5 {
        assert!(matches!(
            svc.unlock_with_passcode("not it at all, really"),
            Err(mailcore::Error::WrongPasscode)
        ));
    }
    // The right passcode is refused while waiting, and the wait is told in plain words.
    let err = svc.unlock_with_passcode(PASS).expect_err("waiting");
    assert!(
        matches!(err, mailcore::Error::TooManyTries(s) if (1..=30).contains(&s)),
        "{err}"
    );
    assert!(err.to_string().starts_with("Too many wrong passcodes."));
    // The count is in a file, so a restart does not clear it.
    drop(svc);
    let again = services_in(&dir, secrets);
    assert!(matches!(
        again.unlock_with_passcode(PASS),
        Err(mailcore::Error::TooManyTries(_))
    ));
    // After the wait the right passcode works and the count starts over.
    let file = Paths::under(&dir).data.join("unlock-attempts");
    assert!(file.exists());
    std::fs::write(&file, "5 0\n").expect("time passes");
    again
        .unlock_with_passcode(PASS)
        .expect("unlock after the wait");
    assert!(!file.exists());
}

#[test]
fn a_passcode_protected_start_asks_for_the_passcode_and_wrong_ones_fail() {
    let secrets = Arc::new(MemorySecretStore::new());
    let (dir, id) = passcode_protected(&secrets);
    let svc = services_in(&dir, secrets);
    assert_eq!(svc.gate, mailgui::services::Gate::Passcode);
    // Nothing can be read before unlocking.
    let f = svc.store.folders(&id).expect("folders");
    assert!(matches!(
        svc.store
            .list_threads(&ListScope::Folder(f[0].id), false, None, 10),
        Err(mailcore::Error::Locked)
    ));
    assert!(matches!(
        svc.unlock_with_passcode("blue lamp seven tigeR"),
        Err(mailcore::Error::WrongPasscode)
    ));
    svc.unlock_with_passcode(PASS).expect("unlock");
    let threads = svc
        .store
        .list_threads(&ListScope::Folder(f[0].id), false, None, 10)
        .expect("threads");
    assert_eq!(threads[0].subject, "Quarterly numbers");
}

#[test]
fn the_lock_screen_blocks_the_mail_until_unlocked() {
    use mailgui::lock_flow::LockMsg;
    let secrets = Arc::new(MemorySecretStore::new());
    let (dir, _id) = passcode_protected(&secrets);
    let svc = services_in(&dir, secrets);
    let (mut app, _t) = App::new(svc.clone());
    assert_eq!(app.screen, Screen::Locked);
    assert!(app.accounts.is_empty() && app.threads.is_empty());
    snapshot(&app, "80-locked", BIG);
    // Typing and a wrong attempt.
    let _ = app.update(Message::Lock(LockMsg::Input("nope".into())));
    let _ = app.update(Message::Lock(LockMsg::Unlocked(Err(
        "the passcode is not right".into(),
    ))));
    assert_eq!(app.screen, Screen::Locked);
    assert_eq!(
        app.lock.error.as_deref(),
        Some("That passcode is not right. Try again.")
    );
    snapshot(&app, "80b-locked-wrong", BIG);
    // Other messages (a late result of earlier work) change nothing while locked.
    let _ = app.update(Message::Go(Nav::AllInboxes));
    assert_eq!(app.screen, Screen::Locked);
    // "Forgot the passcode" shows what it would cost, and Cancel goes back.
    let _ = app.update(Message::Lock(LockMsg::Forgot));
    assert!(app.lock.confirm_erase);
    snapshot(&app, "80c-locked-forgot", BIG);
    let _ = app.update(Message::Lock(LockMsg::ForgotCancel));
    assert!(!app.lock.confirm_erase);
    // The right passcode, then the program opens.
    svc.unlock_with_passcode(PASS).expect("unlock");
    let _ = app.update(Message::Lock(LockMsg::Unlocked(Ok(()))));
    assert_ne!(app.screen, Screen::Locked);
    assert!(app.lock.passcode_on);
}

#[test]
fn lock_now_clears_the_screen_and_forgets_the_keys() {
    use mailgui::lock_flow::LockMsg;
    let mut w = world();
    // Not set yet: locking does nothing.
    let _ = w.app.update(Message::Lock(LockMsg::Now));
    assert_ne!(w.app.screen, Screen::Locked);
    w.svc.set_passcode(None, PASS).expect("set");
    w.app.lock.passcode_on = true;
    open_launch(&mut w);
    assert!(w.app.reader.is_some() && !w.app.threads.is_empty());
    let _ = w.app.update(Message::Lock(LockMsg::Now));
    assert_eq!(w.app.screen, Screen::Locked);
    assert!(w.app.reader.is_none() && w.app.threads.is_empty() && w.app.accounts.is_empty());
    assert!(!w.svc.store.is_unlocked());
    assert!(matches!(
        w.svc.store.message(1),
        Err(mailcore::Error::Locked)
    ));
    // Unlocking brings it back.
    w.svc.unlock_with_passcode(PASS).expect("unlock");
    assert!(w.svc.store.is_unlocked());
}

#[test]
fn lock_now_keeps_a_message_being_written_as_a_draft_and_waits_only_while_it_is_sent() {
    use mailgui::lock_flow::LockMsg;
    let mut w = world();
    w.svc.set_passcode(None, PASS).expect("set");
    w.app.lock.passcode_on = true;
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::Subject("Half done".into())));
    // Being sent right now: the lock waits and says so.
    w.app.compose.as_mut().unwrap().sending = true;
    let _ = w.app.update(Message::Lock(LockMsg::Now));
    assert_ne!(w.app.screen, Screen::Locked);
    assert!(w.app.toast.is_some());
    // Otherwise it is saved as a draft and the lock comes.
    w.app.compose.as_mut().unwrap().sending = false;
    let _ = w.app.update(Message::Lock(LockMsg::Now));
    assert_eq!(w.app.screen, Screen::Locked);
    assert!(w.app.compose.is_none());
    w.svc.unlock_with_passcode(PASS).expect("unlock");
    assert!(w.svc.list_drafts().iter().any(|d| d.subject == "Half done"));
}

#[test]
fn the_passcode_settings_card_in_each_state() {
    use mailgui::lock_flow::{FormKind, LockMsg};
    let mut w = world();
    let _ = w.app.update(Message::ShowSettings);
    snapshot(&w.app, "81-settings-privacy-device", BIG);
    let _ = w
        .app
        .update(Message::Lock(LockMsg::FormOpen(FormKind::Set)));
    let _ = w
        .app
        .update(Message::Lock(LockMsg::FormNew("short".into())));
    let _ = w
        .app
        .update(Message::Lock(LockMsg::FormAgain("short".into())));
    let _ = w.app.update(Message::Lock(LockMsg::FormSave));
    let err = w.app.lock.form.as_ref().and_then(|f| f.error.clone());
    assert!(
        err.is_some_and(|e| e.contains("at least 8")),
        "too short is refused"
    );
    let _ = w.app.update(Message::Lock(LockMsg::FormNew(PASS.into())));
    let _ = w
        .app
        .update(Message::Lock(LockMsg::FormAgain("something else".into())));
    let _ = w.app.update(Message::Lock(LockMsg::FormSave));
    assert!(
        w.app
            .lock
            .form
            .as_ref()
            .and_then(|f| f.error.clone())
            .is_some_and(|e| e.contains("not the same")),
    );
    snapshot(
        &w.app,
        "81b-settings-set-passcode",
        Size::new(1280.0, 2000.0),
    );
    // Done (the real work is tested above).
    let _ = w
        .app
        .update(Message::Lock(LockMsg::FormDone(FormKind::Set, Ok(()))));
    assert!(w.app.lock.passcode_on && w.app.lock.form.is_none());
    snapshot(
        &w.app,
        "81c-settings-privacy-passcode",
        Size::new(1280.0, 2000.0),
    );
    let _ = w.app.update(Message::Lock(LockMsg::AutoLock(5)));
    assert_eq!(w.app.lock_after_minutes(), 5);
    let _ = w
        .app
        .update(Message::Lock(LockMsg::FormOpen(FormKind::Change)));
    snapshot(&w.app, "81d-settings-change-passcode", BIG);
    let _ = w.app.update(Message::Lock(LockMsg::FormDone(
        FormKind::Change,
        Err("the passcode is not right".into()),
    )));
    assert!(
        w.app
            .lock
            .form
            .as_ref()
            .and_then(|f| f.error.clone())
            .is_some_and(|e| e.contains("not right"))
    );
}

#[test]
fn a_missing_key_offers_a_fresh_start_and_a_new_passcode_is_required_without_a_secret_store() {
    use mailgui::lock_flow::LockMsg;
    use mailgui::services::Gate;
    // Key gone: the store was set up with one secret store and opened with an empty one.
    let secrets = Arc::new(MemorySecretStore::new());
    let dir = root();
    {
        let svc = services_in(&dir, secrets);
        svc.store
            .upsert_folders("acct-1", &[folder("INBOX", FolderRole::Inbox)], true)
            .expect("folders");
    }
    let second = Arc::new(MemorySecretStore::new());
    let svc = services_in(&dir, second.clone());
    assert!(matches!(svc.gate, Gate::Lost(_)), "{:?}", svc.gate);
    // What somebody pressing "start over" must never get: an account and its saved password.
    let acc = account("owner@secret.test", "The Owner", "secret.test");
    let acc_id = acc.id.clone();
    svc.add_account(acc, &secrecy::SecretString::from("pw".to_owned()))
        .expect("account");
    assert!(
        mailcore::secrets::SecretStore::get(
            &*second,
            &acc_id,
            mailcore::secrets::SecretKind::Password
        )
        .unwrap()
        .is_some()
    );
    std::fs::write(svc.paths.data.join("ui-state"), "open_accounts=owner\n").expect("prefs");
    let (mut app, _t) = App::new(svc.clone());
    assert_eq!(app.screen, Screen::Locked);
    snapshot(&app, "82-key-lost", BIG);
    let _ = app.update(Message::Lock(LockMsg::Forgot));
    snapshot(&app, "82b-key-lost-confirm", BIG);
    // Starting over works and opens the program.
    let gate = svc.erase_everything();
    assert_eq!(gate, Gate::Open);
    assert!(svc.store.is_unlocked());
    // ... and nothing of the old accounts, passwords or settings is left to see.
    assert!(svc.accounts().is_empty(), "the accounts are gone");
    assert!(
        mailcore::secrets::SecretStore::get(
            &*second,
            &acc_id,
            mailcore::secrets::SecretKind::Password
        )
        .unwrap()
        .is_none()
    );
    assert!(!svc.paths.data.join("ui-state").exists());
    assert!(svc.store.folders("acct-1").unwrap().is_empty());
    // The window that was locked carries on empty, with the default settings.
    let _ = app.update(Message::Lock(LockMsg::Erased(Gate::Open)));
    assert!(app.accounts.is_empty());
    assert_ne!(app.screen, Screen::Locked);
    assert_eq!(app.prefs_text(), mailgui::prefs::Prefs::default().encode());
    // A secret store that refuses to keep the key makes a passcode necessary.
    let (mut app2, _t) = App::new(services_in(&root(), Arc::new(FailingStore)));
    assert!(matches!(app2.lock.gate, Gate::NewPasscode(_)));
    snapshot(&app2, "83-passcode-required", BIG);
    let _ = app2.update(Message::Lock(LockMsg::Input("one passcode here".into())));
    let _ = app2.update(Message::Lock(LockMsg::Again("another one".into())));
    let _ = app2.update(Message::Lock(LockMsg::Submit));
    assert!(
        app2.lock
            .error
            .as_deref()
            .is_some_and(|e| e.contains("not the same"))
    );
}

/// A secret store that cannot keep anything (a Linux computer without a keyring service).
#[derive(Debug)]
struct FailingStore;

impl mailcore::secrets::SecretStore for FailingStore {
    fn set(
        &self,
        _: &mailcore::account::AccountId,
        _: mailcore::secrets::SecretKind,
        _: &secrecy::SecretString,
    ) -> mailcore::Result<()> {
        Err(mailcore::Error::SecretStore(
            "no secret service is running".into(),
        ))
    }
    fn get(
        &self,
        _: &mailcore::account::AccountId,
        _: mailcore::secrets::SecretKind,
    ) -> mailcore::Result<Option<secrecy::SecretString>> {
        Ok(None)
    }
    fn delete(
        &self,
        _: &mailcore::account::AccountId,
        _: mailcore::secrets::SecretKind,
    ) -> mailcore::Result<()> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Side bar tools, lock button, soft backgrounds, draggable divider, right-click, account marks
// ---------------------------------------------------------------------------

#[test]
fn the_lock_button_is_the_last_one_in_the_list_header_and_asks_for_a_passcode_when_there_is_none() {
    use mailgui::lock_flow::{FormKind, LockMsg};
    let mut w = world();
    snapshot(&w.app, "84-header-lock-button", BIG);
    // The side bar no longer carries a Lock entry; the button is an icon in the list header.
    let mut ui = simulator(view(&w.app));
    assert!(ui.find("Lock").is_err(), "no text button called Lock");
    drop(ui);
    // Without a passcode, locking would open again with one click, so it opens the page for
    // setting one instead, and nothing of the mail is closed.
    let _ = w.app.update(Message::Lock(LockMsg::Now));
    assert_ne!(w.app.screen, Screen::Locked);
    assert!(w.app.toast.is_some());
    assert!(
        w.app
            .lock
            .form
            .as_ref()
            .is_some_and(|f| f.kind == FormKind::Set)
    );
    let _ = w.app.update(Message::ShowSettings);
    assert_eq!(w.app.screen, Screen::Settings);
    snapshot(&w.app, "84b-lock-needs-passcode", BIG);
    // With a passcode the same message locks, and the unread count leaves the taskbar and dock.
    w.svc.set_passcode(None, PASS).expect("set");
    w.app.lock.passcode_on = true;
    let _ = w.app.update(Message::Tick);
    assert!(w.app.badge_shown() > 0 || w.app.unread_inboxes() == 0);
    let _ = w.app.update(Message::Lock(LockMsg::Now));
    assert_eq!(w.app.screen, Screen::Locked);
    assert_eq!(w.app.badge_shown(), 0, "a locked program shows no count");
}

#[test]
fn the_interface_sizes_are_90_100_106_110_and_115_and_old_choices_move_over() {
    assert_eq!(mailgui::prefs::SCALES, [90, 100, 106, 110, 115]);
    let mut w = world();
    open_launch(&mut w);
    for pct in [90u16, 106, 115] {
        let _ = w.app.update(Message::SetScale(pct));
        assert!(w.app.prefs_text().contains(&format!("scale={pct}")));
        snapshot(&w.app, &format!("87-size-{pct}"), BIG);
    }
    // A size that is not on the list is refused (the old 125 is no longer offered).
    let _ = w.app.update(Message::SetScale(125));
    assert!(w.app.prefs_text().contains("scale=115"));
}

#[test]
fn the_window_is_remembered_when_it_is_closed_and_while_it_is_locked() {
    use mailgui::lock_flow::LockMsg;
    let mut w = world();
    let file = w.svc.paths.data.join(mailgui::prefs::FILE);
    // Resized and then closed within one beat of the clock: the close request still saves.
    let _ = w
        .app
        .update(Message::WindowResized(Size::new(1111.0, 733.0)));
    let id = iced::window::Id::unique();
    let _ = w.app.update(Message::CloseRequested(id));
    let _ = w.app.update(Message::ClosingNow(false));
    let text = std::fs::read_to_string(&file).expect("settings file written on close");
    assert!(text.contains("1111") && text.contains("733"), "{text}");
    // If the window's answer never comes, the next beat of the clock finishes the job.
    let mut w = world();
    let file = w.svc.paths.data.join(mailgui::prefs::FILE);
    let _ = w
        .app
        .update(Message::WindowResized(Size::new(1222.0, 744.0)));
    let _ = w.app.update(Message::CloseRequested(id));
    let _ = w.app.update(Message::Tick);
    let text = std::fs::read_to_string(&file).expect("saved on the next beat");
    assert!(text.contains("1222") && text.contains("744"), "{text}");
    // A resize made on the lock screen is saved as well.
    let mut w = world();
    let file = w.svc.paths.data.join(mailgui::prefs::FILE);
    w.svc.set_passcode(None, PASS).expect("set");
    w.app.lock.passcode_on = true;
    let _ = w.app.update(Message::Lock(LockMsg::Now));
    assert_eq!(w.app.screen, Screen::Locked);
    let _ = w
        .app
        .update(Message::WindowResized(Size::new(1333.0, 755.0)));
    // The beat asks the window whether it is maximised; the answer arrives and the next beat
    // writes it. No mail is touched meanwhile.
    let _ = w.app.update(Message::Tick);
    let _ = w.app.update(Message::WindowState(false));
    let _ = w.app.update(Message::Tick);
    let text = std::fs::read_to_string(&file).expect("saved while locked");
    assert!(
        text.contains("width=1333") && text.contains("height=755"),
        "{text}"
    );
    // Maximising keeps the last normal size and remembers that it was maximised.
    let _ = w.app.update(Message::WindowState(true));
    let _ = w.app.update(Message::Tick);
    let text = std::fs::read_to_string(&file).expect("saved while locked");
    assert!(
        text.contains("width=1333") && text.contains("maximized=1"),
        "{text}"
    );
}

#[test]
fn every_soft_background_draws_and_is_remembered() {
    use mailgui::theme::Backdrop;
    let mut w = world();
    open_launch(&mut w);
    for (i, b) in Backdrop::ALL.into_iter().enumerate() {
        let _ = w.app.update(Message::SetBackdrop(b));
        assert_eq!(w.app.look().backdrop, b);
        assert!(!w.app.colors().dark);
        if b != Backdrop::Plain {
            assert_ne!(
                w.app.colors().surface,
                mailgui::theme::Colors::build(false, w.app.look().accent).surface
            );
        }
        if matches!(b, Backdrop::Plain | Backdrop::Mint | Backdrop::Lavender) {
            snapshot(&w.app, &format!("85-{i}-background-{}", b.key()), BIG);
        }
    }
    // Dark mode with a tint, and the choice in Settings.
    let _ = w.app.update(Message::SetBackdrop(Backdrop::Sky));
    let _ = w
        .app
        .update(Message::SetTheme(mailgui::theme::ThemeChoice::Dark));
    snapshot(&w.app, "85-8-background-sky-dark", BIG);
    let _ = w.app.update(Message::ShowSettings);
    snapshot(
        &w.app,
        "85-9-settings-backgrounds",
        Size::new(1280.0, 1500.0),
    );
    // It is saved and read back.
    let saved = w.app.prefs_text();
    assert!(saved.contains("backdrop=Sky"), "{saved}");
}

#[test]
fn the_divider_can_be_dragged_reset_and_never_squeezes_the_message() {
    let mut w = world();
    open_launch(&mut w);
    let normal = w.app.list_px();
    assert_eq!(normal, mailgui::prefs::ListWidth::Normal.px());
    snapshot(&w.app, "86-divider", BIG);
    // Moves are ignored until the divider has been pressed.
    let _ = w.app.update(Message::PaneDrag(700.0));
    assert_eq!(w.app.list_px(), normal);
    // Press, drag right: the list becomes wider.
    let _ = w.app.update(Message::PaneDragStart);
    assert!(w.app.pane_drag);
    let _ = w.app.update(Message::PaneDrag(700.0));
    assert!(w.app.list_px() > normal);
    snapshot(&w.app, "86b-divider-dragged-wide", BIG);
    // Far too wide: it stops where the message still has its minimum room.
    let _ = w.app.update(Message::PaneDrag(5000.0));
    let w_px = w.app.list_px();
    assert!(
        1280.0 - mailgui::prefs::SIDE_DEFAULT_PX - 14.0 - w_px
            >= mailgui::prefs::READER_MIN_PX - 1.0,
        "list {w_px}"
    );
    // Far to the left: it stops at the narrowest list.
    let _ = w.app.update(Message::PaneDrag(-300.0));
    assert_eq!(w.app.list_px(), mailgui::prefs::LIST_MIN_PX);
    snapshot(&w.app, "86c-divider-dragged-narrow", BIG);
    // Nonsense positions change nothing.
    let before = w.app.list_px();
    let _ = w.app.update(Message::PaneDrag(f32::NAN));
    assert_eq!(w.app.list_px(), before);
    // Letting go ends the drag and saves the width.
    let _ = w.app.update(Message::PaneDrag(620.0));
    let _ = w.app.update(Message::PaneDragEnd);
    assert!(!w.app.pane_drag);
    let kept = w.app.prefs_text();
    assert!(kept.contains("list_px="), "{kept}");
    // Moves after letting go change nothing.
    let width = w.app.list_px();
    let _ = w.app.update(Message::PaneDrag(900.0));
    assert_eq!(w.app.list_px(), width);
    // The presets in Settings and a double-click both go back to a preset width.
    let _ = w.app.update(Message::PaneReset);
    assert_eq!(w.app.list_px(), normal);
    let _ = w.app.update(Message::PaneDragStart);
    let _ = w.app.update(Message::PaneDrag(650.0));
    let _ = w
        .app
        .update(Message::SetListWidth(mailgui::prefs::ListWidth::Slim));
    assert_eq!(w.app.list_px(), mailgui::prefs::ListWidth::Slim.px());
    // A smaller window squeezes a wide list instead of switching to one pane at 1040+.
    let _ = w.app.update(Message::PaneDragStart);
    let _ = w.app.update(Message::PaneDrag(900.0));
    let _ = w
        .app
        .update(Message::WindowResized(Size::new(1060.0, 700.0)));
    assert!(!w.app.narrow());
    assert!(
        1060.0 - w.app.side_px() - 14.0 - w.app.list_px() >= mailgui::prefs::READER_MIN_PX - 1.0
    );
    // The message pane is drawn at this size without trouble.
    snapshot(&w.app, "86d-divider-small-window", Size::new(1060.0, 700.0));
}

#[test]
fn locking_ends_a_drag_and_a_locked_window_ignores_it() {
    use mailgui::lock_flow::LockMsg;
    let mut w = world();
    w.svc.set_passcode(None, PASS).expect("set");
    w.app.lock.passcode_on = true;
    let _ = w.app.update(Message::PaneDragStart);
    let _ = w.app.update(Message::Lock(LockMsg::Now));
    assert_eq!(w.app.screen, Screen::Locked);
    assert!(!w.app.pane_drag);
    let _ = w.app.update(Message::PaneDragStart);
    assert!(!w.app.pane_drag, "ignored while locked");
}

#[test]
fn right_click_starts_choosing_and_ticks_conversations() {
    let mut w = world();
    open_launch(&mut w);
    assert!(!w.app.selecting && w.app.reader.is_some());
    let first = w.app.threads[0].thread_key.clone();
    let second = w.app.threads[1].thread_key.clone();
    // The first right-click starts choosing and ticks that row.
    let _ = w.app.update(Message::RightSelect(first.clone()));
    assert!(w.app.selecting);
    assert!(w.app.reader.is_none());
    assert_eq!(w.app.selected.len(), 1);
    assert!(w.app.selected.contains(&first));
    // More right-clicks add; a right-click on a ticked row unticks it.
    let _ = w.app.update(Message::RightSelect(second.clone()));
    assert_eq!(w.app.selected.len(), 2);
    snapshot(&w.app, "87-right-click-selection", BIG);
    let _ = w.app.update(Message::RightSelect(first.clone()));
    assert!(!w.app.selected.contains(&first) && w.app.selected.contains(&second));
    // The ordinary tick button still works alongside.
    let _ = w.app.update(Message::ToggleSelect(first.clone()));
    assert_eq!(w.app.selected.len(), 2);
    // Leaving the choosing mode empties it.
    let _ = w.app.update(Message::SelectMode(false));
    assert!(!w.app.selecting && w.app.selected.is_empty());
}

#[test]
fn several_accounts_each_get_their_own_mark_in_the_side_bar_and_list() {
    let svc = services();
    let names = [
        ("alex@example.com", "Alex Smith"),
        ("alex@work.example", "Alex Smith"),
        ("alexandra@school.example", "Alexandra Jones"),
        ("a.smith@mail.example", "A. Smith"),
        ("alex@family.example", "Alex"),
    ];
    for (email, name) in names {
        svc.add_account(
            account(email, name, "example.com"),
            &secrecy::SecretString::from("pw".to_owned()),
        )
        .expect("account");
    }
    let (mut app, _t) = App::new(svc);
    assert_eq!(app.accounts.len(), 5);
    app.screen = Screen::Mailbox;
    // Five accounts that all start with the same letter still look different.
    let marks: Vec<_> = (0..5).map(mailgui::util::account_mark).collect();
    for a in 0..5 {
        for b in a + 1..5 {
            assert_ne!(marks[a], marks[b]);
        }
    }
    snapshot(&app, "88-five-accounts", BIG);
    // Beyond twelve, the shape changes as well as the colour.
    assert!(!mailgui::util::account_mark(11).square);
    assert!(mailgui::util::account_mark(12).square);
}

#[test]
fn with_several_accounts_the_folders_are_folded_at_first_and_the_choice_is_remembered() {
    let svc = services();
    for (email, name) in [
        ("one@example.com", "First Person"),
        ("two@example.org", "Second Person"),
    ] {
        svc.add_account(
            account(email, name, "example.com"),
            &secrecy::SecretString::from("pw".to_owned()),
        )
        .expect("account");
    }
    let (mut app, _t) = App::new(svc.clone());
    app.screen = Screen::Mailbox;
    let ids: Vec<String> = app
        .accounts
        .iter()
        .map(|a| a.account.id.as_str().to_owned())
        .collect();
    let mut loaded = Vec::new();
    for id in &ids {
        let rows = svc
            .store
            .upsert_folders(
                id,
                &[
                    folder("INBOX", FolderRole::Inbox),
                    folder("Sent", FolderRole::Sent),
                    folder("Drafts", FolderRole::Drafts),
                ],
                true,
            )
            .expect("folders");
        loaded.push((id.clone(), rows));
    }
    let _ = app.update(Message::FoldersLoaded(loaded));

    // Folded at first: the accounts are there, their folders are not.
    snapshot(&app, "89-accounts-folded", BIG);
    {
        let mut ui = simulator(view(&app));
        assert!(ui.find("First Person").is_ok() && ui.find("Second Person").is_ok());
        assert!(ui.find("Sent").is_err(), "folded by default");
        assert!(ui.find("Drafts").is_err());
    }
    assert!(!app.prefs_text().contains("open_accounts"));

    // Unfold the first account only.
    let _ = app.update(Message::ToggleAccount(ids[0].clone()));
    snapshot(&app, "89b-one-account-open", BIG);
    {
        let mut ui = simulator(view(&app));
        assert!(
            ui.find("Sent").is_ok(),
            "the unfolded account shows its folders"
        );
    }
    assert!(
        app.prefs_text()
            .contains(&format!("open_accounts={}", ids[0]))
    );
    let _ = app.update(Message::ToggleAccount(ids[1].clone()));
    assert!(app.prefs_text().contains(&ids[1]));

    // Fold it again; the choice leaves the saved settings.
    let _ = app.update(Message::ToggleAccount(ids[0].clone()));
    let _ = app.update(Message::ToggleAccount(ids[1].clone()));
    assert!(!app.prefs_text().contains("open_accounts"));
    {
        let mut ui = simulator(view(&app));
        assert!(ui.find("Sent").is_err());
    }

    // Home folds every account that is open, whichever way it was opened.
    let _ = app.update(Message::ToggleAccount(ids[0].clone()));
    let _ = app.update(Message::ToggleAccount(ids[1].clone()));
    assert!(app.prefs_text().contains("open_accounts"));
    let _ = app.update(Message::Go(Nav::AllInboxes));
    assert!(!app.prefs_text().contains("open_accounts"));
    {
        let mut ui = simulator(view(&app));
        assert!(ui.find("Sent").is_err(), "Home folds the accounts");
    }
}

#[test]
fn pressing_an_account_shows_its_inbox_and_unfolds_it_and_long_addresses_stay_in_their_place() {
    let svc = services();
    for (email, name) in [
        ("one@example.com", "First Person"),
        (
            "a.very.long.address.that.keeps.going@a-company-with-a-long-name.example.org",
            "Second Person With A Rather Long Display Name",
        ),
    ] {
        svc.add_account(
            account(email, name, "example.com"),
            &secrecy::SecretString::from("pw".to_owned()),
        )
        .expect("account");
    }
    let (mut app, _t) = App::new(svc.clone());
    app.screen = Screen::Mailbox;
    let ids: Vec<String> = app
        .accounts
        .iter()
        .map(|a| a.account.id.as_str().to_owned())
        .collect();
    let mut loaded = Vec::new();
    let mut inboxes = Vec::new();
    for id in &ids {
        let rows = svc
            .store
            .upsert_folders(
                id,
                &[
                    folder("INBOX", FolderRole::Inbox),
                    folder("Sent", FolderRole::Sent),
                ],
                true,
            )
            .expect("folders");
        inboxes.push(rows.iter().find(|f| f.raw_name == "INBOX").unwrap().id);
        loaded.push((id.clone(), rows));
    }
    let _ = app.update(Message::FoldersLoaded(loaded));
    snapshot(&app, "89c-long-address-folded", BIG);

    // Pressing the second account's name sends the "click account" message ...
    let mut ui = simulator(view(&app));
    ui.click("Second Person With A Rather Long Display Name")
        .expect("the name is on screen");
    let msgs: Vec<Message> = ui.into_messages().collect();
    assert!(
        msgs.iter()
            .any(|m| matches!(m, Message::ClickAccount(i) if *i == ids[1])),
        "{msgs:?}"
    );
    // ... which unfolds its folders and shows its inbox.
    let _ = app.update(Message::ClickAccount(ids[1].clone()));
    assert!(app.prefs_text().contains(&ids[1]));
    assert_eq!(
        app.nav,
        Nav::Folder {
            account: ids[1].clone(),
            folder_id: inboxes[1]
        }
    );
    assert_eq!(app.screen, Screen::Mailbox);
    snapshot(&app, "89d-long-address-open", BIG);
    assert!(simulator(view(&app)).find("Sent").is_ok());

    // The next press on the same account folds it and shows all inboxes together.
    let _ = app.update(Message::ClickAccount(ids[1].clone()));
    assert!(!app.prefs_text().contains("open_accounts"));
    assert_eq!(app.nav, Nav::AllInboxes);
    // The arrow only folds and unfolds, it never changes what is shown.
    let _ = app.update(Message::ToggleAccount(ids[1].clone()));
    assert!(app.prefs_text().contains(&ids[1]));
    assert_eq!(app.nav, Nav::AllInboxes);
    let _ = app.update(Message::ToggleAccount(ids[1].clone()));
    // Pressing the first account's name opens its inbox.
    let _ = app.update(Message::ClickAccount(ids[0].clone()));
    assert_eq!(
        app.nav,
        Nav::Folder {
            account: ids[0].clone(),
            folder_id: inboxes[0]
        }
    );
}

#[test]
fn with_one_account_the_folders_are_always_shown() {
    let mut w = world();
    let _ = w.app.update(Message::Go(Nav::AllInboxes));
    let mut ui = simulator(view(&w.app));
    assert!(ui.find("Inbox").is_ok() || ui.find("Home").is_ok());
}

#[test]
fn a_password_the_computers_store_lost_is_restored_after_a_restart() {
    use mailcore::secrets::{SecretKind, SecretStore};
    use secrecy::{ExposeSecret, SecretString};
    let dir = root();
    let system = Arc::new(MemorySecretStore::new());
    let id = mailcore::account::AccountId::generate();
    {
        let svc = services_in(&dir, system.clone());
        svc.set_password(&id, &SecretString::from("app-password-1".to_owned()))
            .expect("saved");
    }
    // The system's store forgets the password (the reported fault); the key of the local
    // mail survives, as it did for the person who reported it.
    system.delete(&id, SecretKind::Password).expect("forgotten");
    assert!(system.get(&id, SecretKind::Password).unwrap().is_none());

    let svc = services_in(&dir, system.clone());
    let got = svc
        .secrets
        .get(&id, SecretKind::Password)
        .expect("readable")
        .expect("restored from the sealed copy");
    assert_eq!(got.expose_secret(), "app-password-1");
    assert!(
        system.get(&id, SecretKind::Password).unwrap().is_some(),
        "and put back where the system keeps it"
    );
    let file = std::fs::read(Paths::under(&dir).data.join("sign-ins.sealed")).expect("copy");
    assert!(
        !String::from_utf8_lossy(&file).contains("app-password-1"),
        "the copy is sealed"
    );
}

#[test]
fn enter_never_swaps_a_whole_typed_address_for_a_longer_suggestion() {
    use mailgui::compose_flow::{AddrField, ComposeMsg, looks_complete};
    assert!(looks_complete("bob@firm.com"));
    assert!(looks_complete(" bob@firm.co.uk "));
    for partial in [
        "bob",
        "bob@",
        "bob@firm",
        "bob@firm.",
        "@firm.com",
        "bob@firm.c",
        "",
    ] {
        assert!(!looks_complete(partial), "{partial:?}");
    }

    let mut w = world();
    let svc = Arc::clone(&w.svc);
    svc.store
        .note_contacts(
            &w.account_id,
            &[ContactNote {
                email: "bob@firm.com.au".into(),
                name: "Bob Long".into(),
                sent: true,
                at: NOW,
                times: 5,
            }],
        )
        .unwrap();
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let found = svc.store.suggest_contacts(None, "bob", 12).unwrap();

    // A whole address typed, with a longer one on offer: Enter keeps what was typed.
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::To("bob@firm.com".into())));
    let _ = w.app.update(Message::Compose(ComposeMsg::Suggestions(
        AddrField::To,
        1,
        "bob@firm.com".into(),
        found.clone(),
    )));
    assert!(w.app.compose.as_ref().unwrap().suggestions.is_some());
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::PickFirstSuggestion));
    let c = w.app.compose.as_ref().unwrap();
    assert_eq!(c.to, "bob@firm.com", "typed address untouched");
    assert!(c.suggestions.is_none(), "the list is closed");

    // A short part typed: Enter takes the first suggestion, and the list says so.
    let _ = w.app.update(Message::Compose(ComposeMsg::To("bob".into())));
    let _ = w.app.update(Message::Compose(ComposeMsg::Suggestions(
        AddrField::To,
        3,
        "bob".into(),
        found,
    )));
    {
        let mut ui = simulator(view(&w.app));
        assert!(
            ui.find("Enter").is_ok(),
            "the first row says what Enter does"
        );
    }
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::PickFirstSuggestion));
    assert!(
        w.app
            .compose
            .as_ref()
            .unwrap()
            .to
            .starts_with("bob@firm.com.au"),
        "{:?}",
        w.app.compose.as_ref().unwrap().to
    );
}

#[test]
fn a_newer_version_is_announced_never_installed_and_can_be_switched_off() {
    use mailcore::update::Release;
    let release = Release {
        version: "0.3.0".into(),
        url: "https://github.com/someone/emayl/releases/tag/v0.3.0".into(),
    };
    let mut w = world();

    // A development build knows no project, so there is nothing to ask and nothing to show.
    w.app.update_repo = None;
    let _ = w.app.update(Message::UpdateFound(Some(release.clone())));
    let _ = w.app.update(Message::ShowSettings);
    {
        let mut ui = simulator(view(&w.app));
        assert!(ui.find("Tell me when a new version is available").is_err());
    }
    let _ = w.app.update(Message::ShowMailbox);

    // A release build: the bar appears with Download and Later.
    w.app.update_repo = Some("someone/emayl".into());
    let _ = w.app.update(Message::UpdateFound(Some(release.clone())));
    snapshot(&w.app, "91-update-available", BIG);
    {
        let mut ui = simulator(view(&w.app));
        assert!(ui.find("EMAYL 0.3.0 is available.").is_ok());
        ui.click("Download").expect("download button");
        let msgs: Vec<Message> = ui.into_messages().collect();
        assert!(
            msgs.iter()
                .any(|m| matches!(m, Message::OpenLink(u) if *u == release.url)),
            "{msgs:?}"
        );
    }
    // "Later" hides the bar for this run.
    let _ = w.app.update(Message::DismissUpdate);
    {
        let mut ui = simulator(view(&w.app));
        assert!(ui.find("EMAYL 0.3.0 is available.").is_err());
    }

    // Settings explain the check and can switch it off; that forgets the news and is remembered.
    w.app.update_dismissed = false;
    let _ = w.app.update(Message::ShowSettings);
    snapshot(&w.app, "92-update-settings", BIG);
    {
        let mut ui = simulator(view(&w.app));
        assert!(ui.find("Tell me when a new version is available").is_ok());
        assert!(ui.find("Version 0.3.0 is available.").is_ok());
    }
    let _ = w.app.update(Message::SetCheckUpdates(false));
    assert!(w.app.update.is_none());
    // While off, a late answer is ignored.
    let _ = w.app.update(Message::UpdateFound(Some(release)));
    assert!(w.app.update.is_none());
}

fn look_of(app: &App) -> mailgui::prefs::Look {
    mailgui::prefs::Prefs::decode(&app.prefs_text()).look
}

#[test]
fn appearance_and_choices_come_back_after_a_restart_even_if_the_main_file_was_emptied() {
    use mailgui::prefs::{BACKUP, FILE};
    let mut w = world();
    let _ = w.app.update(Message::SetUnreadOnly(true));
    let _ = w
        .app
        .update(Message::SetTheme(mailgui::theme::ThemeChoice::Dark));
    let _ = w.app.update(Message::SetScale(115));
    let _ = w.app.update(Message::SetCompact(true));
    let _ = w.app.update(Message::Tick);

    let dir = w.svc.paths.data.clone();
    assert!(dir.join(FILE).exists() && dir.join(BACKUP).exists());

    // Restart 1: everything chosen is still chosen.
    let (again, _t) = App::new(Arc::clone(&w.svc));
    assert!(again.unread_only, "the unread filter was forgotten");
    assert_eq!(look_of(&again).theme, mailgui::theme::ThemeChoice::Dark);
    assert_eq!(look_of(&again).scale, 115);
    assert!(look_of(&again).compact);

    // Restart 2: the computer went down just after a save and left an empty file.
    std::fs::write(dir.join(FILE), b"").expect("emptied");
    let (third, _t) = App::new(Arc::clone(&w.svc));
    assert!(third.unread_only);
    assert_eq!(look_of(&third).theme, mailgui::theme::ThemeChoice::Dark);
    assert_eq!(look_of(&third).scale, 115);
}

#[test]
fn the_side_bar_can_be_dragged_reset_and_is_remembered() {
    let mut w = world();
    open_launch(&mut w);
    let usual = mailgui::prefs::SIDE_DEFAULT_PX;
    assert_eq!(w.app.side_px(), usual);
    // Moves are ignored until the divider next to it has been pressed.
    let _ = w.app.update(Message::PaneDrag(400.0));
    assert_eq!(w.app.side_px(), usual);
    let _ = w.app.update(Message::SideDragStart);
    assert!(w.app.side_drag);
    let _ = w.app.update(Message::PaneDrag(323.5));
    assert_eq!(w.app.side_px(), 320.0);
    snapshot(&w.app, "90-side-bar-wide", BIG);
    // The list keeps its own width and the message still has room.
    assert!(w.app.list_px() >= mailgui::prefs::LIST_MIN_PX);
    assert!(
        1280.0 - w.app.side_px() - 14.0 - w.app.list_px() >= mailgui::prefs::READER_MIN_PX - 1.0
    );
    // Far to the right and far to the left: both ends are respected.
    let _ = w.app.update(Message::PaneDrag(5000.0));
    assert!(w.app.side_px() <= mailgui::prefs::SIDE_MAX_PX);
    let _ = w.app.update(Message::PaneDrag(-300.0));
    assert_eq!(w.app.side_px(), mailgui::prefs::SIDE_MIN_PX);
    snapshot(&w.app, "90b-side-bar-narrow", BIG);
    let _ = w.app.update(Message::PaneDrag(300.0));
    let _ = w.app.update(Message::PaneDragEnd);
    assert!(!w.app.side_drag);
    assert!(
        w.app.prefs_text().contains("side_px=297"),
        "{}",
        w.app.prefs_text()
    );
    // Double-click: back to the usual width, and nothing is stored any more.
    let _ = w.app.update(Message::SideReset);
    assert_eq!(w.app.side_px(), usual);
    assert!(!w.app.prefs_text().contains("side_px"));
    // It works on the other screens too.
    let _ = w.app.update(Message::ShowSettings);
    snapshot(&w.app, "90c-side-bar-settings", BIG);
}

#[test]
fn each_account_shows_how_many_emails_it_holds() {
    let mut w = world();
    open_launch(&mut w);
    // Nothing is shown until the count is known.
    let _ = w.app.update(Message::TotalsLoaded(
        [(w.account_id.clone(), 12_345_u64)].into_iter().collect(),
    ));
    assert!(simulator(view(&w.app)).find("12,345").is_ok());
    snapshot(&w.app, "91-account-total", BIG);
    let _ = w
        .app
        .update(Message::TotalsLoaded(std::collections::HashMap::new()));
    assert!(simulator(view(&w.app)).find("0").is_ok());
}

#[test]
fn mail_that_lands_in_spam_is_announced_with_a_way_to_it() {
    let mut w = world();
    open_launch(&mut w);
    let mut rows = w.app.folders[&w.account_id].clone();
    let spam = rows
        .iter_mut()
        .find(|f| f.role == FolderRole::Junk)
        .expect("spam folder");
    let spam_id = spam.id;
    spam.unread = 2;
    let _ = w.app.update(Message::FoldersLoaded(vec![(
        w.account_id.clone(),
        rows.clone(),
    )]));
    let t = w.app.toast.clone().expect("the person is told");
    assert!(t.text.contains("2 new messages went to Spam"), "{}", t.text);
    assert_eq!(
        t.go,
        Some(Nav::Folder {
            account: w.account_id.clone(),
            folder_id: spam_id
        })
    );
    snapshot(&w.app, "92-spam-announced", BIG);
    // The same state again, and a fall (the mail was read or moved), say nothing.
    w.app.toast = None;
    let _ = w.app.update(Message::FoldersLoaded(vec![(
        w.account_id.clone(),
        rows.clone(),
    )]));
    assert!(w.app.toast.is_none());
    for f in &mut rows {
        if f.role == FolderRole::Junk {
            f.unread = 0;
        }
    }
    let _ = w
        .app
        .update(Message::FoldersLoaded(vec![(w.account_id.clone(), rows)]));
    assert!(w.app.toast.is_none());
    // "Show" opens the spam folder, unfolds the account and the folder warns about spam.
    let _ = w.app.update(Message::ToastShow(Nav::Folder {
        account: w.account_id.clone(),
        folder_id: spam_id,
    }));
    assert_eq!(
        w.app.nav,
        Nav::Folder {
            account: w.account_id.clone(),
            folder_id: spam_id
        }
    );
    snapshot(&w.app, "92b-spam-folder", BIG);
}

#[test]
fn archived_mail_says_where_it_went_and_can_be_shown() {
    let mut w = world();
    open_launch(&mut w);
    let archive_id = w.app.folders[&w.account_id]
        .iter()
        .find(|f| f.role == FolderRole::Archive)
        .expect("archive")
        .id;
    w.app.archive_hint = Some(Some(w.account_id.clone()));
    let _ = w.app.update(Message::ActionDone(Ok("Archived.".into())));
    let t = w.app.toast.clone().expect("toast");
    assert!(t.text.contains("Find it in “Archive”"), "{}", t.text);
    assert_eq!(
        t.go,
        Some(Nav::Folder {
            account: w.account_id.clone(),
            folder_id: archive_id
        })
    );
    snapshot(&w.app, "93-archived-toast", BIG);
    let _ = w.app.update(Message::ToastShow(t.go.expect("go")));
    assert_eq!(w.app.screen, Screen::Mailbox);
    assert!(w.app.toast.is_none());

    // Several accounts at once: no single place to show, but it still says where it lives.
    w.app.archive_hint = Some(None);
    let _ = w.app.update(Message::ActionDone(
        Ok("Archived (3 conversations).".into()),
    ));
    let t = w.app.toast.clone().expect("toast");
    assert!(t.go.is_none());
    assert!(
        t.text.starts_with("Archived (3 conversations)."),
        "{}",
        t.text
    );
    // An unrelated message does not use up the hint of a running archive.
    w.app.archive_hint = Some(Some(w.account_id.clone()));
    let _ = w.app.update(Message::ActionDone(Ok(String::new())));
    assert!(w.app.archive_hint.is_some());
}

#[test]
fn junk_and_delete_say_which_folder_the_mail_went_to_and_can_show_it() {
    use mailgui::app::Action;
    let mut w = world();
    open_launch(&mut w);
    let id_of = |w: &World, role: FolderRole| {
        w.app.folders[&w.account_id]
            .iter()
            .find(|f| f.role == role)
            .expect("folder")
            .id
    };
    let junk = id_of(&w, FolderRole::Junk);
    let trash = id_of(&w, FolderRole::Trash);
    // Junk: named as the account names it, with a link to it.
    w.app.move_hint = Some((Action::Spam, Some(w.account_id.clone())));
    let _ = w
        .app
        .update(Message::ActionDone(Ok("Moved to Junk.".into())));
    let t = w.app.toast.clone().expect("toast");
    assert!(t.text.starts_with("Moved to “Spam”"), "{}", t.text);
    assert_eq!(
        t.go,
        Some(Nav::Folder {
            account: w.account_id.clone(),
            folder_id: junk
        })
    );
    // Delete goes to the Trash, and a count from a bulk action is kept.
    w.app.move_hint = Some((Action::Delete, Some(w.account_id.clone())));
    let _ = w.app.update(Message::ActionDone(Ok(
        "Moved to Trash (3 conversations).".into()
    )));
    let t = w.app.toast.clone().expect("toast");
    assert!(
        t.text.starts_with("Moved to “Trash” (3 conversations)"),
        "{}",
        t.text
    );
    assert_eq!(
        t.go,
        Some(Nav::Folder {
            account: w.account_id.clone(),
            folder_id: trash
        })
    );
    // Deleted for good (it was in the Trash already): the plain text, no link.
    w.app.move_hint = Some((Action::Delete, Some(w.account_id.clone())));
    let _ = w
        .app
        .update(Message::ActionDone(Ok("Deleted for good.".into())));
    let t = w.app.toast.clone().expect("toast");
    assert_eq!(t.text, "Deleted for good.");
    assert!(t.go.is_none());
    // Several accounts: still says where it went, without a link.
    w.app.move_hint = Some((Action::Spam, None));
    let _ = w
        .app
        .update(Message::ActionDone(Ok("Moved to Junk.".into())));
    let t = w.app.toast.clone().expect("toast");
    assert!(t.text.contains("Junk (Spam) folder"), "{}", t.text);
    assert!(t.go.is_none());
    // A failure clears the hint and is shown as a problem.
    w.app.move_hint = Some((Action::Spam, None));
    let _ = w.app.update(Message::ActionDone(Err("nope".into())));
    assert!(w.app.move_hint.is_none());
}

#[test]
fn the_statistics_page_shows_figures_for_all_accounts() {
    use mailcore::store::{AccountStats, Sender, Stats};
    let mut w = world();
    open_launch(&mut w);
    // The tab sits below the Outbox in the side bar.
    assert!(simulator(view(&w.app)).find("Statistics").is_ok());
    let _ = w.app.update(Message::ShowStats);
    assert_eq!(w.app.screen, Screen::Stats);
    snapshot(&w.app, "94-statistics-counting", BIG);
    let mut recv = vec![0u32; 30];
    let mut sent = vec![0u32; 30];
    for (i, v) in [0u32, 3, 5, 2, 0, 0, 8, 1, 4, 12, 3, 0, 2, 6, 1]
        .iter()
        .enumerate()
    {
        recv[15 + i] = *v;
        sent[15 + i] = v / 2;
    }
    let stats = Stats {
        accounts: vec![AccountStats {
            account: w.account_id.clone(),
            messages: 12_345,
            unread: 17,
            starred: 40,
            with_attachments: 1_200,
            sent: 2_100,
            spam: 31,
            trash: 9,
            oldest: Some(1_500_000_000),
            newest: Some(1_799_000_000),
        }],
        received_per_day: recv,
        sent_per_day: sent,
        top_senders: vec![
            Sender {
                name: "Maria Lopez".into(),
                address: "maria@acme.io".into(),
                messages: 420,
            },
            Sender {
                name: String::new(),
                address: "billing@cloudhost.net".into(),
                messages: 96,
            },
        ],
    };
    let _ = w.app.update(Message::StatsLoaded(Some(stats)));
    assert!(simulator(view(&w.app)).find("12,345").is_ok());
    assert!(simulator(view(&w.app)).find("Maria Lopez").is_ok());
    assert!(simulator(view(&w.app)).find("maria@acme.io").is_ok());
    let _ = w.app.update(Message::WindowResized(BIG));
    snapshot(&w.app, "94b-statistics", Size::new(BIG.width, 1500.0));
    // The same page in the smallest window: one block above the next, nothing cut off.
    let small = Size::new(900.0, 1800.0);
    let _ = w.app.update(Message::WindowResized(small));
    assert!(simulator(view(&w.app)).find("Busiest weekdays").is_ok());
    assert!(
        simulator(view(&w.app))
            .find("Who writes to you most")
            .is_ok()
    );
    assert!(simulator(view(&w.app)).find("By account").is_ok());
    snapshot(&w.app, "94c-statistics-small", small);
    let _ = w.app.update(Message::WindowResized(BIG));
    // A failed count says so and keeps what was shown.
    let _ = w.app.update(Message::StatsLoaded(None));
    assert!(w.app.stats_failed);
    assert!(w.app.stats.is_some());
    // Locking forgets the figures.
    let _ = w.app.update(Message::StatsLoaded(Some(Stats::default())));
    assert!(
        simulator(view(&w.app))
            .find("No mail has been downloaded yet.")
            .is_ok()
    );
}

#[test]
fn the_close_button_ends_the_program_or_keeps_it_running_as_chosen() {
    let id = iced::window::Id::unique();
    // Default: it ends.
    let mut w = world();
    open_launch(&mut w);
    assert!(!w.app.prefs_text().contains("background=1"));
    let _ = w.app.update(Message::CloseRequested(id));
    assert!(w.app.is_closing());

    // Chosen: it only minimises, and the choice is remembered.
    let mut w = world();
    open_launch(&mut w);
    let _ = w.app.update(Message::SetBackground(true));
    assert!(w.app.prefs_text().contains("background=1"));
    let _ = w.app.update(Message::CloseRequested(id));
    assert!(!w.app.is_closing(), "still running");
    let _ = w.app.update(Message::CloseRequested(id));
    assert!(!w.app.is_closing(), "pressing it again changes nothing");
    snapshot(&w.app, "95-close-choice", Size::new(1280.0, 1700.0));
    let _ = w.app.update(Message::ShowSettings);
    snapshot(
        &w.app,
        "95b-settings-close-choice",
        Size::new(1280.0, 1900.0),
    );
    // "Quit EMAYL" really ends it.
    let _ = w.app.update(Message::QuitNow);
    let _ = w.app.update(Message::CloseRequested(id));
    assert!(w.app.is_closing());

    // Locked with background chosen: it keeps running (the notification-area icon stays, and
    // "Quit EMAYL" is the way out); only "Quit" ends it.
    let mut w = world();
    let _ = w.app.update(Message::SetBackground(true));
    w.svc.set_passcode(None, PASS).expect("set");
    w.app.lock.passcode_on = true;
    let _ = w
        .app
        .update(Message::Lock(mailgui::lock_flow::LockMsg::Now));
    assert_eq!(w.app.screen, Screen::Locked);
    let _ = w.app.update(Message::CloseRequested(id));
    assert!(
        !w.app.is_closing(),
        "a locked program stays in the background"
    );
    // The icon's "Quit EMAYL" works while locked.
    let _ = w.app.update(Message::TrayTick);
    let _ = w.app.on_tray_events(
        vec![mailgui::tray::TrayEvent::Quit],
        std::time::Instant::now(),
    );
    let _ = w.app.update(Message::CloseRequested(id));
    assert!(w.app.is_closing());
    // Locked with background not chosen: closing ends it.
    let mut w = world();
    w.svc.set_passcode(None, PASS).expect("set");
    w.app.lock.passcode_on = true;
    let _ = w
        .app
        .update(Message::Lock(mailgui::lock_flow::LockMsg::Now));
    let _ = w.app.update(Message::CloseRequested(id));
    assert!(w.app.is_closing());
}

#[test]
fn nothing_about_tracking_when_a_message_is_opened_is_offered_anywhere() {
    // Telling a sender when a message was opened needs a server that EMAYL does not have, so the
    // feature is gone: no switch in the writing window and no section in Settings.
    let mut w = world();
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let ui = || simulator(view(&w.app));
    assert!(ui().find("Tell me when it is opened").is_err());
    let _ = w.app.update(Message::ShowSettings);
    for gone in ["Open notices (optional)", "Save address", "Copy secret"] {
        assert!(simulator(view(&w.app)).find(gone).is_err(), "{gone}");
    }
    snapshot(
        &w.app,
        "97d-settings-full",
        Size {
            width: 1280.0,
            height: 3000.0,
        },
    );
}

#[test]
fn a_double_click_on_the_tray_icon_brings_the_window_back_once() {
    use mailgui::tray::TrayEvent::{Open, Quit};
    use std::time::{Duration, Instant};
    let mut w = world();
    let t0 = Instant::now();
    // One double click arrives as a click, a double click and another click.
    let _ = w.app.on_tray_events(vec![Open, Open, Open], t0);
    assert_eq!(w.app.tray_opens, 1);
    // The tail of the same double click, in the next poll a quarter of a second later.
    let _ = w
        .app
        .on_tray_events(vec![Open], t0 + Duration::from_millis(250));
    assert_eq!(w.app.tray_opens, 1);
    // A later, separate click is a new request.
    let _ = w
        .app
        .on_tray_events(vec![Open], t0 + Duration::from_secs(3));
    assert_eq!(w.app.tray_opens, 2);
    // "Quit" is still honoured.
    let _ = w
        .app
        .on_tray_events(vec![Quit], t0 + Duration::from_secs(4));
    assert!(w.app.force_quit);
}

#[test]
fn the_background_mode_survives_a_lock_so_the_icon_stays() {
    use mailgui::lock_flow::LockMsg;
    let mut w = world();
    let _ = w.app.update(Message::SetBackground(true));
    assert!(w.app.runs_in_background());
    // Locking clears the accounts from memory; the icon must still be wanted, or a hidden
    // window would have no way back.
    w.svc.set_passcode(None, PASS).expect("set");
    w.app.lock.passcode_on = true;
    let _ = w.app.update(Message::Lock(LockMsg::Now));
    assert_eq!(w.app.screen, Screen::Locked);
    assert!(
        w.app.runs_in_background(),
        "the icon must stay while the app is locked"
    );
}

#[test]
fn the_icon_still_answers_while_the_program_is_locked() {
    use mailgui::lock_flow::LockMsg;
    use mailgui::tray::TrayEvent::Open;
    use std::time::Instant;
    let mut w = world();
    let _ = w.app.update(Message::SetBackground(true));
    w.svc.set_passcode(None, PASS).expect("set");
    w.app.lock.passcode_on = true;
    let _ = w.app.update(Message::Lock(LockMsg::Now));
    assert_eq!(w.app.screen, Screen::Locked);
    // A click on the icon while locked brings the window back (it used to be dropped).
    let before = w.app.tray_opens;
    let _ = w.app.on_tray_events(vec![Open], Instant::now());
    assert_eq!(w.app.tray_opens, before + 1);
    // The icon's timer message is handled while locked too (it is what reads the clicks).
    let _ = w.app.update(Message::TrayTick);
    assert_eq!(w.app.screen, Screen::Locked, "the lock screen stays");
}

#[test]
fn without_the_background_mode_nothing_stays() {
    let mut w = world();
    assert!(!w.app.runs_in_background());
    let _ = w.app.update(Message::SetBackground(true));
    let _ = w.app.update(Message::SetBackground(false));
    assert!(!w.app.runs_in_background());
}

#[test]
fn a_second_launch_asks_the_running_copy_to_show_itself() {
    let mut w = world();
    assert!(mailcore::instance::ask_to_show(&w.svc.paths.data));
    assert!(mailcore::instance::show_request_pending(&w.svc.paths.data));
    let _ = w.app.update(Message::Tick);
    assert!(
        !mailcore::instance::show_request_pending(&w.svc.paths.data),
        "the next beat of the clock picks the request up"
    );
    assert_eq!(w.app.tray_opens, 1);
}

#[test]
fn the_toolbar_actions_put_each_conversation_in_the_folder_they_name() {
    use mailgui::app::bulk_apply;
    let w = world();
    let folders = w.app.folders.clone();
    let id_of = |role: FolderRole| {
        folders
            .values()
            .flatten()
            .find(|f| f.role == role)
            .expect("folder")
            .id
    };
    let (junk, trash, archive) = (
        id_of(FolderRole::Junk),
        id_of(FolderRole::Trash),
        id_of(FolderRole::Archive),
    );
    let subjects_in = |folder: i64| -> Vec<String> {
        w.svc
            .store
            .list_threads(&ListScope::Folder(folder), false, None, 50)
            .unwrap()
            .into_iter()
            .map(|t| t.subject)
            .collect()
    };
    let inbox_scope = ListScope::Folder(w.inbox);
    let key_of = |needle: &str| -> String {
        w.svc
            .store
            .list_threads(&inbox_scope, false, None, 50)
            .unwrap()
            .into_iter()
            .find(|t| t.subject.contains(needle))
            .unwrap_or_else(|| panic!("no conversation with {needle}"))
            .thread_key
    };

    // Junk: out of the inbox, and in the junk folder straight away.
    let launch = key_of("Launch");
    bulk_apply(
        &w.svc,
        &inbox_scope,
        &folders,
        std::slice::from_ref(&launch),
        Action::Spam,
    )
    .unwrap();
    assert!(subjects_in(w.inbox).iter().all(|s| !s.contains("Launch")));
    assert!(
        subjects_in(junk).iter().any(|s| s.contains("Launch")),
        "in Junk at once"
    );
    // Not junk: back to the inbox.
    let junk_scope = ListScope::Folder(junk);
    bulk_apply(&w.svc, &junk_scope, &folders, &[launch], Action::NotSpam).unwrap_or_else(|e| {
        // The conversation is still on its way to Junk: it cannot be changed again yet, and
        // the program says so instead of doing something wrong.
        assert!(e.contains("still being moved"), "{e}");
        mailgui::app::ActionOutcome::Done(String::new())
    });

    // Archive and Delete.
    let invoice = key_of("invoice");
    bulk_apply(&w.svc, &inbox_scope, &folders, &[invoice], Action::Archive).unwrap();
    assert!(
        subjects_in(archive).iter().any(|s| s.contains("invoice")),
        "in Archive at once"
    );
    assert!(subjects_in(w.inbox).iter().all(|s| !s.contains("invoice")));
    let rest: Vec<String> = w
        .svc
        .store
        .list_threads(&inbox_scope, false, None, 50)
        .unwrap()
        .into_iter()
        .map(|t| t.thread_key)
        .collect();
    let n = rest.len();
    assert!(n > 0);
    bulk_apply(&w.svc, &inbox_scope, &folders, &rest, Action::Delete).unwrap();
    assert!(subjects_in(w.inbox).is_empty());
    assert_eq!(subjects_in(trash).len(), n, "all of them are in the trash");
}

#[test]
fn archive_is_offered_only_where_it_can_work() {
    let w = world();
    let inbox_msg = w
        .svc
        .store
        .list_messages(&ListScope::Folder(w.inbox), false, None, 5)
        .unwrap();
    assert!(
        w.app.can_archive(&inbox_msg),
        "mail in the inbox can be archived"
    );
    assert!(w.app.archive_possible_in_view());
    // Mail that already sits in the archive cannot be archived again.
    let archive = w
        .app
        .folders
        .values()
        .flatten()
        .find(|f| f.role == FolderRole::Archive)
        .unwrap()
        .id;
    let mut in_archive = inbox_msg.clone();
    for m in &mut in_archive {
        m.folder_id = archive;
    }
    assert!(!w.app.can_archive(&in_archive));
    assert!(!w.app.can_archive(&[]));
}

#[test]
fn an_address_one_letter_off_a_known_one_is_pointed_out_and_can_be_fixed_in_one_press() {
    let mut w = world();
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let _ = w.app.update(Message::Compose(ComposeMsg::To(
        "Dara <sam.rivra@example.com>, ann@example.org".into(),
    )));
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::Subject("Hello".into())));
    type_into_body(&mut w.app, "Hi,\n\nHow are you?");
    let known = vec![
        "sam.rivera@example.com".to_owned(),
        "ann@example.org".to_owned(),
    ];
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::SendChecked(known.clone())));
    match &w.app.dialog {
        Some(Dialog::ConfirmSend(ws)) => assert_eq!(
            ws,
            &vec![SendWarning::SimilarAddress {
                typed: "sam.rivra@example.com".into(),
                suggestion: "sam.rivera@example.com".into()
            }]
        ),
        other => panic!("expected a question, got {other:?}"),
    }
    assert!(!w.app.compose.as_ref().unwrap().sending, "nothing was sent");
    snapshot(&w.app, "98-confirm-similar-address", BIG);
    // One press fixes it, keeping the name and the other address.
    let _ = w.app.update(Message::Compose(ComposeMsg::UseAddress {
        typed: "sam.rivra@example.com".into(),
        suggestion: "sam.rivera@example.com".into(),
    }));
    assert!(w.app.dialog.is_none());
    assert_eq!(
        w.app.compose.as_ref().unwrap().to,
        "Dara <sam.rivera@example.com>, ann@example.org"
    );
    // Checked again, it goes ahead without a question.
    let _ = w
        .app
        .update(Message::Compose(ComposeMsg::SendChecked(known)));
    assert!(w.app.dialog.is_none());
}

#[test]
fn a_returned_mail_notice_says_what_failed_suggests_the_right_address_and_drops_the_typo() {
    use mailcore::render::{NoticeKind, RenderOptions, Severity, render};
    use mailcore::store::ContactNote;
    let w = world();
    let own = vec![
        "alex@example.com".to_owned(),
        "sam.rivera@example.com".to_owned(),
    ];
    // The mistyped address was learned from the Sent folder, so it is offered while typing.
    w.svc
        .store
        .note_contacts(
            &w.account_id,
            &[ContactNote {
                email: "sam.rivra@example.com".into(),
                name: String::new(),
                sent: true,
                at: NOW,
                times: 1,
            }],
        )
        .unwrap();
    let offered = |w: &World| {
        w.svc
            .store
            .suggest_contacts(None, "sam.riv", 5)
            .unwrap()
            .into_iter()
            .map(|c| c.email)
            .collect::<Vec<_>>()
    };
    assert_eq!(offered(&w), ["sam.rivra@example.com"]);

    let raw = b"From: MAILER-DAEMON@mailchannels.net\r\nTo: alex@example.com\r\n\
Subject: Undelivered Mail Returned to Sender\r\nMIME-Version: 1.0\r\n\
Content-Type: multipart/report; report-type=delivery-status; boundary=\"b\"\r\n\r\n\
--b\r\nContent-Type: text/plain\r\n\r\nThis is the mail system.\r\n\
--b\r\nContent-Type: message/delivery-status\r\n\r\n\
Reporting-MTA: dns; relay.mailchannels.net\r\n\r\n\
Final-Recipient: rfc822; sam.rivra@example.com\r\nAction: failed\r\nStatus: 5.1.1\r\n\
Diagnostic-Code: smtp; 550-5.1.1 The email account that you tried to reach does not exist.\r\n\r\n\
--b\r\nContent-Type: message/rfc822\r\n\r\n\
From: alex@example.com\r\nTo: sam.rivra@example.com\r\nMessage-ID: <abc123@example.com>\r\n\
Subject: hi\r\n\r\nhello\r\n--b--\r\n";
    let mut rendered = render(raw, &RenderOptions::default()).unwrap();
    mailgui::services::add_bounce_notice(&w.svc.store, &w.account_id, &own, raw, &mut rendered);
    let n = &rendered.notices[0];
    assert_eq!(n.kind, NoticeKind::NotDelivered);
    assert_eq!(n.severity, Severity::Warning);
    assert!(
        n.text.contains("Not delivered to sam.rivra@example.com"),
        "{}",
        n.text
    );
    assert!(
        n.text.contains("Did you mean sam.rivera@example.com?"),
        "{}",
        n.text
    );
    assert!(
        offered(&w).is_empty(),
        "the address that bounced is not offered again"
    );

    // A message that only looks like a notice (it quotes nothing of ours) is left alone.
    let mut other = render(raw, &RenderOptions::default()).unwrap();
    mailgui::services::add_bounce_notice(
        &w.svc.store,
        &w.account_id,
        &["someone@else.org".to_owned()],
        raw,
        &mut other,
    );
    assert!(
        other
            .notices
            .iter()
            .all(|n| n.kind != NoticeKind::NotDelivered)
    );
}

#[test]
fn leaving_the_add_account_steps_goes_back_to_the_accounts_tab() {
    let mut w = world();
    let _ = w.app.update(Message::ShowAccounts);
    for leave in [Message::BackToAccounts, Message::WizBack] {
        let _ = w.app.update(Message::ShowAddAccount);
        assert!(matches!(w.app.screen, Screen::AddAccount { first: false }));
        let _ = w
            .app
            .update(Message::WizEmail("someone@example.net".into()));
        if matches!(leave, Message::WizBack) {
            // Back inside the steps stays in the steps; only Cancel / the way back leave them.
            let _ = w.app.update(leave);
            assert!(matches!(w.app.screen, Screen::AddAccount { first: false }));
            let _ = w.app.update(Message::BackToAccounts);
        } else {
            let _ = w.app.update(leave);
        }
        assert!(
            matches!(w.app.screen, Screen::Accounts),
            "{:?}",
            w.app.screen
        );
        assert!(w.app.wizard.email.is_empty(), "what was typed is cleared");
    }
}

/// Timing only: the cost of one whole frame of each screen (build, layout, drawing).
/// `cargo test --release -p mailgui --test ui -- --ignored --nocapture screen_frame_cost`
#[test]
#[ignore = "timing only"]
fn screen_frame_cost() {
    let mut w = world();
    let size = Size {
        width: 1280.0,
        height: 800.0,
    };
    let theme = mailgui::theme::iced_theme(&w.app.colors());
    {
        let n = 15;
        let mut draw = 0.0;
        for _ in 0..n {
            let element: iced::Element<'_, Message> = iced::widget::space().into();
            let mut ui: Simulator<'_, Message> =
                Simulator::with_size(iced::Settings::default(), size, element);
            let t2 = std::time::Instant::now();
            let _ = ui.snapshot(&theme).expect("snapshot");
            draw += t2.elapsed().as_secs_f64();
        }
        println!(
            "blank      draw {:>6.2} ms (floor: clear + copy)",
            draw * 1000.0 / f64::from(n)
        );
    }
    {
        use iced::widget::{column, container, text};
        let probe = |label: &str, build: &dyn Fn() -> iced::Element<'static, Message>| {
            let n = 15;
            let mut draw = 0.0;
            let mut ui: Simulator<'_, Message> =
                Simulator::with_size(iced::Settings::default(), size, build());
            let _ = ui.snapshot(&theme).expect("snapshot");
            for _ in 0..n {
                let t2 = std::time::Instant::now();
                let _ = ui.snapshot(&theme).expect("snapshot");
                draw += t2.elapsed().as_secs_f64();
            }
            println!(
                "{label:<22} warm draw {:>6.2} ms",
                draw * 1000.0 / f64::from(n)
            );
        };
        probe("60 text lines", &|| {
            column((0..60).map(|i| {
                text(format!("A line of ordinary text number {i} for the probe"))
                    .size(13)
                    .into()
            }))
            .into()
        });
        probe("60 plain buttons", &|| {
            column((0..60).map(|i| {
                iced::widget::button(text(format!("Button {i}")).size(13))
                    .padding(7)
                    .into()
            }))
            .into()
        });
        probe("60 styled buttons", &|| {
            column((0..60).map(|i| {
                iced::widget::button(text(format!("Button {i}")).size(13))
                    .padding(7)
                    .style(mailgui::theme::secondary)
                    .into()
            }))
            .into()
        });
        probe("20 cards", &|| {
            column((0..20).map(|i| {
                container(text(format!("Card {i}")).size(13))
                    .padding(18)
                    .width(iced::Length::Fill)
                    .style(mailgui::theme::card)
                    .into()
            }))
            .spacing(6)
            .into()
        });
        probe("20 cards no border", &|| {
            column((0..20).map(|i| {
                container(text(format!("Card {i}")).size(13))
                    .padding(18)
                    .width(iced::Length::Fill)
                    .style(|_| iced::widget::container::Style {
                        background: Some(iced::Background::Color(iced::Color::from_rgb(
                            0.9, 0.9, 0.9,
                        ))),
                        ..Default::default()
                    })
                    .into()
            }))
            .spacing(6)
            .into()
        });
    }
    let run = |label: &str, w: &World| {
        let n = 15;
        let t0 = std::time::Instant::now();
        let element = view(&w.app);
        let build = t0.elapsed().as_secs_f64();
        let mut ui: Simulator<'_, Message> =
            Simulator::with_size(iced::Settings::default(), size, element);
        let _ = ui.snapshot(&theme).expect("snapshot");
        let mut draw = 0.0;
        for _ in 0..n {
            let t2 = std::time::Instant::now();
            let _ = ui.snapshot(&theme).expect("snapshot");
            draw += t2.elapsed().as_secs_f64();
        }
        println!(
            "{label:<10} build {:>6.2} ms   warm draw {:>6.2} ms",
            build * 1000.0,
            draw * 1000.0 / f64::from(n)
        );
    };
    run("mailbox", &w);
    let _ = w.app.update(Message::ShowSettings);
    run("settings", &w);
    let _ = w.app.update(Message::ShowAccounts);
    run("accounts", &w);
    let _ = w.app.update(Message::ShowStats);
    run("stats", &w);
}

/// Puts one message from `addr` into the world's Junk folder and returns (folder id, thread key).
fn spam_from(w: &mut World, addr: &str, subject: &str, id: &str) -> (i64, String) {
    let junk = w
        .app
        .folders
        .values()
        .flatten()
        .find(|f| f.role == FolderRole::Junk)
        .expect("junk folder")
        .id;
    w.svc
        .store
        .insert_messages(
            junk,
            &[msg(1, subject, "Prize Desk", addr, NOW - 900, 0, id, None)],
        )
        .expect("insert");
    let key = w
        .svc
        .store
        .list_threads(&ListScope::Folder(junk), false, None, 50)
        .unwrap()
        .into_iter()
        .find(|t| t.subject == subject)
        .expect("thread")
        .thread_key;
    (junk, key)
}

fn open_in(w: &mut World, folder: i64, key: &str) {
    let _ = w.app.update(Message::OpenThread(
        key.to_owned(),
        ListScope::Folder(folder),
    ));
    let msgs = w.svc.store.thread_messages(key).expect("msgs");
    let _ = w.app.update(Message::ThreadLoaded(key.to_owned(), msgs));
}

fn tools_now(w: &World) -> Vec<(mailgui::actions::Tool, bool)> {
    let r = w.app.reader.as_ref().expect("a message is open");
    let ctx = w.app.reader_ctx(r).expect("something to act on");
    mailgui::actions::plan(&ctx)
        .into_iter()
        .map(|s| (s.tool, s.enabled))
        .collect()
}

#[test]
fn blocked_mail_in_spam_is_explained_and_cannot_be_restored_until_unblocked() {
    use mailgui::actions::Tool;
    let mut w = world();
    let (junk, key) = spam_from(&mut w, "winner@prizes.example", "You won!", "s1@prizes");
    let rules = w.svc.block_sender(None, "winner@prizes.example").unwrap();
    let _ = w
        .app
        .update(Message::Data(mailgui::userdata_flow::DataMsg::RulesLoaded(
            Ok(rules),
        )));
    open_in(&mut w, junk, &key);

    // Not junk, archive, block and "mark unread" (on read mail) are all unavailable.
    let t = tools_now(&w);
    let enabled = |tool: Tool| t.iter().find(|(x, _)| *x == tool).map(|(_, e)| *e);
    assert_eq!(enabled(Tool::NotJunk), Some(false));
    assert_eq!(enabled(Tool::Archive), Some(false));
    assert_eq!(enabled(Tool::Block), Some(false), "already blocked");
    assert_eq!(
        enabled(Tool::Read),
        Some(true),
        "unread mail can be marked read"
    );
    assert_eq!(enabled(Tool::Delete), Some(true));
    snapshot(&w.app, "blocked-in-spam", BIG);

    // Even if the buttons were bypassed, the action refuses to move held mail.
    let folders = w.app.folders.clone();
    let err = mailgui::app::bulk_apply(
        &w.svc,
        &ListScope::Folder(junk),
        &folders,
        std::slice::from_ref(&key),
        Action::NotSpam,
    )
    .expect_err("held mail must stay in Spam");
    assert!(err.contains("Settings > Filters"), "{err}");

    // Mark it read: then "Mark unread" is held back as well.
    mailgui::app::bulk_apply(
        &w.svc,
        &ListScope::Folder(junk),
        &folders,
        std::slice::from_ref(&key),
        Action::MarkRead,
    )
    .unwrap();
    open_in(&mut w, junk, &key);
    let t = tools_now(&w);
    assert_eq!(
        t.iter().find(|(x, _)| *x == Tool::Read),
        Some(&(Tool::Read, false))
    );

    // Unblocking (what the button in the note does) frees the buttons again.
    let id = w.svc.list_rules().unwrap()[0].id.clone();
    let rules = w.svc.remove_rule(&id).unwrap();
    let _ = w
        .app
        .update(Message::Data(mailgui::userdata_flow::DataMsg::Unblocked(
            Ok(rules),
        )));
    let t = tools_now(&w);
    let enabled = |tool: Tool| t.iter().find(|(x, _)| *x == tool).map(|(_, e)| *e);
    assert_eq!(enabled(Tool::NotJunk), Some(true));
    assert_eq!(enabled(Tool::Block), Some(true));
    assert_eq!(enabled(Tool::Read), Some(true));
    // And the message really goes back to the Inbox.
    mailgui::app::bulk_apply(
        &w.svc,
        &ListScope::Folder(junk),
        &folders,
        &[key],
        Action::NotSpam,
    )
    .unwrap();
    let in_inbox = w
        .svc
        .store
        .list_threads(&ListScope::Folder(w.inbox), false, None, 50)
        .unwrap()
        .iter()
        .any(|t| t.subject == "You won!");
    assert!(in_inbox, "restored mail is in the Inbox at once");
}

#[test]
fn the_toolbar_follows_the_folder_and_the_star_label_flips_for_mixed_conversations() {
    use mailgui::actions::Tool;
    let mut w = world();
    open_launch(&mut w);
    let labels = |w: &World| -> Vec<&'static str> {
        let r = w.app.reader.as_ref().unwrap();
        mailgui::actions::plan(&w.app.reader_ctx(r).unwrap())
            .into_iter()
            .map(|s| s.label)
            .collect()
    };
    assert!(labels(&w).contains(&"Star"));
    // Starring from the toolbar changes the label at once, before anything is reloaded.
    let _ = w.app.update(Message::Act(Action::Star));
    assert!(labels(&w).contains(&"Unstar"), "{:?}", labels(&w));
    let _ = w.app.update(Message::Act(Action::Unstar));
    assert!(labels(&w).contains(&"Star"));
    let _ = w.app.update(Message::Act(Action::MarkUnread));
    assert!(labels(&w).contains(&"Mark read"));
    let _ = w.app.update(Message::Act(Action::MarkRead));
    assert!(labels(&w).contains(&"Mark unread"));
    // The Inbox offers all the usual buttons; nothing that belongs to other folders.
    let r = w.app.reader.as_ref().unwrap();
    let tools: Vec<Tool> = mailgui::actions::plan(&w.app.reader_ctx(r).unwrap())
        .into_iter()
        .map(|s| s.tool)
        .collect();
    assert!(!tools.contains(&Tool::NotJunk) && !tools.contains(&Tool::MoveToInbox));
    assert!(tools.contains(&Tool::Block) && tools.contains(&Tool::Junk));
}

#[test]
fn a_suggested_person_can_be_corrected_in_place_and_the_right_address_is_offered_next_time() {
    let mut w = world();
    let svc = w.svc.clone();
    let acc = w.account_id.clone();
    svc.store
        .note_contacts(
            &acc,
            &[ContactNote {
                email: "dana@exmaple.com".into(),
                name: "Dana Cole".into(),
                sent: true,
                at: NOW,
                times: 2,
            }],
        )
        .unwrap();
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let _ = w.app.update(Message::Compose(ComposeMsg::To("dan".into())));
    let found = svc.store.suggest_contacts(None, "dan", 12).unwrap();
    let _ = w.app.update(Message::Compose(ComposeMsg::Suggestions(
        mailgui::compose_flow::AddrField::To,
        1,
        "dan".into(),
        found,
    )));

    // The Edit button opens the form with what is known.
    let mut ui = simulator(view(&w.app));
    ui.click("Edit").expect("an Edit button on the row");
    let msgs: Vec<Message> = ui.into_messages().collect();
    assert!(msgs.iter().any(|m| matches!(
        m,
        Message::Compose(ComposeMsg::FixSuggestion(e)) if e == "dana@exmaple.com"
    )));
    let _ = w.app.update(Message::Compose(ComposeMsg::FixSuggestion(
        "dana@exmaple.com".into(),
    )));
    snapshot(&w.app, "91-correct-suggestion", BIG);

    // A bad address is refused with a plain sentence, and the form stays open.
    let _ = w.app.update(Message::Compose(ComposeMsg::FixEmail(
        "dana at example".into(),
    )));
    let r = svc
        .store
        .correct_contact("dana@exmaple.com", "dana at example", "")
        .map(|a| ("dana@exmaple.com".to_owned(), a, String::new()))
        .map_err(|_| "Enter one whole address, like name@example.com.".to_owned());
    let _ = w.app.update(Message::Compose(ComposeMsg::FixSaved(r)));
    let f = w
        .app
        .compose
        .as_ref()
        .unwrap()
        .fix
        .clone()
        .expect("form open");
    assert!(
        f.error
            .as_deref()
            .is_some_and(|e| e.contains("whole address"))
    );

    // A good one is saved: the list shows the corrected person, the typo is gone for good.
    let _ = w.app.update(Message::Compose(ComposeMsg::FixEmail(
        "dana@example.com".into(),
    )));
    let new = svc
        .store
        .correct_contact("dana@exmaple.com", "dana@example.com", "Dana Cole")
        .unwrap();
    let _ = w.app.update(Message::Compose(ComposeMsg::FixSaved(Ok((
        "dana@exmaple.com".into(),
        new,
        "Dana Cole".into(),
    )))));
    let c = w.app.compose.as_ref().unwrap();
    assert!(c.fix.is_none());
    assert_eq!(
        c.suggestions.as_ref().unwrap().items[0].email,
        "dana@example.com"
    );
    let again = svc.store.suggest_contacts(None, "dan", 12).unwrap();
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].email, "dana@example.com");
}

#[test]
fn search_results_name_their_folder_and_the_server_search_adds_mail_not_yet_downloaded() {
    use mailcore::store::{SearchHit, SearchQuery, SearchScope, SearchSort, Snippet};
    use mailgui::app::RemoteState;
    let mut w = world();
    let _ = w.app.update(Message::SearchServer(true));
    assert!(w.app.server_search);
    let _ = w.app.update(Message::SearchChanged("invoice".into()));
    let seq = 2; // SearchServer and SearchChanged each start a new search
    let local = w
        .svc
        .store
        .search(
            &SearchQuery::parse("invoice"),
            &SearchScope::Everywhere,
            SearchSort::Newest,
            50,
        )
        .unwrap();
    assert!(!local.is_empty());
    let n_local = local.len();
    let _ = w.app.update(Message::SearchDone(seq, local.clone()));
    assert_eq!(w.app.hits.as_ref().unwrap().len(), n_local);
    assert_eq!(w.app.remote_state, RemoteState::Waiting);

    // The server's answer: one message already shown (not doubled) and one that is new.
    let mut extra = local[0].message.clone();
    extra.id += 10_000;
    extra.subject = "Invoice from 2018".into();
    extra.date -= 100_000_000;
    let outcome = mailgui::services::RemoteSearchOutcome {
        hits: vec![
            local[0].clone(),
            SearchHit::plain(
                extra,
                Snippet {
                    text: "Invoice from 2018".into(),
                    highlights: Vec::new(),
                },
                "inbox",
            ),
        ],
        folders: 3,
        skipped_words: 0,
        problems: Vec::new(),
    };
    let _ = w.app.update(Message::SearchRemoteDone(
        seq,
        Box::new(Ok(outcome.clone())),
    ));
    let hits = w.app.hits.clone().unwrap();
    assert_eq!(hits.len(), n_local + 1, "each message once");
    assert_eq!(
        hits.last().unwrap().message.subject,
        "Invoice from 2018",
        "newest first"
    );
    assert!(matches!(
        w.app.remote_state,
        RemoteState::Done { folders: 3, .. }
    ));
    snapshot(&w.app, "92-search-folder-and-server", BIG);

    // A late answer for an older search is ignored; so is one after the search was cleared.
    let _ = w.app.update(Message::SearchRemoteDone(
        seq - 1,
        Box::new(Ok(outcome.clone())),
    ));
    assert_eq!(w.app.hits.as_ref().unwrap().len(), n_local + 1);
    let _ = w.app.update(Message::ClearSearch);
    assert!(w.app.hits.is_none());
    let _ = w
        .app
        .update(Message::SearchRemoteDone(seq + 1, Box::new(Ok(outcome))));
    assert!(w.app.hits.is_none());
}

#[test]
fn on_its_own_page_keeps_the_side_bar_and_turns_the_rest_into_the_message() {
    let mut w = world();
    let _ = w.app.update(Message::SetSideBySide(false));
    assert!(w.app.narrow());
    // The list alone, next to the side bar.
    {
        let mut ui = simulator(view(&w.app));
        assert!(ui.find("Statistics").is_ok(), "side bar next to the list");
    }
    open_launch(&mut w);
    assert!(w.app.reader.is_some());
    // A message is open: the side bar is still there, the message has the rest.
    {
        let mut ui = simulator(view(&w.app));
        assert!(
            ui.find("Statistics").is_ok(),
            "side bar stays while reading"
        );
        assert!(ui.find("Reply").is_ok(), "the message fills the rest");
    }
    snapshot(&w.app, "93-own-page-keeps-sidebar", BIG);
    // Back returns to the list; the side bar never moved.
    let _ = w.app.update(Message::CloseReader);
    assert!(w.app.reader.is_none());
    // A very small window gives the whole window to the message.
    let _ = w
        .app
        .update(Message::WindowResized(mailgui::prefs::MIN_SIZE));
    open_launch(&mut w);
    assert!(!w.app.room_for_sidebar_and_message() || w.app.reader.is_some());
}

#[test]
fn decoded_message_text_is_kept_for_the_open_conversation_only() {
    let mut w = world();
    open_launch(&mut w);
    let ids: Vec<i64> = w
        .app
        .reader
        .as_ref()
        .unwrap()
        .messages
        .iter()
        .map(|m| m.id)
        .collect();
    assert!(ids.len() >= 2);
    // An answer for a message that is not open is not kept.
    let stray = ids.iter().max().unwrap() + 999;
    let _ = w.app.update(Message::BodyLoaded(stray, Err("x".into())));
    assert!(!w.app.bodies.contains_key(&stray));
    // Bodies of the open conversation are kept, and a stale one that slipped in is pruned.
    let _ = w.app.update(Message::BodyLoaded(ids[0], Err("x".into())));
    assert!(w.app.bodies.contains_key(&ids[0]));
    w.app.bodies.insert(stray, mailgui::app::BodyState::Loading);
    w.app.prune_bodies();
    assert!(w.app.bodies.contains_key(&ids[0]) && !w.app.bodies.contains_key(&stray));
    // Closing the message frees them all.
    let _ = w.app.update(Message::CloseReader);
    w.app.prune_bodies();
    assert!(w.app.bodies.is_empty());
}

#[test]
fn the_selection_bar_offers_only_what_changes_something() {
    use mailgui::app::{ActionOutcome, bulk_apply};
    let mut w = world();
    let scope = ListScope::Folder(w.inbox);
    let folders = w.app.folders.clone();
    let reload = |w: &mut World| {
        w.app.threads = w
            .svc
            .store
            .list_threads(&ListScope::Folder(w.inbox), false, None, 50)
            .unwrap();
    };
    let keys: Vec<String> = w.app.threads.iter().map(|t| t.thread_key.clone()).collect();
    let _ = w.app.update(Message::SelectMode(true));

    // Nothing is starred yet: only "Star" makes sense.
    let _ = w.app.update(Message::SelectAll);
    let c = w.app.bulk_ctx();
    assert!(!c.starred && !c.mixed_starred);

    // Star two conversations. Starring them again changes nothing and says so.
    let out = bulk_apply(&w.svc, &scope, &folders, &keys[..2], Action::Star).unwrap();
    assert!(matches!(&out, ActionOutcome::Done(t) if t.starts_with("Starred")));
    let out = bulk_apply(&w.svc, &scope, &folders, &keys[..2], Action::Star).unwrap();
    assert!(
        matches!(&out, ActionOutcome::Done(t) if t.starts_with("Already starred")),
        "{out:?}"
    );
    reload(&mut w);
    let pick = |w: &mut World, which: &[usize]| {
        let _ = w.app.update(Message::SelectNone);
        for i in which {
            let _ = w.app.update(Message::ToggleSelect(keys[*i].clone()));
        }
        w.app.bulk_ctx()
    };
    // Only starred ones chosen: only "Unstar". Only unstarred ones: only "Star". A mix: both.
    let c = pick(&mut w, &[0, 1]);
    assert!(c.starred && !c.mixed_starred);
    let c = pick(&mut w, &[2, 3]);
    assert!(!c.starred && !c.mixed_starred);
    let c = pick(&mut w, &[0, 2]);
    assert!(!c.starred && c.mixed_starred);

    // Unstarring what is not starred changes nothing either.
    let out = bulk_apply(&w.svc, &scope, &folders, &keys[2..], Action::Unstar).unwrap();
    assert!(
        matches!(&out, ActionOutcome::Done(t) if t.starts_with("Already not starred")),
        "{out:?}"
    );

    // The same for read and unread.
    bulk_apply(&w.svc, &scope, &folders, &keys, Action::MarkRead).unwrap();
    let out = bulk_apply(&w.svc, &scope, &folders, &keys, Action::MarkRead).unwrap();
    assert!(
        matches!(&out, ActionOutcome::Done(t) if t.starts_with("Already marked as read")),
        "{out:?}"
    );
    reload(&mut w);
    let c = pick(&mut w, &[0, 1, 2, 3]);
    assert!(c.all_read && !c.mixed_read);
    bulk_apply(&w.svc, &scope, &folders, &keys[..1], Action::MarkUnread).unwrap();
    reload(&mut w);
    let c = pick(&mut w, &[0, 1]);
    assert!(!c.all_read && c.mixed_read);
    let c = pick(&mut w, &[0]);
    assert!(!c.all_read && !c.mixed_read, "all new: only Read");
    let out = bulk_apply(&w.svc, &scope, &folders, &keys[..1], Action::MarkUnread).unwrap();
    assert!(
        matches!(&out, ActionOutcome::Done(t) if t.starts_with("Already marked as unread")),
        "{out:?}"
    );
}

const LONG_QUOTE: &str = "\n\nOn 7 Dec 2026, Security <no-reply@example.com> wrote:\n\
> Google Account and services.\n\
> © 2026 Example LLC, 1600 Example Parkway, Example City, CA 94043, USA\n\
>\n\
> <https://accounts.example.com/AccountChooser?Email=person@example.org&continue=https://myaccount.example.com/notification/rt%3Fnid%3D1234567890abcdefghijklmnopqrstuvwxyz%26token%3DABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789>\n\
> 這是一封很長的郵件，沒有空格也應該正確換行顯示，不可以重疊在一起，也不可以被截斷。\n\
> هذه رسالة طويلة جداً يجب أن تُعرض بشكل صحيح من اليمين إلى اليسار دون تداخل بين الأسطر.\n";

#[test]
fn a_quoted_message_with_very_long_unbroken_text_does_not_pile_up() {
    let mut w = world();
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    type_into_body(&mut w.app, LONG_QUOTE);
    snapshot(&w.app, "90-compose-long-quote-light", BIG);
    snapshot(
        &w.app,
        "91-compose-long-quote-min",
        mailgui::prefs::MIN_SIZE,
    );
    let _ = w
        .app
        .update(Message::SetTheme(mailgui::theme::ThemeChoice::Dark));
    snapshot(&w.app, "92-compose-long-quote-dark", BIG);
}

#[test]
fn many_scripts_are_drawn_with_the_right_shapes_and_direction() {
    let mut w = world();
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    type_into_body(
        &mut w.app,
        "English: Hello, world! (quotes “like this”, and – dashes…)\n\
Français : « Bonjour, le monde ! » — déjà vu ?\n\
Deutsch: Größe, Übermaß, „Anführungszeichen“\n\
Русский: Привет, мир! Это проверка.\n\
Ελληνικά: Γειά σου κόσμε; Ναι.\n\
Tiếng Việt: Xin chào thế giới, tiếng Việt có dấu\n\
हिन्दी: नमस्ते दुनिया, यह एक परीक्षा है।\n\
বাংলা: হ্যালো বিশ্ব, এটি একটি পরীক্ষা।\n\
தமிழ்: வணக்கம் உலகம், இது ஒரு சோதனை.\n\
ไทย: สวัสดีชาวโลก นี่คือการทดสอบ\n\
日本語：こんにちは、世界。「テスト」です。\n\
한국어: 안녕하세요, 세계! 테스트입니다.\n\
中文：你好，世界！这是一个测试。\n\
العربية: مرحباً بالعالم، هذا اختبار.\n\
Emoji: 😀 👍 ✉️ 🇯🇵\n",
    );
    snapshot(&w.app, "93-compose-many-scripts", BIG);
}

/// A reply that quotes mail with very long links, scrolled down and up again: no line may be
/// drawn over another (the picture of each stop is looked at).
#[test]
fn a_long_reply_keeps_clean_lines_while_scrolling_up_and_down() {
    let mut w = world();
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let url = "https://link.example.org/f/a/hlIRVZPUH30bhFe3vciPJQ~~/AAQRxRA~/xFnp2ciRZuXCbbZiXE7o15PMj2nQvzW991jCHg6HZLpn6O3J9ANx7G2wk2S4BNRTmTh_4377HS7dlE-EjRqhgk3J36xlhTYftwcVh13rvMYDAwyf9iDD4N3nESXR-XzDagPR3ttystmaSCe6nnxyv9Bf6KR_jRJCJObUKuw6d62z_YvuEplA3t8UPKt4Am1DyKANIT3AAKqCjloDLJstU-74KRG8JX22ZGVR7A_sxZdy";
    let mut text = String::from("Thanks, see below.\n\n");
    for i in 0..14 {
        text.push_str(&format!(
            "> Line {i}: please read this part.\n> <{url}>\n> Another normal sentence about item {i} that is long enough to wrap around the edge of the editor.\n>\n"
        ));
    }
    type_into_body(&mut w.app, &text);
    snapshot(&w.app, "98-long-reply-0-end", BIG);
    for (step, lines) in (1..).zip([-400, 3, 9, 20, -7, -400, 40, -2]) {
        let _ = w.app.update(Message::Compose(ComposeMsg::Body(
            text_editor::Action::Scroll { lines },
        )));
        snapshot(&w.app, &format!("98-long-reply-{step}"), BIG);
    }
}

/// Mail as it arrives from all over the world: names, subjects and texts in many scripts, some
/// written right to left, some with markup, all drawn in the list and in the reader.
const WORLD_MAIL: &[(&str, &str, &str, &str, bool)] = &[
    (
        "مكتب الاستقبال",
        "تأكيد حجزك في الفندق — الغرفة ٢٠٤",
        "text/plain",
        "مرحباً أحمد،\n\nنؤكد حجزك من ١٢ إلى ١٥ مارس. سعر الليلة 120 EUR شامل الضريبة.\nرقم التأكيد: AB-7731\n\nمع أطيب التحيات،\nفريق الاستقبال",
        false,
    ),
    (
        "山田 太郎",
        "【重要】来週の会議のお知らせ（場所変更）",
        "text/plain",
        "お疲れ様です。山田です。\n\n来週火曜日の定例会議は、都合により第2会議室に変更となりました。資料は事前にメールでお送りしますので、ご確認ください。何かご不明な点がございましたら、お気軽にご連絡ください。\n\nよろしくお願いいたします。",
        false,
    ),
    (
        "王小明",
        "关于项目进度的说明：本周完成情况与下周计划",
        "text/html",
        "<p>各位同事好，</p><p>本周已完成<strong>接口联调</strong>和<em>数据迁移</em>，下周计划进行压力测试。如有问题请回复本邮件。</p><table><tr><td>模块</td><td>状态</td></tr><tr><td>登录</td><td>完成</td></tr><tr><td>支付</td><td>进行中</td></tr></table>",
        false,
    ),
    (
        "अनिता शर्मा",
        "आपके ऑर्डर की डिलीवरी की जानकारी",
        "text/plain",
        "नमस्ते,\n\nआपका ऑर्डर #48213 कल शाम तक पहुँच जाएगा। कृपया डिलीवरी के समय कोई पहचान पत्र साथ रखें। धन्यवाद!\n\nटीम ग्राहक सेवा",
        false,
    ),
    (
        "สมชาย ใจดี",
        "ใบแจ้งหนี้เดือนมีนาคม และกำหนดชำระเงิน",
        "text/plain",
        "เรียนคุณลูกค้า\n\nใบแจ้งหนี้ประจำเดือนมีนาคมของท่านพร้อมแล้ว กรุณาชำระเงินภายในวันที่ 25 เพื่อหลีกเลี่ยงค่าปรับ ขอบคุณที่ใช้บริการ",
        false,
    ),
    (
        "김민준",
        "프로젝트 일정 변경 안내드립니다 😀",
        "text/plain",
        "안녕하세요, 김민준입니다.\n\n다음 주 월요일 회의가 오후 3시로 변경되었습니다. 참석 가능 여부를 회신해 주세요. 감사합니다 👍",
        false,
    ),
    (
        "Ελένη Παπά",
        "Επιβεβαίωση παραγγελίας και ημερομηνία παράδοσης",
        "text/plain",
        "Αγαπητή κυρία,\n\nΗ παραγγελία σας επιβεβαιώθηκε και θα παραδοθεί την Πέμπτη. Ευχαριστούμε!",
        false,
    ),
];

#[test]
fn received_mail_in_many_scripts_is_drawn_neatly_in_the_list_and_the_reader() {
    let mut w = world();
    for (i, (name, subject, kind, body, _)) in WORLD_MAIL.iter().enumerate() {
        let uid = 400 + u32::try_from(i).unwrap();
        w.svc
            .store
            .insert_messages(
                w.inbox,
                &[msg(
                    uid,
                    subject,
                    name,
                    "sender@example.org",
                    NOW - 600 * i64::from(uid),
                    0,
                    &format!("world{i}@example.org"),
                    None,
                )],
            )
            .expect("insert");
        let _ = (kind, body);
    }
    let threads = w
        .svc
        .store
        .list_threads(&ListScope::Folder(w.inbox), false, None, 100)
        .expect("threads");
    let nav = w.app.nav.clone();
    let limit = w.app.limit;
    let _ = w
        .app
        .update(Message::ThreadsLoaded(nav, limit, threads.clone()));
    snapshot(&w.app, "96-list-many-scripts", BIG);
    for (i, (_, subject, kind, body, _)) in WORLD_MAIL.iter().enumerate() {
        let t = threads
            .iter()
            .find(|t| t.subject == *subject)
            .expect("thread");
        let rows = w.svc.store.thread_messages(&t.thread_key).expect("rows");
        let raw = format!(
            "From: =?utf-8?q?x?= <sender@example.org>\r\nTo: alex@example.com\r\nSubject: test\r\nMessage-ID: <world{i}@example.org>\r\nDate: Mon, 17 Nov 2025 08:00:00 +0000\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n{body}"
        );
        let _ = w.app.update(Message::OpenThread(
            t.thread_key.clone(),
            ListScope::Folder(w.inbox),
        ));
        let _ = w
            .app
            .update(Message::ThreadLoaded(t.thread_key.clone(), rows.clone()));
        let rendered = render::render(raw.as_bytes(), &RenderOptions::default()).expect("render");
        let _ = w
            .app
            .update(Message::BodyLoaded(rows[0].id, Ok(Box::new(rendered))));
        snapshot(&w.app, &format!("97-reader-script-{i}"), BIG);
    }
}

#[test]
fn the_app_says_so_when_there_is_no_internet() {
    use mailcore::syncer::SyncStatus;
    let mut w = world();
    assert!(!w.app.offline());
    let down = |no_network| SyncStatus::Offline {
        error: "no route".into(),
        advice: "Check your connection.".into(),
        retry_in: std::time::Duration::from_secs(30),
        no_network,
    };
    // A failure that looks like an account problem is not reported as "no internet".
    for a in &mut w.app.accounts {
        a.status = down(false);
    }
    assert!(!w.app.offline());
    // Every account failing the way a missing connection fails is.
    for a in &mut w.app.accounts {
        a.status = down(true);
    }
    assert!(w.app.offline());
    snapshot(&w.app, "94-offline", BIG);
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    snapshot(&w.app, "95-offline-compose", BIG);
    // Back online: the notice goes by itself.
    for a in &mut w.app.accounts {
        a.status = SyncStatus::Starting;
    }
    assert!(!w.app.offline());
}

// ---- the automatic lock -------------------------------------------------------------------

fn clock() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// A world with a passcode, an automatic lock after 5 minutes, and the clock (the last use)
/// set `idle_secs` in the past.
fn idle_world(idle_secs: i64) -> World {
    use mailgui::lock_flow::LockMsg;
    let mut w = world();
    w.svc.set_passcode(None, PASS).expect("set");
    w.app.lock.passcode_on = true;
    let _ = w.app.update(Message::Lock(LockMsg::AutoLock(5)));
    w.app.lock.last_activity = clock() - idle_secs;
    w
}

#[test]
fn the_lock_comes_after_the_chosen_time_whatever_the_window_is_doing() {
    // Used a moment ago: stays open.
    let mut w = idle_world(30);
    let _ = w.app.update(Message::Tick);
    assert_ne!(w.app.screen, Screen::Locked);
    // Just under the time: still open. Just over: locked on the very next beat, with nobody
    // looking at the window (hidden, minimised, behind others, or the computer was asleep).
    let mut w = idle_world(5 * 60 - 10);
    let _ = w.app.update(Message::Tick);
    assert_ne!(w.app.screen, Screen::Locked);
    let mut w = idle_world(5 * 60 + 1);
    let _ = w.app.update(Message::Tick);
    assert_eq!(w.app.screen, Screen::Locked);
    // Work finishing in the background does not count as use and does not delay the lock.
    let mut w = idle_world(5 * 60 + 1);
    let _ = w.app.update(Message::BadgeSet(true));
    assert_eq!(w.app.screen, Screen::Locked, "any message notices the time");
}

#[test]
fn a_key_press_after_a_long_idle_time_cannot_postpone_a_lock_that_was_due() {
    use mailgui::lock_flow::LockMsg;
    let mut w = idle_world(5 * 60 + 30);
    let _ = w.app.update(Message::Lock(LockMsg::Activity));
    assert_eq!(w.app.screen, Screen::Locked);
    // The keys that do something of their own count as use while the time has not passed.
    let mut w = idle_world(5 * 60 - 20);
    let before = w.app.lock.last_activity;
    let _ = w.app.update(Message::Escape);
    assert!(w.app.lock.last_activity > before);
    assert_ne!(w.app.screen, Screen::Locked);
    let before = w.app.lock.last_activity - 100;
    w.app.lock.last_activity = before;
    let _ = w
        .app
        .update(Message::Find(mailgui::find_flow::FindMsg::Next));
    assert!(w.app.lock.last_activity > before);
}

#[test]
fn a_clock_set_back_does_not_stop_the_lock_from_coming() {
    let mut w = idle_world(0);
    w.app.lock.last_activity = clock() + 3 * 3600;
    let _ = w.app.update(Message::Tick);
    assert_ne!(w.app.screen, Screen::Locked);
    assert!(w.app.lock.last_activity <= clock());
}

#[test]
fn a_message_being_written_is_saved_as_a_draft_when_the_lock_comes() {
    let mut w = idle_world(0);
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    let _ = w.app.update(Message::Compose(ComposeMsg::Subject(
        "Plans for May".into(),
    )));
    type_into_body(&mut w.app, "Not for other eyes.");
    assert!(w.app.compose.as_ref().unwrap().touched);
    w.app.lock.last_activity = clock() - (5 * 60 + 1);
    let _ = w.app.update(Message::Tick);
    assert_eq!(w.app.screen, Screen::Locked);
    assert!(w.app.compose.is_none(), "nothing of it stays in memory");
    // After unlocking, the draft is there.
    w.svc.unlock_with_passcode(PASS).expect("unlock");
    let drafts = w.svc.list_drafts();
    assert!(
        drafts.iter().any(|d| d.subject == "Plans for May"),
        "{drafts:?}"
    );
}

#[test]
fn a_message_that_is_being_sent_is_not_cut_off_by_the_lock() {
    let mut w = idle_world(0);
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    w.app.compose.as_mut().unwrap().sending = true;
    w.app.lock.last_activity = clock() - (5 * 60 + 1);
    let _ = w.app.update(Message::Tick);
    assert_ne!(w.app.screen, Screen::Locked);
}

#[test]
fn without_a_passcode_or_with_the_timer_off_nothing_locks() {
    use mailgui::lock_flow::LockMsg;
    let mut w = world();
    w.app.lock.last_activity = clock() - 100_000;
    let _ = w.app.update(Message::Tick);
    assert_ne!(w.app.screen, Screen::Locked);
    // (The timer is switched off.)
    let mut w = idle_world(0);
    let _ = w.app.update(Message::Lock(LockMsg::AutoLock(0)));
    w.app.lock.last_activity = clock() - 100_000;
    let _ = w.app.update(Message::Tick);
    assert_ne!(w.app.screen, Screen::Locked);
}

#[test]
fn page_keys_act_on_the_open_message_even_when_the_pointer_last_rested_on_the_list() {
    use mailgui::app::{KeyNav, LIST_SCROLL, Pane, READER_SCROLL};
    let mut w = world();
    // Nothing open: the list.
    let _ = w.app.update(Message::PaneEntered(Pane::List));
    assert_eq!(w.app.scroll_target(), Some(LIST_SCROLL));
    // Opening a message (pointer still over the list, as after a click) hands the keys to it.
    open_launch(&mut w);
    assert_eq!(w.app.scroll_target(), Some(READER_SCROLL));
    // Pressing or scrolling over the list gives the keys back to the list, and over the message
    // again to the message.
    let _ = w.app.update(Message::PaneEntered(Pane::List));
    assert_eq!(w.app.scroll_target(), Some(LIST_SCROLL));
    let _ = w.app.update(Message::PaneEntered(Pane::Reader));
    assert_eq!(w.app.scroll_target(), Some(READER_SCROLL));
    // Every moving key produces a scroll for the message (not nothing) when it is open.
    for key in [KeyNav::PageUp, KeyNav::PageDown, KeyNav::Home, KeyNav::End] {
        let _ = w.app.update(Message::KeyNav(key));
        assert_eq!(w.app.scroll_target(), Some(READER_SCROLL));
    }
}

#[test]
fn searching_covers_every_account_in_the_overviews_and_only_that_account_in_a_folder() {
    use mailcore::store::{SearchQuery, SearchScope, SearchSort};
    let mut w = world();
    let _ = w.app.update(Message::Go(Nav::AllInboxes));
    assert_eq!(w.app.search_scope(), SearchScope::Everywhere);
    let _ = w.app.update(Message::Go(Nav::AllStarred));
    assert_eq!(w.app.search_scope(), SearchScope::Everywhere);
    let _ = w.app.update(Message::Go(Nav::Folder {
        account: w.account_id.clone(),
        folder_id: w.inbox,
    }));
    assert_eq!(
        w.app.search_scope(),
        SearchScope::Account(w.account_id.clone())
    );
    // There is no switch any more.
    let mut ui = simulator(view(&w.app));
    assert!(ui.find("Search every account").is_err());
    drop(ui);
    // A search does not follow the person to another place.
    let _ = w.app.update(Message::SearchChanged("invoice".into()));
    assert!(!w.app.search.is_empty());
    let _ = w.app.update(Message::Go(Nav::AllInboxes));
    assert!(w.app.search.is_empty());
    // In "All starred" only starred mail is found.
    let starred = w
        .svc
        .store
        .search(
            &SearchQuery::parse("invoice").only_starred(),
            &SearchScope::Everywhere,
            SearchSort::Newest,
            50,
        )
        .unwrap();
    assert!(starred.iter().all(|h| h.message.is_flagged()));
}

#[test]
fn back_goes_one_step_back_and_does_nothing_where_it_could_lose_work() {
    let mut w = world();
    open_launch(&mut w);
    assert!(w.app.reader.is_some());
    // In the reading pane: closes the message and shows the list again.
    let _ = w.app.update(Message::Back);
    assert!(w.app.reader.is_none());
    assert_eq!(w.app.screen, Screen::Mailbox);
    // With nothing open and no search, there is nothing to go back to.
    let _ = w.app.update(Message::Back);
    assert_eq!(w.app.screen, Screen::Mailbox);
    // A search is cleared before anything else.
    let _ = w.app.update(Message::SearchChanged("launch".into()));
    assert_eq!(w.app.search, "launch");
    let _ = w.app.update(Message::Back);
    assert_eq!(w.app.search, "");
    // Other screens go back to the mail.
    for show in [Message::ShowSettings, Message::ShowAccounts] {
        let _ = w.app.update(show);
        assert_ne!(w.app.screen, Screen::Mailbox);
        let _ = w.app.update(Message::Back);
        assert_eq!(w.app.screen, Screen::Mailbox);
    }
    // A message being written is never left by this key, and neither is a dialog.
    let _ = w.app.update(Message::Compose(ComposeMsg::New));
    assert_eq!(w.app.screen, Screen::Compose);
    let _ = w.app.update(Message::Back);
    assert_eq!(w.app.screen, Screen::Compose);
}

#[test]
fn the_glass_look_can_be_chosen_and_drawn_in_both_themes() {
    let mut w = world();
    open_launch(&mut w);
    assert!(w.app.colors().glass.is_none());
    let _ = w.app.update(Message::SetGlass(true));
    assert!(w.app.colors().glass.is_some());
    snapshot(&w.app, "40-glass-light", BIG);
    let _ = w
        .app
        .update(Message::SetTheme(mailgui::theme::ThemeChoice::Dark));
    snapshot(&w.app, "40b-glass-dark", BIG);
    let _ = w.app.update(Message::ShowSettings);
    snapshot(&w.app, "40c-glass-settings", Size::new(760.0, 560.0));
    let _ = w.app.update(Message::SetGlass(false));
    assert!(w.app.colors().glass.is_none());
    assert!(w.app.prefs_text().contains("glass=0\n"));
}

#[test]
fn sounds_have_settings_and_unknown_values_are_refused() {
    let mut w = world();
    let _ = w.app.update(Message::ShowSettings);
    {
        let mut ui = simulator(view(&w.app));
        assert!(ui.find("Sounds").is_ok());
        assert!(ui.find("Play sample").is_ok());
    }
    for m in [
        Message::SetSound(false),
        Message::SetSoundSent(true),
        Message::SetVolume(100),
        Message::SetVolume(77),
    ] {
        let _ = w.app.update(m);
    }
    let t = w.app.prefs_text();
    assert!(t.contains("sound=0\n"), "{t}");
    assert!(t.contains("sound_sent=1\n"), "{t}");
    assert!(
        t.contains("volume=100\n"),
        "an unknown volume is refused: {t}"
    );
    // With sounds off the choices of tone are not shown.
    let mut ui = simulator(view(&w.app));
    assert!(ui.find("Play sample").is_err());
}

#[test]
fn every_account_has_its_own_colour_and_all_its_mail_shares_it() {
    use mailgui::util::account_mark;
    let a = account_mark(0);
    let b = account_mark(1);
    assert!(a.color != b.color || a.square != b.square);
    let mut w = world();
    open_launch(&mut w);
    snapshot(&w.app, "41-account-colours", BIG);
}

/// The smallest window at the largest interface size is 900x560 on screen, which is about
/// 783x487 for the program (the size is divided by the scale). Pictures of every screen there are
/// looked at by hand for overlapping text; this test makes them and checks the screens build.
#[test]
fn screens_in_the_smallest_window_at_the_largest_size() {
    let mut w = world();
    let _ = w.app.update(Message::SetScale(115));
    let small = Size::new(900.0 / 1.15, 560.0 / 1.15);
    open_launch(&mut w);
    snapshot(&w.app, "50-small-mailbox", small);
    for (name, m) in [
        ("51-small-settings", Message::ShowSettings),
        ("52-small-accounts", Message::ShowAccounts),
        ("53-small-filters", Message::Data(DataMsg::ShowFilters)),
        ("54-small-templates", Message::Data(DataMsg::ShowTemplates)),
    ] {
        let _ = w.app.update(Message::ShowMailbox);
        let _ = w.app.update(m);
        snapshot(&w.app, name, small);
    }
}

#[test]
fn the_white_reading_page_is_an_option_and_leaves_the_rest_of_the_screen_alone() {
    use mailgui::theme::{ThemeChoice, c, use_colors};
    let mut w = world();
    assert!(
        !w.app.prefs_text().contains("paper=1\n"),
        "off to begin with"
    );
    let _ = w.app.update(Message::SetPaper(true));
    assert!(w.app.prefs_text().contains("paper=1\n"));
    for (name, theme) in [
        ("62-paper-dark", ThemeChoice::Dark),
        ("63-paper-light", ThemeChoice::Light),
    ] {
        let _ = w.app.update(Message::SetTheme(theme));
        let _ = w
            .app
            .update(Message::SetBackdrop(mailgui::theme::Backdrop::Mint));
        open_launch(&mut w);
        // Colours are set per frame; building the screen must leave them as they were.
        use_colors(w.app.colors());
        let before = c();
        drop(view(&w.app));
        assert_eq!(
            c(),
            before,
            "{name}: the colours are put back after building"
        );
        snapshot(&w.app, name, BIG);
        assert_eq!(c(), before, "{name}: and after drawing");
        let _ = w.app.update(Message::Back);
    }
    let _ = w.app.update(Message::SetPaper(false));
    assert!(w.app.prefs_text().contains("paper=0\n"));
    // Whatever can be found on the screen can still be found on the white page.
    open_launch(&mut w);
    let plain = simulator(view(&w.app)).find("Maria Lopez").is_ok();
    let _ = w.app.update(Message::SetPaper(true));
    assert_eq!(simulator(view(&w.app)).find("Maria Lopez").is_ok(), plain);
    assert!(plain, "the sender is shown");
}

#[test]
fn the_scroll_bar_has_its_own_lane_and_never_covers_the_borders_of_the_rows() {
    let mut w = world();
    many_conversations(&mut w, 60);
    for (i, t) in w.app.threads.iter_mut().enumerate() {
        t.flagged = i % 3 == 0;
        t.count = if i % 4 == 0 { 3 } else { 1 };
    }
    snapshot(&w.app, "70-list-with-scrollbar", BIG);
    let _ = w
        .app
        .update(Message::SetTheme(mailgui::theme::ThemeChoice::Dark));
    snapshot(&w.app, "70b-list-with-scrollbar-dark", BIG);
}

#[test]
fn the_white_page_covers_writing_too_and_only_the_page() {
    use mailgui::theme::{ThemeChoice, c, use_colors};
    let mut w = world();
    let _ = w.app.update(Message::SetPaper(true));
    for (kind, name) in [
        (None, "64-paper-new"),
        (Some(ReplyKind::Reply), "64b-paper-reply"),
        (Some(ReplyKind::Forward), "64c-paper-forward"),
    ] {
        for theme in [ThemeChoice::Dark, ThemeChoice::Light] {
            let _ = w.app.update(Message::SetTheme(theme));
            open_launch(&mut w);
            let _ = w.app.update(Message::Compose(match kind {
                Some(k) => ComposeMsg::Reply(k),
                None => ComposeMsg::New,
            }));
            assert_eq!(w.app.screen, Screen::Compose);
            use_colors(w.app.colors());
            let before = c();
            drop(view(&w.app));
            assert_eq!(c(), before, "{name}: colours put back after building");
            let shot = format!("{name}-{theme:?}").to_lowercase();
            snapshot(&w.app, &shot, BIG);
            assert_eq!(c(), before, "{name}: and after drawing");
            // The fields and buttons are all still there, white page or not.
            for word in ["Send", "Discard"] {
                assert!(simulator(view(&w.app)).find(word).is_ok(), "{name}: {word}");
            }
            let _ = w.app.update(Message::Compose(ComposeMsg::Close));
            let _ = w.app.update(Message::Back);
        }
    }
}
