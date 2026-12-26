// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Searching the local mail (FTS5), with a small, forgiving query language:
//!
//! `words` (all must match; the last one also matches as a prefix), `"exact phrase"`,
//! `from:` `to:` `subject:` (a word or a quoted phrase), `is:unread|read|starred|answered`,
//! `has:attachment`, `in:inbox|sent|drafts|archive|junk|trash`, `before:YYYY-MM-DD`,
//! `after:YYYY-MM-DD`. Anything else is plain text. There is no way to write
//! raw FTS5 syntax: every term is quoted before it reaches SQLite.

use rusqlite::types::Value;

use super::Store;
use super::messages::{MSG_COLS, MessageRow, msg_row};
use crate::Result;

const MAX_TERMS: usize = 20;
const MAX_QUERY_CHARS: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchSort {
    #[default]
    Newest,
    Relevance,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SearchScope {
    #[default]
    Everywhere,
    Account(String),
    Folder(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    Any,
    Subject,
    Sender,
    Recipients,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Term {
    column: Column,
    text: String,
    prefix: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SearchQuery {
    terms: Vec<Term>,
    unread: Option<bool>,
    starred: bool,
    answered: bool,
    attachment: bool,
    roles: Vec<&'static str>,
    before: Option<i64>,
    after: Option<i64>,
}

/// What of a search can be asked of a mail server.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RemoteSearch {
    /// IMAP search keys, ready to send: every word is quoted and plain ASCII.
    pub keys: Vec<String>,
    /// Words that cannot be asked of a server (accents, other alphabets): those are only
    /// looked for on this computer.
    pub skipped: usize,
}

/// A word that is safe to put between quotes in an IMAP search: printable ASCII, no quote or
/// backslash, not too long.
fn remote_safe(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 100
        && text
            .bytes()
            .all(|b| (0x20..0x7f).contains(&b) && b != b'"' && b != b'\\')
}

/// Whether a search key is one that [`SearchQuery::remote`] makes (checked again before one is
/// sent, so nothing else can reach the server).
pub fn remote_key_is_safe(key: &str) -> bool {
    if matches!(key, "UNSEEN" | "SEEN" | "FLAGGED" | "ANSWERED") {
        return true;
    }
    ["TEXT ", "SUBJECT ", "FROM ", "TO "].iter().any(|p| {
        key.strip_prefix(p).is_some_and(|rest| {
            rest.len() >= 3
                && rest.starts_with('"')
                && rest.ends_with('"')
                && remote_safe(&rest[1..rest.len() - 1])
        })
    })
}

/// A piece of text with the parts that matched marked.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Snippet {
    pub text: String,
    /// Byte ranges in `text`.
    pub highlights: Vec<std::ops::Range<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    /// The copy shown (see `places`).
    pub message: MessageRow,
    pub snippet: Snippet,
    /// The subject, and the sender as it is indexed (name and address), with the matching words
    /// marked. Empty when the search had no words.
    pub subject_marks: Snippet,
    pub sender_marks: Snippet,
    /// The role of the folder `message` is in (`inbox`, `archive`, ... or empty).
    pub role: String,
    /// The folders that hold this message, the shown one first. A message that sits in both the
    /// Inbox and All Mail is one result with two places.
    pub places: Vec<i64>,
}

impl SearchHit {
    /// A hit with nothing marked, in the folder the message row says.
    pub fn plain(message: MessageRow, snippet: Snippet, role: &str) -> Self {
        Self {
            places: vec![message.folder_id],
            message,
            snippet,
            subject_marks: Snippet::default(),
            sender_marks: Snippet::default(),
            role: role.to_owned(),
        }
    }
}

/// Marks the words in a text that is plain ASCII where they begin a word (what a mail server's
/// search finds), ignoring case, to the end of that word. For results the server found, which
/// have no marks of their own.
pub fn mark_ascii(text: &str, words: &[&str]) -> Snippet {
    let lower = text.to_ascii_lowercase();
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
    for w in words {
        let w = w.to_ascii_lowercase();
        if w.is_empty() || !w.is_ascii() {
            continue;
        }
        let mut from = 0;
        while let Some(found) = lower[from..].find(&w) {
            let start = from + found;
            let at_word_start = lower[..start]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric());
            from = start + w.len();
            if !at_word_start || !text.is_char_boundary(start) {
                continue;
            }
            let mut end = start + w.len();
            while let Some(c) = text[end..].chars().next().filter(|c| c.is_alphanumeric()) {
                end += c.len_utf8();
            }
            ranges.push(start..end);
        }
    }
    ranges.sort_by_key(|r| (r.start, r.end));
    let mut merged: Vec<std::ops::Range<usize>> = Vec::new();
    for r in ranges {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    Snippet {
        text: text.to_owned(),
        highlights: merged,
    }
}

/// Which copy of a message is shown when it sits in several folders: the Inbox first, then
/// the ordinary folders, the archive ("All Mail") after them, junk and trash last.
fn role_rank(role: &str) -> u8 {
    match role {
        "inbox" => 0,
        "sent" => 1,
        "drafts" => 2,
        "archive" | "all" | "flagged" | "important" => 4,
        "junk" => 5,
        "trash" => 6,
        _ => 3,
    }
}

/// One result for each message, even when it was found in several folders (Gmail keeps every
/// message in "All Mail" as well as under its label). Copies are told apart by account and
/// Message-ID; a message without an ID is never merged, nor are two messages of the same folder. The order of the results is kept (each
/// takes the place of its first copy).
pub fn merge_copies(hits: Vec<SearchHit>) -> Vec<SearchHit> {
    use std::collections::HashMap;
    let mut at: HashMap<(String, String), usize> = HashMap::new();
    let mut out: Vec<SearchHit> = Vec::with_capacity(hits.len());
    for h in hits {
        let key = h
            .message
            .message_id
            .as_deref()
            .filter(|m| !m.is_empty())
            .map(|m| (h.message.account.clone(), m.to_owned()));
        let Some(key) = key else {
            out.push(h);
            continue;
        };
        match at.get(&key) {
            None => {
                at.insert(key, out.len());
                out.push(h);
            }
            // Two messages of one folder are two messages, whatever their IDs say.
            Some(&i) if out[i].places.contains(&h.message.folder_id) => out.push(h),
            Some(&i) => {
                let first = &mut out[i];
                for p in &h.places {
                    if !first.places.contains(p) {
                        first.places.push(*p);
                    }
                }
                // The nicer folder is the one shown; what matched is kept from whichever copy
                // has marks.
                let better = role_rank(&h.role) < role_rank(&first.role);
                let places = std::mem::take(&mut first.places);
                if better {
                    let mut shown = h;
                    if shown.snippet.highlights.is_empty() {
                        shown.snippet = first.snippet.clone();
                    }
                    if shown.subject_marks.text.is_empty() {
                        shown.subject_marks = first.subject_marks.clone();
                        shown.sender_marks = first.sender_marks.clone();
                    }
                    *first = shown;
                } else {
                    if first.snippet.highlights.is_empty() {
                        first.snippet = h.snippet.clone();
                    }
                    if first.subject_marks.text.is_empty() {
                        first.subject_marks = h.subject_marks.clone();
                        first.sender_marks = h.sender_marks.clone();
                    }
                }
                first.places = places;
                // The shown folder leads.
                let shown_folder = first.message.folder_id;
                if let Some(pos) = first.places.iter().position(|p| *p == shown_folder) {
                    first.places.swap(0, pos);
                }
            }
        }
    }
    out
}

struct Token {
    key: Option<String>,
    text: String,
    quoted: bool,
}

fn tokenize(input: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut chars = input.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        if chars.peek().is_none() {
            break;
        }
        let mut key = String::new();
        let mut text = String::new();
        let mut quoted = false;
        let mut in_quote = false;
        let mut seen_colon = false;
        for c in chars.by_ref() {
            if c == '"' {
                in_quote = !in_quote;
                quoted = true;
                continue;
            }
            if !in_quote && c.is_whitespace() {
                break;
            }
            if !in_quote
                && !seen_colon
                && !quoted
                && c == ':'
                && !text.is_empty()
                && text.chars().all(|x| x.is_ascii_alphabetic())
            {
                seen_colon = true;
                key = std::mem::take(&mut text).to_ascii_lowercase();
                continue;
            }
            text.push(c);
        }
        out.push(Token {
            key: seen_colon.then_some(key),
            text,
            quoted,
        });
        if out.len() >= MAX_TERMS * 3 {
            break;
        }
    }
    out
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
                29
            } else {
                28
            }
        }
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `YYYY-MM-DD` → seconds since the epoch at 00:00 UTC.
fn parse_date(s: &str) -> Option<i64> {
    let mut it = s.trim().split(['-', '/']);
    let (y, m, d) = (it.next()?, it.next()?, it.next()?);
    if it.next().is_some()
        || y.len() != 4
        || m.is_empty()
        || m.len() > 2
        || d.is_empty()
        || d.len() > 2
    {
        return None;
    }
    let (y, m, d): (i64, i64, i64) = (y.parse().ok()?, m.parse().ok()?, d.parse().ok()?);
    if !(1970..=9999).contains(&y) || !(1..=12).contains(&m) || d < 1 || d > days_in_month(y, m) {
        return None;
    }
    Some(days_from_civil(y, m, d) * 86_400)
}

