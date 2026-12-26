// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! The application state and everything that changes it.
//!
//! `update` never blocks: database work and network work run as background
//! tasks and report back with a message. The view (see `view/`) only reads state.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use iced::{Size, Task};
use mailcore::account::{Account, AccountId};
use mailcore::diagnostics::Diagnosis;
use mailcore::drafts::DraftSummary;
use mailcore::imap::FolderRole;
use mailcore::outbox::OutboxItem;
use mailcore::provider::ResolvedConfig;
use mailcore::render::{Link, RenderedMessage};
use mailcore::rules::{RuleAction, decide};
use mailcore::store::{
    FLAG_FLAGGED, FLAG_SEEN, FolderRow, ListScope, MessageRow, Recovery, SearchHit, SearchQuery,
    SearchScope, SearchSort, ThreadRow, is_placeholder,
};
use mailcore::syncer::{self, Deleted, SyncHandle, SyncStatus};
use secrecy::SecretString;

use crate::accounts_flow::SigningIn;
use crate::compose_flow::{ComposeMsg, ComposeState, OutboxMsg, SendWarning};
use crate::prefs::{self, Prefs};
use crate::services::{Paths, Services, SignIn};
use crate::util;
use crate::wizard::{Outcome, SecurityChoice, Step, Wizard};

const PAGE: usize = 100;

/// Identifies the conversation list's scroll area.
pub const LIST_SCROLL: &str = "mail-list";
/// The open message, the side bar, and the single-column screens (settings, filters, ...).
pub const READER_SCROLL: &str = "mail-reader";
/// The ids of the two text fields that Ctrl+F and Ctrl+K style shortcuts move the cursor to.
pub const FIND_INPUT: &str = "find-in-message";
pub const SEARCH_INPUT: &str = "search-mail";
pub const SIDE_SCROLL: &str = "mail-side";
pub const PAGE_SCROLL: &str = "page";

/// Which part of the mailbox the pointer is over: the keys that scroll act on that one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Side,
    List,
    Reader,
}

/// What a key does when no text field has taken it.
pub(crate) fn key_nav(key: iced::keyboard::key::Named, shift: bool) -> Option<KeyNav> {
    use iced::keyboard::key::Named;
    match key {
        Named::Tab if shift => Some(KeyNav::BackTab),
        Named::Tab => Some(KeyNav::Tab),
        Named::PageUp => Some(KeyNav::PageUp),
        Named::PageDown => Some(KeyNav::PageDown),
        Named::Home => Some(KeyNav::Home),
        Named::End => Some(KeyNav::End),
        _ => None,
    }
}

/// Keys that move around without a text field taking them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyNav {
    Tab,
    BackTab,
    PageUp,
    PageDown,
    Home,
    End,
}
const SEARCH_DELAY: Duration = Duration::from_millis(220);
/// How long the typing must pause before the mail servers are asked.
const REMOTE_SEARCH_DELAY: Duration = Duration::from_millis(900);
const TOAST_SECS: i64 = 5;

/// How a search on the mail servers is going.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteState {
    Idle,
    Waiting,
    Searching,
    Done {
        folders: usize,
        skipped_words: usize,
        problems: usize,
    },
    Failed(String),
}

