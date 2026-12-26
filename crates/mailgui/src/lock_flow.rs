// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! The lock: asking for the passcode at start, locking (by hand or after a time without use),
//! and the passcode settings.
//!
//! The mail on disk is always sealed (see `mailcore::vault`). Locking forgets the keys, so
//! nothing can be read again without the passcode, and clears what is shown on screen.

use iced::Task;
use zeroize::Zeroize;

use crate::app::{App, Message, Screen, blocking, unix_now};
use crate::services::Gate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormKind {
    Set,
    Change,
    Remove,
}

/// The passcode form in Settings.
#[derive(Debug, Clone)]
pub struct PasscodeForm {
    pub kind: FormKind,
    pub current: String,
    pub new: String,
    pub again: String,
    pub error: Option<String>,
    pub busy: bool,
}

impl PasscodeForm {
    fn new(kind: FormKind) -> Self {
        Self {
            kind,
            current: String::new(),
            new: String::new(),
            again: String::new(),
            error: None,
            busy: false,
        }
    }

    fn wipe(&mut self) {
        self.current.zeroize();
        self.new.zeroize();
        self.again.zeroize();
    }
}

#[derive(Debug)]
pub struct LockState {
    /// What the lock screen is waiting for.
    pub gate: Gate,
    /// Whether a passcode is set (so locking makes sense).
    pub passcode_on: bool,
    pub input: String,
    pub again: String,
    pub error: Option<String>,
    pub busy: bool,
    /// "Forgot the passcode?" was pressed and the consequences are shown.
    pub confirm_erase: bool,
    /// Last click or key press, for locking after a time without use.
    pub last_activity: i64,
    /// A session (accounts syncing) has been started at least once; the sending loop must
    /// not be started twice.
    pub sender_started: bool,
    pub form: Option<PasscodeForm>,
}

