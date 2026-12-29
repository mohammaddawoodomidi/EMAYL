// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
use std::time::Duration;

use secrecy::SecretString;

use super::*;
use crate::account::{AccountId, AuthMethod, Security, ServerConfig};
use crate::email::EmailAddress;
use crate::imap::testserver::{self as srv, Behavior, CertFlaw, MockServer, Pki, make_pki};
use crate::net::{Timeouts, client_config_with_extra_roots};
use crate::oauth::{HttpReply, OAuthClients, OAuthError, TokenManager};
use crate::secrets::{MemorySecretStore, SecretKind, SecretStore};
use crate::store::{ListScope, SearchQuery, SearchScope, SearchSort};

struct NoNet;
impl TokenTransport for NoNet {
    async fn post_form(&self, _u: &str, _b: String) -> std::result::Result<HttpReply, OAuthError> {
        Err(OAuthError::Transient("no network in tests".into()))
    }
}

fn timeouts() -> Timeouts {
    let s = Duration::from_secs(5);
    Timeouts {
        dns: s,
        connect: s,
        tls: s,
        greeting: s,
        command: s,
    }
}

struct World {
    _pki: Pki,
    secrets: Arc<dyn SecretStore>,
    tokens: TokenManager<NoNet>,
    clients: OAuthClients,
    tls: Arc<rustls::ClientConfig>,
    server: MockServer,
    account: Account,
    store: Arc<Store>,
}

async fn world_with(behavior: Behavior, password: &str) -> World {
    let pki = make_pki(CertFlaw::None);
    let server = srv::start(behavior, &pki).await;
    let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let account = Account {
        id: AccountId::generate(),
        display_name: "Alice".into(),
        email: EmailAddress::parse("alice@example.com").unwrap(),
        imap: ServerConfig {
            host: "localhost".into(),
            port: server.port,
            security: Security::Tls,
        },
        imap_username: "alice".into(),
        smtp: ServerConfig {
            host: "localhost".into(),
            port: 1,
            security: Security::Tls,
        },
        smtp_username: "alice".into(),
        auth: AuthMethod::Password,
    };
    secrets
        .set(
            &account.id,
            SecretKind::Password,
            &SecretString::from(password.to_owned()),
        )
        .unwrap();
    let tls = client_config_with_extra_roots(vec![pki.ca.clone()]).unwrap();
    World {
        _pki: pki,
        tokens: TokenManager::new(secrets.clone(), NoNet),
        secrets,
        clients: OAuthClients::default(),
        tls,
        server,
        account,
        store: Arc::new(Store::open_in_memory().unwrap()),
    }
}

async fn world() -> World {
    world_with(Behavior::default(), "s3cret").await
}

impl World {
    fn env(&self) -> Env<'_, NoNet> {
        Env {
            secrets: &self.secrets,
            tokens: &self.tokens,
            clients: &self.clients,
            tls: &self.tls,
            timeouts: timeouts(),
        }
    }
    async fn sync(&self) -> SyncReport {
        sync_account(
            &self.env(),
            &self.account,
            &self.store,
            &SyncOptions::default(),
        )
        .await
        .unwrap()
    }
    fn acct(&self) -> &str {
        self.account.id.as_str()
    }
    fn inbox(&self) -> FolderRow {
        self.store
            .folders(self.acct())
            .unwrap()
            .into_iter()
            .find(|f| f.role == FolderRole::Inbox)
            .unwrap()
    }
    fn inbox_uids(&self) -> Vec<u32> {
        self.store.uids_in_folder(self.inbox().id).unwrap()
    }
    async fn connect(&self) -> ImapSession {
        connect_account(
            &self.account,
            &self.secrets,
            &self.tokens,
            &self.clients,
            &self.tls,
            timeouts(),
        )
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn first_sync_downloads_headers_and_lists_folders() {
    let w = world().await;
    let rep = w.sync().await;
    let inbox = w.inbox();
    assert_eq!((inbox.total, inbox.unread), (3, 2));
    assert_eq!(w.inbox_uids(), vec![101, 102, 103]);
    assert!(rep.new_messages >= 3);
    assert!(inbox.last_synced.is_some() && inbox.uid_validity == Some(7));
    // A folder the server cannot open is reported, the rest still synced.
    let names: Vec<String> = w
        .store
        .folders(w.acct())
        .unwrap()
        .into_iter()
        .map(|f| f.display_name)
        .collect();
    assert!(names.iter().any(|n| n == "INBOX"), "{names:?}");
    assert!(rep.folders_synced >= 2, "{rep:?}");
    let hits = w
        .store
        .search(
            &SearchQuery::parse("hello"),
            &SearchScope::Account(w.acct().into()),
            SearchSort::Newest,
            10,
        )
        .unwrap();
    assert!(hits.len() >= 3);
    let list = w
        .store
        .list_messages(&ListScope::Folder(inbox.id), false, None, 10)
        .unwrap();
    assert_eq!(list[0].from_name, "Bob");
    assert!(list.iter().find(|m| m.uid == 101).unwrap().flags & crate::store::FLAG_SEEN != 0);
}

#[tokio::test]
async fn second_sync_without_changes_changes_nothing() {
    let w = world().await;
    w.sync().await;
    let rep = w.sync().await;
    assert_eq!(
        (rep.new_messages, rep.removed_messages, rep.flag_changes),
        (0, 0, 0),
        "{rep:?}"
    );
    assert_eq!(w.inbox_uids().len(), 3);
}

#[tokio::test]
async fn new_mail_flags_and_deletions_are_picked_up() {
    let w = world().await;
    w.sync().await;
    let uid = w.server.add_message("Fresh news", "text");
    w.server.set_flag(103, "\\Flagged", true);
    w.server.set_flag(102, "\\Seen", true);
    w.server.remove_uid(101);
    let rep = w.sync().await;
    assert!(
        rep.new_messages >= 1 && rep.removed_messages >= 1 && rep.flag_changes >= 2,
        "{rep:?}"
    );
    assert_eq!(w.inbox_uids(), vec![102, 103, uid]);
    let m103 = w.store.message_by_uid(w.inbox().id, 103).unwrap().unwrap();
    assert!(m103.is_flagged());
    assert!(
        !w.store
            .message_by_uid(w.inbox().id, 102)
            .unwrap()
            .unwrap()
            .is_unread()
    );
    assert_eq!(
        w.store
            .search(
                &SearchQuery::parse("fresh"),
                &SearchScope::Everywhere,
                SearchSort::Newest,
                10
            )
            .unwrap()
            .len(),
        // The new message is in two folders of the test server (a label and "All Mail"):
        // one result that names both.
        1
    );
}

#[tokio::test]
async fn renumbered_folder_is_rebuilt_not_mixed() {
    let w = world().await;
    w.sync().await;
    w.server.remove_uid(102);
    w.server.renumber(99);
    let rep = w.sync().await;
    assert!(rep.rebuilt_folders.iter().any(|f| f == "INBOX"), "{rep:?}");
    assert_eq!(w.inbox_uids(), vec![1, 2]);
    assert_eq!(w.inbox().uid_validity, Some(99));
}

#[tokio::test]
async fn waiting_actions_are_sent_and_the_server_agrees() {
    let w = world().await;
    w.sync().await;
    let inbox = w.inbox().id;
    let m102 = w.store.message_by_uid(inbox, 102).unwrap().unwrap();
    let m101 = w.store.message_by_uid(inbox, 101).unwrap().unwrap();
    set_read(&w.store, &m102, true).unwrap();
    set_starred(&w.store, &m102, true).unwrap();
    move_to_folder(
        &w.store,
        &m101,
        w.store
            .folders(w.acct())
            .unwrap()
            .iter()
            .find(|f| f.role == FolderRole::Sent)
            .unwrap()
            .id,
    )
    .unwrap();
    assert_eq!(w.store.pending_count(w.acct()).unwrap(), 3);
    // Locally it already looks done.
    assert!(
        !w.store
            .message_by_uid(inbox, 102)
            .unwrap()
            .unwrap()
            .is_unread()
    );
    assert_eq!(w.inbox_uids(), vec![102, 103]);
    let rep = w.sync().await;
    assert_eq!(rep.actions_sent, 3, "{rep:?}");
    assert_eq!(w.store.pending_count(w.acct()).unwrap(), 0);
    let flags = w.server.flags_of(102);
    assert!(
        flags.contains(&"\\Seen".to_owned()) && flags.contains(&"\\Flagged".to_owned()),
        "{flags:?}"
    );
    assert!(!w.server.uids().contains(&101));
    // The sync did not bring the moved message back, and kept our flags.
    assert_eq!(w.inbox_uids(), vec![102, 103]);
    assert!(
        w.store
            .message_by_uid(inbox, 102)
            .unwrap()
            .unwrap()
            .is_flagged()
    );
}

#[tokio::test]
async fn a_local_change_wins_over_a_stale_server_flag_until_sent() {
    let w = world().await;
    w.sync().await;
    let inbox = w.inbox().id;
    let m = w.store.message_by_uid(inbox, 102).unwrap().unwrap();
    set_read(&w.store, &m, true).unwrap();
    // The server changes some other flag in the meantime; our pending change must survive.
    w.server.set_flag(102, "\\Answered", true);
    w.sync().await;
    let now = w.store.message_by_uid(inbox, 102).unwrap().unwrap();
    assert!(!now.is_unread());
    assert!(w.server.flags_of(102).contains(&"\\Seen".to_owned()));
}

#[tokio::test]
async fn delete_goes_to_trash_or_is_refused_without_one() {
    let w = world().await;
    w.sync().await;
    let m = w.store.message_by_uid(w.inbox().id, 102).unwrap().unwrap();
    // The mock server has no Trash folder.
    let err = delete(&w.store, &m).unwrap_err();
    assert!(matches!(err, Error::NotFound(_)));
    assert!(mark_spam(&w.store, &m).is_err());
    assert_eq!(w.inbox_uids().len(), 3, "a refused action changes nothing");
    delete_permanently(&w.store, &m).unwrap();
    assert_eq!(w.inbox_uids().len(), 2);
    let rep = w.sync().await;
    assert!(rep.actions_sent >= 1);
    assert!(!w.server.uids().contains(&102));
}

fn all_mail_folder() -> crate::imap::Folder {
    crate::imap::Folder {
        raw_name: "[Gmail]/All Mail".into(),
        display_name: "All Mail".into(),
        delimiter: Some("/".into()),
        role: FolderRole::All,
        selectable: true,
    }
}

#[tokio::test]
async fn archive_without_an_archive_folder_targets_one_named_archive() {
    let w = world().await;
    w.sync().await;
    let m = w.store.message_by_uid(w.inbox().id, 102).unwrap().unwrap();
    archive(&w.store, &m).unwrap();
    assert_eq!(w.inbox_uids().len(), 2, "gone from the inbox at once");
    let ops = w.store.pending_for_folder(w.inbox().id).unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].kind, OpKind::Move);
    assert_eq!(ops[0].arg, AUTO_ARCHIVE_FOLDER);
}

