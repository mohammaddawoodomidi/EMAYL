// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! The address book: people the user has written to or has had mail from, so that the address
//! fields can offer them while typing.
//!
//! Nothing here is typed in by hand, shipped with the program or kept apart from the mail.
//! The book is a cache that is worked out from the mail this computer holds for the accounts
//! that exist now (the people a message in Sent went to, the people who wrote), nothing else:
//!
//! * it is thrown away and worked out again from the mail whenever the rules for what is
//!   learned change (`RULES`), so nothing learned by an older version is carried forward;
//! * a person written to is only added to it when the sent copy reaches the Sent folder; until
//!   then they are held in memory (`Recent`), and a message that is cancelled or bounced takes
//!   them out again;
//! * removing an account removes everyone met through it, also when it was left behind;
//! * names and addresses are sealed by the vault like the mail itself, so a locked mail
//!   shows nothing; a lookup value (`vidx`) lets the same person be recognised again.
//!
//! The only thing kept that is not mail is the user's own choice to stop offering someone
//! (`hidden`), so that a wrong address that sits in old sent mail does not come back.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};

use super::Store;
use crate::Result;
use crate::imap::FolderRole;
use crate::replies::parse_recipients_lenient;

/// One person in the address book.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contact {
    pub email: String,
    /// The name the person uses; may be empty.
    pub name: String,
    /// How many messages were sent to this person.
    pub sent: u32,
    /// How many messages came from this person.
    pub received: u32,
    /// Date (seconds since 1970) of the latest message either way.
    pub last_at: i64,
}

impl Contact {
    /// People written to count three times as much as people heard from.
    pub fn score(&self) -> u64 {
        u64::from(self.sent) * 3 + u64::from(self.received)
    }
}

/// One sighting of a person in a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactNote {
    pub email: String,
    pub name: String,
    /// True when the message was sent to this person; false when it came from them.
    pub sent: bool,
    pub at: i64,
    /// How many messages this note stands for (several are folded into one when reading old mail).
    pub times: u32,
}

/// Which rules decided what the book learns. Change it whenever those rules change: the next
/// start throws the book away and works it out again from the mail (see
/// [`Store::rebuild_contacts_if_stale`]), so nothing an earlier version learned survives.
pub(super) const RULES: &str = "5";
/// Most people kept for one account; the least used and oldest go first.
const MAX_PER_ACCOUNT: i64 = if cfg!(test) { 40 } else { 20_000 };
/// Most people held in memory for messages that have just been sent.
const MAX_RECENT: usize = 200;

/// Someone just written to, not yet seen in the Sent folder. Memory only.
#[derive(Debug, Clone)]
pub(super) struct Recent {
    account: String,
    /// What the message is called (its outbox id), so that cancelling it takes the people out.
    tag: String,
    note: ContactNote,
}

/// Most people one message can add (a mailing to hundreds would otherwise flood the book).
const MAX_PER_MESSAGE: usize = 20;
/// Longest name kept.
const MAX_NAME_CHARS: usize = 80;
/// Most suggestions a lookup returns, whatever is asked.
const MAX_SUGGESTIONS: usize = 20;

/// Addresses that only machines write from: they are never worth offering.
fn looks_automated(address: &str) -> bool {
    let local = address
        .split('@')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    const MACHINE: [&str; 9] = [
        "noreply",
        "no-reply",
        "no_reply",
        "donotreply",
        "do-not-reply",
        "mailer-daemon",
        "postmaster",
        "bounce",
        "notification",
    ];
    MACHINE.iter().any(|m| local.contains(m))
}

/// Whether the address is one worth keeping: one `@`, a local part and a domain of lawful
/// length, no spaces, control or invisible characters.
fn usable_address(address: &str) -> bool {
    let Some((local, domain)) = address.rsplit_once('@') else {
        return false;
    };
    address.len() <= 254
        && !local.is_empty()
        && local.len() <= 64
        && !domain.is_empty()
        && !address.contains(|c: char| {
            c.is_whitespace()
                || c.is_control()
                || crate::textsafe::is_invisible(c)
                || "<>,;\"()[]\\".contains(c)
        })
}

/// A name fit to keep: no control or invisible characters, one line, not longer than
/// `MAX_NAME_CHARS`, and not an address in disguise ("name" that reads `someone@other.example`).
fn clean_name(name: &str) -> String {
    let n = crate::textsafe::clean_line(name, MAX_NAME_CHARS);
    if n.contains('@') { String::new() } else { n }
}

