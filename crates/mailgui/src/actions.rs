// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Which buttons the toolbar above a message (and the selection bar above the list) offers in
//! each kind of folder, and which of them are greyed out for the mail at hand.
//!
//! Two rules keep the bar quiet and honest:
//!
//! * A button that makes no sense in a folder is **not shown** (no "Not junk" in the Inbox, no
//!   "Archive" in Drafts, no "Block" on your own Sent mail).
//! * A button that makes sense but cannot work *right now* is **shown greyed out with the reason**
//!   (for example "Not junk" for mail from a blocked sender: it would only be moved back to Spam).
//!
//! This is pure logic with no window in it, so every folder can be tested.

use mailcore::imap::FolderRole;

/// One button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// Back to the Inbox from the Archive or the Trash.
    MoveToInbox,
    Archive,
    Delete,
    Junk,
    NotJunk,
    Block,
    Read,
    Star,
}

/// What the buttons need to know about the mail they act on.
#[derive(Debug, Clone, Copy)]
pub struct Ctx {
    pub role: FolderRole,
    /// Archive can do something for this mail (an Archive folder exists or can be made).
    pub archive_possible: bool,
    /// Every message is read.
    pub all_read: bool,
    /// The conversation is starred (as the list shows it: any message in it is). For the
    /// selection bar, every chosen conversation is.
    pub starred: bool,
    /// Several conversations are chosen and some are read and some are not / some are starred
    /// and some are not: both buttons of the pair are offered, since neither is wrong.
    pub mixed_read: bool,
    pub mixed_starred: bool,
    /// Every sender is blocked (a "block" rule).
    pub all_blocked: bool,
    /// At least one message is held in Spam by a rule (a blocked sender or a filter), so moving it
    /// out would only be undone the next time rules run.
    pub any_held: bool,
    /// A message is still on its way into this folder (the move is waiting for the server), so
    /// it cannot be changed again yet.
    pub moving: bool,
}

/// A button as it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    pub tool: Tool,
    pub label: &'static str,
    pub enabled: bool,
    /// Why a greyed-out button is greyed out (shown when the pointer rests on it).
    pub reason: Option<&'static str>,
}

fn on(tool: Tool, label: &'static str) -> Slot {
    Slot {
        tool,
        label,
        enabled: true,
        reason: None,
    }
}

fn off(tool: Tool, label: &'static str, reason: &'static str) -> Slot {
    Slot {
        tool,
        label,
        enabled: false,
        reason: Some(reason),
    }
}

const NOT_ARCHIVABLE: &str = "Not available: already archived, or the provider has no Archive folder and does not allow one.";
const BLOCKED_NO_ARCHIVE: &str =
    "A block or filter rule keeps this in Spam. Remove the rule in Settings > Filters first.";
const SPAM_NO_ARCHIVE: &str = "Spam cannot be archived. If it is fine, press Not junk first.";
const BLOCKED_NO_RESTORE: &str = "A block or filter rule sends this to Spam, so it would move back. Remove the rule in Settings > Filters first.";
const ALREADY_BLOCKED: &str =
    "This sender is blocked. To receive their mail, unblock them in Settings > Filters.";
const BLOCKED_STAYS_READ: &str =
    "Mail held in Spam by a block or filter rule stays marked as read.";

const STILL_MOVING: &str = "Still on its way here. Try again in a moment.";

/// The buttons for mail in a folder of this kind, in the order they are drawn.
pub fn plan(c: &Ctx) -> Vec<Slot> {
    let slots = plan_for_folder(c);
    if !c.moving {
        return slots;
    }
    slots
        .into_iter()
        .map(|s| off(s.tool, s.label, STILL_MOVING))
        .collect()
}