#[tokio::test]
async fn archive_prefers_an_archive_folder_then_all_mail() {
    let w = world().await;
    w.sync().await;
    let all = all_mail_folder();
    w.store
        .upsert_folders(w.acct(), std::slice::from_ref(&all), false)
        .unwrap();
    let rows = w.store.folders(w.acct()).unwrap();
    assert_eq!(archive_folder(&rows).unwrap().raw_name, all.raw_name);
    let mut arch = all.clone();
    arch.raw_name = "Archive".into();
    arch.display_name = "Archive".into();
    arch.role = FolderRole::Archive;
    w.store
        .upsert_folders(w.acct(), std::slice::from_ref(&arch), false)
        .unwrap();
    let rows = w.store.folders(w.acct()).unwrap();
    assert_eq!(archive_folder(&rows).unwrap().raw_name, "Archive");
    let m = w.store.message_by_uid(w.inbox().id, 102).unwrap().unwrap();
    archive(&w.store, &m).unwrap();
    let ops = w.store.pending_for_folder(w.inbox().id).unwrap();
    assert_eq!(ops[0].arg, "Archive");
}

#[test]
fn archive_folder_is_none_without_an_archive_or_all_mail_folder() {
    assert!(archive_folder(&[]).is_none());
}

#[tokio::test]
async fn archiving_creates_the_missing_folder_and_the_mail_can_be_found_there() {
    let w = world_with(
        Behavior {
            strict_move: true,
            ..Behavior::default()
        },
        "s3cret",
    )
    .await;
    w.sync().await;
    let m = w.store.message_by_uid(w.inbox().id, 102).unwrap().unwrap();
    archive(&w.store, &m).unwrap();
    let rep = w.sync().await;
    assert_eq!(rep.actions_sent, 1);
    assert_eq!(rep.actions_dropped, 0);
    let rows = w.store.folders(w.acct()).unwrap();
    let arch = rows
        .iter()
        .find(|f| f.raw_name == AUTO_ARCHIVE_FOLDER)
        .expect("the Archive folder was created and listed");
    assert_eq!(arch.role, FolderRole::Archive);
    assert!(
        !w.store.uids_in_folder(arch.id).unwrap().is_empty(),
        "the archived message is downloaded into it"
    );
}

#[tokio::test]
async fn body_is_downloaded_on_demand_cached_and_searchable() {
    let w = world().await;
    w.sync().await;
    let inbox = w.inbox().id;
    let m = w.store.message_by_uid(inbox, 101).unwrap().unwrap();
    assert!(!m.has_body);
    let mut s = w.connect().await;
    let raw = fetch_body(&mut s, &w.store, m.id, &SyncOptions::default())
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&raw).contains("Body of message 101"));
    let again = w.store.message(m.id).unwrap().unwrap();
    assert!(again.has_body);
    assert!(
        again.preview.contains("Body of message 101"),
        "{:?}",
        again.preview
    );
    // Second call is served from the cache: no new FETCH reaches the server.
    let before = w
        .server
        .log()
        .iter()
        .filter(|l| l.contains("FETCH"))
        .count();
    let raw2 = fetch_body(&mut s, &w.store, m.id, &SyncOptions::default())
        .await
        .unwrap();
    assert_eq!(raw, raw2);
    assert_eq!(
        w.server
            .log()
            .iter()
            .filter(|l| l.contains("FETCH"))
            .count(),
        before
    );
    let hits = w
        .store
        .search(
            &SearchQuery::parse("\"message 101\""),
            &SearchScope::Folder(inbox),
            SearchSort::Newest,
            10,
        )
        .unwrap();
    assert_eq!(hits.len(), 1);
    s.logout().await;
}

#[tokio::test]
async fn body_of_a_message_gone_from_the_server_is_reported_and_forgotten() {
    let w = world().await;
    w.sync().await;
    let inbox = w.inbox().id;
    let m = w.store.message_by_uid(inbox, 103).unwrap().unwrap();
    w.server.remove_uid(103);
    let mut s = w.connect().await;
    let r = fetch_body(&mut s, &w.store, m.id, &SyncOptions::default()).await;
    assert!(matches!(r, Err(SyncError::Gone)), "{r:?}");
    assert!(w.store.message(m.id).unwrap().is_none());
    s.logout().await;
}

#[tokio::test]
async fn too_large_messages_are_refused_before_download() {
    let w = world().await;
    w.sync().await;
    let m = w.store.message_by_uid(w.inbox().id, 101).unwrap().unwrap();
    let mut s = w.connect().await;
    let opts = SyncOptions {
        max_message_bytes: 10,
        ..SyncOptions::default()
    };
    let before = w
        .server
        .log()
        .iter()
        .filter(|l| l.contains("BODY.PEEK[]"))
        .count();
    let r = fetch_body(&mut s, &w.store, m.id, &opts).await;
    assert!(matches!(r, Err(SyncError::TooLarge(10))), "{r:?}");
    assert_eq!(
        w.server
            .log()
            .iter()
            .filter(|l| l.contains("BODY.PEEK[]"))
            .count(),
        before
    );
    s.logout().await;
}

