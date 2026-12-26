// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! The steps for adding and removing accounts.

use iced::{Subscription, Task, keyboard};
use mailcore::account::{Account, AccountId, AuthMethod};
use mailcore::secrets::purge_account;
use secrecy::SecretString;

use crate::app::{App, Dialog, Message, Nav, Screen};
use crate::services::SignIn;
use crate::wizard::{ManualFields, Outcome, Step, provider_label};

/// A sign-in through a provider's website that is waiting for the browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningIn {
    pub account: AccountId,
    /// True when an existing account signs in again (not the add-account steps).
    pub existing: bool,
}

fn friendly_secret_error(e: &mailcore::Error) -> String {
    format!(
        "The password store rejected the password ({e}). On Linux, install and unlock a password manager such as GNOME Keyring or KWallet, then retry."
    )
}

impl App {
    pub(crate) fn wiz_continue(&mut self) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        if self.wizard.is_busy() {
            return Task::none();
        }
        let email = match self.wizard.parsed_email() {
            Ok(e) => e,
            Err(msg) => {
                self.wizard.outcome = Outcome::Problem(msg);
                return Task::none();
            }
        };
        if self.accounts.iter().any(|a| {
            a.account
                .email
                .to_string()
                .eq_ignore_ascii_case(&email.to_string())
        }) {
            self.wizard.outcome = Outcome::Problem("This address has already been added.".into());
            return Task::none();
        }
        self.wizard.outcome = Outcome::Busy("Looking up the settings for your provider…");
        Task::perform(svc.discover(email), |r| Message::WizFound(r.map(Box::new)))
    }

    pub(crate) fn wiz_found(&mut self, r: Result<Box<mailcore::provider::ResolvedConfig>, String>) {
        match r {
            Ok(cfg) => {
                self.wizard.found = Some(*cfg);
                self.wizard.step = Step::Password;
                self.wizard.outcome = Outcome::Idle;
            }
            Err(_) => {
                let domain = self
                    .wizard
                    .email
                    .rsplit('@')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                self.wizard.found = None;
                self.wizard.manual = ManualFields {
                    imap_host: format!("imap.{domain}"),
                    smtp_host: format!("smtp.{domain}"),
                    ..ManualFields::default()
                };
                self.wizard.step = Step::Manual;
                self.wizard.outcome = Outcome::Problem(
                    "Settings for this address were not found. Your provider's help pages list its IMAP and SMTP server names; the guesses below are often right.".into(),
                );
            }
        }
    }

    pub(crate) fn wiz_submit(&mut self) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        if self.wizard.is_busy() {
            return Task::none();
        }
        if self.wizard.step == Step::Password && self.wizard.needs_website_sign_in() {
            self.wizard.outcome = Outcome::Problem(
                "This provider only allows sign-in through its website, which is not supported yet.".into(),
            );
            return Task::none();
        }
        if self.wizard.password_to_use().is_empty() {
            self.wizard.outcome =
                Outcome::Problem("Please type the password for this account.".into());
            return Task::none();
        }
        let account = match self.wizard.build_account() {
            Ok(a) => a,
            Err(msg) => {
                self.wizard.outcome = Outcome::Problem(msg);
                return Task::none();
            }
        };
        self.wizard.username_retried = false;
        let secret = SecretString::from(self.wizard.password_to_use());
        if let Err(e) = svc.set_password(&account.id, &secret) {
            self.wizard.outcome = Outcome::Problem(friendly_secret_error(&e));
            return Task::none();
        }
        self.wizard.outcome = Outcome::Busy("Checking your settings and password…");
        let shown = account.clone();
        Task::perform(svc.check_account(account), move |d| {
            Message::WizChecked(Box::new(shown.clone()), d.map(Box::new))
        })
    }

    pub(crate) fn wiz_checked(
        &mut self,
        account: mailcore::account::Account,
        d: Option<Box<mailcore::diagnostics::Diagnosis>>,
    ) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        let forget = |svc: &crate::services::Services| {
            let _ = purge_account(svc.secrets.as_ref(), &account.id);
        };
        let Some(d) = d else {
            forget(&svc);
            self.wizard.outcome =
                Outcome::Problem("The check stopped before it finished. Please try again.".into());
            return Task::none();
        };
        if !d.all_ok() {
            if let Some(again) = self.wizard.retry_with_full_address(&account, &d) {
                self.wizard.outcome =
                    Outcome::Busy("Trying the full email address as the user name…");
                let shown = again.clone();
                return Task::perform(svc.check_account(again), move |d| {
                    Message::WizChecked(Box::new(shown.clone()), d.map(Box::new))
                });
            }
            forget(&svc);
            self.wizard.outcome = Outcome::CheckFailed(d);
            return Task::none();
        }
        let saved = match account.auth {
            AuthMethod::Password => {
                let secret = SecretString::from(self.wizard.password_to_use());
                svc.add_account(account.clone(), &secret)
            }
            AuthMethod::OAuth2 { .. } => svc.add_website_account(account.clone()),
        };
        match saved {
            Ok(()) => {
                self.wizard = crate::wizard::Wizard::default();
                self.screen = Screen::Mailbox;
                self.nav = Nav::AllInboxes;
                self.threads.clear();
                self.list_scroll = 0.0;
                self.toast("Account added. Your mail is being downloaded…", false);
                let start = self.start_account_public(account);
                Task::batch([start, self.reload_all()])
            }
            Err(e) => {
                forget(&svc);
                self.wizard.outcome = Outcome::Problem(e.to_string());
                Task::none()
            }
        }
    }

    /// "Sign in with Google/Microsoft" on the password step.
    pub(crate) fn wiz_web_sign_in(&mut self) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        if self.wizard.is_busy() || self.signing_in.is_some() {
            return Task::none();
        }
        let Some(provider) = self
            .wizard
            .web_provider()
            .filter(|p| svc.oauth_available(*p))
        else {
            self.wizard.outcome =
                Outcome::Problem("Sign-in with this provider is not set up in this build.".into());
            return Task::none();
        };
        let account = match self.wizard.build_website_account(provider) {
            Ok(a) => a,
            Err(msg) => {
                self.wizard.outcome = Outcome::Problem(msg);
                return Task::none();
            }
        };
        self.wizard.outcome =
            Outcome::Busy("Waiting for you to finish signing in, in your web browser…");
        self.signing_in = Some(SigningIn {
            account: account.id.clone(),
            existing: false,
        });
        let hint = account.email.to_string();
        let id = account.id.clone();
        Task::perform(svc.sign_in_through_website(id, provider, hint), move |r| {
            Message::WizWebSignedIn(Box::new(account.clone()), r)
        })
    }

    pub(crate) fn wiz_web_signed_in(&mut self, account: Account, result: SignIn) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        let current = self
            .signing_in
            .as_ref()
            .is_some_and(|s| !s.existing && s.account == account.id);
        if !current {
            // Cancelled or replaced while the browser was open: leave nothing behind.
            if result == SignIn::Done {
                let _ = purge_account(svc.secrets.as_ref(), &account.id);
            }
            return Task::none();
        }
        self.signing_in = None;
        match result {
            SignIn::Done => {
                self.wizard.outcome = Outcome::Busy("Checking your settings…");
                let shown = account.clone();
                Task::perform(svc.check_account(account), move |d| {
                    Message::WizChecked(Box::new(shown.clone()), d.map(Box::new))
                })
            }
            SignIn::Cancelled => {
                self.wizard.outcome = Outcome::Idle;
                Task::none()
            }
            SignIn::Failed(m) => {
                self.wizard.outcome = Outcome::Problem(m);
                Task::none()
            }
        }
    }

    /// Stops a sign-in that is waiting for the browser.
    pub(crate) fn stop_sign_in(&mut self) {
        if self.signing_in.take().is_some() {
            if let Some(svc) = &self.svc {
                svc.cancel_sign_in();
            }
            if matches!(self.wizard.outcome, Outcome::Busy(_)) {
                self.wizard.outcome = Outcome::Idle;
            }
        }
    }

    /// An account that uses a website sign-in signs in again (expired or revoked).
    pub(crate) fn resign_in(&mut self, id: &str) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        if self.signing_in.is_some() {
            self.toast("Another sign-in is already waiting for your browser.", true);
            return Task::none();
        }
        let Some(account) = svc.account(id) else {
            return Task::none();
        };
        let AuthMethod::OAuth2 { provider } = account.auth else {
            return Task::none();
        };
        if !svc.oauth_available(provider) {
            self.dialog = Some(Dialog::Info {
                title: "Sign-in is not available".into(),
                text: format!(
                    "This build has no {} sign-in registration, so it cannot sign in again. Install the official release.",
                    provider_label(provider)
                ),
            });
            return Task::none();
        }
        self.signing_in = Some(SigningIn {
            account: account.id.clone(),
            existing: true,
        });
        let hint = account.email.to_string();
        let id = id.to_owned();
        Task::perform(
            svc.sign_in_through_website(account.id.clone(), provider, hint),
            move |r| Message::ResignedIn(id.clone(), r),
        )
    }

    pub(crate) fn resigned_in(&mut self, id: &str, result: SignIn) {
        let current = self
            .signing_in
            .as_ref()
            .is_some_and(|s| s.existing && s.account.as_str() == id);
        if !current {
            return;
        }
        self.signing_in = None;
        match result {
            SignIn::Done => {
                if let Some(a) = self.account_state(id) {
                    a.handle.wake();
                }
                self.toast("Signed in again. Trying to reach your mail…", false);
            }
            SignIn::Cancelled => {}
            SignIn::Failed(text) => {
                self.dialog = Some(Dialog::Info {
                    title: "Sign-in did not finish".into(),
                    text,
                });
            }
        }
    }

    pub(crate) fn remove_account(&mut self, id: &str) -> Task<Message> {
        self.dialog = None;
        let (Some(svc), Ok(account_id)) = (self.svc.clone(), AccountId::parse(id)) else {
            return Task::none();
        };
        if let Some(pos) = self
            .accounts
            .iter()
            .position(|a| a.account.id.as_str() == id)
        {
            self.accounts[pos].handle.stop();
            self.accounts.remove(pos);
        }
        match svc.remove_account(&account_id) {
            Ok(()) => self.toast("Account removed from this computer.", false),
            Err(e) => self.toast(
                format!("The account was removed, but cleaning up failed: {e}"),
                true,
            ),
        }
        self.folders.remove(id);
        if matches!(&self.nav, Nav::Folder { account, .. } if account == id) {
            self.nav = Nav::AllInboxes;
        }
        // Search results hold mail of the removed account, and the place that decided where a
        // search looks is gone.
        self.search.clear();
        self.search_seq += 1;
        self.drop_hits();
        self.reader = None;
        if self.accounts.is_empty() {
            self.screen = Screen::AddAccount { first: true };
            self.wizard = crate::wizard::Wizard::default();
        }
        Task::batch([self.list_to_top(), self.reload_all()])
    }

    pub fn subscription(&self) -> Subscription<Message> {
        // While the divider is being dragged every pointer move matters; otherwise they are not
        // listened to at all, so an idle window does no work.
        let drag = if self.pane_drag || self.side_drag {
            iced::event::listen_with(|event, _status, _window| match event {
                iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
                    Some(Message::PaneDrag(position.x))
                }
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(_))
                | iced::Event::Mouse(iced::mouse::Event::CursorLeft)
                | iced::Event::Window(iced::window::Event::Unfocused) => Some(Message::PaneDragEnd),
                _ => None,
            })
        } else {
            Subscription::none()
        };
        Subscription::batch([
            drag,
            iced::window::close_requests().map(Message::CloseRequested),
            iced::time::every(std::time::Duration::from_secs(2)).map(|_| Message::Tick),
            if self.tray_on() {
                iced::time::every(std::time::Duration::from_millis(250)).map(|_| Message::TrayTick)
            } else {
                Subscription::none()
            },
            iced::system::theme_changes().map(Message::SystemTheme),
            iced::window::resize_events().map(|(_, size)| Message::WindowResized(size)),
            iced::event::listen_with(|event, status, _window| match event {
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    ..
                }) => Some(Message::Escape),
                // Ctrl+F (Cmd+F on a Mac): find in the open message. F3 and Shift+F3 step on.
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Character(c),
                    modifiers,
                    ..
                }) if modifiers.command()
                    && !modifiers.alt()
                    && c.as_str().eq_ignore_ascii_case("f") =>
                {
                    Some(Message::Find(crate::find_flow::FindMsg::Open))
                }
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::F3),
                    modifiers,
                    ..
                }) => Some(Message::Find(if modifiers.shift() {
                    crate::find_flow::FindMsg::Prev
                } else {
                    crate::find_flow::FindMsg::Next
                })),
                // Backspace that no text box used, Alt+Left, and the mouse's back button: back.
                // A key that is held down repeats; only the first press counts, so holding it
                // does not walk back through several screens.
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Backspace),
                    modifiers,
                    repeat: false,
                    ..
                }) if status == iced::event::Status::Ignored && modifiers.is_empty() => {
                    Some(Message::Back)
                }
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::ArrowLeft),
                    modifiers,
                    repeat: false,
                    ..
                }) if status == iced::event::Status::Ignored
                    && modifiers == keyboard::Modifiers::ALT =>
                {
                    Some(Message::Back)
                }
                iced::Event::Mouse(iced::mouse::Event::ButtonPressed(
                    iced::mouse::Button::Back,
                )) => Some(Message::Back),
                // Keys a text field did not use itself (it keeps Home, End and the arrows for
                // moving its cursor).
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(named),
                    modifiers,
                    ..
                }) if status == iced::event::Status::Ignored
                    && !modifiers.control()
                    && !modifiers.alt()
                    && !modifiers.logo()
                    && crate::app::key_nav(named, modifiers.shift()).is_some() =>
                {
                    crate::app::key_nav(named, modifiers.shift()).map(Message::KeyNav)
                }
                // Reading by scrolling is use too, as is touching the screen. (Plain pointer
                // moves are not listened to: that would redraw the window on every move.)
                iced::Event::Mouse(
                    iced::mouse::Event::ButtonPressed(_) | iced::mouse::Event::WheelScrolled { .. },
                )
                | iced::Event::Touch(iced::touch::Event::FingerPressed { .. }) => {
                    Some(Message::Lock(crate::lock_flow::LockMsg::Activity))
                }
                iced::Event::Keyboard(keyboard::Event::KeyPressed { .. }) => {
                    Some(Message::Lock(crate::lock_flow::LockMsg::Activity))
                }
                iced::Event::Window(iced::window::Event::FileDropped(path)) => Some(
                    Message::Compose(crate::compose_flow::ComposeMsg::Dropped(path)),
                ),
                _ => None,
            }),
        ])
    }
}