fn role_name(s: &str) -> Option<&'static str> {
    Some(match s.to_ascii_lowercase().as_str() {
        "inbox" => "inbox",
        "sent" => "sent",
        "drafts" | "draft" => "drafts",
        "archive" => "archive",
        "junk" | "spam" => "junk",
        "trash" | "bin" | "deleted" => "trash",
        _ => return None,
    })
}

/// True if the text contains something the index would keep.
fn has_word_chars(s: &str) -> bool {
    s.chars().any(char::is_alphanumeric)
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// Chinese and Japanese text has no spaces between words, so the index would take a whole
/// sentence as one word and a search for a word inside it would find nothing. Every character
/// of those scripts is therefore set off from its neighbours by an invisible separator (a
/// zero-width space, which the index treats as a gap), both in what is indexed and in what is
/// searched for; a searched word then matches as a run of neighbouring characters. Korean
/// is written with spaces and is left as it is.
pub(crate) const GAP: char = '\u{200B}';

fn is_unspaced_script(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF   // hiragana, katakana
        | 0x31F0..=0x31FF // small katakana
        | 0x3400..=0x4DBF // Han, extension A
        | 0x4E00..=0x9FFF // Han
        | 0xF900..=0xFAFF // Han compatibility
        | 0xFF66..=0xFF9F // half-width katakana
        | 0x20000..=0x2FA1F // Han, extensions B to F and compatibility
    )
}