#[tokio::test]
async fn first_download_is_limited_and_older_mail_loads_on_request() {
    let w = world().await;
    let opts = SyncOptions {
        initial_window: 2,
        ..SyncOptions::default()
    };
    sync_account(&w.env(), &w.account, &w.store, &opts)
        .await
        .unwrap();
    assert_eq!(w.inbox_uids(), vec![102, 103]);
    assert_eq!(w.inbox().floor_uid, 102);
    // Syncing again must not fetch the older message by itself.
    sync_account(&w.env(), &w.account, &w.store, &opts)
        .await
        .unwrap();
    assert_eq!(w.inbox_uids(), vec![102, 103]);
    // New mail still arrives.
    let uid = w.server.add_message("Newer", "x");
    sync_account(&w.env(), &w.account, &w.store, &opts)
        .await
        .unwrap();
    assert_eq!(w.inbox_uids(), vec![102, 103, uid]);
    let mut s = w.connect().await;
    let n = load_older(&mut s, &w.store, w.inbox().id, 10, &opts)
        .await
        .unwrap();
    assert_eq!(n, 1);
    assert_eq!(w.inbox_uids(), vec![101, 102, 103, uid]);
    assert_eq!(w.inbox().floor_uid, 1);
    assert_eq!(
        load_older(&mut s, &w.store, w.inbox().id, 10, &opts)
            .await
            .unwrap(),
        0
    );
    s.logout().await;
}

#[tokio::test]
async fn wrong_password_is_a_problem_for_the_person_not_a_retry() {
    let w = world_with(Behavior::default(), "wrong").await;
    let e = sync_account(&w.env(), &w.account, &w.store, &SyncOptions::default())
        .await
        .unwrap_err();
    match e {
        SyncError::Server(c) => {
            assert_eq!(c.kind, FailureKind::AuthRejected);
            assert!(!c.is_transient());
        }
        other => panic!("{other:?}"),
    }
    assert!(w.store.folders(w.acct()).unwrap().is_empty());
}

