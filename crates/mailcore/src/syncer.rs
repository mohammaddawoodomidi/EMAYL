// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Keeps the local database ([`crate::store`]) in step with an IMAP account.
//!
//! The rules follow RFC 4549 ("disconnected IMAP"): the server is the truth,
//! the local copy is a cache, and the only thing that exists solely here is the
//! queue of actions waiting to be sent (see `store::pending`).
//!
//! One pass ([`sync_session`]) does, in order:
//!
//! 1. read the folder list and record it;
//! 2. send waiting actions (read/starred/move/delete) to the server;
//! 3. for each folder: compare `UIDVALIDITY`/`UIDNEXT`/`HIGHESTMODSEQ` with what
//!    was saved ([`crate::imap::sync::plan`]), download headers of new mail
//!    (newest first), notice messages that disappeared, and copy flag changes.
//!
//! A first download only takes the newest [`SyncOptions::initial_window`]
//! messages of each folder; older ones come on request ([`load_older`]).
//! Message bodies are downloaded when opened ([`fetch_body`]).
//!
//! A folder's saved state is updated only after its messages are stored, so an
//! interrupted pass is simply repeated (storing is idempotent).
//!
//! The background loop ([`run_account_loop`]) keeps one connection open and
//! waits with IDLE; it backs off after failures and never retries a rejected
//! password on its own (repeated wrong logins can lock an account).

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, watch};

use crate::Error;
use crate::account::Account;
use crate::imap::sync::{self as plan_mod, FlagSync, LocalFolderState, SyncPlan};
use crate::imap::{FlagChange, FolderRole, ImapSession, MessageFlags, connect_account};
use crate::net::{ConnError, FailureKind};
use crate::oauth::TokenTransport;
use crate::retry::{RetryPolicy, random_unit};
use crate::rules::{Rule, RuleAction, decide};
use crate::sender::Env;
use crate::store::{FolderRow, FolderState, MessageRow, NewMessage, OpKind, Store};

/// Server errors that mean "this folder or command was refused" rather than
/// "the connection or login is broken".
fn is_refusal(e: &ConnError) -> bool {
    e.kind == FailureKind::Protocol
}

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error("{0}")]
    Server(#[from] ConnError),
    #[error("{0}")]
    Store(Error),
    #[error("the message is larger than the {0} byte download limit")]
    TooLarge(usize),
    #[error("the message no longer exists on the server")]
    Gone,
    #[error("the folder was renumbered on the server; refresh and try again")]
    FolderChanged,
    #[error("the message is still being moved to another folder; try again in a moment")]
    Moving,
}

impl From<Error> for SyncError {
    fn from(e: Error) -> Self {
        Self::Store(e)
    }
}

#[derive(Debug, Clone)]
pub struct SyncOptions {
    /// Newest messages fetched from the inbox on the first download.
    pub initial_window: usize,
    /// Newest messages fetched from every other folder on the first download.
    /// Kept small so the first pass ends quickly; the rest loads on request.
    pub other_window: usize,
    /// Headers requested per round trip.
    pub batch_size: usize,
    /// Gmail-style "All Mail" folders hold a copy of everything. They are downloaded (the newest
    /// part first, like every other folder) because that is where Gmail puts archived mail: skip
    /// them and archived mail is nowhere to be found in the program.
    pub include_all_mail: bool,
    pub max_message_bytes: usize,
    /// How long one IDLE lasts before it is renewed (servers drop idle clients
    /// after about 30 minutes; RFC 2177 says to renew before 29).
    pub idle_timeout: Duration,
    /// Used instead of IDLE when the server has none.
    pub poll_interval: Duration,
    /// Limits how many accounts connect and download at the same moment (shared by all of
    /// them). `None` means no limit.
    pub gate: Option<SyncGate>,
}

/// A shared limit on simultaneous work. Waiting for news (IDLE) costs nothing and holds no
/// place; only connecting and downloading does. With dozens of accounts that keeps the start-up
/// burst short, the database free for the window, and the providers' login limits unprovoked.
/// Places are given out in the order they were asked for.
#[derive(Debug, Clone)]
pub struct SyncGate(Arc<Semaphore>);