/// `text` with [`GAP`] put next to every character of an unspaced script that touches a
/// letter or digit. Text without such characters comes back unchanged.
pub(crate) fn spread(text: &str) -> String {
    if !text.chars().any(is_unspaced_script) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() * 2);
    let mut prev: Option<char> = None;
    for c in text.chars() {
        if let Some(p) = prev
            && p != GAP
            && c != GAP
            && p.is_alphanumeric()
            && c.is_alphanumeric()
            && (is_unspaced_script(p) || is_unspaced_script(c))
        {
            out.push(GAP);
        }
        out.push(c);
        prev = Some(c);
    }
    out
}

impl SearchQuery {
    /// Only starred mail.
    #[must_use]
    pub fn only_starred(mut self) -> Self {
        self.starred = true;
        self
    }

    /// Parses what the person typed. Never fails: what is not understood is
    /// searched as plain text.
    pub fn parse(input: &str) -> Self {
        // Control characters (a NUL makes SQLite's text-search parser fail) act as spaces.
        let input: String = input
            .chars()
            .take(MAX_QUERY_CHARS)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let mut q = Self::default();
        let mut last_plain_is_open = false;
        for t in tokenize(&input) {
            let as_text = || (t.text.clone(), t.quoted);
            let handled = match (t.key.as_deref(), t.text.to_ascii_lowercase().as_str()) {
                (Some("is"), "unread") => {
                    q.unread = Some(true);
                    true
                }
                (Some("is"), "read") => {
                    q.unread = Some(false);
                    true
                }
                (Some("is"), "starred" | "flagged") => {
                    q.starred = true;
                    true
                }
                (Some("is"), "answered" | "replied") => {
                    q.answered = true;
                    true
                }
                (Some("has"), "attachment" | "attachments") => {
                    q.attachment = true;
                    true
                }
                (Some("in"), v) => match role_name(v) {
                    Some(r) => {
                        if !q.roles.contains(&r) {
                            q.roles.push(r);
                        }
                        true
                    }
                    None => false,
                },
                (Some(k @ ("before" | "after")), _) => match parse_date(&t.text) {
                    Some(ts) => {
                        if k == "before" {
                            q.before = Some(ts)
                        } else {
                            q.after = Some(ts)
                        }
                        true
                    }
                    None => false,
                },
                _ => false,
            };
            if handled {
                continue;
            }
            let column = match t.key.as_deref() {
                Some("from") => Some(Column::Sender),
                Some("to") => Some(Column::Recipients),
                Some("subject") => Some(Column::Subject),
                _ => None,
            };
            let (text, quoted) = match column {
                Some(_) => as_text(),
                None => match &t.key {
                    // An unrecognised "key:value" is just text ("re:", "http://...").
                    Some(k) => (format!("{k} {}", t.text), t.quoted),
                    None => as_text(),
                },
            };
            if !has_word_chars(&text) || q.terms.len() >= MAX_TERMS {
                continue;
            }
            q.terms.push(Term {
                column: column.unwrap_or(Column::Any),
                text,
                prefix: !quoted,
            });
            last_plain_is_open = !quoted;
        }
        // Only the final term is matched as a prefix (the person may still be typing it).
        let n = q.terms.len();
        for (i, t) in q.terms.iter_mut().enumerate() {
            t.prefix = t.prefix && i + 1 == n && last_plain_is_open;
        }
        q
    }

