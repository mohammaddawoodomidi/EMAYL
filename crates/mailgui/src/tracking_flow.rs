//! "Tell me when it is opened": the relay settings, asking the relay now and then, and what is
//! shown for a sent message. See `mailcore::tracking` for how it works and what it cannot do.

use std::collections::HashMap;

use iced::Task;
use mailcore::imap::FolderRole;
use mailcore::store::Followed;

use crate::app::{App, Message, Nav, blocking};

/// How often the relay is asked, in seconds.
pub const POLL_EVERY_SECS: i64 = 300;

#[derive(Debug, Default)]
pub struct TrackState {
    /// A relay is set up (so the writing window may offer the switch).
    pub ready: bool,
    pub base: Option<String>,
    pub base_input: String,
    pub busy: bool,
    pub polled_at: i64,
    pub polling: bool,
    /// What is known about the messages shown (`None`: not followed).
    pub follows: HashMap<i64, Option<Followed>>,
    /// Feedback under the settings: text and whether it is a problem.
    pub note: Option<(String, bool)>,
}

#[derive(Debug, Clone)]
pub enum TrackMsg {
    Loaded(Option<String>),
    BaseInput(String),
    Save,
    Saved(Result<String, String>),
    Remove,
    Removed(Result<(), String>),
    CopySecret,
    SecretReady(Result<String, String>),
    Poll,
    Polled(u32),
    /// Look up what is known about a message of the list.
    Follow(i64),
    Followed(i64, Option<Followed>),
}

impl App {
    /// Reads whether a relay is set up (needs the program unlocked).
    pub(crate) fn refresh_tracking(&self) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        Task::perform(blocking(move || svc.relay_base()), |r| {
            Message::Track(TrackMsg::Loaded(r.flatten()))
        })
    }

    /// Forgets what is shown (the program was locked).
    pub(crate) fn forget_tracking_view(&mut self) {
        self.track = TrackState::default();
    }

    /// Asks the relay when it is time, at most every [`POLL_EVERY_SECS`] seconds.
    pub(crate) fn track_due(&mut self) -> Task<Message> {
        if !self.track.ready
            || self.track.polling
            || self.now - self.track.polled_at < POLL_EVERY_SECS
        {
            return Task::none();
        }
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        self.track.polling = true;
        Task::perform(svc.poll_tracking(), |n| Message::Track(TrackMsg::Polled(n)))
    }

    /// After a message body is shown: looks up whether it is one being followed.
    pub(crate) fn track_lookup(&self, id: i64) -> Task<Message> {
        if !self.track.ready {
            return Task::none();
        }
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        Task::perform(blocking(move || svc.followed_message(id)), move |r| {
            Message::Track(TrackMsg::Followed(id, r.flatten()))
        })
    }

    fn sent_folder_nav(&self) -> Option<Nav> {
        self.accounts.iter().find_map(|a| {
            let id = a.account.id.as_str();
            self.folders
                .get(id)?
                .iter()
                .find(|f| f.role == FolderRole::Sent)
                .map(|f| Nav::Folder {
                    account: id.to_owned(),
                    folder_id: f.id,
                })
        })
    }

    pub(crate) fn update_track(&mut self, m: TrackMsg) -> Task<Message> {
        let Some(svc) = self.svc.clone() else {
            return Task::none();
        };
        match m {
            TrackMsg::Loaded(base) => {
                self.track.ready = base.is_some();
                if self.track.base_input.is_empty() {
                    self.track.base_input = base.clone().unwrap_or_default();
                }
                self.track.base = base;
            }
            TrackMsg::BaseInput(t) => {
                self.track.base_input = t;
                self.track.note = None;
            }
            TrackMsg::Save => {
                if self.track.busy {
                    return Task::none();
                }
                self.track.busy = true;
                let text = self.track.base_input.clone();
                return Task::perform(blocking(move || svc.save_relay(&text)), |r| {
                    Message::Track(TrackMsg::Saved(
                        r.unwrap_or_else(|| Err("The program is busy. Try again.".to_owned())),
                    ))
                });
            }
            TrackMsg::Saved(r) => {
                self.track.busy = false;
                match r {
                    Ok(base) => {
                        self.track.ready = true;
                        self.track.base_input = base.clone();
                        self.track.base = Some(base);
                        self.track.polled_at = 0;
                        self.track.note = Some((
                            "Saved. Press “Copy secret” and paste it into your relay as EMAYL_SECRET (see the steps in the project's relay folder).".to_owned(),
                            false,
                        ));
                    }
                    Err(e) => self.track.note = Some((e, true)),
                }
            }
            TrackMsg::Remove => {
                return Task::perform(blocking(move || svc.remove_relay()), |r| {
                    Message::Track(TrackMsg::Removed(
                        r.unwrap_or_else(|| Err("The program is busy. Try again.".to_owned())),
                    ))
                });
            }
            TrackMsg::Removed(r) => match r {
                Ok(()) => {
                    self.track = TrackState::default();
                    if let Some(c) = &mut self.compose {
                        c.track_opens = false;
                    }
                    self.track.note = Some((
                        "Removed. Nothing is followed any more; messages already sent keep their picture, which now reports to nobody you can read from.".to_owned(),
                        false,
                    ));
                }
                Err(e) => self.track.note = Some((e, true)),
            },
            TrackMsg::CopySecret => {
                return Task::perform(blocking(move || svc.relay_secret_text()), |r| {
                    Message::Track(TrackMsg::SecretReady(
                        r.unwrap_or_else(|| Err("The program is busy. Try again.".to_owned())),
                    ))
                });
            }
            TrackMsg::SecretReady(r) => match r {
                Ok(secret) => {
                    self.toast("The secret is copied. Paste it into your relay.", false);
                    return iced::clipboard::write(secret);
                }
                Err(e) => self.track.note = Some((e, true)),
            },
            TrackMsg::Poll => {
                self.track.polled_at = 0;
                return self.track_due();
            }
            TrackMsg::Polled(n) => {
                self.track.polling = false;
                self.track.polled_at = self.now;
                if n > 0 {
                    let text = if n == 1 {
                        "A message you tracked was opened.".to_owned()
                    } else {
                        format!("{n} messages you tracked were opened.")
                    };
                    match self.sent_folder_nav() {
                        Some(nav) => self.toast_with_show(text, nav),
                        None => self.toast(text, false),
                    }
                    let ids: Vec<i64> = self.track.follows.keys().copied().collect();
                    return Task::batch(ids.into_iter().map(|id| self.track_lookup(id)));
                }
            }
            TrackMsg::Follow(id) => return self.track_lookup(id),
            TrackMsg::Followed(id, f) => {
                self.track.follows.insert(id, f);
            }
        }
        Task::none()
    }
}
