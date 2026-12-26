// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! What the buttons need to know: which folder the mail is in, whether it is read or starred, and
//! whether a block or filter rule holds it in Spam. Worked out from the messages in the open
//! folder only (a conversation can also hold your own replies in the Sent folder, and those must
//! not decide what the button says).

use mailcore::imap::FolderRole;
use mailcore::rules::{Rule, RuleAction};
use mailcore::store::{MessageRow, ThreadRow, is_placeholder};
use mailcore::syncer::SyncStatus;

use crate::actions::Ctx;
use crate::app::{App, Nav, Reader, in_scope};

impl App {
    /// The kind of folder this message is in.
    pub fn role_of(&self, m: &MessageRow) -> Option<FolderRole> {
        self.folders
            .get(&m.account)?
            .iter()
            .find(|f| f.id == m.folder_id)
            .map(|f| f.role)
    }

    /// The rule that sends this message to Spam, if there is one.
    pub fn held_by(&self, m: &MessageRow) -> Option<&Rule> {
        self.rules
            .iter()
            .find(|r| r.action == RuleAction::Junk && r.matches(m))
    }

    /// The "block" rule (From, to Spam) that covers this message's sender, if there is one.
    pub fn block_rule_for(&self, m: &MessageRow) -> Option<&Rule> {
        self.rules.iter().find(|r| r.is_block() && r.matches(m))
    }

    /// The messages of the open conversation that the toolbar acts on.
    pub fn reader_targets<'a>(&self, r: &'a Reader) -> Vec<&'a MessageRow> {
        r.messages
            .iter()
            .filter(|m| in_scope(&r.scope, m, &self.folders))
            .collect()
    }

    /// The state of the toolbar above the open conversation. `None` when nothing in the open
    /// folder can be acted on.
    pub fn reader_ctx(&self, r: &Reader) -> Option<Ctx> {
        let targets = self.reader_targets(r);
        let first = targets.first()?;
        Some(Ctx {
            role: self.role_of(first).unwrap_or(FolderRole::Other),
            archive_possible: self.can_archive_refs(&targets),
            all_read: targets.iter().all(|m| !m.is_unread()),
            // As in the list, a conversation is starred when any message in it is; Unstar
            // clears them all, Star is only offered when none is.
            starred: targets.iter().any(|m| m.is_flagged()),
            mixed_read: false,
            mixed_starred: false,
            all_blocked: targets.iter().all(|m| self.block_rule_for(m).is_some()),
            any_held: targets.iter().any(|m| self.held_by(m).is_some()),
            moving: targets.iter().any(|m| is_placeholder(m.uid)),
        })
    }

    /// The state of the selection bar above the list: the kind of folder that is open (the
    /// messages themselves are not loaded, so read, star and held state are not known).
    pub fn bulk_ctx(&self) -> Ctx {
        let role = match &self.nav {
            Nav::AllInboxes | Nav::AllStarred => FolderRole::Inbox,
            Nav::Folder { account, folder_id } => self
                .folders
                .get(account)
                .and_then(|f| f.iter().find(|f| f.id == *folder_id))
                .map_or(FolderRole::Other, |f| f.role),
        };
        // What the chosen conversations look like in the list: unread when any message is,
        // starred when any message is.
        let chosen: Vec<&ThreadRow> = self
            .threads
            .iter()
            .filter(|t| self.selected.contains(&t.thread_key))
            .collect();
        let unread = chosen.iter().filter(|t| t.unread > 0).count();
        let starred = chosen.iter().filter(|t| t.flagged).count();
        Ctx {
            role,
            archive_possible: self.archive_possible_in_view(),
            all_read: !chosen.is_empty() && unread == 0,
            starred: !chosen.is_empty() && starred == chosen.len(),
            mixed_read: unread > 0 && unread < chosen.len(),
            mixed_starred: starred > 0 && starred < chosen.len(),
            all_blocked: false,
            any_held: false,
            moving: false,
        }
    }

    /// Whether the computer looks to be without internet: every account is failing in the way a
    /// missing connection fails (no route, no answer, a server name that cannot be looked up).
    /// One account failing while another works is a problem with that account, not with the
    /// connection. Nothing is sent anywhere to find out.
    pub fn offline(&self) -> bool {
        !self.accounts.is_empty()
            && self.accounts.iter().all(|a| {
                matches!(
                    a.status,
                    SyncStatus::Offline {
                        no_network: true,
                        ..
                    }
                )
            })
    }

    fn can_archive_refs(&self, messages: &[&MessageRow]) -> bool {
        let owned: Vec<MessageRow> = messages.iter().map(|m| (*m).clone()).collect();
        self.can_archive(&owned)
    }
}