fn plan_for_folder(c: &Ctx) -> Vec<Slot> {
    let archive = || {
        if c.archive_possible {
            on(Tool::Archive, "Archive")
        } else {
            off(Tool::Archive, "Archive", NOT_ARCHIVABLE)
        }
    };
    let restore = |label: &'static str| {
        if c.any_held {
            off(Tool::MoveToInbox, label, BLOCKED_NO_RESTORE)
        } else {
            on(Tool::MoveToInbox, label)
        }
    };
    let delete = |label: &'static str| on(Tool::Delete, label);
    let junk = || on(Tool::Junk, "Junk");
    let block = || {
        if c.all_blocked {
            off(Tool::Block, "Blocked", ALREADY_BLOCKED)
        } else {
            on(Tool::Block, "Block")
        }
    };
    let read = |in_spam: bool| {
        if c.all_read {
            if in_spam && c.any_held {
                off(Tool::Read, "Mark unread", BLOCKED_STAYS_READ)
            } else {
                on(Tool::Read, "Mark unread")
            }
        } else {
            on(Tool::Read, "Mark read")
        }
    };
    let star = || on(Tool::Star, if c.starred { "Unstar" } else { "Star" });
    match c.role {
        FolderRole::Drafts => vec![delete("Delete")],
        FolderRole::Sent => vec![archive(), delete("Delete"), star()],
        FolderRole::Trash => vec![restore("Restore"), delete("Delete forever")],
        FolderRole::Junk => vec![
            if c.any_held {
                off(Tool::NotJunk, "Not junk", BLOCKED_NO_RESTORE)
            } else {
                on(Tool::NotJunk, "Not junk")
            },
            off(
                Tool::Archive,
                "Archive",
                if c.any_held {
                    BLOCKED_NO_ARCHIVE
                } else {
                    SPAM_NO_ARCHIVE
                },
            ),
            delete("Delete"),
            block(),
            read(true),
        ],
        FolderRole::Archive => vec![
            restore("Move to Inbox"),
            delete("Delete"),
            junk(),
            block(),
            read(false),
            star(),
        ],
        // Gmail's "All Mail" is where archived mail lives: there is nothing to archive into.
        FolderRole::All => vec![delete("Delete"), junk(), block(), read(false), star()],
        FolderRole::Inbox | FolderRole::Flagged | FolderRole::Important | FolderRole::Other => {
            vec![
                archive(),
                delete("Delete"),
                junk(),
                block(),
                read(false),
                star(),
            ]
        }
    }
}

/// A line of help for a button that works, shown when the pointer rests on it. A button greyed
/// out shows its `reason` instead.
pub fn hint(s: &Slot) -> &'static str {
    match s.tool {
        Tool::MoveToInbox => "Put this back in your Inbox.",
        Tool::Archive => "Take it out of the Inbox and keep it in Archive.",
        Tool::Delete if s.label == "Delete forever" => "Delete for good. This cannot be undone.",
        Tool::Delete => "Move to Trash. Deleting it there removes it for good.",
        Tool::Junk => "Move to Spam. This sender's mail can still reach the Inbox.",
        Tool::NotJunk => "This is not spam: move it back to the Inbox.",
        Tool::Block => {
            "Send all mail from this sender to Spam from now on and move this one now. Undo in Settings > Filters."
        }
        Tool::Read if s.label == "Mark unread" => "Show it as new again (in bold, with a dot).",
        Tool::Read => "Show it as read.",
        Tool::Star if s.label == "Unstar" => "Take it out of Starred.",
        Tool::Star => "Mark it to find it again later, in Starred.",
    }
}