/// A place in the [`SyncGate`]; given back when dropped.
#[derive(Debug)]
pub struct SyncPermit(#[allow(dead_code)] Option<OwnedSemaphorePermit>);

impl SyncGate {
    /// At most `places` accounts work at once (at least one).
    pub fn new(places: usize) -> Self {
        Self(Arc::new(Semaphore::new(places.max(1))))
    }

    #[cfg(test)]
    pub(crate) fn free_places(&self) -> usize {
        self.0.available_permits()
    }

    /// Waits for a place (for work that has no stop signal of its own, such as a background
    /// download).
    pub async fn wait_turn(&self) -> SyncPermit {
        let got = Arc::clone(&self.0).acquire_owned().await;
        SyncPermit(got.ok())
    }

    /// Waits for a place. `None` when the loop was told to stop while waiting.
    async fn enter(gate: Option<&Self>, stop: &watch::Receiver<bool>) -> Option<SyncPermit> {
        let mut stop = stop.clone();
        let Some(gate) = gate else {
            return Some(SyncPermit(None));
        };
        tokio::select! {
            got = Arc::clone(&gate.0).acquire_owned() => got.ok().map(|p| SyncPermit(Some(p))),
            _ = stop.wait_for(|s| *s) => None,
        }
    }
}

impl Default for SyncOptions {
    fn default() -> Self {
        Self {
            initial_window: 1000,
            other_window: 200,
            batch_size: 100,
            include_all_mail: true,
            max_message_bytes: crate::store::MAX_CACHED_MESSAGE_BYTES,
            idle_timeout: Duration::from_secs(25 * 60),
            poll_interval: Duration::from_secs(5 * 60),
            gate: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderProblem {
    pub folder: String,
    pub error: String,
}

/// A change the server would not accept. The mail stays where it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DroppedAction {
    /// For example `move a message to “Archive”`.
    pub what: String,
    /// What the server said.
    pub reason: String,
}

impl DroppedAction {
    /// The sentence shown to the person.
    pub fn sentence(&self) -> String {
        format!(
            "Your mail provider did not accept this change: {}. The message stays where it was. ({})",
            self.what, self.reason
        )
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub folders_synced: usize,
    pub new_messages: usize,
    pub removed_messages: usize,
    pub flag_changes: usize,
    /// New messages a filter rule did something with.
    pub filtered: usize,
    pub actions_sent: usize,
    pub actions_dropped: usize,
    /// What the server refused for good, in words the person can read.
    pub dropped: Vec<DroppedAction>,
    /// Folders the server renumbered (their cache was rebuilt).
    pub rebuilt_folders: Vec<String>,
    /// Folders that could not be synced this time (others were).
    pub folder_problems: Vec<FolderProblem>,
}

/// How far a pass has got; shown while the first download runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncProgress {
    /// The folder being downloaded (empty before the first one starts).
    pub folder: String,
    pub folders_done: usize,
    pub folders_total: usize,
    /// Messages stored so far from this folder, and how many it will take.
    pub messages_done: usize,
    pub messages_total: usize,
    /// Every message stored since the pass began (changes whenever mail arrives).
    pub stored_total: usize,
}

/// Receives progress; the loop turns it into [`SyncStatus::Syncing`].
type ProgressSink<'a> = &'a mut (dyn FnMut(&SyncProgress) + Send);

struct Tracker<'a> {
    now: SyncProgress,
    sink: ProgressSink<'a>,
}

impl Tracker<'_> {
    fn publish(&mut self) {
        (self.sink)(&self.now);
    }
}

/// The order folders are downloaded in: what people open first comes first, and
/// the folders they rarely open (spam, bin) come last.
fn sync_priority(role: FolderRole) -> u8 {
    match role {
        FolderRole::Inbox => 0,
        FolderRole::Sent => 1,
        FolderRole::Drafts => 2,
        FolderRole::Archive => 3,
        FolderRole::Other => 4,
        FolderRole::Junk => 5,
        FolderRole::Trash => 6,
        FolderRole::All | FolderRole::Flagged | FolderRole::Important => 7,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncScope {
    /// Every folder.
    All,
    /// Only the inbox (after an IDLE wake-up).
    InboxOnly,
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// Runs a blocking store call off the async threads.
async fn db<R: Send + 'static>(
    store: &Arc<Store>,
    f: impl FnOnce(&Store) -> crate::Result<R> + Send + 'static,
) -> Result<R, SyncError> {
    let s = Arc::clone(store);
    tokio::task::spawn_blocking(move || f(&s))
        .await
        .map_err(|e| SyncError::Store(Error::Database(format!("background task failed: {e}"))))?
        .map_err(SyncError::Store)
}

fn should_sync(f: &FolderRow, opts: &SyncOptions) -> bool {
    f.selectable
        && f.role != FolderRole::Flagged
        && f.role != FolderRole::Important
        && (f.role != FolderRole::All || opts.include_all_mail)
}

/// Connects and runs one full pass.
pub async fn sync_account<T: TokenTransport>(
    env: &Env<'_, T>,
    account: &Account,
    store: &Arc<Store>,
    opts: &SyncOptions,
) -> Result<SyncReport, SyncError> {
    let mut session = connect_account(
        account,
        env.secrets,
        env.tokens,
        env.clients,
        env.tls,
        env.timeouts,
    )
    .await?;
    let r = sync_session(
        &mut session,
        account.id.as_str(),
        store,
        opts,
        SyncScope::All,
    )
    .await;
    session.logout().await;
    r
}

/// One pass over an open session.
pub async fn sync_session(
    session: &mut ImapSession,
    account: &str,
    store: &Arc<Store>,
    opts: &SyncOptions,
    scope: SyncScope,
) -> Result<SyncReport, SyncError> {
    sync_session_reporting(session, account, store, opts, scope, &mut |_| {}).await
}

/// [`sync_session`], telling `progress` how far it has got after every batch.
pub async fn sync_session_reporting(
    session: &mut ImapSession,
    account: &str,
    store: &Arc<Store>,
    opts: &SyncOptions,
    scope: SyncScope,
    progress: ProgressSink<'_>,
) -> Result<SyncReport, SyncError> {
    let mut report = SyncReport::default();
    let mut track = Tracker {
        now: SyncProgress::default(),
        sink: progress,
    };
    let acct = account.to_owned();
    let mut rows = if scope == SyncScope::All {
        let listed = session.list_folders().await?;
        db(store, move |s| s.upsert_folders(&acct, &listed, true)).await?
    } else {
        db(store, move |s| s.folders(&acct)).await?
    };

    // 1. Waiting actions first, so the server agrees with what the person did.
    let acct = account.to_owned();
    let mut ctx = Replay {
        folders: rows.clone(),
        touched: HashSet::new(),
        created_folder: false,
    };
    for fid in db(store, move |s| s.folders_with_pending(&acct)).await? {
        let Some(row) = rows.iter().find(|r| r.id == fid) else {
            continue;
        };
        match replay_folder(session, store, row, &mut report, &mut ctx).await {
            Ok(()) => {}
            Err(SyncError::Server(e)) if is_refusal(&e) => {
                report.folder_problems.push(FolderProblem {
                    folder: row.display_name.clone(),
                    error: e.to_string(),
                })
            }
            Err(e) => return Err(e),
        }
    }

    // A folder made for the person (the first archive) is listed now, so it is known by name.
    let (moved_to, created_folder) = (ctx.touched, ctx.created_folder);
    if created_folder {
        let listed = session.list_folders().await?;
        let acct = account.to_owned();
        rows = db(store, move |s| s.upsert_folders(&acct, &listed, true)).await?;
    }

    // An archive folder exists now (made by us or by the person): archiving works here.
    if archive_folder(&rows).is_some() {
        let acct = account.to_owned();
        db(store, move |s| s.set_archive_blocked(&acct, false)).await?;
    }

    // 2. Folders, the ones people open first before the rest. A folder that mail was just moved
    // into is always included, so what was archived shows up at once and not at the next full pass.
    let mut todo: Vec<&FolderRow> = rows
        .iter()
        .filter(|r| should_sync(r, opts))
        .filter(|r| {
            scope == SyncScope::All || r.role == FolderRole::Inbox || moved_to.contains(&r.raw_name)
        })
        .collect();
    todo.sort_by_key(|r| sync_priority(r.role));
    track.now.folders_total = todo.len();
    track.publish();
    for row in todo {
        track.now.folder = row.display_name.clone();
        track.now.messages_done = 0;
        track.now.messages_total = 0;
        track.publish();
        let result = sync_folder(session, store, row.id, opts, &mut report, &mut track).await;
        track.now.folders_done += 1;
        track.publish();
        match result {
            Ok(()) => report.folders_synced += 1,
            Err(SyncError::Server(e)) if is_refusal(&e) => {
                report.folder_problems.push(FolderProblem {
                    folder: row.display_name.clone(),
                    error: e.to_string(),
                })
            }
            Err(e) => return Err(e),
        }
    }
    Ok(report)
}

/// What the replay of waiting actions needs to know and report back.
struct Replay {
    /// The account's folders as listed at the start of the pass.
    folders: Vec<FolderRow>,
    /// Folders that must be looked at in this pass: where mail was moved to, and where a refused
    /// change left mail that has to be shown again.
    touched: HashSet<String>,
    created_folder: bool,
}

impl Replay {
    fn knows(&self, raw_name: &str) -> bool {
        self.folders.iter().any(|f| f.raw_name == raw_name)
    }
}

/// Server answers that mean "not now" rather than "no". Such a change is tried again.
fn looks_temporary(text: &str) -> bool {
    let t = text.to_ascii_uppercase();
    ["[UNAVAILABLE]", "[INUSE]", "TEMPORAR", "TRY AGAIN", "LOCK"]
        .iter()
        .any(|m| t.contains(m))
}

fn says_already_exists(e: &ConnError) -> bool {
    e.to_string().to_ascii_uppercase().contains("ALREADYEXISTS")
}

fn describe(op: &crate::store::PendingOp) -> String {
    match op.kind {
        OpKind::Move => format!(
            "move a message to “{}”",
            crate::imap::folder::pretty_name(&op.arg)
        ),
        OpKind::Expunge => "delete a message for good".to_owned(),
        OpKind::AddFlag | OpKind::RemoveFlag => "save a mark on a message".to_owned(),
    }
}

async fn replay_folder(
    session: &mut ImapSession,
    store: &Arc<Store>,
    row: &FolderRow,
    report: &mut SyncReport,
    ctx: &mut Replay,
) -> Result<(), SyncError> {
    let fid = row.id;
    let ops = db(store, move |s| s.pending_for_folder(fid)).await?;
    if ops.is_empty() {
        return Ok(());
    }
    let remote = session.select(&row.raw_name).await?;
    if row.uid_validity != Some(remote.uid_validity) {
        // The UIDs these actions name no longer exist; the folder sync that follows (it is made
        // sure to run) rebuilds the folder and drops them.
        ctx.touched.insert(row.raw_name.clone());
        return Ok(());
    }
    for op in ops {
        let uid = op.uid.to_string();
        let mut create_refused = false;
        let res = match op.kind {
            OpKind::AddFlag => session.change_flag(&uid, &op.arg, FlagChange::Add).await,
            OpKind::RemoveFlag => session.change_flag(&uid, &op.arg, FlagChange::Remove).await,
            OpKind::Move => {
                let mut r = session.move_to(&uid, &op.arg).await.map(|_| ());
                // A destination that is not in the folder list is the archive folder of an
                // account that has none: make it, once, and try again (it may also exist already
                // under a name we did not recognise).
                if matches!(&r, Err(e) if is_refusal(e)) && !ctx.knows(&op.arg) {
                    match session.create_folder(&op.arg).await {
                        Ok(()) => ctx.created_folder = true,
                        Err(e) if is_refusal(&e) && says_already_exists(&e) => {
                            ctx.created_folder = true;
                        }
                        Err(e) if is_refusal(&e) => create_refused = true,
                        Err(e) => return Err(e.into()),
                    }
                    if !create_refused {
                        r = session.move_to(&uid, &op.arg).await.map(|_| ());
                    }
                }
                if r.is_ok() {
                    ctx.touched.insert(op.arg.clone());
                }
                r
            }
            OpKind::Expunge => session.expunge_uids(&uid).await.map(|_| ()),
        };
        match res {
            Ok(()) => {
                db(store, move |s| s.complete_op(op.id)).await?;
                report.actions_sent += 1;
            }
            Err(e) if is_refusal(&e) => {
                // The server said no (target folder missing, message gone...).
                let text = e.to_string();
                if create_refused {
                    // The provider does not let a folder be made, so archiving cannot work on
                    // this account until it has an archive folder of its own.
                    let acct = row.account.clone();
                    db(store, move |s| s.set_archive_blocked(&acct, true)).await?;
                }
                // A change the server refuses for good is dropped at once: waiting would only
                // leave "sending a change" on the screen for a change that cannot happen.
                let keep_trying = if looks_temporary(&text) { 3 } else { 1 };
                let what = describe(&op);
                let shown = text.clone();
                let dropped = db(store, move |s| s.fail_op(op.id, &text, keep_trying)).await?;
                if dropped {
                    report.actions_dropped += 1;
                    report.dropped.push(DroppedAction {
                        what,
                        reason: shown,
                    });
                    // The message is still on the server: look at its folder again so that it
                    // shows up where it was.
                    ctx.touched.insert(row.raw_name.clone());
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Downloads the headers of `uids` (newest first, in batches) and stores them.
/// Only messages that were asked for are kept, whatever the server sends.
async fn fetch_and_store(
    session: &mut ImapSession,
    store: &Arc<Store>,
    folder_id: i64,
    uids: &[u32],
    batch: usize,
    track: &mut Tracker<'_>,
) -> Result<usize, SyncError> {
    let wanted: HashSet<u32> = uids.iter().copied().collect();
    let mut stored = 0;
    track.now.messages_done = 0;
    track.now.messages_total = uids.len();
    track.publish();
    for set in plan_mod::newest_first_batches(uids, batch) {
        let sums = session.fetch_headers(&set).await?;
        let msgs: Vec<NewMessage> = sums
            .iter()
            .filter(|s| wanted.contains(&s.uid))
            .map(NewMessage::from_summary)
            .collect();
        let n = db(store, move |s| s.insert_messages(folder_id, &msgs)).await?;
        stored += n;
        track.now.messages_done = (track.now.messages_done + sums.len()).min(uids.len());
        track.now.stored_total += n;
        track.publish();
    }
    Ok(stored)
}

async fn blocked_uids(store: &Arc<Store>, folder_id: i64) -> Result<HashSet<u32>, SyncError> {
    let ops = db(store, move |s| s.pending_for_folder(folder_id)).await?;
    Ok(ops
        .into_iter()
        .filter(|o| matches!(o.kind, OpKind::Move | OpKind::Expunge))
        .map(|o| o.uid)
        .collect())
}

async fn sync_folder(
    session: &mut ImapSession,
    store: &Arc<Store>,
    folder_id: i64,
    opts: &SyncOptions,
    report: &mut SyncReport,
    track: &mut Tracker<'_>,
) -> Result<(), SyncError> {
    let Some(mut row) = db(store, move |s| s.folder(folder_id)).await? else {
        return Ok(());
    };
    let remote = session.select(&row.raw_name).await?;
    let local = match (row.uid_validity, row.uid_next) {
        (Some(v), Some(n)) => Some(LocalFolderState {
            uid_validity: v,
            uid_next: n,
            highest_modseq: row.highest_modseq,
        }),
        _ => None,
    };
    let mut plan = plan_mod::plan(local, remote);
    if plan == SyncPlan::Reset {
        db(store, move |s| s.reset_folder(folder_id)).await?;
        report.rebuilt_folders.push(row.display_name.clone());
        row.floor_uid = 1;
        plan = SyncPlan::Initial;
    }
    let local_uids = db(store, move |s| s.uids_in_folder(folder_id)).await?;
    let blocked = blocked_uids(store, folder_id).await?;
    let mut floor = row.floor_uid.max(1);

    match plan {
        SyncPlan::Reset => {}
        SyncPlan::Initial => {
            let mut all = session.uid_search_all().await?;
            all.sort_unstable();
            all.dedup();
            let size = if row.role == FolderRole::Inbox {
                opts.initial_window
            } else {
                opts.other_window
            };
            let window: Vec<u32> = all.iter().rev().take(size).copied().collect();
            floor = if all.len() <= size {
                1
            } else {
                window.last().copied().unwrap_or(1)
            };
            let have: HashSet<u32> = local_uids.iter().copied().collect();
            let added: Vec<u32> = window
                .into_iter()
                .filter(|u| !have.contains(u) && !blocked.contains(u))
                .collect();
            report.new_messages +=
                fetch_and_store(session, store, folder_id, &added, opts.batch_size, track).await?;
        }
        SyncPlan::Incremental { new_from, flags } => {
            let need_search = new_from.is_some()
                || flags != FlagSync::Skip
                || floor > 1
                || usize::try_from(remote.exists).unwrap_or(usize::MAX) != local_uids.len();
            if need_search {
                let mut all = session.uid_search_all().await?;
                all.sort_unstable();
                all.dedup();
                let window: Vec<u32> = all.iter().copied().filter(|u| *u >= floor).collect();
                let diff = plan_mod::diff_uids(&local_uids, &window);
                let added: Vec<u32> = diff
                    .added
                    .into_iter()
                    .filter(|u| !blocked.contains(u))
                    .collect();
                let new_uids = added.clone();
                report.new_messages +=
                    fetch_and_store(session, store, folder_id, &added, opts.batch_size, track)
                        .await?;
                if row.role == FolderRole::Inbox && !new_uids.is_empty() {
                    report.filtered += db(store, move |s| {
                        Ok(apply_rules_to_uids(s, folder_id, &new_uids))
                    })
                    .await?;
                }
                // A cached message is "removed" only if it is absent from the whole
                // server list (not merely below the window).
                let on_server: HashSet<u32> = all.into_iter().collect();
                let gone: Vec<u32> = local_uids
                    .iter()
                    .copied()
                    .filter(|u| !on_server.contains(u))
                    .collect();
                if !gone.is_empty() {
                    report.removed_messages +=
                        db(store, move |s| s.delete_uids(folder_id, &gone)).await?;
                }
            }
            let since = match flags {
                FlagSync::Skip => None,
                FlagSync::ChangedSince(m) => Some(Some(m)),
                FlagSync::Full => Some(None),
            };
            if let Some(since) = since {
                let updates: Vec<(u32, MessageFlags)> = session
                    .fetch_flags(since)
                    .await?
                    .into_iter()
                    .map(|u| (u.uid, u.flags))
                    .collect();
                report.flag_changes +=
                    db(store, move |s| s.apply_flag_updates(folder_id, &updates)).await?;
            }
        }
    }

    let state = FolderState {
        uid_validity: remote.uid_validity,
        uid_next: remote.uid_next,
        highest_modseq: remote.highest_modseq,
        floor_uid: floor,
        last_synced: now_secs(),
    };
    db(store, move |s| s.set_folder_state(folder_id, state)).await?;
    // The real messages are in: the stand-ins of finished moves can go.
    db(store, move |s| s.clear_finished_placeholders(folder_id)).await?;
    Ok(())
}

/// Fetches up to `count` older messages of a folder that the first download left out.
/// Returns how many were added (0 means nothing older is left).
pub async fn load_older(
    session: &mut ImapSession,
    store: &Arc<Store>,
    folder_id: i64,
    count: usize,
    opts: &SyncOptions,
) -> Result<usize, SyncError> {
    let Some(row) = db(store, move |s| s.folder(folder_id)).await? else {
        return Err(SyncError::Store(Error::NotFound("folder".into())));
    };
    let (Some(validity), Some(next)) = (row.uid_validity, row.uid_next) else {
        return Err(SyncError::FolderChanged);
    };
    if row.floor_uid <= 1 {
        return Ok(0);
    }
    let remote = session.select(&row.raw_name).await?;
    if remote.uid_validity != validity {
        return Err(SyncError::FolderChanged);
    }
    let mut all = session.uid_search_all().await?;
    all.sort_unstable();
    all.dedup();
    let older: Vec<u32> = all
        .iter()
        .rev()
        .copied()
        .filter(|u| *u < row.floor_uid)
        .collect();
    let take: Vec<u32> = older.iter().take(count.max(1)).copied().collect();
    let new_floor = if older.len() <= take.len() {
        1
    } else {
        take.last().copied().unwrap_or(1)
    };
    let mut quiet = |_: &SyncProgress| {};
    let mut track = Tracker {
        now: SyncProgress::default(),
        sink: &mut quiet,
    };
    let added = fetch_and_store(
        session,
        store,
        folder_id,
        &take,
        opts.batch_size,
        &mut track,
    )
    .await?;
    let state = FolderState {
        uid_validity: validity,
        uid_next: next,
        highest_modseq: row.highest_modseq,
        floor_uid: new_floor,
        last_synced: row.last_synced.unwrap_or_else(now_secs),
    };
    db(store, move |s| s.set_folder_state(folder_id, state)).await?;
    Ok(added)
}

/// Asks the server which messages of a folder match a search (`RemoteSearch::keys`), downloads
/// the headers of the newest `cap` of them that are not stored yet, and returns those messages
/// (the newest first, stored or not before). Only reads from the server.
pub async fn search_remote(
    session: &mut ImapSession,
    store: &Arc<Store>,
    folder_id: i64,
    keys: &[String],
    cap: usize,
    opts: &SyncOptions,
) -> Result<Vec<MessageRow>, SyncError> {
    let Some(row) = db(store, move |s| s.folder(folder_id)).await? else {
        return Err(SyncError::Store(Error::NotFound("folder".into())));
    };
    let Some(validity) = row.uid_validity else {
        return Err(SyncError::FolderChanged);
    };
    let remote = session.select(&row.raw_name).await?;
    if remote.uid_validity != validity {
        return Err(SyncError::FolderChanged);
    }
    let mut found = session.uid_search_keys(keys).await?;
    found.sort_unstable();
    found.dedup();
    let newest: Vec<u32> = found.iter().rev().copied().take(cap.max(1)).collect();
    // Messages that are being moved or deleted here are not shown again.
    let blocked = blocked_uids(store, folder_id).await?;
    let local: HashSet<u32> = db(store, move |s| s.uids_in_folder(folder_id))
        .await?
        .into_iter()
        .collect();
    let missing: Vec<u32> = newest
        .iter()
        .copied()
        .filter(|u| !local.contains(u) && !blocked.contains(u))
        .collect();
    if !missing.is_empty() {
        let mut quiet = |_: &SyncProgress| {};
        let mut track = Tracker {
            now: SyncProgress::default(),
            sink: &mut quiet,
        };
        fetch_and_store(
            session,
            store,
            folder_id,
            &missing,
            opts.batch_size,
            &mut track,
        )
        .await?;
    }
    let wanted: Vec<u32> = newest
        .into_iter()
        .filter(|u| !blocked.contains(u))
        .collect();
    let rows = db(store, move |s| {
        let mut out = Vec::new();
        for u in wanted {
            if let Some(m) = s.message_by_uid(folder_id, u)? {
                out.push(m);
            }
        }
        Ok(out)
    })
    .await?;
    Ok(rows)
}

/// Background download of the newest Inbox messages: how many, the largest one, the total.
pub const PREFETCH_COUNT: usize = 20;
pub const PREFETCH_MAX_MESSAGE_BYTES: u32 = 600 * 1024;
pub const PREFETCH_TOTAL_BYTES: u64 = 8 * 1024 * 1024;
/// Assumed size of a message whose size the server did not tell us.
const PREFETCH_UNKNOWN_SIZE: u64 = 100 * 1024;

/// Which messages of an account to download ahead of time so that opening them is instant:
/// the newest Inbox messages whose text is not stored yet, none large, within a total budget
/// (a message that does not fit is skipped, a smaller one after it may still fit).
pub fn prefetch_plan(store: &Store, account: &str) -> Vec<i64> {
    let mut chosen = Vec::new();
    let mut budget = PREFETCH_TOTAL_BYTES;
    for f in store.inbox_folders().unwrap_or_default() {
        if f.account != account {
            continue;
        }
        let ids = store
            .uncached_recent(f.id, PREFETCH_MAX_MESSAGE_BYTES, PREFETCH_COUNT)
            .unwrap_or_default();
        for id in ids {
            let size = store
                .message(id)
                .ok()
                .flatten()
                .and_then(|m| m.size)
                .map_or(PREFETCH_UNKNOWN_SIZE, u64::from);
            if size <= budget {
                budget -= size;
                chosen.push(id);
            }
        }
    }
    chosen
}

/// Returns the raw message, downloading it first if it is not cached.
pub async fn fetch_body(
    session: &mut ImapSession,
    store: &Arc<Store>,
    message_id: i64,
    opts: &SyncOptions,
) -> Result<Vec<u8>, SyncError> {
    if let Some(raw) = db(store, move |s| s.body(message_id)).await? {
        return Ok(raw);
    }
    let Some(msg) = db(store, move |s| s.message(message_id)).await? else {
        return Err(SyncError::Gone);
    };
    // The size from the list is checked first: the library reads a message completely
    // into memory, so a hostile or huge one must be refused before it is requested.
    if msg
        .size
        .is_some_and(|sz| usize::try_from(sz).unwrap_or(usize::MAX) > opts.max_message_bytes)
    {
        return Err(SyncError::TooLarge(opts.max_message_bytes));
    }
    if crate::store::is_placeholder(msg.uid) {
        return Err(SyncError::Moving);
    }
    let folder_id = msg.folder_id;
    let Some(row) = db(store, move |s| s.folder(folder_id)).await? else {
        return Err(SyncError::Gone);
    };
    let remote = session.select(&row.raw_name).await?;
    if row.uid_validity != Some(remote.uid_validity) {
        return Err(SyncError::FolderChanged);
    }
    let Some(raw) = session
        .fetch_message(msg.uid, opts.max_message_bytes)
        .await?
    else {
        let uid = msg.uid;
        db(store, move |s| s.delete_uids(folder_id, &[uid])).await?;
        return Err(SyncError::Gone);
    };
    let copy = raw.clone();
    db(store, move |s| s.store_body(message_id, &copy)).await?;
    Ok(raw)
}

// ---------------------------------------------------------------------------
// What the person does to a message. Each call changes the local copy at once
// and queues the server update; call `SyncHandle::wake` afterwards.
// ---------------------------------------------------------------------------

/// Does what the rules say to one message. Returns whether anything was done. A problem with
/// one step (for example, no Junk folder on this account) never stops the others.
pub fn apply_rules_to_message(store: &Store, rules: &[Rule], m: &MessageRow) -> bool {
    let d = decide(rules, m);
    if d.is_empty() {
        return false;
    }
    let mut done = false;
    if d.mark_read && m.is_unread() {
        done |= set_read(store, m, true).is_ok();
    }
    if d.star && !m.is_flagged() {
        done |= set_starred(store, m, true).is_ok();
    }
    match d.move_to {
        Some(RuleAction::Junk) => done |= mark_spam(store, m).is_ok(),
        Some(RuleAction::Archive) => done |= archive(store, m).is_ok(),
        _ => {}
    }
    done
}

/// Applies the stored rules to the given messages of an Inbox. Returns how many were changed.
pub fn apply_rules_to_uids(store: &Store, folder_id: i64, uids: &[u32]) -> usize {
    let rules = store.rules();
    if rules.is_empty() {
        return 0;
    }
    uids.iter()
        .filter_map(|u| store.message_by_uid(folder_id, *u).ok().flatten())
        .filter(|m| apply_rules_to_message(store, &rules, m))
        .count()
}

/// "Apply now": runs the rules over what is already in the Inbox of every account.
/// Returns how many messages were changed.
pub fn apply_rules_to_inboxes(store: &Store) -> crate::Result<usize> {
    let rules = store.rules();
    if rules.is_empty() {
        return Ok(0);
    }
    let mut changed = 0;
    for folder in store.inbox_folders()? {
        for uid in store.uids_in_folder(folder.id)? {
            if let Some(m) = store.message_by_uid(folder.id, uid)?
                && apply_rules_to_message(store, &rules, &m)
            {
                changed += 1;
            }
        }
    }
    Ok(changed)
}

pub fn set_read(store: &Store, m: &MessageRow, read: bool) -> crate::Result<()> {
    store.queue_flag(m.folder_id, m.uid, "\\Seen", read)
}

pub fn set_starred(store: &Store, m: &MessageRow, starred: bool) -> crate::Result<()> {
    store.queue_flag(m.folder_id, m.uid, "\\Flagged", starred)
}

fn find_folder(
    store: &Store,
    m: &MessageRow,
    roles: &[FolderRole],
) -> crate::Result<Option<FolderRow>> {
    let all = store.folders(&m.account)?;
    for role in roles {
        if let Some(f) = all.iter().find(|f| f.role == *role && f.selectable) {
            return Ok(Some(f.clone()));
        }
    }
    Ok(None)
}

fn move_to_role(
    store: &Store,
    m: &MessageRow,
    roles: &[FolderRole],
    what: &str,
) -> crate::Result<()> {
    let Some(dest) = find_folder(store, m, roles)? else {
        return Err(Error::NotFound(format!("{what} folder")));
    };
    if dest.id == m.folder_id {
        return Ok(());
    }
    store.queue_move(m.folder_id, m.uid, &dest.raw_name)
}

/// The folder made on the server for an account that has no archive folder of its own.
pub const AUTO_ARCHIVE_FOLDER: &str = "Archive";

/// The name for an archive folder that has to be made. Servers that keep every folder under the
/// inbox (`INBOX.Sent`, `INBOX/Sent`...) refuse a top-level name, so the new folder goes where the
/// others are.
pub fn archive_name_for(folders: &[FolderRow]) -> String {
    for f in folders {
        let Some(d) = f.delimiter.as_deref().filter(|d| !d.is_empty()) else {
            continue;
        };
        let prefix_len = "INBOX".len() + d.len();
        let prefix = f.raw_name.get(..prefix_len).filter(|p| {
            let (head, tail) = p.as_bytes().split_at("INBOX".len());
            head.eq_ignore_ascii_case(b"INBOX") && tail == d.as_bytes()
        });
        if f.raw_name.len() > prefix_len
            && let Some(p) = prefix
        {
            return format!("{p}{AUTO_ARCHIVE_FOLDER}");
        }
    }
    AUTO_ARCHIVE_FOLDER.to_owned()
}

/// Moves the message to the archive folder (Gmail: "All Mail"). An account without one gets a
/// folder named "Archive" made on the first use, as other mail programs do, unless the provider
/// has already refused to make one (then there is nothing to archive into).
pub fn archive(store: &Store, m: &MessageRow) -> crate::Result<()> {
    let all = store.folders(&m.account)?;
    match archive_folder(&all) {
        Some(dest) if dest.id == m.folder_id => Ok(()),
        Some(dest) => store.queue_move(m.folder_id, m.uid, &dest.raw_name),
        None if store.archive_blocked(&m.account)? => {
            Err(Error::NotFound("archive folder".to_owned()))
        }
        None => store.queue_move(m.folder_id, m.uid, &archive_name_for(&all)),
    }
}

/// Where [`archive`] puts mail for this account: the folder, or `None` when it will be made.
pub fn archive_folder(folders: &[FolderRow]) -> Option<&FolderRow> {
    [FolderRole::Archive, FolderRole::All]
        .iter()
        .find_map(|role| folders.iter().find(|f| f.role == *role && f.selectable))
}

pub fn mark_spam(store: &Store, m: &MessageRow) -> crate::Result<()> {
    move_to_role(store, m, &[FolderRole::Junk], "junk")
}

/// Takes a message out of Junk, back to the Inbox.
pub fn mark_not_spam(store: &Store, m: &MessageRow) -> crate::Result<()> {
    move_to_role(store, m, &[FolderRole::Inbox], "inbox")
}

/// Moves a message to another folder of the same account.
pub fn move_to_folder(store: &Store, m: &MessageRow, folder_id: i64) -> crate::Result<()> {
    let Some(dest) = store.folder(folder_id)? else {
        return Err(Error::NotFound("folder".into()));
    };
    if dest.account != m.account {
        return Err(Error::InvalidState("folders of different accounts"));
    }
    if dest.id == m.folder_id {
        return Ok(());
    }
    store.queue_move(m.folder_id, m.uid, &dest.raw_name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deleted {
    MovedToTrash,
    /// It was already in the trash: gone for good.
    Permanently,
}

/// "Delete": to the trash, or permanently if it is in the trash already.
/// Errors with `NotFound("trash folder")` if the account has no trash folder;
/// the interface should then ask before calling [`delete_permanently`].
pub fn delete(store: &Store, m: &MessageRow) -> crate::Result<Deleted> {
    let here = store.folder(m.folder_id)?;
    if here.as_ref().is_some_and(|f| f.role == FolderRole::Trash) {
        store.queue_expunge(m.folder_id, m.uid)?;
        return Ok(Deleted::Permanently);
    }
    move_to_role(store, m, &[FolderRole::Trash], "trash")?;
    Ok(Deleted::MovedToTrash)
}

pub fn delete_permanently(store: &Store, m: &MessageRow) -> crate::Result<()> {
    store.queue_expunge(m.folder_id, m.uid)
}

// ---------------------------------------------------------------------------
// The background loop
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum SyncStatus {
    Starting,
    Connecting,
    /// Downloading mail; says how far it has got.
    Syncing(SyncProgress),
    Online {
        last_sync: i64,
        /// New messages found since the loop started (the interface can notify when it grows).
        new_messages_total: u64,
        pending_actions: usize,
        /// How many changes the server has refused for good since the loop started, and the
        /// newest one in words. The interface shows a message when the number grows.
        refused_total: u64,
        last_refused: Option<String>,
    },
    /// A temporary problem; the loop retries by itself.
    Offline {
        error: String,
        advice: String,
        retry_in: Duration,
        /// The failure looks like a missing internet connection (the server's name cannot be
        /// found, there is no route to it, or nothing answers), not like a problem with the
        /// account. Worked out from the failure itself; nothing is sent anywhere to find out.
        no_network: bool,
    },
    /// Needs the person (wrong password, untrusted certificate...). No automatic retry.
    NeedsAttention {
        error: String,
        advice: String,
    },
    Stopped,
}

/// The interface's side: read the status, wake the loop, stop it.
#[derive(Clone, Debug)]
pub struct SyncHandle {
    stop: Arc<watch::Sender<bool>>,
    wake: Arc<Notify>,
    status: watch::Receiver<SyncStatus>,
}

impl SyncHandle {
    /// Sync now (also retries after "needs attention", and sends queued actions).
    pub fn wake(&self) {
        self.wake.notify_one();
    }
    pub fn stop(&self) {
        let _ = self.stop.send(true);
    }
    pub fn status(&self) -> SyncStatus {
        self.status.borrow().clone()
    }
    pub fn subscribe(&self) -> watch::Receiver<SyncStatus> {
        self.status.clone()
    }
}

/// The loop's side. Hand to [`run_account_loop`].
#[derive(Debug)]
pub struct SyncLoop {
    stop: watch::Receiver<bool>,
    wake: Arc<Notify>,
    status: watch::Sender<SyncStatus>,
    /// The place in the [`SyncGate`] while this account is working (none while it waits).
    permit: Option<SyncPermit>,
}

pub fn sync_channel() -> (SyncHandle, SyncLoop) {
    let (stop_tx, stop_rx) = watch::channel(false);
    let (status_tx, status_rx) = watch::channel(SyncStatus::Starting);
    let wake = Arc::new(Notify::new());
    (
        SyncHandle {
            stop: Arc::new(stop_tx),
            wake: wake.clone(),
            status: status_rx,
        },
        SyncLoop {
            stop: stop_rx,
            wake,
            status: status_tx,
            permit: None,
        },
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Woken {
    Timer,
    Wake,
    Stop,
}

impl SyncLoop {
    fn stopped(&self) -> bool {
        *self.stop.borrow()
    }
    fn set(&self, s: SyncStatus) {
        self.status.send_replace(s);
    }
    /// Waits for the timer (if any), a wake-up, or stop. A dropped handle means stop.
    async fn wait(&mut self, d: Option<Duration>) -> Woken {
        let mut stop = self.stop.clone();
        let timer = async {
            match d {
                Some(d) => tokio::time::sleep(d).await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            () = timer => Woken::Timer,
            () = self.wake.notified() => Woken::Wake,
            _ = stop.wait_for(|s| *s) => Woken::Stop,
        }
    }
}

/// After a login that worked, a later rejection is more often a hiccup than a real change:
/// the provider restarting a login service, a token refresh racing a rotation, a limit on
/// simultaneous connections, or the computer's password vault being briefly unavailable after
/// sleep. So, before asking the person to sign in again, the program tries a few more times
/// at these spaced-out intervals (about 14 minutes in all). A login that has *never* worked in
/// this run is not retried: a wrong password is not made right by waiting, and repeated
/// attempts could get the account locked.
const LOGIN_DOUBTS: [Duration; 3] = [
    Duration::from_secs(60),
    Duration::from_secs(3 * 60),
    Duration::from_secs(10 * 60),
];

/// How long to wait before trying a rejected login again, or `None` when the person should
/// be asked. `doubts` is how many such retries have already been used since the last success.
fn login_doubt(e: &SyncError, signed_in_before: bool, doubts: usize) -> Option<Duration> {
    let SyncError::Server(c) = e else {
        return None;
    };
    let rejected = matches!(
        c.kind,
        FailureKind::AuthRejected | FailureKind::AuthTokenRejected
    );
    if !rejected || !signed_in_before {
        return None;
    }
    LOGIN_DOUBTS.get(doubts).copied()
}

const DOUBT_ADVICE: &str = "The server refused the sign-in just now. This often passes; EMAYL will retry. If it persists, you will be asked to sign in again.";

fn classify(e: &SyncError) -> (bool, String, String) {
    match e {
        // The password vault can be unavailable for a while (just after waking from sleep, or
        // before it is unlocked). That is no reason to stop: keep trying, slowly.
        SyncError::Server(c) if c.kind == FailureKind::SecretStore => {
            (false, c.to_string(), c.advice().to_owned())
        }
        SyncError::Server(c) => {
            let attention = !c.is_transient() && !is_refusal(c);
            (attention, c.to_string(), c.advice().to_owned())
        }
        other => (
            false,
            other.to_string(),
            "Saving mail on this computer failed. Check that the disk is not full. We will retry."
                .to_owned(),
        ),
    }
}

/// How soon a change that the server has not taken yet is tried again.
const RETRY_PENDING_AFTER: Duration = Duration::from_secs(45);

/// What a running account loop has counted so far, for the status line.
#[derive(Default)]
struct Totals {
    /// Messages that arrived since the loop started.
    new_messages: u64,
    /// Changes the server refused, and the last one in words.
    refused: u64,
    last_refused: Option<String>,
}

async fn serve_session(
    ctl: &mut SyncLoop,
    mut session: ImapSession,
    account: &str,
    store: &Arc<Store>,
    opts: &SyncOptions,
    failures: &mut u32,
    totals: &mut Totals,
) -> Result<(), SyncError> {
    let mut scope = SyncScope::All;
    loop {
        if ctl.stopped() {
            session.logout().await;
            return Ok(());
        }
        // A place is held while downloading, not while waiting for news.
        if ctl.permit.is_none() {
            ctl.permit = SyncGate::enter(opts.gate.as_ref(), &ctl.stop).await;
            if ctl.permit.is_none() {
                session.logout().await;
                return Ok(());
            }
        }
        ctl.set(SyncStatus::Syncing(SyncProgress::default()));
        let status = ctl.status.clone();
        let mut report_progress = |p: &SyncProgress| {
            status.send_replace(SyncStatus::Syncing(p.clone()));
        };
        let rep = sync_session_reporting(
            &mut session,
            account,
            store,
            opts,
            scope,
            &mut report_progress,
        )
        .await?;
        *failures = 0;
        totals.new_messages += u64::try_from(rep.new_messages).unwrap_or(0);
        if let Some(last) = rep.dropped.last() {
            totals.refused += u64::try_from(rep.dropped.len()).unwrap_or(1);
            totals.last_refused = Some(last.sentence());
        }
        let acct = account.to_owned();
        let pending = db(store, move |s| s.pending_count(&acct))
            .await
            .unwrap_or(0);
        ctl.set(SyncStatus::Online {
            last_sync: now_secs(),
            new_messages_total: totals.new_messages,
            pending_actions: pending,
            refused_total: totals.refused,
            last_refused: totals.last_refused.clone(),
        });
        ctl.permit = None;
        // A change that could not be sent yet (the server said "not now") is tried again soon,
        // not after a long wait for news.
        let idle_for = if pending > 0 {
            opts.idle_timeout.min(RETRY_PENDING_AFTER)
        } else {
            opts.idle_timeout
        };
        let poll_for = if pending > 0 {
            opts.poll_interval.min(RETRY_PENDING_AFTER)
        } else {
            opts.poll_interval
        };

        // Wait for something to do.
        let mut used_idle = false;
        if session.features().idle && session.select("INBOX").await.is_ok() {
            let wake = ctl.wake.clone();
            let mut stop = ctl.stop.clone();
            let asked = std::sync::atomic::AtomicBool::new(false);
            let interrupt = async {
                tokio::select! {
                    () = wake.notified() => asked.store(true, std::sync::atomic::Ordering::Relaxed),
                    _ = stop.wait_for(|s| *s) => {},
                }
            };
            let (s, outcome) = session.idle_until(idle_for, interrupt).await?;
            session = s;
            used_idle = true;
            // New mail in the inbox needs only the inbox looked at; a timeout or an
            // explicit "refresh" is the moment to look at everything.
            scope = match outcome {
                crate::imap::IdleOutcome::Changed
                    if !asked.load(std::sync::atomic::Ordering::Relaxed) =>
                {
                    SyncScope::InboxOnly
                }
                _ => SyncScope::All,
            };
            if ctl.stopped() {
                session.logout().await;
                return Ok(());
            }
        }
        if !used_idle {
            scope = SyncScope::All;
            match ctl.wait(Some(poll_for)).await {
                Woken::Stop => {
                    session.logout().await;
                    return Ok(());
                }
                Woken::Timer | Woken::Wake => {}
            }
        }
    }
}

/// Runs until stopped: connect, sync, wait for news (IDLE), repeat.
/// Failures back off (5 s doubling to 15 min); rejected credentials and
/// certificate problems stop the retries until the person wakes the loop.
pub async fn run_account_loop<T: TokenTransport>(
    env: &Env<'_, T>,
    account: &Account,
    store: Arc<Store>,
    opts: SyncOptions,
    mut ctl: SyncLoop,
) {
    let id = account.id.as_str().to_owned();
    let mut failures: u32 = 0;
    let mut totals = Totals::default();
    // Whether signing in has worked in this run, and how many rejected logins since.
    let mut signed_in_before = false;
    let mut doubts: usize = 0;
    loop {
        if ctl.stopped() {
            break;
        }
        ctl.set(SyncStatus::Connecting);
        let Some(permit) = SyncGate::enter(opts.gate.as_ref(), &ctl.stop).await else {
            break;
        };
        ctl.permit = Some(permit);
        let conn = connect_account(
            account,
            env.secrets,
            env.tokens,
            env.clients,
            env.tls,
            env.timeouts,
        )
        .await;
        let err: SyncError = match conn {
            Err(e) => {
                ctl.permit = None;
                e.into()
            }
            Ok(session) => {
                // The login worked: later rejections get the benefit of the doubt.
                signed_in_before = true;
                doubts = 0;
                match serve_session(
                    &mut ctl,
                    session,
                    &id,
                    &store,
                    &opts,
                    &mut failures,
                    &mut totals,
                )
                .await
                {
                    Ok(()) => break,
                    Err(e) => e,
                }
            }
        };
        // Waiting to try again takes no place.
        ctl.permit = None;
        let (attention, error, mut advice) = classify(&err);
        if attention && let Some(wait) = login_doubt(&err, signed_in_before, doubts) {
            doubts += 1;
            advice = DOUBT_ADVICE.to_owned();
            ctl.set(SyncStatus::Offline {
                error,
                advice,
                retry_in: wait,
                no_network: false,
            });
            match ctl.wait(Some(wait)).await {
                Woken::Stop => break,
                Woken::Wake => doubts = 0,
                Woken::Timer => {}
            }
            continue;
        }
        if attention {
            ctl.set(SyncStatus::NeedsAttention { error, advice });
            match ctl.wait(None).await {
                Woken::Stop => break,
                _ => failures = 0,
            }
        } else {
            let retry_in = RetryPolicy::SYNC.delay_for(failures, random_unit());
            failures = failures.saturating_add(1);
            ctl.set(SyncStatus::Offline {
                error,
                advice,
                retry_in,
                no_network: matches!(&err, SyncError::Server(c) if c.suggests_no_network()),
            });
            match ctl.wait(Some(retry_in)).await {
                Woken::Stop => break,
                Woken::Wake => failures = 0,
                Woken::Timer => {}
            }
        }
    }
    ctl.set(SyncStatus::Stopped);
}

#[cfg(test)]
mod doubt_tests {
    use super::*;
    use crate::net::Stage;

    fn login(kind: FailureKind) -> SyncError {
        SyncError::Server(ConnError::new(Stage::Login, kind, "x"))
    }

    #[test]
    fn a_login_that_never_worked_is_not_retried() {
        assert_eq!(
            login_doubt(&login(FailureKind::AuthRejected), false, 0),
            None
        );
        assert_eq!(
            login_doubt(&login(FailureKind::AuthTokenRejected), false, 0),
            None
        );
    }

    #[test]
    fn after_a_good_login_a_rejection_is_retried_three_times_then_the_person_is_asked() {
        for kind in [FailureKind::AuthRejected, FailureKind::AuthTokenRejected] {
            let e = login(kind);
            assert_eq!(login_doubt(&e, true, 0), Some(Duration::from_secs(60)));
            assert_eq!(login_doubt(&e, true, 1), Some(Duration::from_secs(180)));
            assert_eq!(login_doubt(&e, true, 2), Some(Duration::from_secs(600)));
            assert_eq!(login_doubt(&e, true, 3), None, "then the person is asked");
        }
    }

    #[test]
    fn other_problems_are_not_given_this_grace() {
        for kind in [
            FailureKind::CertificateUntrusted,
            FailureKind::AuthMethodUnsupported,
            FailureKind::Protocol,
        ] {
            assert_eq!(login_doubt(&login(kind), true, 0), None, "{kind:?}");
        }
        assert_eq!(login_doubt(&SyncError::Gone, true, 0), None);
    }

    #[test]
    fn an_unavailable_password_vault_never_stops_the_loop() {
        let (attention, _, advice) = classify(&login(FailureKind::SecretStore));
        assert!(!attention);
        assert!(advice.contains("vault"), "{advice}");
        // A wrong password still stops it.
        assert!(classify(&login(FailureKind::AuthRejected)).0);
    }
}

#[cfg(test)]
mod tests;