/// What the stored mail matched and what the servers matched, as one list: each message once
/// (the stored match keeps its highlighted snippet), the newest first.
pub fn merge_hits(local: &[SearchHit], remote: &[SearchHit]) -> Vec<SearchHit> {
    let mut seen: std::collections::HashSet<i64> = local.iter().map(|h| h.message.id).collect();
    let mut all: Vec<SearchHit> = local.to_vec();
    all.extend(remote.iter().filter(|h| seen.insert(h.message.id)).cloned());
    all.sort_by(|a, b| {
        b.message
            .date
            .cmp(&a.message.date)
            .then(b.message.id.cmp(&a.message.id))
    });
    // A message the server found in a folder that the stored search found it in too (or in
    // another) is still one result.
    let mut all = mailcore::store::merge_copies(all);
    all.truncate(300);
    all
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Nav {
    AllInboxes,
    /// Every starred message of every account (the same messages, not copies).
    AllStarred,
    Folder {
        account: String,
        folder_id: i64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Read and star are explicit (never "toggle"): the button names what it will do, and the
    /// action does exactly that, even if the rows on screen are a moment out of date.
    MarkRead,
    MarkUnread,
    Star,
    Unstar,
    /// Back from Junk to the Inbox.
    NotSpam,
    /// Back from the Trash or the Archive to the Inbox.
    MoveToInbox,
    Archive,
    Delete,
    Spam,
}

#[derive(Debug, Clone)]
pub enum BodyState {
    Loading,
    Ready(Box<RenderedMessage>),
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct Reader {
    pub thread_key: String,
    pub messages: Vec<MessageRow>,
    pub expanded: BTreeSet<i64>,
    /// Messages whose quoted earlier messages are unfolded.
    pub quotes_open: BTreeSet<i64>,
    /// Messages whose details (privacy, signature checks) are shown.
    pub details_open: BTreeSet<i64>,
    /// Which messages the toolbar acts on: those in this folder (or any inbox).
    pub scope: ListScope,
}

#[derive(Debug, Clone)]
pub enum Dialog {
    Link(Link),
    RemoveAccount(String),
    ChangePassword {
        account: String,
        input: String,
    },
    Report {
        title: String,
        ok: bool,
        text: String,
    },
    Info {
        title: String,
        text: String,
    },
    /// There is no Trash folder: deleting would be permanent.
    PermanentDelete(Vec<(i64, u32)>),
    /// Something looks unintended about the message that is about to go out.
    ConfirmSend(Vec<SendWarning>),
    /// Throw away the message being written.
    DiscardDraft,
    /// Delete everything the program keeps on this computer.
    DeleteAllData,
    /// Saving a file that can run programs.
    SaveRisky {
        message: i64,
        index: usize,
        name: String,
        disguised: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    Mailbox,
    /// The add-account steps; `first` is true when no account exists yet.
    AddAccount {
        first: bool,
    },
    Accounts,
    /// Writing a message.
    Compose,
    /// Messages waiting to be sent, failed ones, and unfinished drafts.
    Outbox,
    /// Figures about all accounts.
    Stats,
    /// Version, folders, privacy notes and the support report.
    Settings,
    /// Blocked senders and filter rules.
    Filters,
    /// Saved reply texts.
    Templates,
    /// The passcode screen: nothing of the mail is shown or loaded.
    Locked,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub text: String,
    pub bad: bool,
    pub until: i64,
    /// A "Show" button that opens this place (for example where archived mail went).
    pub go: Option<Nav>,
}

/// A message that was sent a moment ago and can still be taken back.
#[derive(Debug)]
pub struct UndoSend {
    pub outbox_id: String,
    pub subject: String,
    /// When the message is really sent (seconds since the epoch).
    pub until: i64,
    /// What was typed, so "Undo" can open it again.
    pub compose: Box<crate::compose_flow::ComposeState>,
    /// "Undo" was pressed and is being carried out.
    pub working: bool,
}

#[derive(Debug)]
pub struct AccountState {
    pub account: Account,
    pub handle: SyncHandle,
    pub status: SyncStatus,
    /// What the last refresh of the lists was based on.
    seen: (i64, u64),
    /// Messages stored by the running pass when the lists were last refreshed.
    progress_seen: usize,
    /// How many refused changes the person has already been told about.
    refused_seen: u64,
}

#[derive(Debug)]
pub struct App {
    pub svc: Option<Arc<Services>>,
    pub fatal: Option<String>,
    pub screen: Screen,
    pub accounts: Vec<AccountState>,
    pub folders: HashMap<String, Vec<FolderRow>>,
    /// How many different emails each account holds on this computer (see
    /// `Store::account_totals`); empty until the first answer arrives.
    pub totals: Option<HashMap<String, u64>>,
    /// The figures of the Statistics page, once counted (`None` while counting or when the
    /// counting failed; see `stats_failed`).
    pub stats: Option<mailcore::store::Stats>,
    pub stats_failed: bool,
    pub nav: Nav,
    pub threads: Vec<ThreadRow>,
    pub limit: usize,
    pub list_loading: bool,
    pub search: String,
    pub(crate) search_seq: u64,
    pub hits: Option<Vec<SearchHit>>,
    /// What the stored mail matched, and what the mail servers matched (kept apart so each can
    /// arrive first); `hits` is the two together.
    local_hits: Vec<SearchHit>,
    remote_hits: Vec<SearchHit>,
    /// The search the servers' answer belongs to.
    remote_seq: u64,
    /// "Also search on the mail server" is on.
    pub server_search: bool,
    pub remote_state: RemoteState,
    pub reader: Option<Reader>,
    /// The find bar of the reader (Ctrl+F), when open.
    pub find: Option<crate::find_flow::Find>,
    pub undo: Option<UndoSend>,
    /// `owner/name` of the project whose release page is asked about new versions; `None`
    /// (development builds) means the feature does not exist.
    pub update_repo: Option<String>,
    /// A newer version, once found.
    pub update: Option<mailcore::update::Release>,
    pub update_dismissed: bool,
    update_asked: bool,
    pub rules: Vec<mailcore::rules::Rule>,
    pub rules_problem: Option<String>,
    pub rules_note: Option<String>,
    pub rule_form: crate::userdata_flow::RuleForm,
    pub templates: Vec<mailcore::templates::Template>,
    pub template_form: crate::userdata_flow::TemplateForm,
    /// Show only conversations with unread mail.
    pub unread_only: bool,
    /// How far the conversation list is scrolled and how tall it is, in logical pixels; only
    /// used to decide which rows to build.
    pub list_scroll: f32,
    pub list_height: f32,
    pub lock: crate::lock_flow::LockState,
    /// Message text arrived in the background: refresh the list's previews at the next tick.
    list_stale: bool,
    /// True while the list shows tick boxes for choosing several conversations.
    pub selecting: bool,
    /// True while the divider between the list and the message is being dragged.
    pub pane_drag: bool,
    /// True while the divider between the side bar and the rest is being dragged.
    pub side_drag: bool,
    /// The window was asked to close; the program ends as soon as its settings are written.
    closing: bool,
    /// "Quit EMAYL" was pressed: the window really closes even if it would only be minimised.
    pub force_quit: bool,
    /// Thread keys ticked in the list.
    pub selected: BTreeSet<String>,
    pub bodies: HashMap<i64, BodyState>,
    pub wizard: Wizard,
    pub dialog: Option<Dialog>,
    pub toast: Option<Toast>,
    pub busy_older: bool,
    pub now: i64,
    pub tz: i32,
    pub compose: Option<ComposeState>,
    pub outbox: Vec<OutboxItem>,
    pub(crate) outbox_gen: u64,
    pub(crate) outbox_primed: bool,
    /// Set while an archive is running: the account it concerns (when there is just one).
    pub archive_hint: Option<Option<String>>,
    /// Like `archive_hint`, for Junk, Not junk and Delete: what was asked and, when it was one
    /// account, which, so that the notice can name the folder the mail went to and link to it.
    pub move_hint: Option<(Action, Option<String>)>,
    /// Accounts whose provider has no archive folder and refuses to make one.
    pub archive_off: HashSet<String>,
    /// Messages the person took back out of the queue themselves (so that their disappearing
    /// from the Outbox is not announced as "sent").
    pub(crate) outbox_taken_back: std::collections::HashSet<String>,
    pub drafts: Vec<DraftSummary>,
    /// A website sign-in that is waiting for the browser.
    pub signing_in: Option<SigningIn>,
    /// The SQLite version, asked for when Settings opens.
    pub sqlite: Option<String>,
    /// What is remembered between runs (see `prefs`), as last written.
    pub(crate) prefs: Prefs,
    /// The folder that was open last time, until the folder list is known.
    pub(crate) restore_view: Option<(String, i64)>,
    restore_starred: bool,
    /// A sound to play after the current message is handled (played from a task, so the
    /// program's logic never waits for it and tests never make a noise).
    pending_sound: Option<chime::Sound>,
    /// No new-mail sound until this time (seconds): the person's own actions can raise the
    /// unread count too, and that is not new mail.
    chime_hold: i64,
    chime_last: Option<std::time::Instant>,
    /// What is wrong with sound, in words, after "Play sample" failed.
    pub(crate) sound_note: Option<String>,
    /// The window's size as last reported.
    window_size: Option<Size>,
    /// The part of the mailbox the pointer was last over (for Page Up/Down, Home, End).
    key_pane: Pane,
    window_dirty: bool,
    pub(crate) prefs_dirty: bool,
    prefs_failed: bool,
    /// The unread count drawn into the window icon right now.
    badge_shown: usize,
    /// Whether the taskbar has taken the badge for `badge_shown` (Windows only; elsewhere true).
    badge_ok: bool,
    /// The notification-area icon is in place (Windows), so closing may hide the window.
    tray_on: bool,
    /// The window was hidden by the close button (not just minimised), so showing it needs no
    /// "restore" step.
    hidden_to_tray: bool,
    /// When the window was last brought back from the icon; a second request just after is the
    /// tail of one double click.
    last_tray_open: Option<std::time::Instant>,
    /// How many times the window really was brought back (the tests look at this).
    pub tray_opens: u32,
    /// Not before this second is the icon tried again after it could not be placed.
    tray_retry_at: i64,
    /// While locked with "keep running in the background" on: one count-only watcher per account
    /// (account id, watcher). Empty otherwise.
    locked_watch: Vec<(String, mailcore::unseen::UnseenHandle)>,
    /// What the operating system says: dark or not.
    system_dark: bool,
    /// Set once the window has been checked against the screen size.
    screen_checked: bool,
    ticks: u32,
}

#[derive(Debug, Clone)]
pub enum Message {
    Tick,
    WindowResized(Size),
    WindowState(bool),
    /// The taskbar answered about the badge (Windows).
    BadgeSet(bool),
    /// The window's close button (or Alt+F4) was used; the program writes down what it
    /// remembers and then ends.
    CloseRequested(iced::window::Id),
    /// Folds or unfolds one account's folders in the side bar (several accounts only).
    ToggleAccount(String),
    /// Pressing an account's name: the first press unfolds its folders and shows its inbox,
    /// the next one folds it again and shows all inboxes together.
    ClickAccount(String),
    /// The answer to "is the window maximised?" asked just before ending.
    ClosingNow(bool),
    ScreenKnown(Option<Size>),
    SyncEnded(String),
    // navigation
    Go(Nav),
    FoldersLoaded(Vec<(String, Vec<FolderRow>)>),
    TotalsLoaded(HashMap<String, u64>),
    ArchiveOffLoaded(HashSet<String>),
    /// Open the Statistics page (and count again).
    ShowStats,
    StatsLoaded(Option<mailcore::store::Stats>),
    ThreadsLoaded(Nav, usize, Vec<ThreadRow>),
    ShowMore,
    LoadOlder(i64),
    OlderLoaded(Result<usize, String>),
    RefreshNow,
    // reading
    OpenThread(String, ListScope),
    ThreadLoaded(String, Vec<MessageRow>),
    BodyLoaded(i64, Result<Box<RenderedMessage>, String>),
    /// The background download of the newest messages finished.
    Prefetched(usize),
    /// Locking, unlocking and the passcode settings.
    Lock(crate::lock_flow::LockMsg),
    ToggleExpand(i64),
    /// Fold or unfold the quoted earlier messages inside a message.
    ToggleQuotes(i64),
    /// Show or hide the notes about a message (what was kept out, signature checks).
    ToggleDetails(i64),
    /// Back from the message to the list (narrow windows).
    CloseReader,
    Act(Action),
    ActionDone(Result<String, String>),
    /// The "Show" button of a message: open the folder it names.
    ToastShow(Nav),
    Data(crate::userdata_flow::DataMsg),
    SetUnreadOnly(bool),
    /// The list was scrolled: offset and height of what is visible.
    ListScrolled(f32, f32),
    // choosing several conversations
    SelectMode(bool),
    ToggleSelect(String),
    SelectAll,
    SelectNone,
    Bulk(Action),
    BulkDone(Result<String, String>),
    AskPermanent(Vec<(i64, u32)>),
    /// Settings > "Delete all EMAYL data", and its confirmation.
    AskDeleteAllData,
    ConfirmDeleteAllData,
    ConfirmPermanentDelete,
    CopyText(String),
    LinkClicked(Link),
    OpenLink(String),
    // updates (notify only)
    UpdateFound(Option<mailcore::update::Release>),
    DismissUpdate,
    SetCheckUpdates(bool),
    /// Close button: end the program, or keep it running in the background.
    SetBackground(bool),
    /// The notification-area icon is looked at (about four times a second while it exists).
    TrayTick,
    /// End the program now, whatever the close button is set to do.
    QuitNow,
    // search
    SearchChanged(String),
    SearchRun(u64),
    SearchDone(u64, Vec<SearchHit>),
    ClearSearch,
    /// "Also search on the mail server" was switched.
    SearchServer(bool),
    SearchRemoteRun(u64),
    SearchRemoteDone(
        u64,
        Box<Result<crate::services::RemoteSearchOutcome, String>>,
    ),
    // accounts
    ShowAddAccount,
    ShowAccounts,
    /// Leave the add-account steps for the Accounts tab they were opened from.
    BackToAccounts,
    /// The operating system's light or dark setting (at start and when it changes).
    SystemTheme(iced::theme::Mode),
    SetTheme(crate::theme::ThemeChoice),
    SetAccent(crate::theme::Accent),
    SetScale(u16),
    SetCompact(bool),
    SetPreviews(bool),
    SetSideBySide(bool),
    SetListWidth(prefs::ListWidth),
    SetBackdrop(crate::theme::Backdrop),
    SetSound(bool),
    SetTone(chime::Tone),
    SetVolume(u8),
    SetSoundSent(bool),
    /// "Play sample": `true` for the sound of a sent message, `false` for new mail.
    PlaySample(bool),
    /// A sound was tried; the text says what was wrong, if anything.
    SoundDone(Option<String>),
    SetGlass(bool),
    SetPaper(bool),
    /// A step of the slow colour change (only while one is under way).
    /// The pointer went down on the divider between the list and the message.
    PaneDragStart,
    /// The pointer moved to this horizontal position (in interface pixels) while dragging.
    PaneDrag(f32),
    PaneDragEnd,
    /// Double-click on the divider: back to the width chosen in Settings.
    PaneReset,
    /// The pointer went down on the divider next to the side bar.
    SideDragStart,
    /// Double-click on that divider: back to the usual side bar width.
    SideReset,
    /// Right-click on a conversation: starts choosing conversations, or ticks / unticks it.
    RightSelect(String),
    SetSendDelay(u8),
    /// Leave Settings, Accounts, Outbox or Write and return to the mail list as it was.
    ShowMailbox,
    WizName(String),
    WizEmail(String),
    WizPassword(String),
    WizToggleShow,
    WizContinue,
    WizFound(Result<Box<ResolvedConfig>, String>),
    WizManual,
    WizBack,
    WizManualImapHost(String),
    WizManualImapPort(String),
    WizManualImapSecurity(SecurityChoice),
    WizManualSmtpHost(String),
    WizManualSmtpPort(String),
    WizManualSmtpSecurity(SecurityChoice),
    WizManualUser(String),
    WizSubmit,
    WizChecked(Box<Account>, Option<Box<Diagnosis>>),
    CheckAccount(String),
    AccountChecked(String, Option<Box<Diagnosis>>),
    AskRemoveAccount(String),
    RemoveAccount(String),
    AskChangePassword(String),
    PasswordInput(String),
    SavePassword,
    RetryAccount(String),
    /// Try every account again now (the "no internet" notice's button).
    RetryAll,
    WizWebSignIn,
    WizWebSignedIn(Box<Account>, SignIn),
    WizCancelSignIn,
    ResignIn(String),
    ResignedIn(String, SignIn),
    // settings
    ShowSettings,
    SqliteKnown(Option<String>),
    // attachments of received mail
    SaveAttachment(i64, usize),
    SaveConfirmed(i64, usize),
    AttachmentSaved(Result<String, String>),
    // writing and sending
    Compose(ComposeMsg),
    Outbox(OutboxMsg),
    // dialogs
    CloseDialog,
    Escape,
    /// Backspace, Alt+Left or the mouse's back button: go back one step, as the Back button of
    /// the screen would.
    Back,
    // keyboard
    KeyNav(KeyNav),
    Find(crate::find_flow::FindMsg),
    PaneEntered(Pane),
}

pub async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(f).await.ok()
}

pub(crate) fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

fn scope_of(nav: &Nav) -> ListScope {
    match nav {
        Nav::AllInboxes => ListScope::AllInboxes,
        Nav::AllStarred => ListScope::AllStarred,
        Nav::Folder { folder_id, .. } => ListScope::Folder(*folder_id),
    }
}

/// Below this width (in interface units) three columns leave the reading pane too narrow, so
/// only one of "list" and "message" is shown at a time.
pub const NARROW_BELOW: f32 = 1040.0;

impl App {
    /// Seconds a sent message waits so it can be taken back (0 = off).
    pub fn send_delay(&self) -> u8 {
        self.prefs.send_delay
    }

    /// True when the list and the message are shown one at a time: because the person chose
    /// that, or because the window is too narrow for both side by side (a wider list needs a
    /// wider window).
    pub fn narrow(&self) -> bool {
        if !self.prefs.look.side_by_side {
            return true;
        }
        // A wider preset list needs a wider window to sit beside a message. A width the person
        // dragged to does not count here: it is always squeezed to fit (see `list_px`).
        let wider_list = self.prefs.look.list_width.px() - prefs::ListWidth::Normal.px();
        self.ui_width() < NARROW_BELOW + wider_list
    }

    /// Whether the side bar and a readable message fit side by side (they do unless the window
    /// is very small).
    pub fn room_for_sidebar_and_message(&self) -> bool {
        self.ui_width() >= self.side_px() + crate::view::DIVIDER_PX + prefs::READER_MIN_PX
    }

    /// The look choices now in force (colours, sizes, list width).
    pub fn look(&self) -> prefs::Look {
        self.prefs.look
    }

    /// What would be written to the settings file now.
    pub fn prefs_text(&self) -> String {
        self.prefs.encode()
    }

    /// The window width in interface pixels (after the interface size setting).
    fn ui_width(&self) -> f32 {
        let w = self
            .window_size
            .unwrap_or_else(|| self.prefs.window_size())
            .width;
        w / (f32::from(self.prefs.look.scale) / 100.0)
    }

    /// The width of a full-screen page (Statistics, Settings...): the window after the side bar,
    /// in interface pixels.
    pub fn page_width(&self) -> f32 {
        (self.ui_width() - self.side_px()).max(0.0)
    }

    /// The most the list can take: what is left after the side bar, the two dividers and the
    /// narrowest message pane.
    fn list_px_limit(&self) -> f32 {
        (self.ui_width() - self.side_px() - 2.0 * crate::view::DIVIDER_PX - prefs::READER_MIN_PX)
            .max(prefs::LIST_MIN_PX)
    }

    /// The most the side bar can take: its own largest width, and never so much that the list
    /// and the message have no room left (in a narrow window: at most half of it).
    fn side_px_limit(&self) -> f32 {
        let room = if self.narrow() {
            self.ui_width() * 0.5
        } else {
            self.ui_width()
                - prefs::LIST_MIN_PX
                - prefs::READER_MIN_PX
                - 2.0 * crate::view::DIVIDER_PX
        };
        room.clamp(prefs::SIDE_MIN_PX, prefs::SIDE_MAX_PX)
    }

    /// The width of the side bar now: what the person chose, kept inside what the window allows.
    pub fn side_px(&self) -> f32 {
        self.prefs
            .look
            .wanted_side_px()
            .min(self.side_px_limit())
            .max(prefs::SIDE_MIN_PX)
    }

    /// The width of the list now: what the person chose, kept inside what the window allows.
    pub fn list_px(&self) -> f32 {
        self.prefs
            .look
            .wanted_list_px()
            .min(self.list_px_limit())
            .max(prefs::LIST_MIN_PX)
    }

    /// Starts the program: opens the stores, begins syncing every account.
    pub fn boot() -> (Self, Task<Message>) {
        let opened = Paths::platform_default()
            .ok_or_else(|| "No home folder found, so EMAYL cannot keep its files.".to_owned())
            .and_then(|p| Services::open(p).map_err(|e| e.to_string()));
        match opened {
            Ok(svc) => Self::new(Arc::new(svc)),
            Err(e) => (Self::fatal(e), Task::none()),
        }
    }

    fn blank(svc: Option<Arc<Services>>) -> Self {
        Self {
            svc,
            fatal: None,
            screen: Screen::Mailbox,
            accounts: Vec::new(),
            folders: HashMap::new(),
            totals: None,
            stats: None,
            stats_failed: false,
            nav: Nav::AllInboxes,
            threads: Vec::new(),
            limit: PAGE,
            list_loading: false,
            search: String::new(),
            search_seq: 0,
            hits: None,
            local_hits: Vec::new(),
            remote_hits: Vec::new(),
            remote_seq: 0,
            server_search: false,
            remote_state: RemoteState::Idle,
            reader: None,
            find: None,
            selecting: false,
            pane_drag: false,
            side_drag: false,
            closing: false,
            force_quit: false,
            selected: BTreeSet::new(),
            undo: None,
            update_repo: option_env!("EMAYL_UPDATE_REPO")
                .map(str::to_owned)
                .filter(|r| mailcore::update::valid_repo(r)),
            update: None,
            update_dismissed: false,
            update_asked: false,
            rules: Vec::new(),
            rules_problem: None,
            rules_note: None,
            rule_form: crate::userdata_flow::RuleForm::default(),
            templates: Vec::new(),
            template_form: crate::userdata_flow::TemplateForm::default(),
            unread_only: false,
            list_scroll: 0.0,
            list_height: 0.0,
            lock: crate::lock_flow::LockState::default(),
            list_stale: false,
            bodies: HashMap::new(),
            wizard: Wizard::default(),
            dialog: None,
            toast: None,
            busy_older: false,
            now: unix_now(),
            tz: util::local_offset_secs(),
            compose: None,
            outbox: Vec::new(),
            outbox_gen: 0,
            outbox_primed: false,
            archive_hint: None,
            move_hint: None,
            archive_off: HashSet::new(),
            outbox_taken_back: std::collections::HashSet::new(),
            drafts: Vec::new(),
            signing_in: None,
            sqlite: None,
            prefs: Prefs::default(),
            restore_view: None,
            restore_starred: false,
            pending_sound: None,
            chime_hold: 0,
            chime_last: None,
            sound_note: None,
            window_size: None,
            key_pane: Pane::List,
            window_dirty: false,
            prefs_dirty: false,
            prefs_failed: false,
            badge_shown: 0,
            badge_ok: true,
            tray_on: false,
            hidden_to_tray: false,
            last_tray_open: None,
            tray_opens: 0,
            tray_retry_at: 0,
            locked_watch: Vec::new(),
            system_dark: false,
            screen_checked: false,
            ticks: 0,
        }
    }

    pub fn fatal(text: String) -> Self {
        let mut a = Self::blank(None);
        a.fatal = Some(text);
        a
    }

    /// The colours for the current choice of theme and accent.
    pub fn colors(&self) -> crate::theme::Colors {
        use crate::theme::ThemeChoice;
        let dark = match self.prefs.look.theme {
            ThemeChoice::Light => false,
            ThemeChoice::Dark => true,
            ThemeChoice::System => self.system_dark,
        };
        crate::theme::Colors::build_tinted(
            dark,
            self.prefs.look.accent,
            crate::theme::Tint::of(self.prefs.look.backdrop),
            self.prefs.look.glass,
        )
    }

    fn change_look(&mut self, f: impl FnOnce(&mut prefs::Look)) {
        f(&mut self.prefs.look);
        self.prefs_dirty = true;
    }

    pub fn new(svc: Arc<Services>) -> (Self, Task<Message>) {
        let mut app = Self::blank(Some(Arc::clone(&svc)));
        app.prefs = Prefs::load(&svc.paths.data);
        app.restore_view = app.prefs.view.clone();
        app.restore_starred = app.prefs.starred_view && app.prefs.view.is_none();
        app.server_search = app.prefs.server_search;
        app.unread_only = app.prefs.unread_only;
        if matches!(svc.recovery, Recovery::Recreated { .. }) {
            app.dialog = Some(Dialog::Info {
                title: "Your mail was reloaded".into(),
                text: "The saved mail on this computer was damaged. It was set aside and is being downloaded again. Nothing on the server changed.".into(),
            });
        }
        app.apply_gate(svc.gate.clone());
        if app.is_locked() {
            // Nothing is loaded and nothing syncs until the mail is unlocked.
            return (
                app,
                Task::batch([iced::system::theme().map(Message::SystemTheme)]),
            );
        }
        let task = app.begin_session();
        (app, task)
    }

    /// Asks, once per run and only if wanted, whether a newer version exists. It only tells.
    pub(crate) fn check_for_update(&mut self) -> Task<Message> {
        let Some(repo) = self.update_repo.clone() else {
            return Task::none();
        };
        if !self.prefs.check_updates || self.update_asked {
            return Task::none();
        }
        self.update_asked = true;
        Task::perform(
            async move {
                // Not in the first seconds: starting up comes first.
                tokio::time::sleep(Duration::from_secs(20)).await;
                let http = mailcore::oauth::HttpTransport::new().ok()?;
                mailcore::update::check(&http, &repo, crate::about::VERSION).await
            },
            Message::UpdateFound,
        )
    }

    pub fn start_account_public(&mut self, account: Account) -> Task<Message> {
        self.start_account(account)
    }

    pub(crate) fn start_account(&mut self, account: Account) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        let id = account.id.as_str().to_owned();
        let (handle, fut) = svc.start_sync(account.clone());
        self.accounts.push(AccountState {
            account,
            handle,
            status: SyncStatus::Starting,
            seen: (0, 0),
            progress_seen: 0,
            refused_seen: 0,
        });
        Task::perform(fut, move |()| Message::SyncEnded(id.clone()))
    }

    /// Whether Archive can do anything for these messages: not for mail that is already in the
    /// archive (or is a draft), and not for an account whose provider has no archive folder and
    /// refuses to make one.
    pub fn can_archive(&self, messages: &[MessageRow]) -> bool {
        messages.iter().any(|m| {
            let rows = self.folders.get(&m.account);
            let here = rows.and_then(|f| f.iter().find(|f| f.id == m.folder_id));
            if here.is_some_and(|f| {
                matches!(
                    f.role,
                    FolderRole::Archive | FolderRole::All | FolderRole::Drafts
                )
            }) {
                return false;
            }
            rows.is_some_and(|f| syncer::archive_folder(f).is_some())
                || !self.archive_off.contains(&m.account)
        })
    }

    /// Whether archiving can work for the mail in the list on screen (used for the buttons of
    /// the selection bar, where the messages themselves are not loaded).
    pub fn archive_possible_in_view(&self) -> bool {
        let works = |account: &str| {
            !self.archive_off.contains(account)
                || self
                    .folders
                    .get(account)
                    .is_some_and(|f| syncer::archive_folder(f).is_some())
        };
        match &self.nav {
            Nav::Folder { account, folder_id } => {
                let in_archive = self.folders.get(account).is_some_and(|f| {
                    f.iter().any(|f| {
                        f.id == *folder_id
                            && matches!(
                                f.role,
                                FolderRole::Archive | FolderRole::All | FolderRole::Drafts
                            )
                    })
                });
                !in_archive && works(account)
            }
            Nav::AllInboxes | Nav::AllStarred => {
                self.accounts.iter().any(|a| works(a.account.id.as_str()))
            }
        }
    }

    // ----- loading -------------------------------------------------------------

    fn load_folders(&self) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        let ids: Vec<String> = self
            .accounts
            .iter()
            .map(|a| a.account.id.as_str().to_owned())
            .collect();
        let totals_svc = svc.clone();
        let off_svc = svc.clone();
        let off_ids: Vec<String> = self
            .accounts
            .iter()
            .map(|a| a.account.id.as_str().to_owned())
            .collect();
        Task::batch([
            Task::perform(
                blocking(move || {
                    off_ids
                        .into_iter()
                        .filter(|id| off_svc.store.archive_blocked(id).unwrap_or(false))
                        .collect::<HashSet<_>>()
                }),
                |r| Message::ArchiveOffLoaded(r.unwrap_or_default()),
            ),
            Task::perform(
                blocking(move || {
                    ids.into_iter()
                        .map(|id| (id.clone(), svc.store.folders(&id).unwrap_or_default()))
                        .collect::<Vec<_>>()
                }),
                |r| Message::FoldersLoaded(r.unwrap_or_default()),
            ),
            Task::perform(
                blocking(move || totals_svc.store.account_totals().unwrap_or_default()),
                |r| Message::TotalsLoaded(r.unwrap_or_default()),
            ),
        ])
    }

    /// Counts the figures for the Statistics page in the background.
    pub(crate) fn load_stats(&self) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        let ids: Vec<String> = self
            .accounts
            .iter()
            .map(|a| a.account.id.as_str().to_owned())
            .collect();
        let own: Vec<String> = self
            .accounts
            .iter()
            .map(|a| a.account.email.to_string())
            .collect();
        let (now, tz) = (self.now.max(unix_now()), i64::from(self.tz));
        Task::perform(
            blocking(move || svc.store.statistics(&ids, &own, now, tz).ok()),
            |r| Message::StatsLoaded(r.flatten()),
        )
    }

    /// Scrolls the conversation list back to the top. Used whenever what the list shows is
    /// replaced (another folder, a search, a filter), so the rows that are built always match
    /// where the scroll area really is.
    pub(crate) fn list_to_top(&mut self) -> Task<Message> {
        self.list_scroll = 0.0;
        iced::widget::operation::snap_to(
            iced::widget::Id::new(LIST_SCROLL),
            iced::widget::scrollable::RelativeOffset::START,
        )
    }

    fn load_threads(&mut self) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        let nav = self.nav.clone();
        let limit = self.limit;
        let unread_only = self.unread_only;
        self.list_loading = true;
        Task::perform(
            blocking(move || {
                svc.store
                    .list_threads(&scope_of(&nav), unread_only, None, limit)
                    .unwrap_or_default()
                    .into_iter()
                    .collect::<Vec<_>>()
                    .pipe(|t| (nav, limit, t))
            }),
            |r| match r {
                Some((nav, limit, t)) => Message::ThreadsLoaded(nav, limit, t),
                None => Message::ThreadsLoaded(Nav::AllInboxes, 0, Vec::new()),
            },
        )
    }

    fn load_thread(&self, key: String) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        let k = key.clone();
        // Each message is shown once, even when the server keeps it under several folders;
        // the copy in the folder being looked at is the one shown.
        let scope = match &self.reader {
            Some(r) if r.thread_key == key => r.scope.clone(),
            _ => scope_of(&self.nav),
        };
        let folders = self.folders.clone();
        Task::perform(
            blocking(move || {
                svc.store
                    .thread_view(&key, |m| in_scope(&scope, m, &folders))
                    .unwrap_or_default()
            }),
            move |r| Message::ThreadLoaded(k.clone(), r.unwrap_or_default()),
        )
    }

    pub fn reload_all(&mut self) -> Task<Message> {
        let mut tasks = vec![self.load_folders(), self.load_threads()];
        if let Some(r) = &self.reader {
            tasks.push(self.load_thread(r.thread_key.clone()));
        }
        if !self.search.trim().is_empty() {
            tasks.push(self.run_search());
        }
        Task::batch(tasks)
    }

    fn load_body(&mut self, id: i64) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        if self.bodies.contains_key(&id) {
            return Task::none();
        }
        self.bodies.insert(id, BodyState::Loading);
        Task::perform(svc.read_message(id, false), move |r| {
            Message::BodyLoaded(id, r.map(Box::new))
        })
    }

    /// Keeps the decoded text of the open conversation only: what was read before is dropped
    /// (it is read again from the database in a moment if it is opened again), so memory does
    /// not grow with every message opened.
    pub fn prune_bodies(&mut self) {
        match &self.reader {
            None => self.bodies.clear(),
            Some(r) => {
                let open: HashSet<i64> = r.messages.iter().map(|m| m.id).collect();
                self.bodies.retain(|id, _| open.contains(id));
            }
        }
        // Give the freed memory back instead of keeping it for the next large message.
        if self.bodies.is_empty() {
            self.bodies.shrink_to(8);
        }
    }

    /// Forgets the search results (also those of the servers), at the end of a search and when
    /// the program locks: they are mail content.
    pub(crate) fn drop_hits(&mut self) {
        self.hits = None;
        self.local_hits = Vec::new();
        self.remote_hits = Vec::new();
        self.remote_state = RemoteState::Idle;
    }

    /// Which accounts a search looks in: with "All inboxes" (and "All starred") every account,
    /// in an account's folder only that account. There is no switch for it: where you are
    /// tells what you mean.
    pub fn search_scope(&self) -> SearchScope {
        match &self.nav {
            Nav::AllInboxes | Nav::AllStarred => SearchScope::Everywhere,
            Nav::Folder { account, .. } => SearchScope::Account(account.clone()),
        }
    }

    fn run_search(&mut self) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        let text = self.search.clone();
        let scope = self.search_scope();
        // In "All starred" only starred mail is searched.
        let only_starred = matches!(self.nav, Nav::AllStarred);
        let seq = self.search_seq;
        Task::perform(
            blocking(move || {
                let mut query = SearchQuery::parse(&text);
                if only_starred {
                    query = query.only_starred();
                }
                svc.store
                    .search(&query, &scope, SearchSort::Newest, 100)
                    .unwrap_or_default()
            }),
            move |r| Message::SearchDone(seq, r.unwrap_or_default()),
        )
    }

    // ----- helpers for the views --------------------------------------------------

    pub fn folder(&self, account: &str, folder_id: i64) -> Option<&FolderRow> {
        self.folders
            .get(account)?
            .iter()
            .find(|f| f.id == folder_id)
    }

    pub fn current_folder(&self) -> Option<&FolderRow> {
        match &self.nav {
            Nav::Folder { account, folder_id } => self.folder(account, *folder_id),
            Nav::AllInboxes | Nav::AllStarred => None,
        }
    }

    pub fn account_state(&self, id: &str) -> Option<&AccountState> {
        self.accounts.iter().find(|a| a.account.id.as_str() == id)
    }

    pub fn unread_inboxes(&self) -> u32 {
        self.folders
            .values()
            .flatten()
            .filter(|f| f.role == FolderRole::Inbox)
            .map(|f| f.unread)
            .sum()
    }

    /// While locked: the unread counts the watchers last heard from the servers, added up.
    fn locked_unread(&self) -> u32 {
        self.locked_watch
            .iter()
            .filter_map(|(_, w)| w.count())
            .fold(0u32, u32::saturating_add)
    }

    /// Keeps the count-only watchers running exactly while the mail is locked, the program is
    /// meant to stay in the background, and it is not on its way out. The watchers cannot open
    /// the mail (it is sealed); they ask each server only how many inbox messages are unread, so
    /// the number on the icon keeps up while nobody has typed the passcode.
    fn sync_locked_watch(&mut self) {
        let wanted = self.is_locked() && self.runs_in_background() && !self.closing;
        if !wanted {
            for (_, w) in self.locked_watch.drain(..) {
                w.stop();
            }
            return;
        }
        if !self.locked_watch.is_empty() {
            return;
        }
        let Some(svc) = self.svc.clone() else {
            return;
        };
        for account in svc.accounts() {
            let id = account.id.as_str().to_owned();
            let handle = svc.start_unseen_watch(account);
            self.locked_watch.push((id, handle));
        }
    }

    /// The unread count currently shown on the window icon.
    pub fn badge_shown(&self) -> usize {
        self.badge_shown
    }

    pub fn title(&self) -> String {
        let n = self.unread_inboxes();
        if n > 0 {
            format!("({n}) EMAYL")
        } else {
            // Only the name: the taskbar and the window list show this text. The version is
            // in Settings.
            "EMAYL".to_owned()
        }
    }

    pub(crate) fn toast(&mut self, text: impl Into<String>, bad: bool) {
        self.toast = Some(Toast {
            text: text.into(),
            bad,
            until: self.now + TOAST_SECS,
            go: None,
        });
    }

    /// A message with a "Show" button; it stays a little longer so there is time to press it.
    pub(crate) fn toast_with_show(&mut self, text: impl Into<String>, go: Nav) {
        self.toast = Some(Toast {
            text: text.into(),
            bad: false,
            until: self.now + TOAST_SECS + 4,
            go: Some(go),
        });
    }

    /// Tells the person when mail has newly landed in the Spam folder of an account, so that a
    /// wanted message that was misjudged is not lost unnoticed. Only a rise counts: reading or
    /// moving mail out of Spam never announces anything.
    fn announce_spam(&mut self, before: &HashMap<String, u32>) {
        let mut found: Vec<(String, i64, u32, String)> = Vec::new();
        for (account, rows) in &self.folders {
            let now = crate::view::sidebar::junk_unread(rows);
            let was = before.get(account).copied().unwrap_or(now);
            if now > was
                && let Some(f) = rows.iter().find(|f| f.role == FolderRole::Junk)
            {
                found.push((
                    account.clone(),
                    f.id,
                    now - was,
                    crate::view::sidebar::folder_label(f),
                ));
            }
        }
        found.sort();
        let Some((account, folder_id, n, label)) = found.first().cloned() else {
            return;
        };
        let who = self
            .account_state(&account)
            .map(|a| a.account.email.to_string())
            .unwrap_or_default();
        let text = if n == 1 {
            format!("A new message went to {label} ({who}).")
        } else {
            format!("{n} new messages went to {label} ({who}).")
        };
        self.toast_with_show(text, Nav::Folder { account, folder_id });
    }

    /// What to say after mail was archived, and where it can be found. `account` is the
    /// account the mail belonged to when that is a single one.
    fn archived_notice(&self, text: &str, account: Option<&str>) -> (String, Option<Nav>) {
        let lead = text.trim_end_matches('.');
        let found = account.and_then(|a| {
            let rows = self.folders.get(a)?;
            let f = mailcore::syncer::archive_folder(rows)?;
            Some((a.to_owned(), f.id, crate::view::sidebar::folder_label(f)))
        });
        match found {
            Some((account, folder_id, label)) => (
                format!("{lead}. Find it in “{label}”."),
                Some(Nav::Folder { account, folder_id }),
            ),
            None => (
                format!("{lead}. It is kept in the “Archive” folder of its account."),
                None,
            ),
        }
    }

    /// What to say after mail was moved to the Junk (Spam) folder, the Trash, or back to the
    /// Inbox: the folder is named as this account names it ("Junk", "Spam", "Junk E-mail"...),
    /// with a link to open it. A message that says anything else (deleted for good, nothing to
    /// change) is kept as it is.
    fn moved_notice(
        &self,
        action: Action,
        text: &str,
        account: Option<&str>,
    ) -> (String, Option<Nav>) {
        let role = match action {
            Action::Spam if text.starts_with("Moved to") => FolderRole::Junk,
            Action::Delete if text.starts_with("Moved to Trash") => FolderRole::Trash,
            Action::NotSpam | Action::MoveToInbox if text.contains("held in Spam") => {
                return (text.to_owned(), None);
            }
            Action::NotSpam | Action::MoveToInbox if text.starts_with("Moved back") => {
                FolderRole::Inbox
            }
            _ => return (text.to_owned(), None),
        };
        let lead = text.trim_end_matches('.');
        // "Moved to Trash (3 conversations)" keeps its count.
        let tail = lead
            .split_once(" (")
            .map(|(_, c)| format!(" ({c}"))
            .unwrap_or_default();
        let found = account.and_then(|a| {
            let f = self
                .folders
                .get(a)?
                .iter()
                .find(|f| f.role == role && f.selectable)?;
            Some((a.to_owned(), f.id, crate::view::sidebar::folder_label(f)))
        });
        match (found, role) {
            (Some((account, folder_id, label)), FolderRole::Inbox) => (
                format!("Moved back to the {label}{tail}."),
                Some(Nav::Folder { account, folder_id }),
            ),
            (Some((account, folder_id, label)), _) => (
                format!("Moved to “{label}”{tail}."),
                Some(Nav::Folder { account, folder_id }),
            ),
            (None, FolderRole::Junk) => (
                format!("Moved to the Junk (Spam) folder of its account{tail}."),
                None,
            ),
            (None, _) => (text.to_owned(), None),
        }
    }

    pub(crate) fn wake_all(&self) {
        for a in &self.accounts {
            a.handle.wake();
        }
    }

    // ----- update ---------------------------------------------------------------

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let task = self.apply(message);
        // Leaving the add-account steps while the browser is open ends that sign-in.
        if self.signing_in.as_ref().is_some_and(|s| !s.existing)
            && !matches!(self.screen, Screen::AddAccount { .. })
        {
            self.stop_sign_in();
        }
        match self.pending_sound.take() {
            Some(sound) => {
                let volume = self.prefs.volume;
                Task::batch([
                    task,
                    Task::perform(
                        async move {
                            chime::play(sound, volume);
                        },
                        |()| Message::SoundDone(None),
                    ),
                ])
            }
            None => task,
        }
    }

    /// Plays a sample of a sound for the settings page and reports what is wrong, if anything.
    fn sample(&mut self, sent: bool) -> Task<Message> {
        self.sound_note = None;
        let sound = if sent {
            chime::Sound::Sent
        } else {
            chime::Sound::NewMail(self.prefs.tone)
        };
        let volume = self.prefs.volume;
        Task::perform(blocking(move || chime::test(sound, volume)), |r| {
            Message::SoundDone(r.and_then(Result::err).map(|e| e.to_string()))
        })
    }

    /// Asks for a sound when an inbox got more unread mail than before and the person did not
    /// cause it. At most one sound per batch, and not more often than every few seconds.
    fn chime_new_mail(&mut self, before: &HashMap<String, u32>) {
        if !self.prefs.sound || self.is_locked() || unix_now() < self.chime_hold {
            return;
        }
        let rose = self.folders.iter().any(|(account, rows)| {
            let now = rows
                .iter()
                .filter(|f| f.role == FolderRole::Inbox)
                .map(|f| f.unread)
                .sum::<u32>();
            // An account not seen before, or one whose inbox was not known yet (first sync), is
            // not new mail: it is the mail that was already there.
            before.get(account).is_some_and(|was| now > *was)
        });
        if !rose {
            return;
        }
        let soon = self
            .chime_last
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(3));
        if !soon {
            self.chime_last = Some(std::time::Instant::now());
            self.pending_sound = Some(chime::Sound::NewMail(self.prefs.tone));
        }
    }

    pub(crate) fn queue_sound(&mut self, sound: chime::Sound) {
        self.pending_sound = Some(sound);
    }

    /// The person's own changes to the mail (mark as unread, move to the inbox, undo) raise the
    /// unread count without any mail arriving: no new-mail sound for a few seconds.
    fn hold_chime(&mut self) {
        self.chime_hold = unix_now() + 8;
    }

    fn apply(&mut self, message: Message) -> Task<Message> {
        // While locked, only the lock screen and the window itself respond. Results of work that
        // was still running when the lock came are dropped, so nothing of the mail reappears.
        if self.is_locked()
            && !matches!(
                message,
                Message::Lock(_)
                    | Message::Tick
                    // The notification-area icon must keep answering while locked: it is the
                    // only way back to a hidden window, and "Quit EMAYL" is the only way out.
                    | Message::TrayTick
                    | Message::WindowResized(_)
                    | Message::WindowState(_)
                    | Message::BadgeSet(_)
                    | Message::CloseRequested(_)
                    | Message::ClosingNow(_)
                    | Message::ScreenKnown(_)
                    | Message::SystemTheme(_)
                    | Message::SyncEnded(_)
            )
        {
            return Task::none();
        }
        // The idle time is judged first, on the wall clock, before anything else is handled. A
        // key press after a long sleep (or a late timer) must not count as activity that
        // postpones a lock that was already due.
        if !self.is_locked() {
            let now = unix_now();
            if now < self.lock.last_activity {
                // The clock was set back: count from here rather than waiting for it to catch up.
                self.lock.last_activity = now;
            }
            if self.idle_expired(now) {
                self.now = now;
                let locking = self.auto_lock_check();
                if self.is_locked() {
                    return locking;
                }
            }
        }
        // Keys that do something of their own are still key presses for the idle lock.
        if matches!(
            message,
            Message::Escape | Message::Back | Message::KeyNav(_) | Message::Find(_)
        ) {
            self.lock.last_activity = unix_now();
        }
        match message {
            Message::Lock(m) => return self.lock_update(m),
            Message::Tick => return self.on_tick(),

            Message::WindowResized(size) => {
                self.window_size = Some(size);
                self.window_dirty = true;
            }
            Message::WindowState(maximized) => self.remember_window_state(maximized),
            Message::BadgeSet(ok) => self.badge_ok = ok,
            Message::ToggleAccount(id) => {
                if !self.prefs.open_accounts.remove(&id) {
                    self.prefs.open_accounts.insert(id);
                }
                self.prefs_dirty = true;
            }
            Message::ClickAccount(id) => {
                // First press: unfold the account and show its inbox. The next press folds it
                // again and shows every account's inbox together.
                if self.prefs.open_accounts.remove(&id) {
                    self.prefs_dirty = true;
                    return self.apply(Message::Go(Nav::AllInboxes));
                }
                self.prefs.open_accounts.insert(id.clone());
                self.prefs_dirty = true;
                let inbox = self
                    .folders
                    .get(&id)
                    .and_then(|f| f.iter().find(|f| f.role == FolderRole::Inbox))
                    .map(|f| f.id);
                if let Some(folder_id) = inbox {
                    return self.apply(Message::Go(Nav::Folder {
                        account: id,
                        folder_id,
                    }));
                }
                // The folders are not known yet: at least show the mail that is on screen.
                self.screen = Screen::Mailbox;
            }
            Message::SetBackground(on) => {
                self.prefs.background = on;
                self.prefs_dirty = true;
            }
            Message::TrayTick => {
                let mut tasks = Vec::new();
                // The icon can disappear after it was placed (the panel that showed it was closed,
                // or the desktop's tray extension switched off). A window hidden for that icon
                // would then be lost, so it comes back.
                if self.tray_on && !crate::tray::alive() {
                    self.tray_on = false;
                    if self.hidden_to_tray {
                        self.hidden_to_tray = false;
                        tasks.push(Self::show_hidden_window());
                    }
                }
                tasks.push(self.on_tray_events(crate::tray::poll(), std::time::Instant::now()));
                return Task::batch(tasks);
            }
            Message::QuitNow => {
                self.force_quit = true;
                return iced::window::oldest()
                    .and_then(|id| Task::done(Message::CloseRequested(id)));
            }
            Message::CloseRequested(id) => {
                match crate::tray::close_action(self.keeps_running_on_close(), self.tray_on) {
                    crate::tray::CloseAction::End => {}
                    action => {
                        // The window leaves the screen; mail goes on arriving. What is
                        // remembered is written now, in case the computer is switched off later.
                        self.flush_prefs();
                        self.hidden_to_tray = action == crate::tray::CloseAction::HideToTray;
                        return if self.hidden_to_tray {
                            iced::window::set_mode(id, iced::window::Mode::Hidden)
                        } else {
                            iced::window::minimize(id, true)
                        };
                    }
                }
                // Ask whether the window is maximised right now, so the very last change is
                // remembered; the regular two-second beat ends the program if the answer never
                // comes, so the close button can never get stuck.
                self.closing = true;
                return iced::window::is_maximized(id).map(Message::ClosingNow);
            }
            Message::ClosingNow(maximized) => {
                self.remember_window_state(maximized);
                return self.finish_closing();
            }
            Message::ScreenKnown(screen) => return self.on_screen_known(screen),
            Message::SaveAttachment(m, i) => return self.save_attachment(m, i, false),
            Message::SaveConfirmed(m, i) => {
                self.dialog = None;
                return self.save_attachment(m, i, true);
            }
            Message::AttachmentSaved(r) => match r {
                // An empty text means the person closed the "Save as" window: nothing to report.
                Ok(t) if t.is_empty() => {}
                Ok(t) => self.toast(t, false),
                Err(e) => self.toast(e, true),
            },
            Message::Compose(m) => return self.update_compose(m),
            Message::Outbox(m) => return self.update_outbox(m),
            Message::SyncEnded(_) => {}
            Message::Go(nav) => {
                // "All inboxes" is the overview: every account folds its folders away.
                if nav == Nav::AllInboxes && !self.prefs.open_accounts.is_empty() {
                    self.prefs.open_accounts.clear();
                    self.prefs_dirty = true;
                }
                self.nav = nav;
                self.limit = PAGE;
                self.screen = Screen::Mailbox;
                self.reader = None;
                self.threads.clear();
                self.selecting = false;
                self.selected.clear();
                self.search.clear();
                self.drop_hits();
                return Task::batch([self.list_to_top(), self.load_threads()]);
            }
            Message::TotalsLoaded(totals) => self.totals = Some(totals),
            Message::ArchiveOffLoaded(off) => self.archive_off = off,
            Message::ShowStats => {
                self.screen = Screen::Stats;
                return self.load_stats();
            }
            Message::StatsLoaded(stats) => {
                self.stats_failed = stats.is_none();
                if stats.is_some() {
                    self.stats = stats;
                }
            }
            Message::FoldersLoaded(all) => {
                let before: HashMap<String, u32> = self
                    .folders
                    .iter()
                    .map(|(a, f)| (a.clone(), crate::view::sidebar::junk_unread(f)))
                    .collect();
                let inbox_before: HashMap<String, u32> = self
                    .folders
                    .iter()
                    .filter(|(_, f)| f.iter().any(|f| f.role == FolderRole::Inbox))
                    .map(|(a, f)| {
                        let n = f
                            .iter()
                            .filter(|f| f.role == FolderRole::Inbox)
                            .map(|f| f.unread)
                            .sum();
                        (a.clone(), n)
                    })
                    .collect();
                let first_load = self.folders.is_empty();
                self.folders = all.into_iter().collect();
                if !first_load {
                    self.announce_spam(&before);
                    self.chime_new_mail(&inbox_before);
                }
                // Reopen the folder that was open last time (once, if it still exists).
                if let Some((account, folder_id)) = self.restore_view.take()
                    && matches!(self.nav, Nav::AllInboxes)
                    && self
                        .folders
                        .get(&account)
                        .is_some_and(|f| f.iter().any(|f| f.id == folder_id))
                {
                    self.nav = Nav::Folder { account, folder_id };
                    return self.load_threads();
                }
                // "All starred" was open when the program was closed (once).
                if std::mem::take(&mut self.restore_starred) && matches!(self.nav, Nav::AllInboxes)
                {
                    self.nav = Nav::AllStarred;
                    return self.load_threads();
                }
                // First start: the inbox shows up after the first sync; prefer it to "all inboxes"
                // when there is a single account.
                if matches!(self.nav, Nav::AllInboxes) && self.accounts.len() == 1 {
                    let id = self.accounts[0].account.id.as_str().to_owned();
                    if let Some(f) = self
                        .folders
                        .get(&id)
                        .and_then(|f| f.iter().find(|f| f.role == FolderRole::Inbox))
                    {
                        self.nav = Nav::Folder {
                            account: id,
                            folder_id: f.id,
                        };
                        return self.load_threads();
                    }
                }
            }
            Message::ThreadsLoaded(nav, limit, threads) => {
                if nav == self.nav && limit == self.limit {
                    self.threads = threads;
                    self.list_loading = false;
                    let present: std::collections::HashSet<&str> =
                        self.threads.iter().map(|t| t.thread_key.as_str()).collect();
                    self.selected.retain(|k| present.contains(k.as_str()));
                }
            }
            Message::ShowMore => {
                self.limit += PAGE;
                return self.load_threads();
            }
            Message::LoadOlder(folder_id) => {
                let Some(svc) = self.svc.clone() else {
                    return Task::none();
                };
                self.busy_older = true;
                return Task::perform(svc.load_older(folder_id), Message::OlderLoaded);
            }
            Message::OlderLoaded(r) => {
                self.busy_older = false;
                match r {
                    Ok(0) => self.toast("There is no older mail on the server.", false),
                    Ok(n) => {
                        self.toast(format!("Loaded {n} older messages."), false);
                        self.limit += PAGE * 5;
                        return self.reload_all();
                    }
                    Err(e) => self.toast(e, true),
                }
            }
            Message::RefreshNow => {
                self.wake_all();
                self.toast("Checking for new mail…", false);
            }
            Message::OpenThread(key, scope) => {
                // Opening a message is for reading it: the keys act on it from here on.
                self.key_pane = Pane::Reader;
                if let Some(f) = &mut self.find {
                    f.current = 0;
                }
                self.reader = Some(Reader {
                    thread_key: key.clone(),
                    messages: Vec::new(),
                    expanded: BTreeSet::new(),
                    quotes_open: BTreeSet::new(),
                    details_open: BTreeSet::new(),
                    scope,
                });
                return self.load_thread(key);
            }
            Message::ThreadLoaded(key, msgs) => return self.on_thread_loaded(key, msgs),
            Message::BodyLoaded(id, r) => {
                // An answer for a message that is no longer open is not kept.
                if !self
                    .reader
                    .as_ref()
                    .is_some_and(|r| r.messages.iter().any(|m| m.id == id))
                {
                    self.bodies.remove(&id);
                    return Task::none();
                }
                self.bodies.insert(
                    id,
                    match r {
                        Ok(m) => BodyState::Ready(m),
                        Err(e) => BodyState::Failed(e),
                    },
                );
                // Bodies are cached now: the list shows their previews. The list is
                // refreshed at the next tick, not once per message.
                self.list_stale = true;
            }
            Message::Prefetched(n) => {
                if n > 0 {
                    self.list_stale = true;
                }
            }
            Message::ToggleExpand(id) => {
                if let Some(r) = &mut self.reader
                    && !r.expanded.remove(&id)
                {
                    r.expanded.insert(id);
                    return self.load_body(id);
                }
            }
            Message::ToggleQuotes(id) => {
                if let Some(r) = &mut self.reader
                    && !r.quotes_open.remove(&id)
                {
                    r.quotes_open.insert(id);
                }
            }
            Message::ToggleDetails(id) => {
                if let Some(r) = &mut self.reader
                    && !r.details_open.remove(&id)
                {
                    r.details_open.insert(id);
                }
            }
            Message::Data(m) => return self.on_data(m),
            Message::SetUnreadOnly(on) => {
                self.unread_only = on;
                self.selected.clear();
                return Task::batch([self.list_to_top(), self.load_threads()]);
            }
            Message::ListScrolled(offset, height) => {
                self.list_scroll = offset;
                self.list_height = height;
            }
            Message::CloseReader => {
                self.reader = None;
                self.find = None;
            }
            Message::Act(action) => return self.on_action(action),
            Message::SelectMode(on) => {
                self.selecting = on;
                self.selected.clear();
                if on {
                    self.reader = None;
                }
            }
            Message::ToggleSelect(key) => {
                if !self.selected.remove(&key) {
                    self.selected.insert(key);
                }
            }
            Message::SelectAll => {
                self.selected = self.threads.iter().map(|t| t.thread_key.clone()).collect();
            }
            Message::SelectNone => self.selected.clear(),
            Message::Bulk(action) => return self.on_bulk(action),
            Message::BulkDone(r) => {
                if r.is_ok() {
                    self.selected.clear();
                    self.selecting = false;
                }
                return self.update(Message::ActionDone(r));
            }
            Message::ActionDone(r) => {
                match r {
                    // The quiet "marked as read" that opening a message does says nothing.
                    Ok(text) if text.is_empty() => {}
                    Ok(text) if text.starts_with("Archived") && self.archive_hint.is_some() => {
                        let account = self.archive_hint.take().flatten();
                        match self.archived_notice(&text, account.as_deref()) {
                            (t, Some(go)) => self.toast_with_show(t, go),
                            (t, None) => self.toast(t, false),
                        }
                    }
                    Ok(text) if self.move_hint.is_some() => {
                        let (action, account) =
                            self.move_hint.take().unwrap_or((Action::Spam, None));
                        match self.moved_notice(action, &text, account.as_deref()) {
                            (t, Some(go)) => self.toast_with_show(t, go),
                            (t, None) => self.toast(t, false),
                        }
                    }
                    Ok(text) => self.toast(text, false),
                    Err(e) => {
                        self.archive_hint = None;
                        self.move_hint = None;
                        self.toast(e, true);
                    }
                }
                self.wake_all();
                return self.reload_all();
            }
            Message::ToastShow(nav) => {
                self.toast = None;
                if let Nav::Folder { account, .. } = &nav
                    && self.accounts.len() > 1
                    && self.prefs.open_accounts.insert(account.clone())
                {
                    self.prefs_dirty = true;
                }
                return self.apply(Message::Go(nav));
            }
            Message::AskPermanent(t) => self.dialog = Some(Dialog::PermanentDelete(t)),
            Message::AskDeleteAllData => self.dialog = Some(Dialog::DeleteAllData),
            Message::ConfirmDeleteAllData => {
                self.dialog = None;
                // A second copy of the program does the removal once this one has closed, so
                // that none of the files are in use.
                if crate::purge::start_after_exit(false) {
                    return iced::exit();
                }
                self.toast("The data could not be deleted from here.", true);
            }
            Message::ConfirmPermanentDelete => {
                let Some(Dialog::PermanentDelete(targets)) = self.dialog.take() else {
                    return Task::none();
                };
                let Some(svc) = self.svc.clone() else {
                    return Task::none();
                };
                self.reader = None;
                self.selected.clear();
                self.selecting = false;
                return Task::perform(
                    blocking(move || {
                        for (folder_id, uid) in targets {
                            let m = svc.store.message_by_uid(folder_id, uid).ok().flatten();
                            if let Some(m) = m {
                                syncer::delete_permanently(&svc.store, &m)
                                    .map_err(|e| e.to_string())?;
                            }
                        }
                        Ok("Deleted for good.".to_owned())
                    }),
                    |r: Option<Result<String, String>>| {
                        Message::ActionDone(
                            r.unwrap_or_else(|| Err("The action did not finish.".into())),
                        )
                    },
                );
            }
            Message::CopyText(t) => {
                self.toast("Copied.", false);
                return iced::clipboard::write(t);
            }
            Message::LinkClicked(link) => self.dialog = Some(Dialog::Link(link)),
            Message::OpenLink(url) => {
                self.dialog = None;
                return Task::perform(blocking(move || util::open_in_browser(&url)), |r| match r {
                    Some(Ok(())) => Message::CloseDialog,
                    Some(Err(e)) => Message::ActionDone(Err(e)),
                    None => Message::CloseDialog,
                });
            }
            Message::SearchChanged(text) => {
                self.selecting = false;
                self.selected.clear();
                self.search = text;
                self.search_seq += 1;
                self.remote_hits.clear();
                self.remote_state = RemoteState::Idle;
                if self.search.trim().is_empty() {
                    self.drop_hits();
                    return self.list_to_top();
                }
                let seq = self.search_seq;
                // The timer is created when the task runs, not here, so this also works
                // outside a Tokio runtime context.
                return Task::perform(
                    async { tokio::time::sleep(SEARCH_DELAY).await },
                    move |()| Message::SearchRun(seq),
                );
            }
            Message::SearchRun(seq) => {
                if seq == self.search_seq && !self.search.trim().is_empty() {
                    return self.run_search();
                }
            }
            Message::SearchDone(seq, hits) => {
                if seq == self.search_seq && !self.search.trim().is_empty() {
                    self.local_hits = hits;
                    let remote: &[SearchHit] = if self.remote_seq == seq {
                        &self.remote_hits
                    } else {
                        &[]
                    };
                    self.hits = Some(merge_hits(&self.local_hits, remote));
                    let mut tasks = vec![self.list_to_top()];
                    // The servers are asked once the typing has paused, not on every key.
                    if self.server_search && self.remote_seq != seq {
                        self.remote_state = RemoteState::Waiting;
                        tasks.push(Task::perform(
                            async { tokio::time::sleep(REMOTE_SEARCH_DELAY).await },
                            move |()| Message::SearchRemoteRun(seq),
                        ));
                    }
                    return Task::batch(tasks);
                }
            }
            Message::SearchRemoteRun(seq) => {
                if seq == self.search_seq
                    && self.server_search
                    && !self.search.trim().is_empty()
                    && let Some(svc) = self.svc.clone()
                {
                    self.remote_state = RemoteState::Searching;
                    let text = self.search.clone();
                    let account = match &self.nav {
                        Nav::Folder { account, .. } => Some(account.clone()),
                        Nav::AllInboxes | Nav::AllStarred => None,
                    };
                    return Task::perform(svc.search_remote(text, account), move |r| {
                        Message::SearchRemoteDone(seq, Box::new(r))
                    });
                }
            }
            Message::SearchRemoteDone(seq, r) => {
                if seq == self.search_seq && self.server_search && !self.search.trim().is_empty() {
                    match *r {
                        Ok(o) => {
                            self.remote_state = RemoteState::Done {
                                folders: o.folders,
                                skipped_words: o.skipped_words,
                                problems: o.problems.len(),
                            };
                            let found = !o.hits.is_empty();
                            self.remote_hits = o.hits;
                            if matches!(self.nav, Nav::AllStarred) {
                                self.remote_hits.retain(|h| h.message.is_flagged());
                            }
                            self.remote_seq = seq;
                            self.hits = Some(merge_hits(&self.local_hits, &self.remote_hits));
                            // Headers of older mail were stored: the counts in the side bar move.
                            if found {
                                return self.load_folders();
                            }
                        }
                        Err(e) => self.remote_state = RemoteState::Failed(e),
                    }
                }
            }
            Message::SearchServer(on) => {
                self.server_search = on;
                self.remote_hits.clear();
                self.remote_state = RemoteState::Idle;
                self.search_seq += 1;
                if !self.search.trim().is_empty() {
                    return self.run_search();
                }
            }
            Message::ClearSearch => {
                self.search.clear();
                self.search_seq += 1;
                self.drop_hits();
                self.local_hits.clear();
                self.remote_hits.clear();
                self.remote_state = RemoteState::Idle;
                return self.list_to_top();
            }
            Message::ShowAddAccount => {
                self.stop_sign_in();
                self.wizard = Wizard::default();
                self.screen = Screen::AddAccount {
                    first: self.accounts.is_empty(),
                };
            }
            Message::ShowAccounts => self.screen = Screen::Accounts,
            Message::ShowMailbox => self.screen = Screen::Mailbox,
            Message::SystemTheme(mode) => self.system_dark = mode == iced::theme::Mode::Dark,
            Message::SetTheme(t) => self.change_look(|l| l.theme = t),
            Message::SetAccent(x) => self.change_look(|l| l.accent = x),
            Message::SetScale(s) => {
                if prefs::SCALES.contains(&s) {
                    self.change_look(|l| l.scale = s);
                }
            }
            Message::SetCompact(on) => self.change_look(|l| l.compact = on),
            Message::SetPreviews(on) => self.change_look(|l| l.previews = on),
            Message::SetSideBySide(on) => self.change_look(|l| l.side_by_side = on),
            Message::SetListWidth(w) => self.change_look(|l| {
                l.list_width = w;
                l.list_px = None;
            }),
            Message::SetBackdrop(b) => self.change_look(|l| l.backdrop = b),
            Message::SetPaper(on) => self.change_look(|l| l.paper = on),
            Message::SetGlass(on) => self.change_look(|l| l.glass = on),
            Message::SetSound(on) => {
                self.prefs.sound = on;
                self.prefs_dirty = true;
                self.sound_note = None;
            }
            Message::SetTone(t) => {
                self.prefs.tone = t;
                self.prefs_dirty = true;
                return self.sample(false);
            }
            Message::SetVolume(v) => {
                if prefs::VOLUMES.contains(&v) {
                    self.prefs.volume = v;
                    self.prefs_dirty = true;
                    return self.sample(false);
                }
            }
            Message::SetSoundSent(on) => {
                self.prefs.sound_sent = on;
                self.prefs_dirty = true;
                if on {
                    return self.sample(true);
                }
            }
            Message::PlaySample(sent) => return self.sample(sent),
            Message::SoundDone(note) => self.sound_note = note,
            Message::PaneDragStart => self.pane_drag = true,
            Message::SideDragStart => self.side_drag = true,
            Message::SideReset => {
                self.side_drag = false;
                self.change_look(|l| l.side_px = None);
            }
            Message::PaneDrag(x) => {
                if self.side_drag && x.is_finite() {
                    // The pointer sits in the middle of the divider handle that follows the
                    // side bar.
                    let want = x - crate::view::DIVIDER_PX / 2.0;
                    let px = want.clamp(prefs::SIDE_MIN_PX, self.side_px_limit());
                    self.prefs.look.side_px = Some(px.round() as u16);
                } else if self.pane_drag && x.is_finite() {
                    // The list starts after the side bar and its divider; the pointer sits in
                    // the middle of the divider handle that follows the list.
                    let want = x - self.side_px() - crate::view::DIVIDER_PX - 3.0;
                    let px = want.clamp(prefs::LIST_MIN_PX, self.list_px_limit());
                    // Whole pixels are enough, and they keep the picture from being redrawn for
                    // a move of a fraction of a pixel.
                    self.prefs.look.list_px = Some(px.round() as u16);
                }
            }
            Message::PaneDragEnd => {
                if self.pane_drag || self.side_drag {
                    self.pane_drag = false;
                    self.side_drag = false;
                    self.prefs_dirty = true;
                }
            }
            Message::PaneReset => {
                self.pane_drag = false;
                self.change_look(|l| l.list_px = None);
            }
            Message::RightSelect(key) => {
                if !self.selecting {
                    self.selecting = true;
                    self.selected.clear();
                    self.reader = None;
                }
                if !self.selected.remove(&key) {
                    self.selected.insert(key);
                }
            }
            Message::UpdateFound(found) => {
                if self.prefs.check_updates {
                    self.update = found;
                }
            }
            Message::DismissUpdate => self.update_dismissed = true,
            Message::SetCheckUpdates(on) => {
                self.prefs.check_updates = on;
                self.prefs_dirty = true;
                if on {
                    return self.check_for_update();
                }
                self.update = None;
            }
            Message::SetSendDelay(s) => {
                if crate::prefs::SEND_DELAYS.contains(&s) {
                    self.prefs.send_delay = s;
                    self.prefs_dirty = true;
                }
            }
            Message::BackToAccounts => {
                self.stop_sign_in();
                self.wizard = Wizard::default();
                self.screen = Screen::Accounts;
            }
            Message::WizName(s) => self.wizard.name = s,
            Message::WizEmail(s) => {
                self.wizard.email = s;
                if matches!(self.wizard.outcome, Outcome::Problem(_)) {
                    self.wizard.outcome = Outcome::Idle;
                }
            }
            Message::WizPassword(s) => self.wizard.password = s,
            Message::WizToggleShow => self.wizard.show_password = !self.wizard.show_password,
            Message::WizContinue => return self.wiz_continue(),
            Message::WizFound(r) => self.wiz_found(r),
            Message::WizManual => {
                if self.wizard.is_busy() {
                    return Task::none();
                }
                self.wizard.step = Step::Manual;
                self.wizard.outcome = Outcome::Idle;
                if let Some(f) = &self.wizard.found {
                    self.wizard.manual = crate::wizard::ManualFields::from_settings(&f.settings);
                }
            }
            Message::WizBack => {
                self.wizard.step = Step::Email;
                self.wizard.outcome = Outcome::Idle;
                self.wizard.clear_password();
            }
            Message::WizManualImapHost(s) => self.wizard.manual.imap_host = s,
            Message::WizManualImapPort(s) => self.wizard.manual.imap_port = s,
            Message::WizManualImapSecurity(s) => self.wizard.manual.imap_security = s,
            Message::WizManualSmtpHost(s) => self.wizard.manual.smtp_host = s,
            Message::WizManualSmtpPort(s) => self.wizard.manual.smtp_port = s,
            Message::WizManualSmtpSecurity(s) => self.wizard.manual.smtp_security = s,
            Message::WizManualUser(s) => self.wizard.manual.username = s,
            Message::WizSubmit => return self.wiz_submit(),
            Message::WizChecked(account, diagnosis) => {
                return self.wiz_checked(*account, diagnosis);
            }
            Message::CheckAccount(id) => {
                let (Some(svc), Some(account)) = (
                    self.svc.clone(),
                    self.svc.as_ref().and_then(|s| s.account(&id)),
                ) else {
                    return Task::none();
                };
                self.toast("Checking the connection…", false);
                return Task::perform(svc.check_account(account), move |d| {
                    Message::AccountChecked(id.clone(), d.map(Box::new))
                });
            }
            Message::AccountChecked(id, d) => {
                let email = self
                    .account_state(&id)
                    .map(|a| a.account.email.to_string())
                    .unwrap_or_default();
                self.toast = None;
                self.dialog = Some(match d {
                    Some(d) => Dialog::Report {
                        title: format!("Connection check for {email}"),
                        ok: d.all_ok(),
                        text: d.render_plain(),
                    },
                    None => Dialog::Info {
                        title: "Check stopped".into(),
                        text: "The check could not run.".into(),
                    },
                });
            }
            Message::AskRemoveAccount(id) => self.dialog = Some(Dialog::RemoveAccount(id)),
            Message::RemoveAccount(id) => return self.remove_account(&id),
            Message::AskChangePassword(id) => {
                self.dialog = Some(Dialog::ChangePassword {
                    account: id,
                    input: String::new(),
                })
            }
            Message::PasswordInput(s) => {
                if let Some(Dialog::ChangePassword { input, .. }) = &mut self.dialog {
                    *input = s;
                }
            }
            Message::SavePassword => {
                if let Some(Dialog::ChangePassword { account, mut input }) = self.dialog.take() {
                    let secret = SecretString::from(std::mem::take(&mut input));
                    zeroize::Zeroize::zeroize(&mut input);
                    if let (Some(svc), Ok(id)) = (&self.svc, AccountId::parse(&account)) {
                        match svc.set_password(&id, &secret) {
                            Ok(()) => {
                                if let Some(a) = self.account_state(&account) {
                                    a.handle.wake();
                                }
                                self.toast("Password saved. Trying again…", false);
                            }
                            Err(e) => self.toast(e.to_string(), true),
                        }
                    }
                }
            }
            Message::WizWebSignIn => return self.wiz_web_sign_in(),
            Message::WizWebSignedIn(account, result) => {
                return self.wiz_web_signed_in(*account, result);
            }
            Message::WizCancelSignIn => self.stop_sign_in(),
            Message::ResignIn(id) => return self.resign_in(&id),
            Message::ResignedIn(id, result) => self.resigned_in(&id, result),
            Message::ShowSettings => {
                self.screen = Screen::Settings;
                if let Some(svc) = self.svc.clone() {
                    return Task::perform(blocking(move || svc.store.sqlite_version().ok()), |v| {
                        Message::SqliteKnown(v.flatten())
                    });
                }
            }
            Message::SqliteKnown(v) => self.sqlite = v,
            Message::RetryAll => self.wake_all(),
            Message::RetryAccount(id) => {
                if let Some(a) = self.account_state(&id) {
                    a.handle.wake();
                }
            }
            Message::CloseDialog => self.dialog = None,
            Message::PaneEntered(pane) => self.key_pane = pane,
            Message::KeyNav(key) => return self.on_key_nav(key),
            Message::Find(m) => return self.on_find(m),
            Message::Back => return self.on_back(),
            Message::Escape => {
                if self.dialog.is_some() {
                    self.dialog = None;
                } else if self.find.is_some() {
                    self.find = None;
                } else if self.selecting {
                    self.selecting = false;
                    self.selected.clear();
                } else if self.narrow() && self.reader.is_some() && self.screen == Screen::Mailbox {
                    self.reader = None;
                } else if !self.search.is_empty() {
                    self.search.clear();
                    self.search_seq += 1;
                    self.drop_hits();
                    return self.list_to_top();
                } else if matches!(
                    self.screen,
                    Screen::Accounts | Screen::Settings | Screen::AddAccount { first: false }
                ) {
                    self.screen = Screen::Mailbox;
                } else if matches!(self.screen, Screen::Filters | Screen::Templates) {
                    self.screen = Screen::Settings;
                }
            }
        }
        Task::none()
    }

    /// Backspace (when no text box is using it), Alt+Left and the mouse's back button: one step
    /// back. It never throws anything away: nothing happens while a question is open, on the
    /// writing screen, on the lock screen, or where something typed and not yet saved would be
    /// left behind.
    fn on_back(&mut self) -> Task<Message> {
        if self.dialog.is_some() || self.is_locked() {
            return Task::none();
        }
        match self.screen.clone() {
            Screen::Mailbox => {
                if self.find.is_some() || self.selecting {
                    return Task::none();
                }
                if self.reader.is_some() {
                    self.reader = None;
                    self.key_pane = Pane::List;
                } else if !self.search.is_empty() {
                    self.search.clear();
                    self.search_seq += 1;
                    self.drop_hits();
                    return self.list_to_top();
                }
            }
            Screen::Accounts | Screen::Outbox | Screen::Stats => self.screen = Screen::Mailbox,
            Screen::Settings => {
                if self.lock.form.is_none() {
                    self.screen = Screen::Mailbox;
                }
            }
            Screen::Filters => {
                if self.rule_form.text.trim().is_empty() {
                    self.screen = Screen::Settings;
                }
            }
            Screen::Templates => {
                if self.template_form.name.trim().is_empty()
                    && self.template_form.body.text().trim().is_empty()
                {
                    self.screen = Screen::Settings;
                }
            }
            // Writing, signing in to a new account and the lock screen have their own buttons.
            Screen::AddAccount { .. } | Screen::Compose | Screen::Locked => {}
        }
        Task::none()
    }

    /// Which scroll area Page Up/Down, Home and End act on: the part of the mailbox the pointer
    /// was last over, or the one column of the other screens.
    pub fn scroll_target(&self) -> Option<&'static str> {
        match self.screen {
            Screen::Mailbox => {
                let mut pane = self.key_pane;
                if self.reader.is_none() && pane == Pane::Reader {
                    pane = Pane::List;
                }
                // With room for one pane only, that one is the message.
                if self.narrow() && self.reader.is_some() && !self.room_for_sidebar_and_message() {
                    pane = Pane::Reader;
                }
                Some(match pane {
                    Pane::Side => SIDE_SCROLL,
                    Pane::List => LIST_SCROLL,
                    Pane::Reader => READER_SCROLL,
                })
            }
            Screen::Compose | Screen::Locked => None,
            _ => Some(PAGE_SCROLL),
        }
    }

    fn on_key_nav(&mut self, key: KeyNav) -> Task<Message> {
        use iced::widget::operation::{AbsoluteOffset, focus_next, focus_previous, scroll_by};
        // A key press is activity, as for the automatic lock.
        self.lock.last_activity = unix_now();
        match key {
            KeyNav::Tab => return focus_next(),
            KeyNav::BackTab => return focus_previous(),
            _ => {}
        }
        if self.dialog.is_some() {
            return Task::none();
        }
        let Some(id) = self.scroll_target() else {
            return Task::none();
        };
        let id = iced::widget::Id::new(id);
        let height = if id == iced::widget::Id::new(LIST_SCROLL) && self.list_height > 0.0 {
            self.list_height
        } else {
            self.window_size
                .unwrap_or_else(|| self.prefs.window_size())
                .height
        };
        // A page is a little less than what is visible, so the line the eye was on stays in view.
        let page = (height * 0.85).max(120.0);
        match key {
            KeyNav::PageUp => scroll_by(id, AbsoluteOffset { x: 0.0, y: -page }),
            KeyNav::PageDown => scroll_by(id, AbsoluteOffset { x: 0.0, y: page }),
            KeyNav::Home => {
                if id == iced::widget::Id::new(LIST_SCROLL) {
                    return self.list_to_top();
                }
                iced::widget::operation::snap_to(
                    id,
                    iced::widget::scrollable::RelativeOffset::START,
                )
            }
            _ => iced::widget::operation::snap_to_end(id),
        }
    }

    fn on_tick(&mut self) -> Task<Message> {
        // A second start of the program asks this one to show its window (it may be hidden in the
        // notification area, or locked).
        let asked = self
            .svc
            .as_ref()
            .is_some_and(|s| mailcore::instance::take_show_request(&s.paths.data));
        let show = if asked {
            self.on_tray_events(
                vec![crate::tray::TrayEvent::Open],
                std::time::Instant::now(),
            )
        } else {
            Task::none()
        };
        Task::batch([show, self.on_tick_inner()])
    }

    fn on_tick_inner(&mut self) -> Task<Message> {
        crate::startup::still_alive();
        self.now = unix_now();
        self.prune_bodies();
        if self.closing {
            // The window never answered whether it is maximised: go by what was last known.
            self.remember_window_state(self.prefs.maximized);
            return self.finish_closing();
        }
        if self.is_locked() {
            // Window changes made on the lock screen are remembered too.
            return self.remember_while_locked();
        }
        let locking = self.auto_lock_check();
        if self.is_locked() {
            return locking;
        }
        if self.toast.as_ref().is_some_and(|t| t.until <= self.now) {
            self.toast = None;
        }
        if self
            .undo
            .as_ref()
            .is_some_and(|u| !u.working && u.until < self.now)
        {
            self.undo = None;
        }
        let mut changed = false;
        let mut prefetch = Vec::new();
        let mut refused_notes: Vec<String> = Vec::new();
        for a in &mut self.accounts {
            let status = a.handle.status();
            if let SyncStatus::Online {
                refused_total,
                last_refused,
                ..
            } = &status
            {
                if *refused_total > a.refused_seen
                    && let Some(note) = last_refused
                {
                    refused_notes.push(note.clone());
                }
                a.refused_seen = *refused_total;
            }
            let sig = match &status {
                SyncStatus::Online {
                    last_sync,
                    new_messages_total,
                    ..
                } => (*last_sync, *new_messages_total),
                _ => a.seen,
            };
            if sig != a.seen {
                a.seen = sig;
                changed = true;
                if matches!(status, SyncStatus::Online { .. }) {
                    prefetch.push(a.account.id.as_str().to_owned());
                }
            }
            // Mail that arrives during the first download is shown as it comes,
            // not only when the whole pass ends.
            let stored = match &status {
                SyncStatus::Syncing(p) => p.stored_total,
                _ => 0,
            };
            if stored != a.progress_seen {
                a.progress_seen = stored;
                changed |= stored > 0;
            }
            a.status = status;
        }
        if let Some(note) = refused_notes.last() {
            self.toast(note, true);
        }
        self.sync_outbox_view();
        let save = self.autosave();
        let remember = self.remember_tick();
        let mut tasks = vec![save, remember];
        if let Some(svc) = &self.svc {
            for id in prefetch {
                tasks.push(Task::perform(svc.prefetch(id), Message::Prefetched));
            }
        }
        if changed {
            tasks.push(self.reload_all());
            self.list_stale = false;
        } else if self.list_stale {
            self.list_stale = false;
            tasks.push(self.load_threads());
        }
        Task::batch(tasks)
    }

    /// Notices changes worth remembering and writes them, at most every couple of
    /// seconds. Also checks, early on, that the window fits the screen.
    fn remember_tick(&mut self) -> Task<Message> {
        let mut tasks = Vec::new();
        self.ticks = self.ticks.saturating_add(1);
        if !self.screen_checked && self.ticks <= 5 {
            tasks.push(
                iced::window::oldest()
                    .and_then(iced::window::monitor_size)
                    .map(Message::ScreenKnown),
            );
        }
        // Reading connections nobody uses are closed now and then (every half minute).
        if self.ticks.is_multiple_of(15)
            && let Some(svc) = self.svc.clone()
        {
            tasks.push(Task::perform(svc.close_idle_fetchers(), |()| ()).discard());
        }
        let view = match &self.nav {
            Nav::AllInboxes | Nav::AllStarred => None,
            Nav::Folder { account, folder_id } => Some((account.clone(), *folder_id)),
        };
        let starred_view = matches!(self.nav, Nav::AllStarred);
        if view != self.prefs.view
            || starred_view != self.prefs.starred_view
            || self.server_search != self.prefs.server_search
            || self.unread_only != self.prefs.unread_only
        {
            self.prefs.view = view;
            self.prefs.starred_view = starred_view;
            self.prefs.server_search = self.server_search;
            self.prefs.unread_only = self.unread_only;
            self.prefs_dirty = true;
        }
        if self.window_dirty {
            self.window_dirty = false;
            tasks.push(
                iced::window::oldest()
                    .and_then(iced::window::is_maximized)
                    .map(Message::WindowState),
            );
        }
        tasks.extend(self.refresh_badge());
        self.flush_prefs();
        Task::batch(tasks)
    }

    /// Keeps the unread-mail marks (taskbar button, window icon, dock) in step with the mail.
    /// Nothing is shown while the program is locked.
    pub(crate) fn refresh_badge(&mut self) -> Vec<Task<Message>> {
        self.sync_locked_watch();
        let unread = if self.is_locked() {
            // Only the bare number, and only when the person chose to keep running in the
            // background (see `sync_locked_watch`); no mail is open.
            self.locked_unread() as usize
        } else {
            self.unread_inboxes() as usize
        };
        let changed = unread != self.badge_shown;
        self.sync_tray(unread, changed);
        let mut tasks = Vec::new();
        if changed {
            self.badge_shown = unread;
            self.badge_ok = false;
            if !cfg!(windows) {
                // The window icon with a bubble in its corner (window lists on Linux). On
                // Windows the taskbar button does not use this icon; see below.
                let rgba =
                    crate::badge::with_badge(crate::WINDOW_ICON, crate::WINDOW_ICON_SIDE, unread);
                // A badge that cannot be drawn must never get in the way of the mail.
                if let Ok(icon) = iced::window::icon::from_rgba(
                    rgba,
                    crate::WINDOW_ICON_SIDE,
                    crate::WINDOW_ICON_SIDE,
                ) {
                    tasks.push(
                        iced::window::oldest()
                            .and_then(move |id| iced::window::set_icon(id, icon.clone())),
                    );
                }
            }
            crate::badge::launcher(unread);
        }
        if cfg!(windows) {
            // The taskbar button may not exist yet just after start, and Explorer forgets the
            // badge when it restarts, so: try again until it is accepted, and put it back once
            // a minute while there is something to show.
            let refresh = unread > 0 && self.ticks.is_multiple_of(30);
            if changed || !self.badge_ok || refresh {
                tasks.push(Self::taskbar_badge(unread).map(Message::BadgeSet));
            }
        } else {
            self.badge_ok = true;
        }
        tasks
    }

    /// Puts (or removes) the badge on the taskbar button of the main window.
    fn taskbar_badge(unread: usize) -> Task<bool> {
        let picture = crate::badge::overlay(unread);
        let text = crate::badge::overlay_text(unread);
        iced::window::oldest().and_then(move |id| {
            let picture = picture.clone();
            let text = text.clone();
            iced::window::run(id, move |window| {
                use iced::window::raw_window_handle::RawWindowHandle;
                let hwnd = match window.window_handle().map(|h| h.as_raw()) {
                    Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
                    _ => 0,
                };
                taskbar::set_overlay(
                    hwnd,
                    picture
                        .as_deref()
                        .map(|rgba| (rgba, crate::badge::OVERLAY_SIDE)),
                    &text,
                )
            })
        })
    }

    /// Writes the settings file if something changed since the last write.
    fn flush_prefs(&mut self) {
        if self.prefs_dirty {
            let saved = match &self.svc {
                Some(svc) => self.prefs.save(&svc.paths.data),
                None => true,
            };
            // A save that failed is tried again at the next beat; it is never just forgotten.
            if !saved && !self.prefs_failed {
                tracing::warn!("the settings could not be saved; trying again");
            }
            self.prefs_failed = !saved;
            self.prefs_dirty = !saved;
        }
    }

    /// Takes in the window's state (size when not maximised, and whether it is maximised).
    fn remember_window_state(&mut self, maximized: bool) {
        self.prefs.maximized = maximized;
        if !maximized && let Some(size) = self.window_size {
            self.prefs.size = Some((size.width.round() as u32, size.height.round() as u32));
        }
        self.prefs_dirty = true;
    }

    /// What the regular beat does while the lock screen is showing: only the window itself is
    /// remembered (no mail is touched).
    fn remember_while_locked(&mut self) -> Task<Message> {
        let mut tasks = Vec::new();
        if self.window_dirty {
            self.window_dirty = false;
            tasks.push(
                iced::window::oldest()
                    .and_then(iced::window::is_maximized)
                    .map(Message::WindowState),
            );
        }
        // Locking hides the count; this also takes it off the taskbar and the dock.
        tasks.extend(self.refresh_badge());
        self.flush_prefs();
        Task::batch(tasks)
    }

    /// True once the program has decided to end (the close button was pressed and is being
    /// answered).
    pub fn is_closing(&self) -> bool {
        self.closing
    }

    /// Whether the notification-area icon is in place.
    pub fn tray_on(&self) -> bool {
        self.tray_on
    }

    /// Whether EMAYL is meant to stay in the notification area: "keep running in the background"
    /// is on, and there is something to keep (an account, or a lock screen standing in front of
    /// accounts that are not open right now). Locking, by the person or by itself, must never make
    /// the icon vanish: a hidden window with no icon cannot be found again. Never after "Quit", before
    /// the first account is set up (nothing would be running), or when the program cannot work.
    pub fn runs_in_background(&self) -> bool {
        self.prefs.background
            && !self.force_quit
            && self.fatal.is_none()
            && (!self.accounts.is_empty() || self.is_locked())
    }

    /// Whether pressing the close button should leave the program running instead of ending it.
    /// This also holds while locked: the icon's "Quit EMAYL" is the way out then.
    fn keeps_running_on_close(&self) -> bool {
        self.runs_in_background() && !self.closing
    }

    /// Keeps the notification-area icon in step with the setting: there while EMAYL is set to run
    /// in the background (and can), gone otherwise. Where there is no such icon the program keeps
    /// minimising to the taskbar.
    fn sync_tray(&mut self, unread: usize, unread_changed: bool) {
        let wanted = self.runs_in_background();
        let text = crate::tray::tooltip_for(u32::try_from(unread).unwrap_or(u32::MAX));
        if wanted && !self.tray_on && self.now >= self.tray_retry_at {
            self.tray_on = crate::tray::install(&text);
            if self.tray_on {
                crate::tray::set_unread(unread);
            } else {
                // No notification area right now (some Linux desktops have none): look again
                // in half a minute, in case it appears.
                self.tray_retry_at = self.now + 30;
            }
        } else if !wanted && self.tray_on {
            crate::tray::remove();
            self.tray_on = false;
        } else if self.tray_on && unread_changed {
            crate::tray::set_tooltip(&text);
            crate::tray::set_unread(unread);
        }
    }

    /// What the icon asked for. A burst of "open" requests (one double click makes several) shows
    /// the window once.
    pub fn on_tray_events(
        &mut self,
        events: Vec<crate::tray::TrayEvent>,
        now: std::time::Instant,
    ) -> Task<Message> {
        let mut tasks = Vec::new();
        for e in events {
            match e {
                crate::tray::TrayEvent::Open => {
                    let again = self.last_tray_open.is_some_and(|t| {
                        now.duration_since(t) < std::time::Duration::from_millis(800)
                    });
                    if !again {
                        self.last_tray_open = Some(now);
                        self.tray_opens += 1;
                        tasks.push(self.show_window());
                        self.hidden_to_tray = false;
                    }
                }
                crate::tray::TrayEvent::Quit => {
                    self.force_quit = true;
                    tasks.push(
                        iced::window::oldest()
                            .and_then(|id| Task::done(Message::CloseRequested(id))),
                    );
                }
            }
        }
        Task::batch(tasks)
    }

    /// Shows a window that was hidden, when there is no icon left to bring it back with.
    fn show_hidden_window() -> Task<Message> {
        iced::window::oldest().and_then(|id| {
            Task::batch([
                iced::window::set_mode(id, iced::window::Mode::Windowed),
                iced::window::gain_focus(id),
            ])
        })
    }

    /// Brings the window back from the notification area (or the taskbar) and in front. Only the
    /// step that is needed is taken: a window that was hidden is shown (nothing more), one that
    /// was minimised is restored. Doing all of it every time made the window flicker.
    fn show_window(&self) -> Task<Message> {
        let hidden = self.hidden_to_tray;
        iced::window::oldest().and_then(move |id| {
            let step = if hidden {
                iced::window::set_mode(id, iced::window::Mode::Windowed)
            } else {
                iced::window::minimize(id, false)
            };
            Task::batch([step, iced::window::gain_focus(id)])
        })
    }

    /// Writes everything that is remembered and ends the program.
    fn finish_closing(&mut self) -> Task<Message> {
        if !self.is_locked() {
            let view = match &self.nav {
                Nav::AllInboxes | Nav::AllStarred => None,
                Nav::Folder { account, folder_id } => Some((account.clone(), *folder_id)),
            };
            self.prefs.view = view;
            self.prefs.starred_view = matches!(self.nav, Nav::AllStarred);
            self.prefs.server_search = self.server_search;
            self.prefs.unread_only = self.unread_only;
            self.prefs_dirty = true;
        }
        self.flush_prefs();
        iced::exit()
    }

    fn on_screen_known(&mut self, screen: Option<Size>) -> Task<Message> {
        let Some(screen) = screen else {
            return Task::none();
        };
        self.screen_checked = true;
        if self.prefs.maximized {
            return Task::none();
        }
        let current = self.window_size.unwrap_or_else(|| self.prefs.window_size());
        match prefs::fit_to_screen(current, screen) {
            Some(fitted) => {
                self.window_size = Some(fitted);
                iced::window::oldest().and_then(move |id| iced::window::resize(id, fitted))
            }
            None => Task::none(),
        }
    }

    fn on_thread_loaded(&mut self, key: String, msgs: Vec<MessageRow>) -> Task<Message> {
        let Some(r) = &mut self.reader else {
            return Task::none();
        };
        if r.thread_key != key {
            return Task::none();
        }
        let first_load = r.messages.is_empty();
        r.messages = msgs;
        let mut tasks = Vec::new();
        if first_load {
            // Open the newest message and any that are unread (at most five).
            let mut open: Vec<i64> = r
                .messages
                .iter()
                .filter(|m| m.is_unread())
                .map(|m| m.id)
                .collect();
            if let Some(last) = r.messages.last()
                && !open.contains(&last.id)
            {
                open.push(last.id);
            }
            let skip = open.len().saturating_sub(5);
            r.expanded = open.into_iter().skip(skip).collect();
            let ids: Vec<i64> = r.expanded.iter().copied().collect();
            // Reading marks it read.
            let unread: Vec<MessageRow> = r
                .messages
                .iter()
                .filter(|m| m.is_unread() && in_scope(&r.scope, m, &self.folders))
                .cloned()
                .collect();
            for id in ids {
                tasks.push(self.load_body(id));
            }
            if !unread.is_empty()
                && let Some(svc) = self.svc.clone()
            {
                tasks.push(Task::perform(
                    blocking(move || {
                        for m in &unread {
                            let _ = syncer::set_read(&svc.store, m, true);
                        }
                        Ok("".to_owned())
                    }),
                    |r: Option<Result<String, String>>| {
                        Message::ActionDone(r.unwrap_or(Ok(String::new())))
                    },
                ));
            }
        }
        Task::batch(tasks)
    }

    /// Runs one action over every ticked conversation (only the messages that are in the
    /// open folder, or in an inbox when "All inboxes" is open).
    fn on_bulk(&mut self, action: Action) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        if self.selected.is_empty() {
            return Task::none();
        }
        let keys: Vec<String> = self.selected.iter().cloned().collect();
        if action == Action::Archive {
            self.archive_hint = Some(match &self.nav {
                Nav::Folder { account, .. } => Some(account.clone()),
                Nav::AllInboxes | Nav::AllStarred => None,
            });
        }
        if matches!(
            action,
            Action::Spam | Action::NotSpam | Action::MoveToInbox | Action::Delete
        ) {
            self.move_hint = Some((
                action,
                match &self.nav {
                    Nav::Folder { account, .. } => Some(account.clone()),
                    Nav::AllInboxes | Nav::AllStarred => None,
                },
            ));
        }
        self.hold_chime();
        let scope = scope_of(&self.nav);
        let folders = self.folders.clone();
        Task::perform(
            blocking(move || bulk_apply(&svc, &scope, &folders, &keys, action)),
            |r| match r {
                Some(Ok(ActionOutcome::Done(text))) => Message::BulkDone(Ok(text)),
                Some(Ok(ActionOutcome::NeedsPermanentConfirm(t))) => Message::AskPermanent(t),
                Some(Err(e)) => Message::BulkDone(Err(e)),
                None => Message::BulkDone(Err("The action did not finish.".into())),
            },
        )
    }

    pub(crate) fn on_action(&mut self, action: Action) -> Task<Message> {
        let (Some(svc), Some(reader)) = (self.svc.clone(), self.reader.clone()) else {
            return Task::none();
        };
        self.hold_chime();
        let targets: Vec<MessageRow> = reader
            .messages
            .iter()
            .filter(|m| in_scope(&reader.scope, m, &self.folders))
            .cloned()
            .collect();
        if targets.is_empty() {
            return Task::none();
        }
        // The button names the next click at once, without waiting for the database round trip.
        if let Some(r) = self.reader.as_mut() {
            let (bit, on) = match action {
                Action::MarkRead => (FLAG_SEEN, true),
                Action::MarkUnread => (FLAG_SEEN, false),
                Action::Star => (FLAG_FLAGGED, true),
                Action::Unstar => (FLAG_FLAGGED, false),
                _ => (0, false),
            };
            if bit != 0 {
                for m in r
                    .messages
                    .iter_mut()
                    .filter(|m| in_scope(&r.scope, m, &self.folders))
                {
                    if on {
                        m.flags |= bit;
                    } else {
                        m.flags &= !bit;
                    }
                }
            }
        }
        let closes = matches!(
            action,
            Action::Archive | Action::Delete | Action::Spam | Action::NotSpam | Action::MoveToInbox
        );
        if closes {
            self.reader = None;
        }
        if action == Action::Archive {
            let mut accounts: Vec<&str> = targets.iter().map(|m| m.account.as_str()).collect();
            accounts.sort_unstable();
            accounts.dedup();
            self.archive_hint = Some(match accounts.as_slice() {
                [one] => Some((*one).to_owned()),
                _ => None,
            });
        }
        if matches!(
            action,
            Action::Spam | Action::NotSpam | Action::MoveToInbox | Action::Delete
        ) {
            let mut accounts: Vec<&str> = targets.iter().map(|m| m.account.as_str()).collect();
            accounts.sort_unstable();
            accounts.dedup();
            self.move_hint = Some((
                action,
                match accounts.as_slice() {
                    [one] => Some((*one).to_owned()),
                    _ => None,
                },
            ));
        }
        Task::perform(
            blocking(move || run_action(&svc, action, &targets)),
            |r| match r {
                Some(Ok(ActionOutcome::Done(text))) => Message::ActionDone(Ok(text)),
                Some(Ok(ActionOutcome::NeedsPermanentConfirm(t))) => Message::AskPermanent(t),
                Some(Err(e)) => Message::ActionDone(Err(e)),
                None => Message::ActionDone(Err("The action did not finish.".into())),
            },
        )
    }
}