impl Default for LockState {
    fn default() -> Self {
        Self {
            gate: Gate::Open,
            passcode_on: false,
            input: String::new(),
            again: String::new(),
            error: None,
            busy: false,
            confirm_erase: false,
            last_activity: unix_now(),
            sender_started: false,
            form: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum LockMsg {
    Input(String),
    Again(String),
    Submit,
    Unlocked(Result<(), String>),
    Forgot,
    ForgotCancel,
    EraseYes,
    Erased(Gate),
    /// Lock now (Settings).
    Now,
    /// A click or key press: the program is in use.
    Activity,
    AutoLock(u16),
    FormOpen(FormKind),
    FormCancel,
    FormCurrent(String),
    FormNew(String),
    FormAgain(String),
    FormSave,
    FormDone(FormKind, Result<(), String>),
}

fn friendly(e: &str) -> String {
    if e.contains("passcode is not right") {
        "That passcode is not right. Try again.".to_owned()
    } else {
        e.to_owned()
    }
}

impl App {
    /// Minutes without use before a passcode-protected program locks itself (0 = never).
    pub fn lock_after_minutes(&self) -> u16 {
        self.prefs.lock_after
    }

    pub(crate) fn is_locked(&self) -> bool {
        self.screen == Screen::Locked
    }

    /// Called after the start-up check: shows the lock screen when the mail is not open yet.
    pub(crate) fn apply_gate(&mut self, gate: Gate) {
        self.lock.passcode_on = matches!(gate, Gate::Passcode)
            || (matches!(gate, Gate::Open)
                && self
                    .svc
                    .as_ref()
                    .is_some_and(|s| s.protection() == mailcore::vault::Setup::Passcode));
        if gate != Gate::Open {
            self.screen = Screen::Locked;
        }
        self.lock.gate = gate;
    }

    /// Locks now: forgets the keys and clears everything that was shown.
    /// The Lock button in the side bar and in Settings. With a passcode it locks at once. Without
    /// one, locking would only ask for a click to open again, which protects nothing, so it takes
    /// the person to Settings with the "Set a passcode" form open instead.
    pub(crate) fn lock_button(&mut self) -> Task<Message> {
        if self.is_locked() {
            return Task::none();
        }
        if self.lock.passcode_on {
            return self.lock_now();
        }
        if self.compose.is_some() {
            self.toast("Finish or save your message first, then lock.", true);
            return Task::none();
        }
        self.lock.form = Some(PasscodeForm::new(FormKind::Set));
        self.toast(
            "Set a passcode first; then Lock closes your mail until it is entered.",
            false,
        );
        Task::done(Message::ShowSettings)
    }

    pub(crate) fn lock_now(&mut self) -> Task<Message> {
        if !self.lock.passcode_on || self.is_locked() {
            return Task::none();
        }
        if !self.park_compose_for_lock() {
            self.toast(
                "Your message could not be saved as a draft yet, so EMAYL stays unlocked.",
                true,
            );
            return Task::none();
        }
        if let Some(svc) = &self.svc {
            svc.lock_mail();
        }
        for a in &self.accounts {
            a.handle.stop();
        }
        self.accounts.clear();
        self.folders.clear();
        self.totals = None;
        self.stats = None;
        self.threads.clear();
        self.drop_hits();
        self.reader = None;
        self.bodies.clear();
        self.selected.clear();
        self.selecting = false;
        self.pane_drag = false;
        self.side_drag = false;
        self.undo = None;
        self.dialog = None;
        self.toast = None;
        self.search.clear();
        self.lock.input.zeroize();
        self.lock.error = None;
        self.lock.confirm_erase = false;
        self.lock.gate = Gate::Passcode;
        self.lock.form = None;
        self.screen = Screen::Locked;
        // The unread count is mail content: take it off the taskbar and the dock at once.
        Task::batch(self.refresh_badge())
    }

    /// Starts working with the mail: syncing every account, loading the lists.
    pub(crate) fn begin_session(&mut self) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        self.lock.last_activity = unix_now();
        if self.is_locked() {
            self.screen = Screen::Mailbox;
        }
        self.lock.gate = Gate::Open;
        let mut tasks = Vec::new();
        for account in svc.accounts() {
            tasks.push(self.start_account(account));
        }
        if self.accounts.is_empty() {
            self.screen = Screen::AddAccount { first: true };
        }
        tasks.push(self.reload_all());
        // The blocked senders: the toolbar and the note above spam need them from the start.
        tasks.push(self.load_rules());
        tasks.push(iced::system::theme().map(Message::SystemTheme));
        if !self.lock.sender_started {
            self.lock.sender_started = true;
            svc.start_sender();
        }
        self.sync_outbox_view();
        tasks.push(self.list_drafts());
        tasks.push(self.check_for_update());
        Task::batch(tasks)
    }

    /// True when the chosen time without use has passed. It goes by the wall clock, so time spent
    /// minimised, hidden in the notification area, or asleep counts in full.
    pub(crate) fn idle_expired(&self, now: i64) -> bool {
        let minutes = i64::from(self.prefs.lock_after);
        minutes > 0
            && self.lock.passcode_on
            && !self.is_locked()
            && now - self.lock.last_activity >= minutes * 60
    }

    /// Locks by itself after the chosen time without use. A message being written is saved as a
    /// draft first, so it never keeps the screen open.
    pub(crate) fn auto_lock_check(&mut self) -> Task<Message> {
        if self.idle_expired(self.now) {
            return self.lock_now();
        }
        Task::none()
    }

    pub(crate) fn lock_update(&mut self, m: LockMsg) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        match m {
            LockMsg::Activity => self.lock.last_activity = unix_now(),
            LockMsg::Input(s) => {
                self.lock.input = s;
                self.lock.error = None;
            }
            LockMsg::Again(s) => {
                self.lock.again = s;
                self.lock.error = None;
            }
            LockMsg::Submit => {
                if self.lock.busy {
                    return Task::none();
                }
                match self.lock.gate.clone() {
                    Gate::Passcode => {
                        if self.lock.input.is_empty() {
                            return Task::none();
                        }
                        self.lock.busy = true;
                        let mut pass = std::mem::take(&mut self.lock.input);
                        return Task::perform(
                            blocking(move || {
                                let r = svc.unlock_with_passcode(&pass).map_err(|e| e.to_string());
                                pass.zeroize();
                                r
                            }),
                            |r| {
                                Message::Lock(LockMsg::Unlocked(
                                    r.unwrap_or_else(|| Err("The unlock did not finish.".into())),
                                ))
                            },
                        );
                    }
                    Gate::NewPasscode(_) => {
                        if self.lock.input != self.lock.again {
                            self.lock.error = Some("The two passcodes are not the same.".into());
                            return Task::none();
                        }
                        if let Err(why) = mailcore::vault::check_new_passcode(&self.lock.input) {
                            self.lock.error = Some(why.to_owned());
                            return Task::none();
                        }
                        self.lock.busy = true;
                        let mut pass = std::mem::take(&mut self.lock.input);
                        self.lock.again.zeroize();
                        return Task::perform(
                            blocking(move || {
                                let r = svc.first_passcode(&pass).map_err(|e| e.to_string());
                                pass.zeroize();
                                r
                            }),
                            |r| {
                                Message::Lock(LockMsg::Unlocked(r.unwrap_or_else(|| {
                                    Err("Setting the passcode did not finish.".into())
                                })))
                            },
                        );
                    }
                    Gate::Open | Gate::Lost(_) => {}
                }
            }
            LockMsg::Unlocked(result) => {
                self.lock.busy = false;
                match result {
                    Ok(()) => {
                        self.lock.error = None;
                        self.lock.passcode_on = true;
                        self.lock.confirm_erase = false;
                        return self.begin_session();
                    }
                    Err(e) => self.lock.error = Some(friendly(&e)),
                }
            }
            LockMsg::Forgot => self.lock.confirm_erase = true,
            LockMsg::ForgotCancel => self.lock.confirm_erase = false,
            LockMsg::EraseYes => {
                if self.lock.busy {
                    return Task::none();
                }
                self.lock.busy = true;
                self.lock.input.zeroize();
                // The usual way: a separate copy of the program removes every file and saved
                // password once this window has closed, then starts again as a new install.
                if crate::purge::start_after_exit(true) {
                    return iced::exit();
                }
                return Task::perform(blocking(move || svc.erase_everything()), |g| {
                    Message::Lock(LockMsg::Erased(
                        g.unwrap_or_else(|| Gate::Lost("The erase did not finish.".into())),
                    ))
                });
            }
            LockMsg::Erased(gate) => {
                self.lock.busy = false;
                self.lock.confirm_erase = false;
                self.lock.error = None;
                self.apply_gate(gate.clone());
                if gate == Gate::Open {
                    self.lock.passcode_on = false;
                    self.dialog = None;
                    // Nothing of the old settings may be shown to whoever is here now.
                    self.prefs = crate::prefs::Prefs::default();
                    self.restore_view = None;
                    let t = self.begin_session();
                    self.dialog = Some(crate::app::Dialog::Info {
                        title: "Starting over".into(),
                        text: "Everything EMAYL had kept on this computer was deleted: accounts, saved passwords, mail, drafts and settings. Mail on the mail servers was not touched. Add an account to begin.".into(),
                    });
                    return t;
                }
            }
            LockMsg::Now => return self.lock_button(),
            LockMsg::AutoLock(minutes) => {
                self.prefs.lock_after = minutes;
                self.prefs_dirty = true;
            }
            LockMsg::FormOpen(kind) => self.lock.form = Some(PasscodeForm::new(kind)),
            LockMsg::FormCancel => {
                if let Some(f) = &mut self.lock.form {
                    f.wipe();
                }
                self.lock.form = None;
            }
            LockMsg::FormCurrent(s) => {
                if let Some(f) = &mut self.lock.form {
                    f.current = s;
                    f.error = None;
                }
            }
            LockMsg::FormNew(s) => {
                if let Some(f) = &mut self.lock.form {
                    f.new = s;
                    f.error = None;
                }
            }
            LockMsg::FormAgain(s) => {
                if let Some(f) = &mut self.lock.form {
                    f.again = s;
                    f.error = None;
                }
            }
            LockMsg::FormSave => {
                let Some(f) = &mut self.lock.form else {
                    return Task::none();
                };
                if f.busy {
                    return Task::none();
                }
                let kind = f.kind;
                if kind != FormKind::Set && f.current.is_empty() {
                    f.error = Some("Enter your current passcode.".into());
                    return Task::none();
                }
                if kind != FormKind::Remove {
                    if f.new != f.again {
                        f.error = Some("The two new passcodes are not the same.".into());
                        return Task::none();
                    }
                    if let Err(why) = mailcore::vault::check_new_passcode(&f.new) {
                        f.error = Some(why.to_owned());
                        return Task::none();
                    }
                }
                f.busy = true;
                let mut current = std::mem::take(&mut f.current);
                let mut new = std::mem::take(&mut f.new);
                f.again.zeroize();
                return Task::perform(
                    blocking(move || {
                        let r = match kind {
                            FormKind::Set => svc.set_passcode(None, &new),
                            FormKind::Change => svc.set_passcode(Some(&current), &new),
                            FormKind::Remove => svc.remove_passcode(&current),
                        }
                        .map_err(|e| e.to_string());
                        current.zeroize();
                        new.zeroize();
                        r
                    }),
                    move |r| {
                        Message::Lock(LockMsg::FormDone(
                            kind,
                            r.unwrap_or_else(|| Err("The change did not finish.".into())),
                        ))
                    },
                );
            }
            LockMsg::FormDone(kind, result) => match result {
                Ok(()) => {
                    self.lock.form = None;
                    self.lock.passcode_on = kind != FormKind::Remove;
                    self.lock.last_activity = unix_now();
                    self.toast(
                        match kind {
                            FormKind::Set => "Passcode set. EMAYL will ask for it when it starts.",
                            FormKind::Change => "Passcode changed.",
                            FormKind::Remove => "Passcode removed.",
                        },
                        false,
                    );
                }
                Err(e) => {
                    if let Some(f) = &mut self.lock.form {
                        f.busy = false;
                        f.error = Some(friendly(&e));
                    }
                }
            },
        }
        Task::none()
    }
}