    /// The part of this search a mail server can do (words, unread, starred, answered).
    pub fn remote(&self) -> RemoteSearch {
        let mut out = RemoteSearch::default();
        for t in &self.terms {
            if !remote_safe(&t.text) {
                out.skipped += 1;
                continue;
            }
            let key = match t.column {
                Column::Any => "TEXT",
                Column::Subject => "SUBJECT",
                Column::Sender => "FROM",
                Column::Recipients => "TO",
            };
            out.keys.push(format!("{key} \"{}\"", t.text));
        }
        // Filters alone ("is:unread") are answered from what is stored; a server is only asked
        // when there are words to look for.
        if out.keys.is_empty() {
            return out;
        }
        match self.unread {
            Some(true) => out.keys.push("UNSEEN".to_owned()),
            Some(false) => out.keys.push("SEEN".to_owned()),
            None => {}
        }
        if self.starred {
            out.keys.push("FLAGGED".to_owned());
        }
        if self.answered {
            out.keys.push("ANSWERED".to_owned());
        }
        out
    }

    /// Whether a folder of this kind is searched: the ones named with `in:`, otherwise every
    /// folder except Trash and Junk (as the local search does).
    pub fn wants_folder(&self, role: crate::imap::FolderRole) -> bool {
        let name = super::folders::role_name(role);
        if self.roles.is_empty() {
            name != "trash" && name != "junk"
        } else {
            self.roles.contains(&name)
        }
    }

    /// The filters a server is not asked about (dates, attachments), for checking messages that
    /// came back from one.
    pub fn accepts_row(&self, m: &MessageRow) -> bool {
        self.before.is_none_or(|b| m.date < b)
            && self.after.is_none_or(|a| m.date >= a)
            && (!self.attachment || m.maybe_attachments)
    }

    /// The words searched for (not the filters), as typed.
    pub fn words(&self) -> Vec<&str> {
        self.terms.iter().map(|t| t.text.as_str()).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
            && self.unread.is_none()
            && !self.starred
            && !self.answered
            && !self.attachment
            && self.roles.is_empty()
            && self.before.is_none()
            && self.after.is_none()
    }