/// Runs `action` over the messages of the given conversations that are in `scope`.
pub fn bulk_apply(
    svc: &Services,
    scope: &ListScope,
    folders: &HashMap<String, Vec<FolderRow>>,
    keys: &[String],
    action: Action,
) -> Result<ActionOutcome, String> {
    let mut targets = Vec::new();
    for k in keys {
        let msgs = svc.store.thread_messages(k).map_err(|e| e.to_string())?;
        targets.extend(msgs.into_iter().filter(|m| in_scope(scope, m, folders)));
    }
    if targets.is_empty() {
        return Ok(ActionOutcome::Done("Nothing to change.".into()));
    }
    match run_action(svc, action, &targets)? {
        ActionOutcome::Done(text) => Ok(ActionOutcome::Done(format!(
            "{} ({} {})",
            text.trim_end_matches('.'),
            keys.len(),
            if keys.len() == 1 {
                "conversation"
            } else {
                "conversations"
            }
        ))),
        other => Ok(other),
    }
}

pub(crate) fn in_scope(
    scope: &ListScope,
    m: &MessageRow,
    folders: &HashMap<String, Vec<FolderRow>>,
) -> bool {
    match scope {
        ListScope::Folder(id) => m.folder_id == *id,
        ListScope::AllInboxes => folders
            .get(&m.account)
            .and_then(|f| f.iter().find(|f| f.id == m.folder_id))
            .is_some_and(|f| f.role == FolderRole::Inbox),
        ListScope::AllStarred => {
            m.is_flagged()
                && folders
                    .get(&m.account)
                    .and_then(|f| f.iter().find(|f| f.id == m.folder_id))
                    .is_some_and(|f| !matches!(f.role, FolderRole::Trash | FolderRole::Junk))
        }
    }
}