/// Lowercase with the usual accents removed, so that "jose" finds "José" and "MULLER" finds
/// "Müller". Letters that have no plain form (ß, æ, Greek, Cyrillic, ...) are only lowercased.
fn fold(s: &str) -> String {
    s.chars()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .flat_map(char::to_lowercase)
        .map(base_letter)
        .collect()
}

fn base_letter(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ĥ' | 'ħ' => 'h',
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'ĵ' => 'j',
        'ķ' => 'k',
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' => 's',
        'ţ' | 'ť' | 'ŧ' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ŵ' => 'w',
        'ý' | 'ÿ' | 'ŷ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        other => other,
    }
}

/// What a message adds to the address book. Mail in Junk, Trash and Drafts adds nothing, and a
/// sent message adds the people it went to; any other message adds the person who wrote it
/// (unless that is a machine).
pub fn notes_from_message(
    role: FolderRole,
    from_name: &str,
    from_addr: &str,
    to: &str,
    cc: &str,
    at: i64,
) -> Vec<ContactNote> {
    match role {
        FolderRole::Junk | FolderRole::Trash | FolderRole::Drafts => Vec::new(),
        FolderRole::Sent => parse_recipients_lenient(&format!("{to}, {cc}"))
            .into_iter()
            .filter(|m| usable_address(&m.address.to_string()))
            .take(MAX_PER_MESSAGE)
            .map(|m| ContactNote {
                email: m.address.to_string(),
                name: m.name,
                sent: true,
                at,
                times: 1,
            })
            .collect(),
        _ => {
            let written = if from_name.trim().is_empty() {
                from_addr.to_owned()
            } else {
                format!("\"{}\" <{from_addr}>", from_name.replace(['"', '\\'], ""))
            };
            parse_recipients_lenient(&written)
                .into_iter()
                .filter(|m| {
                    let a = m.address.to_string();
                    // A sender at a host without a dot ("root@localhost") is a machine too.
                    usable_address(&a)
                        && !looks_automated(&a)
                        && a.rsplit_once('@').is_some_and(|(_, d)| d.contains('.'))
                })
                .take(1)
                .map(|m| ContactNote {
                    email: m.address.to_string(),
                    name: m.name,
                    sent: false,
                    at,
                    times: 1,
                })
                .collect()
        }
    }
}