#[tokio::test]
async fn the_loop_syncs_notices_new_mail_by_itself_and_stops() {
    let w = world().await;
    let (handle, ctl) = sync_channel();
    let opts = SyncOptions {
        idle_timeout: Duration::from_secs(30),
        poll_interval: Duration::from_millis(200),
        ..SyncOptions::default()
    };
    let env = w.env();
    let runner = run_account_loop(&env, &w.account, w.store.clone(), opts, ctl);
    let driver = async {
        let wait_for = async |pred: &dyn Fn() -> bool| {
            for _ in 0..200 {
                if pred() {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            false
        };
        assert!(
            wait_for(&|| matches!(handle.status(), SyncStatus::Online { .. })).await,
            "{:?}",
            handle.status()
        );
        assert_eq!(w.inbox_uids().len(), 3);
        // The mock server does not push; a wake-up (what "refresh" does) interrupts IDLE and re-syncs.
        w.server.add_message("While you were away", "x");
        handle.wake();
        assert!(
            wait_for(&|| w.inbox_uids().len() == 4).await,
            "{:?}",
            handle.status()
        );
        // Queue an action while idle; waking sends it.
        let m = w.store.message_by_uid(w.inbox().id, 102).unwrap().unwrap();
        set_read(&w.store, &m, true).unwrap();
        handle.wake();
        assert!(wait_for(&|| w.server.flags_of(102).contains(&"\\Seen".to_owned())).await);
        // One connection served all of it.
        assert!(
            w.server.connections() <= 2,
            "connections: {}",
            w.server.connections()
        );
        handle.stop();
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(runner, driver)
    })
    .await
    .expect("loop must stop when asked");
    assert_eq!(handle.status(), SyncStatus::Stopped);
}

#[tokio::test]
async fn the_loop_waits_for_the_person_after_a_rejected_password() {
    let w = world_with(Behavior::default(), "wrong").await;
    let (handle, ctl) = sync_channel();
    let env = w.env();
    let runner = run_account_loop(
        &env,
        &w.account,
        w.store.clone(),
        SyncOptions::default(),
        ctl,
    );
    let driver = async {
        for _ in 0..200 {
            if matches!(handle.status(), SyncStatus::NeedsAttention { .. }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            matches!(handle.status(), SyncStatus::NeedsAttention { .. }),
            "{:?}",
            handle.status()
        );
        let tries = w.server.connections();
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(
            w.server.connections(),
            tries,
            "must not retry a bad password by itself"
        );
        // The person fixes the password and presses retry.
        w.secrets
            .set(
                &w.account.id,
                SecretKind::Password,
                &SecretString::from("s3cret".to_owned()),
            )
            .unwrap();
        handle.wake();
        for _ in 0..200 {
            if matches!(handle.status(), SyncStatus::Online { .. }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            matches!(handle.status(), SyncStatus::Online { .. }),
            "{:?}",
            handle.status()
        );
        handle.stop();
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(runner, driver)
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_dropped_handle_stops_the_loop() {
    let w = world().await;
    let (handle, ctl) = sync_channel();
    let env = w.env();
    let runner = run_account_loop(
        &env,
        &w.account,
        w.store.clone(),
        SyncOptions::default(),
        ctl,
    );
    let driver = async {
        for _ in 0..200 {
            if matches!(handle.status(), SyncStatus::Online { .. }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        handle.stop();
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(runner, driver)
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn the_inbox_is_downloaded_first_and_progress_is_reported() {
    let w = world().await;
    for i in 0..60 {
        w.server.add_message(&format!("Bulk {i}"), "x");
    }
    let opts = SyncOptions {
        initial_window: 40,
        other_window: 10,
        batch_size: 15,
        ..SyncOptions::default()
    };
    let mut seen: Vec<SyncProgress> = Vec::new();
    let mut s = w.connect().await;
    let mut sink = |p: &SyncProgress| seen.push(p.clone());
    sync_session_reporting(&mut s, w.acct(), &w.store, &opts, SyncScope::All, &mut sink)
        .await
        .unwrap();
    s.logout().await;

    // The inbox is the first folder named, and it is named before any other.
    let named: Vec<&str> = seen
        .iter()
        .map(|p| p.folder.as_str())
        .filter(|f| !f.is_empty())
        .collect();
    assert_eq!(named.first().copied(), Some("INBOX"));
    let last_inbox = named.iter().rposition(|f| *f == "INBOX").unwrap();
    let first_other = named.iter().position(|f| *f != "INBOX").unwrap();
    assert!(last_inbox < first_other, "inbox work is not interleaved");

    // Counting up inside the inbox, in batches of 15, towards 40.
    let mut inbox_done: Vec<usize> = seen
        .iter()
        .filter(|p| p.folder == "INBOX" && p.messages_total == 40)
        .map(|p| p.messages_done)
        .collect();
    inbox_done.dedup();
    assert_eq!(inbox_done, vec![0, 15, 30, 40]);

    // The totals match what is stored: 40 newest in the inbox, 10 in the others.
    assert_eq!(w.inbox_uids().len(), 40);
    let sent = w
        .store
        .folders(w.acct())
        .unwrap()
        .into_iter()
        .find(|f| f.role == FolderRole::Sent)
        .unwrap();
    assert_eq!(w.store.uids_in_folder(sent.id).unwrap().len(), 10);
    let end = seen.last().unwrap();
    assert_eq!(end.folders_done, end.folders_total);
    assert_eq!(end.stored_total, 50);
    // The older mail is still reachable.
    assert!(w.inbox().floor_uid > 1);
}

#[tokio::test]
async fn a_status_watcher_sees_the_download_advance_before_it_ends() {
    let w = world().await;
    for i in 0..30 {
        w.server.add_message(&format!("Bulk {i}"), "x");
    }
    let (handle, ctl) = sync_channel();
    let opts = SyncOptions {
        batch_size: 5,
        ..SyncOptions::default()
    };
    let mut rx = handle.subscribe();
    let store = Arc::clone(&w.store);
    let account = w.account.clone();
    let watcher = tokio::spawn(async move {
        let mut best = 0;
        loop {
            if rx.changed().await.is_err() {
                break;
            }
            match rx.borrow().clone() {
                SyncStatus::Syncing(p) => best = best.max(p.stored_total),
                SyncStatus::Online { .. } => break,
                _ => {}
            }
        }
        best
    });
    let run = async {
        let env = w.env();
        run_account_loop(&env, &account, store, opts, ctl).await;
    };
    let stop = async {
        let best = tokio::time::timeout(Duration::from_secs(20), watcher)
            .await
            .expect("the first pass finished")
            .unwrap();
        handle.stop();
        best
    };
    let (_, best) = tokio::join!(run, stop);
    // The watcher saw (at least some of) the 33 stored messages being counted.
    assert!(best > 0);
    assert_eq!(w.inbox_uids().len(), 33);
}

#[tokio::test]
async fn rules_are_applied_to_new_inbox_mail_but_not_to_the_first_download() {
    use crate::rules::{Rule, RuleAction, RuleField};
    let w = world().await;
    let rules = vec![
        Rule::new(None, RuleField::Subject, "promo", RuleAction::Star).unwrap(),
        Rule::new(None, RuleField::Subject, "promo", RuleAction::MarkRead).unwrap(),
    ];
    w.store.set_rules(rules);
    let first = w.sync().await;
    assert_eq!(
        first.filtered, 0,
        "old mail is left alone until 'apply now'"
    );
    let uid = w.server.add_message("Big promo today", "x");
    let other = w.server.add_message("Hello", "y");
    let rep = w.sync().await;
    assert_eq!(rep.filtered, 1);
    let inbox = w.inbox().id;
    let m = w.store.message_by_uid(inbox, uid).unwrap().unwrap();
    assert!(m.is_flagged() && !m.is_unread());
    let o = w.store.message_by_uid(inbox, other).unwrap().unwrap();
    assert!(!o.is_flagged() && o.is_unread());
    // The server hears about it on the next pass.
    w.sync().await;
    let f = w.server.flags_of(uid);
    assert!(f.contains(&"\\Flagged".to_owned()) && f.contains(&"\\Seen".to_owned()));
}

#[tokio::test]
async fn apply_now_runs_rules_over_the_inbox_and_a_missing_junk_folder_stops_nothing() {
    use crate::rules::{Rule, RuleAction, RuleField};
    let w = world().await;
    w.sync().await;
    assert_eq!(
        apply_rules_to_inboxes(&w.store).unwrap(),
        0,
        "no rules: no change"
    );
    w.store.set_rules(vec![
        // The mock server has no Junk folder, so this part cannot be done...
        Rule::new(None, RuleField::From, "@example.com", RuleAction::Junk).unwrap(),
        // ...but this one still must be.
        Rule::new(None, RuleField::From, "@example.com", RuleAction::Star).unwrap(),
    ]);
    let n = apply_rules_to_inboxes(&w.store).unwrap();
    assert_eq!(n, w.inbox_uids().len());
    assert_eq!(w.inbox_uids().len(), 3, "nothing was lost");
    // Running it again changes nothing more (everything is starred already).
    assert_eq!(apply_rules_to_inboxes(&w.store).unwrap(), 0);
}

#[test]
fn junk_rules_move_mail_to_the_junk_folder() {
    use crate::imap::Folder;
    use crate::rules::{Rule, RuleAction, RuleField};
    let s = Store::open_in_memory().unwrap();
    let mk = |raw: &str, role| Folder {
        raw_name: raw.into(),
        display_name: raw.into(),
        delimiter: Some("/".into()),
        role,
        selectable: true,
    };
    let f = s
        .upsert_folders(
            "a1",
            &[mk("INBOX", FolderRole::Inbox), mk("Spam", FolderRole::Junk)],
            true,
        )
        .unwrap();
    let inbox = f.iter().find(|f| f.role == FolderRole::Inbox).unwrap().id;
    let new = |uid: u32, from: &str| NewMessage {
        uid,
        message_id: Some(format!("m{uid}@x")),
        subject: "hi".into(),
        from_name: "X".into(),
        from_addr: from.into(),
        to: "me@example.org".into(),
        date: 1_700_000_000,
        ..NewMessage::default()
    };
    s.insert_messages(
        inbox,
        &[new(1, "bad@spam.example"), new(2, "good@friend.example")],
    )
    .unwrap();
    s.set_rules(vec![
        Rule::new(None, RuleField::From, "@spam.example", RuleAction::Junk).unwrap(),
    ]);
    assert_eq!(apply_rules_to_uids(&s, inbox, &[1, 2]), 1);
    assert_eq!(s.uids_in_folder(inbox).unwrap(), vec![2]);
    let ops = s.pending_for_folder(inbox).unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!(
        (ops[0].kind, ops[0].arg.as_str(), ops[0].uid),
        (OpKind::Move, "Spam", 1)
    );
}

#[tokio::test]
async fn prefetch_plan_covers_new_mail_and_empties_once_downloaded() {
    let w = world().await;
    // Nothing is known before the first sync.
    assert!(prefetch_plan(&w.store, w.acct()).is_empty());
    w.sync().await;
    let plan = prefetch_plan(&w.store, w.acct());
    assert_eq!(
        plan.len(),
        w.inbox_uids().len(),
        "every new message is planned"
    );
    // Another account's mail is never planned.
    assert!(prefetch_plan(&w.store, "someone-else").is_empty());
    // Downloading the planned messages through the same path a person's "open" uses.
    let mut s = w.connect().await;
    for id in &plan {
        let raw = fetch_body(&mut s, &w.store, *id, &SyncOptions::default())
            .await
            .unwrap();
        assert!(!raw.is_empty());
    }
    assert!(
        prefetch_plan(&w.store, w.acct()).is_empty(),
        "nothing left to fetch"
    );
    for id in plan {
        assert!(w.store.message(id).unwrap().unwrap().has_body);
    }
}

#[test]
fn prefetch_plan_respects_count_size_and_budget() {
    let store = Store::open_in_memory().unwrap();
    let f = store
        .upsert_folders(
            "acct",
            &[crate::imap::Folder {
                raw_name: "INBOX".into(),
                display_name: "INBOX".into(),
                delimiter: Some("/".into()),
                role: FolderRole::Inbox,
                selectable: true,
            }],
            true,
        )
        .unwrap();
    let inbox = f[0].id;
    // 40 messages of 500 KB each: the count cap (20) and the byte budget (8 MB = 16) both bite;
    // the budget is stricter.
    let msgs: Vec<_> = (1..=40u32)
        .map(|uid| crate::store::NewMessage {
            uid,
            message_id: Some(format!("m{uid}@x")),
            subject: format!("s{uid}"),
            from_addr: "a@example.com".into(),
            date: i64::from(uid),
            size: Some(500 * 1024),
            ..crate::store::NewMessage::default()
        })
        .collect();
    store.insert_messages(inbox, &msgs).unwrap();
    let plan = prefetch_plan(&store, "acct");
    assert_eq!(plan.len(), 16);
    let newest = store.message_by_uid(inbox, 40).unwrap().unwrap().id;
    assert_eq!(plan[0], newest, "newest first");
}

// ---------------------------------------------------------------------------
// What the toolbar actions do on servers laid out like real providers
// ---------------------------------------------------------------------------

async fn layout_world(layout: srv::Layout) -> World {
    world_with(
        Behavior {
            layout,
            ..Behavior::default()
        },
        "s3cret",
    )
    .await
}

fn folder_with(w: &World, role: FolderRole) -> FolderRow {
    w.store
        .folders(w.acct())
        .unwrap()
        .into_iter()
        .find(|f| f.role == role)
        .unwrap_or_else(|| panic!("no {role:?} folder"))
}

/// Subjects of the messages the program shows in a folder.
fn shown_in(w: &World, f: &FolderRow) -> Vec<String> {
    w.store
        .list_messages(&ListScope::Folder(f.id), false, None, 100)
        .unwrap()
        .into_iter()
        .map(|m| m.subject)
        .collect()
}

fn inbox_message(w: &World, uid: u32) -> MessageRow {
    w.store.message_by_uid(w.inbox().id, uid).unwrap().unwrap()
}

fn only_message_of(w: &World, f: &FolderRow) -> MessageRow {
    let mut rows = w
        .store
        .list_messages(&ListScope::Folder(f.id), false, None, 100)
        .unwrap();
    assert_eq!(
        rows.len(),
        1,
        "expected exactly one message in {}",
        f.raw_name
    );
    rows.remove(0)
}

#[tokio::test]
async fn junk_then_not_junk_moves_the_mail_on_the_server_and_in_the_program() {
    for layout in [
        srv::Layout::Flat,
        srv::Layout::Nested,
        srv::Layout::NestedPlain,
        srv::Layout::Gmail,
    ] {
        let w = layout_world(layout).await;
        w.sync().await;
        let junk = folder_with(&w, FolderRole::Junk);
        let m = inbox_message(&w, 102);
        mark_spam(&w.store, &m).unwrap();
        assert!(
            !w.inbox_uids().contains(&102),
            "{layout:?}: gone from the inbox at once"
        );
        assert_eq!(
            shown_in(&w, &junk),
            ["Hello 102"],
            "{layout:?}: shown in Junk at once, before the server has done anything"
        );
        let rep = w.sync().await;
        assert_eq!(rep.actions_sent, 1, "{layout:?}");
        assert_eq!(
            w.server.subjects_in(&junk.raw_name),
            ["Hello 102"],
            "{layout:?}: on the server"
        );
        assert!(
            !w.server.uids().contains(&102),
            "{layout:?}: no longer in the server's inbox"
        );
        assert_eq!(
            shown_in(&w, &junk),
            ["Hello 102"],
            "{layout:?}: shown in Junk after one pass"
        );
        assert_eq!(w.store.pending_count(w.acct()).unwrap(), 0, "{layout:?}");

        // And back.
        let back = only_message_of(&w, &junk);
        mark_not_spam(&w.store, &back).unwrap();
        w.sync().await;
        assert!(shown_in(&w, &junk).is_empty(), "{layout:?}");
        assert!(
            w.server.subjects_in(&junk.raw_name).is_empty(),
            "{layout:?}"
        );
        assert!(
            shown_in(&w, &w.inbox()).contains(&"Hello 102".to_owned()),
            "{layout:?}: back in the inbox"
        );
        assert_eq!(w.store.pending_count(w.acct()).unwrap(), 0, "{layout:?}");
    }
}

#[tokio::test]
async fn delete_goes_to_the_trash_and_deleting_there_removes_it_for_good() {
    for layout in [
        srv::Layout::Flat,
        srv::Layout::Nested,
        srv::Layout::NestedPlain,
        srv::Layout::Gmail,
    ] {
        let w = layout_world(layout).await;
        w.sync().await;
        let trash = folder_with(&w, FolderRole::Trash);
        let m = inbox_message(&w, 103);
        assert_eq!(
            delete(&w.store, &m).unwrap(),
            Deleted::MovedToTrash,
            "{layout:?}"
        );
        assert_eq!(
            shown_in(&w, &trash),
            ["Hello 103"],
            "{layout:?}: in the trash at once"
        );
        w.sync().await;
        assert_eq!(
            w.server.subjects_in(&trash.raw_name),
            ["Hello 103"],
            "{layout:?}"
        );
        assert_eq!(
            shown_in(&w, &trash),
            ["Hello 103"],
            "{layout:?}: shown in the trash"
        );
        assert!(
            !shown_in(&w, &w.inbox()).contains(&"Hello 103".to_owned()),
            "{layout:?}"
        );

        let in_trash = only_message_of(&w, &trash);
        assert_eq!(
            delete(&w.store, &in_trash).unwrap(),
            Deleted::Permanently,
            "{layout:?}"
        );
        w.sync().await;
        assert!(
            w.server.subjects_in(&trash.raw_name).is_empty(),
            "{layout:?}: gone from the server"
        );
        assert!(shown_in(&w, &trash).is_empty(), "{layout:?}");
        assert_eq!(w.store.pending_count(w.acct()).unwrap(), 0, "{layout:?}");
    }
}

#[tokio::test]
async fn archive_uses_the_archive_folder_all_mail_or_makes_one_the_server_accepts() {
    // (layout, the folder the mail must end up in)
    for (layout, target) in [
        (srv::Layout::FlatWithArchive, "Archive"),
        (srv::Layout::Gmail, "[Gmail]/All Mail"),
        (srv::Layout::Flat, "Archive"),
        (srv::Layout::Nested, "INBOX.Archive"),
        (srv::Layout::NestedPlain, "INBOX.Archive"),
    ] {
        let w = layout_world(layout).await;
        w.sync().await;
        let m = inbox_message(&w, 102);
        archive(&w.store, &m).unwrap();
        assert!(
            !w.inbox_uids().contains(&102),
            "{layout:?}: gone from the inbox at once"
        );
        let rep = w.sync().await;
        assert_eq!(rep.actions_sent, 1, "{layout:?}");
        assert_eq!(rep.actions_dropped, 0, "{layout:?}");
        assert!(
            w.server.has_folder(target),
            "{layout:?}: the folder exists on the server"
        );
        assert_eq!(
            w.server.subjects_in(target),
            ["Hello 102"],
            "{layout:?}: on the server"
        );
        let rows = w.store.folders(w.acct()).unwrap();
        let found =
            archive_folder(&rows).unwrap_or_else(|| panic!("{layout:?}: no archive folder known"));
        assert_eq!(found.raw_name, target, "{layout:?}");
        assert_eq!(
            shown_in(&w, found),
            ["Hello 102"],
            "{layout:?}: shown after one pass"
        );
        assert_eq!(
            w.store.pending_count(w.acct()).unwrap(),
            0,
            "{layout:?}: nothing left waiting"
        );
    }
}

#[tokio::test]
async fn moving_to_a_chosen_folder_puts_the_mail_there() {
    let w = layout_world(srv::Layout::Flat).await;
    w.sync().await;
    let junk = folder_with(&w, FolderRole::Junk);
    let sent = folder_with(&w, FolderRole::Sent);
    let m = inbox_message(&w, 101);
    move_to_folder(&w.store, &m, sent.id).unwrap();
    w.sync().await;
    assert_eq!(w.server.subjects_in("Sent"), ["Hello 101"]);
    assert_eq!(shown_in(&w, &sent), ["Hello 101"]);
    assert!(shown_in(&w, &junk).is_empty());
}

#[tokio::test]
async fn an_archive_the_provider_cannot_make_is_dropped_at_once_and_switched_off() {
    let w = world_with(
        Behavior {
            layout: srv::Layout::Flat,
            create_refused: true,
            ..Behavior::default()
        },
        "s3cret",
    )
    .await;
    w.sync().await;
    assert!(!w.store.archive_blocked(w.acct()).unwrap());
    let m = inbox_message(&w, 102);
    archive(&w.store, &m).unwrap();
    assert!(!w.inbox_uids().contains(&102));

    let rep = w.sync().await;
    assert_eq!(rep.actions_sent, 0);
    assert_eq!(
        rep.actions_dropped, 1,
        "refused for good: dropped in this pass"
    );
    assert!(rep.dropped[0].what.contains("Archive"), "{:?}", rep.dropped);
    assert!(rep.dropped[0].sentence().contains("stays where it was"));
    // Nothing is left "sending", and the message is back where it was, on the server and here.
    assert_eq!(w.store.pending_count(w.acct()).unwrap(), 0);
    assert!(w.server.uids().contains(&102));
    assert!(
        w.inbox_uids().contains(&102),
        "shown again after the same pass"
    );
    // Archiving is switched off for this account, and says so instead of queueing a change.
    assert!(w.store.archive_blocked(w.acct()).unwrap());
    let again = inbox_message(&w, 102);
    assert!(matches!(archive(&w.store, &again), Err(Error::NotFound(_))));
    assert_eq!(w.store.pending_count(w.acct()).unwrap(), 0);
    // Other actions still work on the same account.
    mark_spam(&w.store, &again).unwrap();
    w.sync().await;
    assert_eq!(w.server.subjects_in("Junk"), ["Hello 102"]);
}

#[tokio::test]
async fn the_loop_reports_a_refused_change_and_leaves_nothing_waiting() {
    let w = world_with(
        Behavior {
            layout: srv::Layout::Flat,
            create_refused: true,
            ..Behavior::default()
        },
        "s3cret",
    )
    .await;
    let (handle, ctl) = sync_channel();
    let opts = SyncOptions {
        idle_timeout: Duration::from_secs(30),
        poll_interval: Duration::from_millis(200),
        ..SyncOptions::default()
    };
    let env = w.env();
    let runner = run_account_loop(&env, &w.account, w.store.clone(), opts, ctl);
    let driver = async {
        let wait_for = async |pred: &dyn Fn() -> bool| {
            for _ in 0..200 {
                if pred() {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            false
        };
        assert!(wait_for(&|| matches!(handle.status(), SyncStatus::Online { .. })).await);
        let m = inbox_message(&w, 102);
        archive(&w.store, &m).unwrap();
        handle.wake();
        assert!(
            wait_for(&|| matches!(
                handle.status(),
                SyncStatus::Online {
                    refused_total: 1,
                    ..
                }
            ))
            .await,
            "{:?}",
            handle.status()
        );
        match handle.status() {
            SyncStatus::Online {
                pending_actions,
                last_refused,
                ..
            } => {
                assert_eq!(pending_actions, 0);
                assert!(last_refused.unwrap().contains("Archive"));
            }
            other => panic!("{other:?}"),
        }
        assert!(w.inbox_uids().contains(&102));
        handle.stop();
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(runner, driver)
    })
    .await
    .expect("loop must stop when asked");
}

#[test]
fn archive_names_follow_where_the_server_keeps_its_folders() {
    fn row(raw: &str, delim: Option<&str>) -> FolderRow {
        FolderRow {
            id: 1,
            account: "a".into(),
            raw_name: raw.into(),
            display_name: raw.into(),
            delimiter: delim.map(str::to_owned),
            role: FolderRole::Other,
            selectable: true,
            uid_validity: None,
            uid_next: None,
            highest_modseq: None,
            floor_uid: 1,
            last_synced: None,
            total: 0,
            unread: 0,
        }
    }
    assert_eq!(archive_name_for(&[]), "Archive");
    assert_eq!(
        archive_name_for(&[row("INBOX", Some(".")), row("Sent", Some("."))]),
        "Archive"
    );
    assert_eq!(
        archive_name_for(&[row("INBOX", Some(".")), row("INBOX.Sent", Some("."))]),
        "INBOX.Archive"
    );
    assert_eq!(
        archive_name_for(&[row("INBOX", Some("/")), row("inbox/Sent", Some("/"))]),
        "inbox/Archive"
    );
    // A folder whose name only starts with the same letters is not "under the inbox".
    assert_eq!(archive_name_for(&[row("INBOXES.x", Some("."))]), "Archive");
    // Multi-byte names do not trip the check.
    assert_eq!(archive_name_for(&[row("Ünbox.Sent", Some("."))]), "Archive");
}

#[test]
fn only_answers_that_mean_not_now_are_tried_again() {
    assert!(looks_temporary("server said NO: [UNAVAILABLE] try later"));
    assert!(looks_temporary("server said NO: temporary failure"));
    assert!(!looks_temporary(
        "server said NO: [CANNOT] invalid mailbox name"
    ));
    assert!(!looks_temporary(
        "server said NO: [NOPERM] folders cannot be created"
    ));
}

#[tokio::test]
async fn every_action_also_works_on_a_server_without_move_or_condstore() {
    // COPY, then flag and expunge; no change counters to lean on.
    let w = world_with(
        Behavior {
            layout: srv::Layout::Nested,
            extra_caps: vec!["IDLE", "UIDPLUS", "SPECIAL-USE", "ID"],
            ..Behavior::default()
        },
        "s3cret",
    )
    .await;
    w.sync().await;
    let junk = folder_with(&w, FolderRole::Junk);
    let trash = folder_with(&w, FolderRole::Trash);

    mark_spam(&w.store, &inbox_message(&w, 101)).unwrap();
    delete(&w.store, &inbox_message(&w, 102)).unwrap();
    archive(&w.store, &inbox_message(&w, 103)).unwrap();
    let rep = w.sync().await;
    assert_eq!(rep.actions_sent, 3);
    assert_eq!(rep.actions_dropped, 0);
    assert_eq!(w.server.subjects_in(&junk.raw_name), ["Hello 101"]);
    assert_eq!(w.server.subjects_in(&trash.raw_name), ["Hello 102"]);
    assert_eq!(w.server.subjects_in("INBOX.Archive"), ["Hello 103"]);
    assert!(
        w.server.uids().is_empty(),
        "nothing left in the server's inbox"
    );
    assert_eq!(shown_in(&w, &junk), ["Hello 101"]);
    assert_eq!(shown_in(&w, &trash), ["Hello 102"]);
    let rows = w.store.folders(w.acct()).unwrap();
    assert_eq!(shown_in(&w, archive_folder(&rows).unwrap()), ["Hello 103"]);
    assert!(w.inbox_uids().is_empty());
    assert_eq!(w.store.pending_count(w.acct()).unwrap(), 0);
}

#[tokio::test]
async fn a_message_being_moved_shows_in_its_new_folder_and_comes_back_if_the_move_is_refused() {
    let w = world_with(
        Behavior {
            layout: srv::Layout::Flat,
            refuse_moves: true,
            ..Behavior::default()
        },
        "s3cret",
    )
    .await;
    w.sync().await;
    let junk = folder_with(&w, FolderRole::Junk);
    let m = inbox_message(&w, 102);
    mark_spam(&w.store, &m).unwrap();
    assert_eq!(shown_in(&w, &junk), ["Hello 102"], "shown at once");
    assert!(!w.inbox_uids().contains(&102));
    // While it is on its way it cannot be acted on again (the server does not know the stand-in).
    let standin = only_message_of(&w, &junk);
    assert!(crate::store::is_placeholder(standin.uid));
    assert!(matches!(
        mark_not_spam(&w.store, &standin),
        Err(Error::InvalidState(_))
    ));
    assert!(matches!(
        set_read(&w.store, &standin, true),
        Err(Error::InvalidState(_))
    ));
    assert_eq!(
        w.store.pending_count(w.acct()).unwrap(),
        1,
        "only the one move waits"
    );

    let rep = w.sync().await;
    assert_eq!(rep.actions_dropped, 1);
    assert!(rep.dropped[0].what.contains("Junk"), "{:?}", rep.dropped);
    assert!(shown_in(&w, &junk).is_empty(), "the stand-in is gone");
    assert!(
        w.inbox_uids().contains(&102),
        "the message is back in the inbox"
    );
    assert!(shown_in(&w, &w.inbox()).contains(&"Hello 102".to_owned()));
    assert_eq!(w.store.pending_count(w.acct()).unwrap(), 0);
}

#[tokio::test]
async fn the_stand_in_is_never_downloaded_or_counted_as_a_server_message() {
    let w = layout_world(srv::Layout::Flat).await;
    w.sync().await;
    let junk = folder_with(&w, FolderRole::Junk);
    mark_spam(&w.store, &inbox_message(&w, 101)).unwrap();
    let standin = only_message_of(&w, &junk);
    assert!(w.store.uids_in_folder(junk.id).unwrap().is_empty());
    assert!(w.store.flag_snapshot(junk.id).unwrap().is_empty());
    assert!(
        w.store
            .uncached_recent(junk.id, u32::MAX, 10)
            .unwrap()
            .is_empty()
    );
    let mut session = w.connect().await;
    let err = fetch_body(&mut session, &w.store, standin.id, &SyncOptions::default())
        .await
        .unwrap_err();
    assert!(matches!(err, SyncError::Moving), "{err:?}");
    assert!(
        w.store.message(standin.id).unwrap().is_some(),
        "asking for the text must not forget the message"
    );
}

#[tokio::test]
async fn marks_set_just_before_a_move_arrive_with_the_moved_message() {
    // Read it, then archive or junk it before the program has talked to the server.
    for (layout, to_junk) in [(srv::Layout::Flat, true), (srv::Layout::Nested, false)] {
        let w = layout_world(layout).await;
        w.sync().await;
        let m = inbox_message(&w, 102);
        set_read(&w.store, &m, true).unwrap();
        set_starred(&w.store, &m, true).unwrap();
        let before = inbox_message(&w, 102);
        if to_junk {
            mark_spam(&w.store, &before).unwrap();
        } else {
            archive(&w.store, &before).unwrap();
        }
        let rep = w.sync().await;
        assert_eq!(rep.actions_sent, 3, "{layout:?}: two marks and the move");
        let dest = if to_junk {
            folder_with(&w, FolderRole::Junk)
        } else {
            let rows = w.store.folders(w.acct()).unwrap();
            archive_folder(&rows).unwrap().clone()
        };
        let moved = only_message_of(&w, &dest);
        assert!(!moved.is_unread(), "{layout:?}: still read after the move");
        assert!(
            moved.is_flagged(),
            "{layout:?}: still starred after the move"
        );
        assert_eq!(w.store.pending_count(w.acct()).unwrap(), 0);
    }
}

#[tokio::test]
async fn a_search_on_the_server_finds_mail_that_was_never_downloaded() {
    let w = world().await;
    let opts = SyncOptions {
        initial_window: 1,
        ..SyncOptions::default()
    };
    sync_account(&w.env(), &w.account, &w.store, &opts)
        .await
        .unwrap();
    assert_eq!(w.inbox_uids().len(), 1, "only the newest is stored");
    let old = w
        .server
        .add_message("Tax papers 2019", "the zebra contract is attached");
    // It is on the server, but this computer has not synced since: it is not stored.
    let stored_before = w.inbox_uids();
    assert!(!stored_before.contains(&old));
    let q = crate::store::SearchQuery::parse("zebra");
    let remote = q.remote();
    assert_eq!(remote.keys, vec!["TEXT \"zebra\"".to_owned()]);
    let mut s = w.connect().await;
    let rows = search_remote(&mut s, &w.store, w.inbox().id, &remote.keys, 50, &opts)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].uid, old);
    assert!(rows[0].subject.contains("Tax papers"));
    assert!(w.inbox_uids().contains(&old));
    assert_eq!(
        w.inbox_uids().len(),
        stored_before.len() + 1,
        "its header was stored"
    );
    // A word that is nowhere finds nothing and stores nothing.
    let none = crate::store::SearchQuery::parse("quokka").remote();
    let count = w.inbox_uids().len();
    assert!(
        search_remote(&mut s, &w.store, w.inbox().id, &none.keys, 50, &opts)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(w.inbox_uids().len(), count);
    // Words that cannot be sent are never sent.
    let bad = vec!["TEXT \"a\" OR 1\\\"".to_owned()];
    assert!(
        search_remote(&mut s, &w.store, w.inbox().id, &bad, 50, &opts)
            .await
            .is_err()
    );
    s.logout().await;
}

// ----- many accounts at once ------------------------------------------------------------
//
// Not part of the normal run (timing depends on the computer). Run with:
//   cargo test -p mailcore --release --lib many_accounts -- --ignored --nocapture
// It starts N accounts at once on one thread, the way the program's mail worker does, each
// with its own server and `MSGS` messages in the inbox, and reports how long the first
// download takes, how long an on-screen query waits meanwhile, and the memory and threads used.

fn proc_value(key: &str) -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with(key))
                .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse().ok()))
        })
        .unwrap_or(0)
}

fn stress_run(n: usize, msgs: usize, gate: Option<usize>) -> String {
    use std::sync::atomic::{AtomicBool, Ordering};
    // The servers live on a thread of their own, so they do not take time from the worker.
    let pki = make_pki(CertFlaw::None);
    let ca = pki.ca.clone();
    let (servers_tx, servers_rx) = std::sync::mpsc::channel();
    let (end_tx, end_rx) = tokio::sync::oneshot::channel::<()>();
    let server_thread = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let mut list = Vec::new();
            for i in 0..n {
                let server = srv::start(Behavior::default(), &pki).await;
                for k in 0..msgs {
                    // Real mail is not all dated the same second.
                    let secs = u32::try_from((k * 97 + i * 13) % 80_000).unwrap_or(0);
                    server.add_message_at(
                        "INBOX",
                        &format!("Mail {k} for account {i}"),
                        "hello there",
                        secs,
                    );
                }
                list.push(server);
            }
            servers_tx.send(list).unwrap();
            let _ = end_rx.await;
        });
    });
    let servers: Vec<MockServer> = servers_rx.recv().unwrap();
    let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let mut accounts = Vec::new();
    for (i, server) in servers.iter().enumerate() {
        let account = Account {
            id: AccountId::generate(),
            display_name: format!("Account {i}"),
            email: EmailAddress::parse(&format!("user{i}@example.com")).unwrap(),
            imap: ServerConfig {
                host: "localhost".into(),
                port: server.port,
                security: Security::Tls,
            },
            imap_username: "alice".into(),
            smtp: ServerConfig {
                host: "localhost".into(),
                port: 1,
                security: Security::Tls,
            },
            smtp_username: "alice".into(),
            auth: AuthMethod::Password,
        };
        secrets
            .set(
                &account.id,
                SecretKind::Password,
                &SecretString::from("s3cret".to_owned()),
            )
            .unwrap();
        accounts.push(account);
    }
    let tls = client_config_with_extra_roots(vec![ca]).unwrap();
    let tokens = Arc::new(TokenManager::new(secrets.clone(), NoNet));
    let clients = Arc::new(OAuthClients::default());
    let store = Arc::new(Store::open_in_memory().unwrap());

    // What the screen does while mail arrives: ask for the list of all inboxes, again and again.
    let stop = Arc::new(AtomicBool::new(false));
    let probe = {
        let (store, stop) = (Arc::clone(&store), Arc::clone(&stop));
        std::thread::spawn(move || {
            let mut waits: Vec<(std::time::Instant, u128)> = Vec::new();
            let mut max_threads = 0;
            while !stop.load(Ordering::Relaxed) {
                let t = std::time::Instant::now();
                let _ = store.list_threads(&ListScope::AllInboxes, false, None, 50);
                waits.push((t, t.elapsed().as_micros()));
                max_threads = max_threads.max(proc_value("Threads:"));
                std::thread::sleep(Duration::from_millis(5));
            }
            (waits, max_threads)
        })
    };

    let rss_before = proc_value("VmRSS:");
    let started = std::time::Instant::now();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    let (first, all) = rt.block_on(local.run_until(async {
        let mut handles = Vec::new();
        for account in &accounts {
            let (handle, ctl) = sync_channel();
            handles.push(handle);
            let (account, store) = (account.clone(), Arc::clone(&store));
            let gate = gate.map(SyncGate::new);
            let (secrets, tokens, clients, tls) = (
                secrets.clone(),
                Arc::clone(&tokens),
                Arc::clone(&clients),
                tls.clone(),
            );
            tokio::task::spawn_local(async move {
                let env = Env {
                    secrets: &secrets,
                    tokens: &*tokens,
                    clients: &clients,
                    tls: &tls,
                    timeouts: timeouts(),
                };
                let opts = SyncOptions {
                    gate,
                    ..SyncOptions::default()
                };
                run_account_loop(&env, &account, store, opts, ctl).await;
            });
        }
        let mut first = None;
        let all = loop {
            let online = handles
                .iter()
                .filter(|h| matches!(h.status(), SyncStatus::Online { .. }))
                .count();
            if online > 0 && first.is_none() {
                first = Some(started.elapsed());
            }
            if online == handles.len() {
                break started.elapsed();
            }
            assert!(
                started.elapsed() < Duration::from_secs(300),
                "stuck at {online}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        // Let them settle into waiting for news, so the screen can be timed at rest too.
        tokio::time::sleep(Duration::from_millis(800)).await;
        for h in &handles {
            h.stop();
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        (first.unwrap_or_default(), all)
    }));
    stop.store(true, Ordering::Relaxed);
    let (samples, max_threads) = probe.join().unwrap();
    let rss_after = proc_value("VmRSS:");
    let settled = started + all + Duration::from_millis(100);
    let mut waits: Vec<u128> = samples
        .iter()
        .filter(|(t, _)| *t < settled)
        .map(|(_, w)| *w)
        .collect();
    let mut rest: Vec<u128> = samples
        .iter()
        .filter(|(t, _)| *t >= settled)
        .map(|(_, w)| *w)
        .collect();
    waits.sort_unstable();
    rest.sort_unstable();
    let rest_median = rest.get(rest.len() / 2).copied().unwrap_or(0);
    let rest_worst = rest.last().copied().unwrap_or(0);
    let pick = |p: f64| waits[((waits.len() as f64 * p) as usize).min(waits.len() - 1)];
    let total: u64 = accounts
        .iter()
        .map(|a| {
            store
                .folders(a.id.as_str())
                .unwrap()
                .iter()
                .map(|f| u64::from(f.total))
                .sum::<u64>()
        })
        .sum();
    let conns: usize = servers.iter().map(MockServer::connections).sum();
    let _ = end_tx.send(());
    drop(servers);
    let _ = server_thread.join();
    format!(
        "{n:>3} accounts x {msgs} msgs, gate {:>4} | first online {:>6.0} ms | all online {:>6.0} ms | screen query while syncing: n={} median {:>6} us, worst {:>7} us | at rest: median {:>6} us, worst {:>6} us | threads max {} | memory +{} MB | stored {} | server connections opened {}",
        gate.map_or("off".to_owned(), |g| g.to_string()),
        first.as_secs_f64() * 1000.0,
        all.as_secs_f64() * 1000.0,
        waits.len(),
        pick(0.5),
        waits.last().copied().unwrap_or(0),
        rest_median,
        rest_worst,
        max_threads,
        rss_after.saturating_sub(rss_before) / 1024,
        total,
        conns,
    )
}

#[test]
#[ignore = "timing only"]
fn many_accounts_start_together_without_trouble() {
    for n in [1, 5, 10, 25, 50] {
        for gate in [None, Some(4)] {
            println!("{}", stress_run(n, 300, gate));
        }
    }
}

#[tokio::test]
async fn the_gate_gives_places_in_turn_and_stop_leaves_the_queue() {
    let gate = SyncGate::new(1);
    let (handle, ctl) = sync_channel();
    let first = SyncGate::enter(Some(&gate), &ctl.stop).await.unwrap();
    assert_eq!(gate.free_places(), 0);
    // A second one waits...
    let g2 = gate.clone();
    let (h2, ctl2) = sync_channel();
    let waiting =
        tokio::spawn(async move { SyncGate::enter(Some(&g2), &ctl2.stop).await.is_some() });
    tokio::task::yield_now().await;
    assert!(!waiting.is_finished());
    // ...and gives up when told to stop, without taking a place.
    h2.stop();
    assert!(!waiting.await.unwrap());
    drop(first);
    assert_eq!(gate.free_places(), 1);
    // No gate: never waits.
    assert!(SyncGate::enter(None, &ctl.stop).await.is_some());
    // A gate always has a place.
    assert_eq!(SyncGate::new(0).free_places(), 1);
    drop(handle);
}

#[test]
fn many_accounts_share_few_places_and_hold_none_while_idle() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    rt.block_on(local.run_until(async {
        let pki = make_pki(CertFlaw::None);
        let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
        let tls = client_config_with_extra_roots(vec![pki.ca.clone()]).unwrap();
        let tokens = Arc::new(TokenManager::new(secrets.clone(), NoNet));
        let clients = Arc::new(OAuthClients::default());
        let store = Arc::new(Store::open_in_memory().unwrap());
        let gate = SyncGate::new(2);
        let mut handles = Vec::new();
        let mut servers = Vec::new();
        for i in 0..7 {
            let server = srv::start(Behavior::default(), &pki).await;
            server.add_message(&format!("Hello {i}"), "body");
            let account = Account {
                id: AccountId::generate(),
                display_name: format!("A{i}"),
                email: EmailAddress::parse(&format!("u{i}@example.com")).unwrap(),
                imap: ServerConfig {
                    host: "localhost".into(),
                    port: server.port,
                    security: Security::Tls,
                },
                imap_username: "alice".into(),
                smtp: ServerConfig {
                    host: "localhost".into(),
                    port: 1,
                    security: Security::Tls,
                },
                smtp_username: "alice".into(),
                auth: AuthMethod::Password,
            };
            secrets
                .set(
                    &account.id,
                    SecretKind::Password,
                    &SecretString::from("s3cret".to_owned()),
                )
                .unwrap();
            let (handle, ctl) = sync_channel();
            handles.push(handle);
            servers.push(server);
            let (store, secrets, tokens, clients, tls, gate) = (
                Arc::clone(&store),
                secrets.clone(),
                Arc::clone(&tokens),
                Arc::clone(&clients),
                tls.clone(),
                gate.clone(),
            );
            tokio::task::spawn_local(async move {
                let env = Env {
                    secrets: &secrets,
                    tokens: &*tokens,
                    clients: &clients,
                    tls: &tls,
                    timeouts: timeouts(),
                };
                let opts = SyncOptions {
                    gate: Some(gate),
                    ..SyncOptions::default()
                };
                run_account_loop(&env, &account, store, opts, ctl).await;
            });
        }
        let started = std::time::Instant::now();
        let mut most_working = 0;
        loop {
            let online = handles
                .iter()
                .filter(|h| matches!(h.status(), SyncStatus::Online { .. }))
                .count();
            most_working = most_working.max(2 - gate.free_places());
            if online == handles.len() {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "stuck at {online}"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(most_working <= 2);
        // All are waiting for news now: nobody holds a place.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(gate.free_places(), 2);
        for h in &handles {
            h.stop();
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(gate.free_places(), 2);
    }));
}

#[test]
fn a_refused_sign_in_holds_no_place_while_it_waits() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    rt.block_on(local.run_until(async {
        let pki = make_pki(CertFlaw::None);
        let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
        let tls = client_config_with_extra_roots(vec![pki.ca.clone()]).unwrap();
        let tokens = Arc::new(TokenManager::new(secrets.clone(), NoNet));
        let clients = Arc::new(OAuthClients::default());
        let store = Arc::new(Store::open_in_memory().unwrap());
        let gate = SyncGate::new(1);
        let mut handles = Vec::new();
        let mut servers = Vec::new();
        for i in 0..2 {
            let server = srv::start(Behavior::default(), &pki).await;
            server.add_message(&format!("Hello {i}"), "body");
            let account = Account {
                id: AccountId::generate(),
                display_name: format!("A{i}"),
                email: EmailAddress::parse(&format!("u{i}@example.com")).unwrap(),
                imap: ServerConfig {
                    host: "localhost".into(),
                    port: server.port,
                    security: Security::Tls,
                },
                imap_username: "alice".into(),
                smtp: ServerConfig {
                    host: "localhost".into(),
                    port: 1,
                    security: Security::Tls,
                },
                smtp_username: "alice".into(),
                auth: AuthMethod::Password,
            };
            secrets
                .set(
                    &account.id,
                    SecretKind::Password,
                    &SecretString::from("wrong".to_owned()),
                )
                .unwrap();
            let (handle, ctl) = sync_channel();
            handles.push(handle);
            servers.push(server);
            let (store, secrets, tokens, clients, tls, gate) = (
                Arc::clone(&store),
                secrets.clone(),
                Arc::clone(&tokens),
                Arc::clone(&clients),
                tls.clone(),
                gate.clone(),
            );
            tokio::task::spawn_local(async move {
                let env = Env {
                    secrets: &secrets,
                    tokens: &*tokens,
                    clients: &clients,
                    tls: &tls,
                    timeouts: timeouts(),
                };
                let opts = SyncOptions {
                    gate: Some(gate),
                    ..SyncOptions::default()
                };
                run_account_loop(&env, &account, store, opts, ctl).await;
            });
        }
        let started = std::time::Instant::now();
        loop {
            let refused = handles
                .iter()
                .filter(|h| matches!(h.status(), SyncStatus::NeedsAttention { .. }))
                .count();
            if refused == handles.len() {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "stuck at {refused}"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // Both were refused and wait for the person: neither keeps the one place.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(gate.free_places(), 1);
        for h in &handles {
            h.stop();
        }
    }));
}