#[derive(Debug)]
pub enum ActionOutcome {
    Done(String),
    NeedsPermanentConfirm(Vec<(i64, u32)>),
}

/// Changes a flag only where it is not already as wanted, so a message that is already starred
/// (or read, or unread) is never queued for the server again. A message still on its way into
/// this folder cannot be changed yet; it is left alone and counted. Returns `(changed, waiting)`.
fn change_flag(
    targets: &[MessageRow],
    needs_change: impl Fn(&MessageRow) -> bool,
    apply: impl Fn(&MessageRow) -> mailcore::Result<()>,
) -> mailcore::Result<(usize, usize)> {
    let (mut changed, mut waiting) = (0, 0);
    for m in targets {
        if is_placeholder(m.uid) {
            waiting += 1;
        } else if needs_change(m) {
            apply(m)?;
            changed += 1;
        }
    }
    Ok((changed, waiting))
}

/// The line shown after a flag change.
fn flag_result(
    changed: usize,
    waiting: usize,
    done: &str,
    already: &str,
) -> Result<String, String> {
    match (changed, waiting) {
        (0, 0) => Ok(already.to_owned()),
        (0, _) => Err("Still on its way here. Try again in a moment.".to_owned()),
        (_, 0) => Ok(done.to_owned()),
        (_, n) => Ok(format!(
            "{done} {n} could not be changed yet: still on the way here."
        )),
    }
}