    /// The FTS5 expression, or `None` if only filters were given.
    fn match_expression(&self) -> Option<String> {
        if self.terms.is_empty() {
            return None;
        }
        let parts: Vec<String> = self
            .terms
            .iter()
            .map(|t| {
                let col = match t.column {
                    Column::Any => "",
                    Column::Subject => "subject : ",
                    Column::Sender => "sender : ",
                    Column::Recipients => "recipients : ",
                };
                format!(
                    "{col}{}{}",
                    quote(&spread(&t.text)),
                    if t.prefix { "*" } else { "" }
                )
            })
            .collect();
        Some(parts.join(" "))
    }
}

fn parse_snippet(s: &str) -> Snippet {
    let mut out = Snippet::default();
    let mut start: Option<usize> = None;
    for c in s.chars() {
        match c {
            '\u{1}' => start = Some(out.text.len()),
            '\u{2}' => {
                if let Some(st) = start.take()
                    && out.text.len() > st
                {
                    out.highlights.push(st..out.text.len());
                }
            }
            GAP => {}
            c => out.text.push(c),
        }
    }
    out
}

impl Store {
    /// Runs a search. Junk and trash are left out unless asked for (`in:`) or
    /// unless the scope is one specific folder.
    pub fn search(
        &self,
        query: &SearchQuery,
        scope: &SearchScope,
        sort: SearchSort,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let limit = i64::try_from(limit.clamp(1, 500)).unwrap_or(500);
        let mut where_parts: Vec<String> = Vec::new();
        let mut args: Vec<Value> = Vec::new();
        let mut push = |sql: &str, v: Option<Value>| {
            where_parts.push(sql.to_owned());
            if let Some(v) = v {
                args.push(v);
            }
        };
        push("(m.flags & 8) = 0", None); // messages marked for deletion are hidden
        let fts = query.match_expression();
        if let Some(e) = &fts {
            push("search MATCH ?", Some(Value::Text(e.clone())));
        }
        match scope {
            SearchScope::Everywhere => {}
            SearchScope::Account(a) => push("f.account = ?", Some(Value::Text(a.clone()))),
            SearchScope::Folder(id) => push("m.folder_id = ?", Some(Value::Integer(*id))),
        }
        match query.unread {
            Some(true) => push("(m.flags & 1) = 0", None),
            Some(false) => push("(m.flags & 1) <> 0", None),
            None => {}
        }
        if query.starred {
            push("(m.flags & 4) <> 0", None);
        }
        if query.answered {
            push("(m.flags & 2) <> 0", None);
        }
        if query.attachment {
            push("m.maybe_attachments <> 0", None);
        }
        if let Some(b) = query.before {
            push("m.date < ?", Some(Value::Integer(b)));
        }
        if let Some(a) = query.after {
            push("m.date >= ?", Some(Value::Integer(a)));
        }
        if !query.roles.is_empty() {
            let marks = vec!["?"; query.roles.len()].join(",");
            where_parts.push(format!("f.role IN ({marks})"));
            args.extend(query.roles.iter().map(|r| Value::Text((*r).to_owned())));
        } else if !matches!(scope, SearchScope::Folder(_)) {
            where_parts.push("f.role NOT IN ('trash','junk')".to_owned());
        }
        let order = match (sort, fts.is_some()) {
            (SearchSort::Relevance, true) => "ORDER BY rank, m.date DESC, m.id DESC",
            _ => "ORDER BY m.date DESC, m.id DESC",
        };
        let (from, snippet_col) = if fts.is_some() {
            (
                "search JOIN messages m ON m.id = search.rowid JOIN folders f ON f.id = m.folder_id",
                "snippet(search, 3, char(1), char(2), '…', 12), f.role,
                 highlight(search, 0, char(1), char(2)), highlight(search, 1, char(1), char(2))",
            )
        } else {
            (
                "messages m JOIN folders f ON f.id = m.folder_id",
                "'', f.role, '', ''",
            )
        };
        // Copies of one message in several folders become one result, so more rows are read
        // than are wanted.
        let read = (limit * 3).min(1500);
        let sql = if fts.is_some() {
            // Two steps: the inner query picks the wanted rows by date or rank only, and the
            // snippets (the expensive part) are cut for just those rows. With one step, a
            // common word made the program cut a snippet for every message that has it.
            // The words are the first value; the outer query needs them once more.
            if let Some(words) = args.first().cloned() {
                args.insert(0, words);
            }
            format!(
                "SELECT {MSG_COLS}, {snippet_col} FROM {from}
                 WHERE search MATCH ? AND m.id IN (SELECT m.id FROM {from} WHERE {} {order} LIMIT {read}) {order}",
                where_parts.join(" AND ")
            )
        } else {
            format!(
                "SELECT {MSG_COLS}, {snippet_col} FROM {from} WHERE {} {order} LIMIT {read}",
                where_parts.join(" AND ")
            )
        };
        self.with(|c| {
            let mut st = c.prepare(&sql)?;
            let rows = st.query_map(rusqlite::params_from_iter(args.iter()), |r| {
                Ok((
                    msg_row(r)?,
                    r.get::<_, String>(16)?,
                    r.get::<_, Option<String>>(17)?.unwrap_or_default(),
                    r.get::<_, String>(18)?,
                    r.get::<_, String>(19)?,
                ))
            })?;
            let mut out = Vec::new();
            for row in rows {
                let (message, snip, role, subject, sender) = row?;
                let mut snippet = parse_snippet(&snip);
                if snippet.text.trim().is_empty() {
                    snippet = Snippet {
                        text: message.preview.clone(),
                        highlights: Vec::new(),
                    };
                }
                let mut hit = SearchHit::plain(message, snippet, &role);
                hit.subject_marks = parse_snippet(&subject);
                hit.sender_marks = parse_snippet(&sender);
                out.push(hit);
            }
            let mut out = merge_copies(out);
            out.truncate(usize::try_from(limit).unwrap_or(500));
            Ok(out)
        })
    }
}