/// The buttons of the selection bar above the list, where the messages themselves are not loaded
/// and no sender is known: the same folder rules, without the Block button.
pub fn bulk_plan(c: &Ctx) -> Vec<Slot> {
    plan(c)
        .into_iter()
        .filter(|s| s.tool != Tool::Block)
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn ctx(role: FolderRole) -> Ctx {
        Ctx {
            role,
            archive_possible: true,
            all_read: false,
            starred: false,
            mixed_read: false,
            mixed_starred: false,
            all_blocked: false,
            any_held: false,
            moving: false,
        }
    }

    fn tools(c: &Ctx) -> Vec<Tool> {
        plan(c).iter().map(|s| s.tool).collect()
    }

    fn find(c: &Ctx, t: Tool) -> Slot {
        plan(c)
            .into_iter()
            .find(|s| s.tool == t)
            .unwrap_or_else(|| panic!("{t:?} is not shown for {:?}", c.role))
    }

    #[test]
    fn each_kind_of_folder_offers_only_what_makes_sense() {
        use Tool::*;
        assert_eq!(
            tools(&ctx(FolderRole::Inbox)),
            [Archive, Delete, Junk, Block, Read, Star]
        );
        assert_eq!(tools(&ctx(FolderRole::Drafts)), [Delete]);
        assert_eq!(tools(&ctx(FolderRole::Sent)), [Archive, Delete, Star]);
        assert_eq!(tools(&ctx(FolderRole::Trash)), [MoveToInbox, Delete]);
        assert_eq!(
            tools(&ctx(FolderRole::Junk)),
            [NotJunk, Archive, Delete, Block, Read]
        );
        assert_eq!(
            tools(&ctx(FolderRole::Archive)),
            [MoveToInbox, Delete, Junk, Block, Read, Star]
        );
        assert_eq!(
            tools(&ctx(FolderRole::All)),
            [Delete, Junk, Block, Read, Star]
        );
        for r in [
            FolderRole::Flagged,
            FolderRole::Important,
            FolderRole::Other,
        ] {
            assert_eq!(tools(&ctx(r)), tools(&ctx(FolderRole::Inbox)), "{r:?}");
        }
    }

    #[test]
    fn nothing_that_needs_a_sender_is_offered_on_your_own_mail() {
        for r in [FolderRole::Sent, FolderRole::Drafts, FolderRole::Trash] {
            let t = tools(&ctx(r));
            assert!(!t.contains(&Tool::Block), "{r:?}");
            assert!(!t.contains(&Tool::Junk), "{r:?}");
            assert!(!t.contains(&Tool::NotJunk), "{r:?}");
        }
        // And "Not junk" is only ever offered in Junk.
        for r in [
            FolderRole::Inbox,
            FolderRole::Archive,
            FolderRole::All,
            FolderRole::Sent,
        ] {
            assert!(!tools(&ctx(r)).contains(&Tool::NotJunk), "{r:?}");
        }
    }

    #[test]
    fn the_buttons_follow_the_state_of_the_mail() {
        let mut c = ctx(FolderRole::Inbox);
        assert_eq!(find(&c, Tool::Read).label, "Mark read");
        assert_eq!(find(&c, Tool::Star).label, "Star");
        c.all_read = true;
        c.starred = true;
        assert_eq!(find(&c, Tool::Read).label, "Mark unread");
        assert_eq!(find(&c, Tool::Star).label, "Unstar");
        assert!(
            find(&c, Tool::Read).enabled,
            "read mail can be marked unread"
        );
    }

    #[test]
    fn mail_from_a_blocked_sender_in_spam_has_the_right_buttons_greyed_out() {
        let mut c = ctx(FolderRole::Junk);
        c.all_blocked = true;
        c.any_held = true;
        c.all_read = true;
        let not_junk = find(&c, Tool::NotJunk);
        assert!(!not_junk.enabled && not_junk.reason.is_some());
        let archive = find(&c, Tool::Archive);
        assert!(!archive.enabled && archive.reason.is_some());
        let block = find(&c, Tool::Block);
        assert!(!block.enabled && block.label == "Blocked");
        let read = find(&c, Tool::Read);
        assert!(!read.enabled && read.label == "Mark unread");
        // Still possible: delete, and mark unread mail as read.
        assert!(find(&c, Tool::Delete).enabled);
        c.all_read = false;
        assert!(find(&c, Tool::Read).enabled);
        // Every greyed-out button says why.
        for s in plan(&c) {
            assert_eq!(s.enabled, s.reason.is_none(), "{s:?}");
        }
    }

    #[test]
    fn ordinary_spam_can_be_restored_but_not_archived() {
        let c = ctx(FolderRole::Junk);
        assert!(find(&c, Tool::NotJunk).enabled);
        assert!(!find(&c, Tool::Archive).enabled);
        assert!(find(&c, Tool::Block).enabled);
        // One blocked sender among several is enough to hold "Not junk" back.
        let mut mixed = c;
        mixed.any_held = true;
        assert!(!find(&mixed, Tool::NotJunk).enabled);
        assert!(
            find(&mixed, Tool::Block).enabled,
            "the others can still be blocked"
        );
    }

    #[test]
    fn held_mail_cannot_be_restored_from_the_trash_or_archive_either() {
        for r in [FolderRole::Trash, FolderRole::Archive] {
            let mut c = ctx(r);
            assert!(find(&c, Tool::MoveToInbox).enabled, "{r:?}");
            c.any_held = true;
            let s = find(&c, Tool::MoveToInbox);
            assert!(!s.enabled && s.reason.is_some(), "{r:?}");
            assert!(find(&c, Tool::Delete).enabled, "{r:?}");
        }
    }

    #[test]
    fn every_button_has_a_hint() {
        for r in [
            FolderRole::Inbox,
            FolderRole::Junk,
            FolderRole::Trash,
            FolderRole::Archive,
            FolderRole::Sent,
            FolderRole::Drafts,
            FolderRole::All,
        ] {
            for read_starred in [false, true] {
                let mut c = ctx(r);
                c.all_read = read_starred;
                c.starred = read_starred;
                for s in plan(&c) {
                    assert!(hint(&s).len() > 10, "{s:?}");
                }
            }
        }
    }

    #[test]
    fn mail_still_on_its_way_waits_instead_of_failing() {
        let mut c = ctx(FolderRole::Junk);
        c.moving = true;
        for s in plan(&c) {
            assert!(!s.enabled && s.reason.is_some(), "{s:?}");
        }
    }

    #[test]
    fn archive_is_greyed_out_when_it_cannot_work() {
        let mut c = ctx(FolderRole::Inbox);
        c.archive_possible = false;
        let a = find(&c, Tool::Archive);
        assert!(!a.enabled && a.reason.is_some());
    }

    #[test]
    fn the_selection_bar_has_no_block_button_and_the_same_folder_rules() {
        let bulk: Vec<Tool> = bulk_plan(&ctx(FolderRole::Junk))
            .iter()
            .map(|s| s.tool)
            .collect();
        assert!(!bulk.contains(&Tool::Block));
        assert!(bulk.contains(&Tool::NotJunk));
        let trash: Vec<Tool> = bulk_plan(&ctx(FolderRole::Trash))
            .iter()
            .map(|s| s.tool)
            .collect();
        assert_eq!(trash, [Tool::MoveToInbox, Tool::Delete]);
    }
}