fn run_action(
    svc: &Services,
    action: Action,
    targets: &[MessageRow],
) -> Result<ActionOutcome, String> {
    let store = &svc.store;
    let e = |e: mailcore::Error| {
        match e {
        mailcore::Error::NotFound(what) if what == "archive folder" => {
            "This account has no Archive folder and does not allow one."
                .to_owned()
        }
        mailcore::Error::NotFound(what) if what == "junk folder" => {
            "This account has no Spam folder, so nothing was moved. Use Delete to send it to the Trash."
                .to_owned()
        }
        mailcore::Error::NotFound(what) => {
            format!("This account has no {what}, so that could not be done.")
        }
        mailcore::Error::InvalidState(what) => {
            let mut t = what.to_owned();
            if let Some(c) = t.get_mut(..1) {
                c.make_ascii_uppercase();
            }
            format!("{t}. Try again in a moment.")
        }
        other => other.to_string(),
    }
    };
    match action {
        Action::NotSpam | Action::MoveToInbox => {
            // Mail that a block or filter rule sends to Spam would be moved straight back the
            // next time the rules run, so it is left where it is, and the person is told why.
            let rules = store.rules();
            let (held, free): (Vec<&MessageRow>, Vec<&MessageRow>) = targets
                .iter()
                .partition(|m| decide(&rules, m).move_to == Some(RuleAction::Junk));
            if free.is_empty() {
                return Err(
                    "A block or filter rule sends this to Spam, so it was not moved. Remove the rule in Settings > Filters first."
                        .into(),
                );
            }
            for m in &free {
                syncer::mark_not_spam(store, m).map_err(e)?;
            }
            Ok(ActionOutcome::Done(if held.is_empty() {
                "Moved back to the Inbox.".into()
            } else {
                format!(
                    "Moved back to the Inbox, except {} held in Spam by a rule.",
                    held.len()
                )
            }))
        }
        Action::MarkRead | Action::MarkUnread => {
            let read = matches!(action, Action::MarkRead);
            let (changed, waiting) = change_flag(
                targets,
                |m| m.is_unread() == read,
                |m| syncer::set_read(store, m, read),
            )
            .map_err(e)?;
            Ok(ActionOutcome::Done(flag_result(
                changed,
                waiting,
                if read {
                    "Marked as read."
                } else {
                    "Marked as unread."
                },
                if read {
                    "Already marked as read."
                } else {
                    "Already marked as unread."
                },
            )?))
        }
        Action::Star | Action::Unstar => {
            let on = matches!(action, Action::Star);
            let (changed, waiting) = change_flag(
                targets,
                |m| m.is_flagged() != on,
                |m| syncer::set_starred(store, m, on),
            )
            .map_err(e)?;
            Ok(ActionOutcome::Done(flag_result(
                changed,
                waiting,
                if on { "Starred." } else { "Star removed." },
                if on {
                    "Already starred."
                } else {
                    "Already not starred."
                },
            )?))
        }
        Action::Archive => {
            for m in targets {
                syncer::archive(store, m).map_err(e)?;
            }
            Ok(ActionOutcome::Done("Archived.".into()))
        }
        Action::Spam => {
            for m in targets {
                syncer::mark_spam(store, m).map_err(e)?;
            }
            Ok(ActionOutcome::Done("Moved to Junk.".into()))
        }
        Action::Delete => {
            let mut permanent = false;
            for m in targets {
                match syncer::delete(store, m) {
                    Ok(Deleted::MovedToTrash) => {}
                    Ok(Deleted::Permanently) => permanent = true,
                    Err(mailcore::Error::NotFound(_)) => {
                        return Ok(ActionOutcome::NeedsPermanentConfirm(
                            targets.iter().map(|m| (m.folder_id, m.uid)).collect(),
                        ));
                    }
                    Err(err) => return Err(err.to_string()),
                }
            }
            Ok(ActionOutcome::Done(if permanent {
                "Deleted for good.".into()
            } else {
                "Moved to Trash.".into()
            }))
        }
    }
}

trait Pipe: Sized {
    fn pipe<R>(self, f: impl FnOnce(Self) -> R) -> R {
        f(self)
    }
}
impl<T> Pipe for T {}

#[cfg(test)]
mod key_tests {
    use super::{KeyNav, key_nav};
    use iced::keyboard::key::Named;

    #[test]
    fn the_moving_keys_are_mapped_and_others_are_left_alone() {
        assert_eq!(key_nav(Named::PageUp, false), Some(KeyNav::PageUp));
        assert_eq!(key_nav(Named::PageDown, false), Some(KeyNav::PageDown));
        assert_eq!(key_nav(Named::Home, false), Some(KeyNav::Home));
        assert_eq!(key_nav(Named::End, false), Some(KeyNav::End));
        assert_eq!(key_nav(Named::Tab, false), Some(KeyNav::Tab));
        assert_eq!(key_nav(Named::Tab, true), Some(KeyNav::BackTab));
        assert_eq!(key_nav(Named::Enter, false), None);
        assert_eq!(key_nav(Named::ArrowDown, false), None);
        assert_eq!(key_nav(Named::Escape, false), None);
    }
}