#[cfg(test)]
pub(super) fn test_parse_date(s: &str) -> Option<i64> {
    parse_date(s)
}

#[cfg(test)]
pub(super) fn test_expression(q: &SearchQuery) -> Option<String> {
    q.match_expression()
}

#[cfg(test)]
mod remote_tests {
    use super::*;
    use crate::imap::FolderRole;

    #[test]
    fn only_safe_words_and_flags_are_asked_of_a_server() {
        let q = SearchQuery::parse("invoice from:anna subject:\"Q3 plan\" is:unread is:starred");
        let r = q.remote();
        assert_eq!(
            r.keys,
            [
                "TEXT \"invoice\"",
                "FROM \"anna\"",
                "SUBJECT \"Q3 plan\"",
                "UNSEEN",
                "FLAGGED"
            ]
        );
        assert_eq!(r.skipped, 0);
        for k in &r.keys {
            assert!(remote_key_is_safe(k), "{k}");
        }
        // Accents and other alphabets stay on this computer.
        let r = SearchQuery::parse("café report").remote();
        assert_eq!(r.keys, ["TEXT \"report\""]);
        assert_eq!(r.skipped, 1);
        assert!(SearchQuery::parse("日本語").remote().keys.is_empty());
        // Only filters: nothing to ask.
        assert!(
            SearchQuery::parse("is:unread in:inbox")
                .remote()
                .keys
                .is_empty()
        );
        // Nothing else can be sent.
        for bad in [
            "TEXT \"x\" OR ALL",
            "TEXT \"a\\\"b\"",
            "TEXT \"\"",
            "DELETE",
            "TEXT x",
            "TEXT \"a\r\nb\"",
        ] {
            assert!(!remote_key_is_safe(bad), "{bad:?}");
        }
    }

    #[test]
    fn folders_follow_the_same_rules_as_the_local_search() {
        let q = SearchQuery::parse("x");
        assert!(q.wants_folder(FolderRole::Inbox) && q.wants_folder(FolderRole::All));
        assert!(!q.wants_folder(FolderRole::Trash) && !q.wants_folder(FolderRole::Junk));
        let q = SearchQuery::parse("x in:trash");
        assert!(q.wants_folder(FolderRole::Trash) && !q.wants_folder(FolderRole::Inbox));
    }
}