/// Writes the notes into the book. Counts add up; a name is kept once it is known. With
/// `revive`, writing to someone *after* the user took them off the list brings them back (a
/// message older than the latest one already counted, such as one read again after a resync,
/// does not); without it (when the book is worked out again from old mail) they stay off.
pub(super) fn note_in(
    c: &Connection,
    account: &str,
    notes: &[ContactNote],
    revive: bool,
) -> Result<()> {
    for n in notes {
        if !usable_address(&n.email) {
            continue;
        }
        let key = n.email.to_ascii_lowercase();
        let name = clean_name(&n.name);
        let (sent, received) = if n.sent { (n.times, 0) } else { (0, n.times) };
        let existing: Option<(i64, String)> = c
            .query_row(
                "SELECT id, vopen_t('contact_name', name) FROM contacts
                 WHERE account = ?2 AND key = vidx('contact', ?1)",
                params![key, account],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match existing {
            None => {
                c.execute(
                    "INSERT INTO contacts (account, key, email, name, sent, received, last_at)
                     VALUES (?7, vidx('contact', ?1), vseal('contact_email', ?2), vseal('contact_name', ?3), ?4, ?5, ?6)",
                    params![key, n.email, name, sent, received, n.at, account],
                )?;
            }
            Some((id, known_name)) => {
                c.execute(
                    // Writing to someone again brings back a person who was removed from the list.
                    "UPDATE contacts SET sent = sent + ?2, received = received + ?3,
                        last_at = MAX(last_at, ?4),
                        hidden = CASE WHEN ?2 > 0 AND ?5 AND ?4 > last_at THEN 0 ELSE hidden END
                     WHERE id = ?1",
                    params![id, sent, received, n.at, revive],
                )?;
                if known_name.is_empty() && !name.is_empty() {
                    c.execute(
                        "UPDATE contacts SET name = vseal('contact_name', ?2) WHERE id = ?1",
                        params![id, name],
                    )?;
                }
            }
        }
    }
    Ok(())
}

/// How well `typed` (already lowercase) matches: 0 best, 3 = no match.
fn match_rank(typed: &str, email: &str, name: &str) -> u8 {
    let typed = &fold(typed);
    let email = fold(email);
    let name = fold(name);
    if email.starts_with(typed.as_str()) || name.starts_with(typed.as_str()) {
        return 0;
    }
    let word_start = |s: &str| {
        s.split(|ch: char| !ch.is_alphanumeric())
            .any(|w| !w.is_empty() && w.starts_with(typed.as_str()))
    };
    if word_start(&name) || word_start(&email) {
        return 1;
    }
    if typed.chars().count() >= 2
        && (email.contains(typed.as_str()) || name.contains(typed.as_str()))
    {
        return 2;
    }
    // A slip while typing (a letter missing, added, changed or swapped) still finds the person,
    // so that someone who types an address the same wrong way again is shown the right one.
    if near_start(typed, &email) || near_start(typed, &name) {
        return 2;
    }
    3
}

/// Whether `typed` is one slip away from the start of `text` or of one of its words.
fn near_start(typed: &str, text: &str) -> bool {
    let n = typed.chars().count();
    if n < 4 {
        return false;
    }
    let words = std::iter::once(text).chain(
        text.split(|ch: char| !ch.is_alphanumeric())
            .filter(|w| !w.is_empty()),
    );
    words.into_iter().any(|w| {
        let chars: Vec<char> = w.chars().collect();
        (n.saturating_sub(1)..=n + 1)
            .filter(|len| *len <= chars.len())
            .any(|len| {
                let head: String = chars[..len].iter().collect();
                crate::addrcheck::one_edit_apart(typed, &head)
            })
    })
}

impl Store {
    /// Adds what mail the store holds says about who the user deals with through one account.
    /// (Learning from mail as it is stored happens by itself; this is for callers that have
    /// read mail some other way.)
    pub fn note_contacts(&self, account: &str, notes: &[ContactNote]) -> Result<()> {
        if notes.is_empty() {
            return Ok(());
        }
        self.with(|c| {
            let tx = c.transaction()?;
            note_in(&tx, account, notes, true)?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Holds the people a message was just sent to in memory, so they are offered at once.
    /// Nothing is written: the book learns them from the Sent folder when the sent copy arrives.
    /// `tag` names the message; [`Self::drop_recent_contacts`] takes them out again if it is
    /// cancelled.
    pub fn note_recent_contacts(&self, account: &str, tag: &str, notes: &[ContactNote]) {
        let mut recent = self
            .recent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for n in notes {
            if usable_address(&n.email) {
                recent.push(Recent {
                    account: account.to_owned(),
                    tag: tag.to_owned(),
                    note: ContactNote {
                        name: clean_name(&n.name),
                        ..n.clone()
                    },
                });
            }
        }
        let extra = recent.len().saturating_sub(MAX_RECENT);
        recent.drain(..extra);
    }

    /// Takes back what [`Self::note_recent_contacts`] held for one message (it was cancelled).
    pub fn drop_recent_contacts(&self, tag: &str) {
        self.recent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|r| r.tag != tag);
    }

    /// Takes back one person of a message the server refused (the address does not work).
    pub fn drop_recent_contact(&self, tag: &str, address: &str) {
        self.recent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|r| !(r.tag == tag && r.note.email.eq_ignore_ascii_case(address.trim())));
    }

    /// Forgets everyone held in memory (the mail was locked).
    pub(super) fn forget_recent_contacts(&self) {
        self.recent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    /// Forgets those held in memory for one account, or for one address (in one account or all).
    pub(super) fn forget_recent_contacts_where(
        &self,
        account: Option<&str>,
        address: Option<&str>,
    ) {
        let address = address.map(|a| a.trim().to_ascii_lowercase());
        self.recent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|r| {
                let in_account = account.is_none_or(|a| r.account == a);
                let same = address
                    .as_deref()
                    .is_none_or(|a| r.note.email.eq_ignore_ascii_case(a));
                !(in_account && same)
            });
    }

    /// People matching what has been typed so far (a name, the start of an address, a part of
    /// either), best first: the closest match, then the people written to most. With an account,
    /// only the people met through that account are considered: what one mailbox learned is not
    /// shown while writing from another, and the work done per keystroke does not grow with the
    /// number of accounts.
    pub fn suggest_contacts(
        &self,
        account: Option<&str>,
        typed: &str,
        limit: usize,
    ) -> Result<Vec<Contact>> {
        let typed = typed.trim().to_owned();
        if typed.is_empty() || typed.chars().count() > 254 {
            return Ok(Vec::new());
        }
        let limit = limit.clamp(1, MAX_SUGGESTIONS);
        let all = self.with(|c| {
            let mut st = c.prepare(
                "SELECT vopen_t('contact_email', email), vopen_t('contact_name', name), sent, received, last_at
                 FROM contacts WHERE hidden = 0 AND (?1 IS NULL OR account = ?1)",
            )?;
            let rows = st.query_map(params![account], |r| {
                Ok(Contact {
                    email: r.get(0)?,
                    name: r.get(1)?,
                    sent: r.get(2)?,
                    received: r.get(3)?,
                    last_at: r.get(4)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let mut all = all;
        // People just written to (memory only). Writing to someone again brings back a person
        // who was taken off the list, as it does in the book.
        {
            let recent = self
                .recent
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for r in recent
                .iter()
                .filter(|r| account.is_none_or(|a| r.account == a))
            {
                all.push(Contact {
                    email: r.note.email.clone(),
                    name: r.note.name.clone(),
                    sent: 1,
                    received: 0,
                    last_at: r.note.at,
                });
            }
        }
        // The same person known through several accounts is one person.
        let mut merged: HashMap<String, Contact> = HashMap::new();
        for c in all {
            match merged.get_mut(&c.email.to_ascii_lowercase()) {
                Some(m) => {
                    m.sent = m.sent.saturating_add(c.sent);
                    m.received = m.received.saturating_add(c.received);
                    m.last_at = m.last_at.max(c.last_at);
                    if m.name.is_empty() {
                        m.name = c.name;
                    }
                }
                None => {
                    merged.insert(c.email.to_ascii_lowercase(), c);
                }
            }
        }
        let mut hits: Vec<(u8, Contact)> = merged
            .into_values()
            .map(|c| (match_rank(&typed, &c.email, &c.name), c))
            .filter(|(rank, _)| *rank < 3)
            .collect();
        hits.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then(b.1.score().cmp(&a.1.score()))
                .then(b.1.last_at.cmp(&a.1.last_at))
                .then(a.1.email.cmp(&b.1.email))
        });
        Ok(hits.into_iter().take(limit).map(|(_, c)| c).collect())
    }

    /// Addresses of people who have written to the person (so they certainly exist), the ones
    /// written to most first. Used to notice a mistyped address. With an account, only the
    /// people who wrote to that account.
    pub fn known_senders(&self, account: Option<&str>, limit: usize) -> Result<Vec<String>> {
        let limit = i64::try_from(limit.clamp(1, 5000)).unwrap_or(5000);
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT vopen_t('contact_email', email) FROM contacts
                 WHERE received > 0 AND hidden = 0 AND (?2 IS NULL OR account = ?2)
                 ORDER BY received DESC, last_at DESC LIMIT ?1",
            )?;
            Ok(st
                .query_map(params![limit, account], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// Fixes a person in the address book: a wrong address (a typo that was learned from a sent
    /// message) or a wrong name. The counts move to the corrected entry, the old address is
    /// hidden for good (mail that arrives from it does not bring it back), and the corrected one
    /// is offered from now on, also when it was removed from the list before. Returns the
    /// corrected address.
    pub fn correct_contact(&self, old: &str, new_email: &str, new_name: &str) -> Result<String> {
        let new = new_email.trim().to_owned();
        let usable = !new.is_empty()
            && new.len() <= 254
            && !new.contains(|c: char| c.is_whitespace() || c.is_control() || "<>,;\"".contains(c))
            && matches!(
                parse_recipients_lenient(&new).as_slice(),
                [m] if m.address.to_string().eq_ignore_ascii_case(&new)
            );
        if !usable {
            return Err(crate::Error::InvalidField {
                field: "address",
                reason: "not a usable address",
            });
        }
        let name: String = new_name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_NAME_CHARS)
            .collect();
        let old_key = old.trim().to_ascii_lowercase();
        let new_key = new.to_ascii_lowercase();
        self.with(|c| {
            let tx = c.transaction()?;
            let rows: Vec<(String, String, u32, u32, i64)> = {
                let mut st = tx.prepare(
                    "SELECT account, vopen_t('contact_name', name), sent, received, last_at
                     FROM contacts WHERE key = vidx('contact', ?1)",
                )?;
                st.query_map(params![old_key], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
            };
            if rows.is_empty() {
                return Err(crate::Error::NotFound("contact".to_owned()));
            }
            for (account, old_name, sent, received, last_at) in rows {
                if old_key != new_key {
                    let note = |sent_by_user: bool, times: u32| ContactNote {
                        email: new.clone(),
                        name: old_name.clone(),
                        sent: sent_by_user,
                        at: last_at,
                        times,
                    };
                    let mut notes = Vec::new();
                    if sent > 0 {
                        notes.push(note(true, sent));
                    }
                    if received > 0 || sent == 0 {
                        notes.push(note(false, received));
                    }
                    note_in(&tx, &account, &notes, true)?;
                    tx.execute(
                        "UPDATE contacts SET hidden = 1 WHERE account = ?1 AND key = vidx('contact', ?2)",
                        params![account, old_key],
                    )?;
                }
                tx.execute(
                    "UPDATE contacts SET hidden = 0 WHERE account = ?1 AND key = vidx('contact', ?2)",
                    params![account, new_key],
                )?;
                if !name.is_empty() {
                    tx.execute(
                        "UPDATE contacts SET name = vseal('contact_name', ?3)
                         WHERE account = ?1 AND key = vidx('contact', ?2)",
                        params![account, new_key, name],
                    )?;
                }
            }
            tx.commit()?;
            Ok(())
        })?;
        Ok(new)
    }

    /// Stops offering one person in every account (they come back if the user writes to them
    /// again). For an address that does not exist.
    pub fn forget_contact(&self, email: &str) -> Result<()> {
        self.forget_contact_in(None, email)
    }

    /// Stops offering one person; with an account, only in that one (taking someone off the
    /// list while writing from one mailbox leaves the others' lists as they are).
    pub fn forget_contact_in(&self, account: Option<&str>, email: &str) -> Result<()> {
        let key = email.trim().to_ascii_lowercase();
        self.forget_recent_contacts_where(account, Some(email));
        self.with(|c| {
            c.execute(
                "UPDATE contacts SET hidden = 1
                 WHERE key = vidx('contact', ?1) AND (?2 IS NULL OR account = ?2)",
                params![key, account],
            )?;
            Ok(())
        })
    }

    /// Works the book out again from the mail in the store when the rules for what is learned
    /// are not the ones it was made with (older versions, or a database that never had them
    /// stamped). Everything learned before is thrown away first, so nothing an older version
    /// remembered survives an upgrade; only the people the user took off the list stay off.
    /// Does nothing when the book is current.
    pub(super) fn rebuild_contacts_if_stale(&self) -> Result<()> {
        let stamp: Option<String> = self.with(|c| {
            Ok(c.query_row(
                "SELECT value FROM meta WHERE key = 'contacts_rules'",
                [],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        if stamp.as_deref() == Some(RULES) {
            return Ok(());
        }
        self.rebuild_contacts()
    }

    /// Throws away what the book learned and works it out again from the mail now in the store.
    pub(super) fn rebuild_contacts(&self) -> Result<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            // Choices stay (hidden people), what was learned goes.
            tx.execute("DELETE FROM contacts WHERE hidden = 0", [])?;
            tx.execute(
                "UPDATE contacts SET sent = 0, received = 0, last_at = 0",
                [],
            )?;
            let mut seen: HashMap<(String, String, bool), ContactNote> = HashMap::new();
            {
                let mut st = tx.prepare(
                    "SELECT f.role, f.account, vopen_t('from_name', m.from_name), vopen_t('from_addr', m.from_addr),
                            vopen_t('to_text', m.to_text), vopen_t('cc_text', m.cc_text), m.date
                     FROM messages m JOIN folders f ON f.id = m.folder_id",
                )?;
                let mut rows = st.query([])?;
                while let Some(r) = rows.next()? {
                    let role = super::folders::role_from_str(&r.get::<_, String>(0)?);
                    let account: String = r.get(1)?;
                    let from_name: String = r.get(2)?;
                    let from_addr: String = r.get(3)?;
                    let to: String = r.get(4)?;
                    let cc: String = r.get(5)?;
                    let at: i64 = r.get(6)?;
                    for n in notes_from_message(role, &from_name, &from_addr, &to, &cc, at) {
                        let k = (account.clone(), n.email.to_ascii_lowercase(), n.sent);
                        match seen.get_mut(&k) {
                            Some(have) => {
                                have.times = have.times.saturating_add(1);
                                have.at = have.at.max(n.at);
                                if have.name.is_empty() {
                                    have.name = n.name;
                                }
                            }
                            None => {
                                seen.insert(k, n);
                            }
                        }
                    }
                }
            }
            for ((account, _, _), note) in seen {
                note_in(&tx, &account, std::slice::from_ref(&note), false)?;
            }
            // A hidden person that no mail mentions any more has nothing left to hide.
            tx.execute(
                "DELETE FROM contacts WHERE hidden = 1 AND sent = 0 AND received = 0",
                [],
            )?;
            let accounts: Vec<String> = {
                let mut st = tx.prepare("SELECT DISTINCT account FROM contacts")?;
                st.query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?
            };
            for account in accounts {
                tx.execute(
                    "DELETE FROM contacts WHERE hidden = 0 AND id IN (
                         SELECT id FROM contacts WHERE account = ?1 AND hidden = 0
                         ORDER BY sent * 3 + received DESC, last_at DESC LIMIT -1 OFFSET ?2)",
                    params![account, MAX_PER_ACCOUNT],
                )?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('contacts_rules', ?1)",
                [RULES],
            )?;
            tx.commit()?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sent_mail_adds_the_people_it_went_to_and_received_mail_the_sender() {
        let n = notes_from_message(
            FolderRole::Sent,
            "Me",
            "me@example.com",
            "Ann Lee <ann@example.org>, bob@example.org",
            "\"Kim, Pat\" <pat@example.org>",
            10,
        );
        let got: Vec<_> = n.iter().map(|x| x.email.as_str()).collect();
        assert_eq!(
            got,
            ["ann@example.org", "bob@example.org", "pat@example.org"]
        );
        assert!(n.iter().all(|x| x.sent));
        assert_eq!(n[2].name, "Kim, Pat");

        let n = notes_from_message(
            FolderRole::Inbox,
            "Ann Lee",
            "ann@example.org",
            "me@example.com",
            "",
            11,
        );
        assert_eq!(n.len(), 1);
        assert!(!n[0].sent);
        assert_eq!(n[0].name, "Ann Lee");
    }

    #[test]
    fn junk_trash_drafts_and_machines_add_nobody() {
        for role in [FolderRole::Junk, FolderRole::Trash, FolderRole::Drafts] {
            assert!(
                notes_from_message(role, "A", "a@example.org", "b@example.org", "", 1).is_empty()
            );
        }
        for machine in [
            "noreply@shop.example",
            "No-Reply@shop.example",
            "mailer-daemon@x.example",
            "notifications@x.example",
        ] {
            assert!(
                notes_from_message(FolderRole::Inbox, "Shop", machine, "me@example.com", "", 1)
                    .is_empty(),
                "{machine}"
            );
        }
        // Someone written to is kept even if the address looks automated: it was a choice.
        assert_eq!(
            notes_from_message(FolderRole::Sent, "", "", "noreply@x.example", "", 1).len(),
            1
        );
    }

    #[test]
    fn a_message_to_a_crowd_adds_only_the_first_few() {
        let crowd: Vec<String> = (0..60).map(|i| format!("p{i}@example.org")).collect();
        let n = notes_from_message(FolderRole::Sent, "", "", &crowd.join(", "), "", 1);
        assert_eq!(n.len(), MAX_PER_MESSAGE);
    }

    #[test]
    fn matching_prefers_the_start_then_a_word_then_any_part() {
        assert_eq!(match_rank("ann", "ann@x.org", "Ann Lee"), 0);
        assert_eq!(match_rank("lee", "ann@x.org", "Ann Lee"), 1);
        assert_eq!(match_rank("x.o", "ann@x.org", ""), 2);
        assert_eq!(match_rank("zz", "ann@x.org", "Ann Lee"), 3);
        // One typed letter matches only the start of something, never the middle.
        assert_eq!(match_rank("n", "ann@x.org", ""), 3);
    }

    #[test]
    fn automated_addresses_are_recognised_by_the_part_before_the_at_sign() {
        assert!(looks_automated("noreply@example.org"));
        assert!(!looks_automated("anna@noreply.example.org"));
        assert!(!looks_automated("hannah@example.org"));
    }
}
