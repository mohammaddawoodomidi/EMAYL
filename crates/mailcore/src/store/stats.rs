// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Figures about the mail kept on this computer, for the Statistics page.
//!
//! Everything here is counted from what is stored locally, so it covers the mail that has been
//! downloaded, not necessarily everything on the servers. A message that several folders or
//! labels show (Gmail's "All Mail", for example) is counted once per account, by its Message-ID.
//! Mail the server marked as deleted, and the Trash, are never part of the main figures.

use std::collections::HashMap;

use rusqlite::params;

use super::Store;
use crate::Result;

/// How many days the activity chart covers.
pub const ACTIVITY_DAYS: usize = 30;
/// How many correspondents are listed.
pub const TOP_SENDERS: usize = 5;

/// One message per row with the facts the figures need. `k` is the key that makes copies of
/// one message equal.
const FACTS: &str = "WITH m AS (
    SELECT f.account AS account, f.role AS role,
           CASE WHEN m.message_id IS NULL OR m.message_id = ''
                THEN 'row:' || m.id ELSE m.message_id END AS k,
           m.flags AS flags, m.date AS date, m.maybe_attachments AS att,
           lower(vopen_t('from_addr', m.from_addr)) AS addr,
           vopen_t('from_name', m.from_name) AS name
    FROM messages m JOIN folders f ON f.id = m.folder_id
    WHERE (m.flags & 8) = 0
), sent AS (SELECT DISTINCT account, k FROM m WHERE role = 'sent')";

/// What is kept for one account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountStats {
    pub account: String,
    /// Different messages, without Trash, Spam and drafts (sent mail included).
    pub messages: u64,
    /// Of those, the ones not read yet (sent mail is never counted as unread).
    pub unread: u64,
    pub starred: u64,
    /// Messages that probably carry an attachment (judged from the headers).
    pub with_attachments: u64,
    /// Messages you sent (found in a Sent folder).
    pub sent: u64,
    /// Messages in the spam folder.
    pub spam: u64,
    /// Messages in the Trash.
    pub trash: u64,
    /// Date of the oldest and newest message, if there is any.
    pub oldest: Option<i64>,
    pub newest: Option<i64>,
}

/// One correspondent and how many messages they sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sender {
    pub name: String,
    pub address: String,
    pub messages: u64,
}

/// Everything for the Statistics page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    /// Accounts with at least one stored message of any kind, in the order asked for.
    pub accounts: Vec<AccountStats>,
    /// Messages received per day, today last ([`ACTIVITY_DAYS`] entries).
    pub received_per_day: Vec<u32>,
    /// Messages sent per day, today last.
    pub sent_per_day: Vec<u32>,
    /// Who wrote most (not you), most first.
    pub top_senders: Vec<Sender>,
}

impl Stats {
    /// The sums over all accounts.
    pub fn totals(&self) -> AccountStats {
        let mut t = AccountStats::default();
        for a in &self.accounts {
            t.messages += a.messages;
            t.unread += a.unread;
            t.starred += a.starred;
            t.with_attachments += a.with_attachments;
            t.sent += a.sent;
            t.spam += a.spam;
            t.trash += a.trash;
            t.oldest = [t.oldest, a.oldest].into_iter().flatten().min();
            t.newest = [t.newest, a.newest].into_iter().flatten().max();
        }
        t
    }
}

impl Store {
    /// Figures over the given accounts. `now` is the current time in seconds, `tz_offset_secs`
    /// the person's offset from UTC (so that "today" ends at their midnight), and `own` the
    /// addresses of the accounts (they are not listed among who wrote to you).
    pub fn statistics(
        &self,
        accounts: &[String],
        own: &[String],
        now: i64,
        tz_offset_secs: i64,
    ) -> Result<Stats> {
        self.with(|c| {
            let mut by: HashMap<String, AccountStats> = accounts
                .iter()
                .map(|a| {
                    (
                        a.clone(),
                        AccountStats {
                            account: a.clone(),
                            ..AccountStats::default()
                        },
                    )
                })
                .collect();

            // (query tail, which field of AccountStats it fills)
            let counted = "role NOT IN ('trash', 'junk', 'drafts')";
            type Fill = fn(&mut AccountStats, u64);
            let simple: [(String, Fill); 7] = [
                (
                    format!("SELECT account, COUNT(DISTINCT k) FROM m WHERE {counted} GROUP BY account"),
                    |a, n| a.messages = n,
                ),
                (
                    format!("SELECT account, COUNT(DISTINCT k) FROM m WHERE {counted} AND role <> 'sent' AND (flags & 1) = 0 GROUP BY account"),
                    |a, n| a.unread = n,
                ),
                (
                    format!("SELECT account, COUNT(DISTINCT k) FROM m WHERE {counted} AND (flags & 4) <> 0 GROUP BY account"),
                    |a, n| a.starred = n,
                ),
                (
                    format!("SELECT account, COUNT(DISTINCT k) FROM m WHERE {counted} AND att = 1 GROUP BY account"),
                    |a, n| a.with_attachments = n,
                ),
                (
                    "SELECT account, COUNT(*) FROM sent GROUP BY account".to_owned(),
                    |a, n| a.sent = n,
                ),
                (
                    "SELECT account, COUNT(DISTINCT k) FROM m WHERE role = 'junk' GROUP BY account".to_owned(),
                    |a, n| a.spam = n,
                ),
                (
                    "SELECT account, COUNT(DISTINCT k) FROM m WHERE role = 'trash' GROUP BY account".to_owned(),
                    |a, n| a.trash = n,
                ),
            ];
            for (tail, fill) in &simple {
                let mut st = c.prepare(&format!("{FACTS} {tail}"))?;
                let rows = st.query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                })?;
                for row in rows {
                    let (account, n) = row?;
                    if let Some(a) = by.get_mut(&account) {
                        fill(a, u64::try_from(n).unwrap_or(0));
                    }
                }
            }
            {
                let mut st = c.prepare(&format!(
                    "{FACTS} SELECT account, MIN(date), MAX(date) FROM m
                     WHERE {counted} AND date > 0 GROUP BY account"
                ))?;
                let rows = st.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<i64>>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                    ))
                })?;
                for row in rows {
                    let (account, lo, hi) = row?;
                    if let Some(a) = by.get_mut(&account) {
                        a.oldest = lo;
                        a.newest = hi;
                    }
                }
            }

            // Activity: how many days ago was each message (0 = today).
            let today = (now + tz_offset_secs).div_euclid(86_400);
            let days = i64::try_from(ACTIVITY_DAYS).unwrap_or(30);
            let bucket = |c: &rusqlite::Connection, sql: String| -> Result<Vec<u32>> {
                let mut out = vec![0u32; ACTIVITY_DAYS];
                let mut st = c.prepare(&sql)?;
                let rows = st.query_map(params![today, tz_offset_secs, days], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
                })?;
                for row in rows {
                    let (ago, n) = row?;
                    if let Ok(i) = usize::try_from(days - 1 - ago)
                        && i < ACTIVITY_DAYS
                    {
                        out[i] = u32::try_from(n).unwrap_or(u32::MAX);
                    }
                }
                Ok(out)
            };
            let received_per_day = bucket(
                c,
                format!(
                    "{FACTS}, one AS (
                        SELECT account, k, MIN(date) AS date FROM m
                        WHERE {counted} AND role <> 'sent'
                          AND NOT EXISTS (SELECT 1 FROM sent s WHERE s.account = m.account AND s.k = m.k)
                        GROUP BY account, k)
                     SELECT (?1 - (date + ?2) / 86400) AS ago, COUNT(*) FROM one
                     WHERE date > 0 AND ago >= 0 AND ago < ?3 GROUP BY ago"
                ),
            )?;
            let sent_per_day = bucket(
                c,
                format!(
                    "{FACTS}, one AS (
                        SELECT account, k, MIN(date) AS date FROM m WHERE role = 'sent'
                        GROUP BY account, k)
                     SELECT (?1 - (date + ?2) / 86400) AS ago, COUNT(*) FROM one
                     WHERE date > 0 AND ago >= 0 AND ago < ?3 GROUP BY ago"
                ),
            )?;

            // Who wrote most.
            let mut senders: Vec<Sender> = Vec::new();
            {
                let mut st = c.prepare(&format!(
                    "{FACTS}, one AS (
                        SELECT account, k, addr, MAX(name) AS name FROM m
                        WHERE {counted} AND role <> 'sent' AND addr <> ''
                          AND NOT EXISTS (SELECT 1 FROM sent s WHERE s.account = m.account AND s.k = m.k)
                        GROUP BY account, k)
                     SELECT addr, MAX(name), COUNT(*) AS n FROM one
                     GROUP BY addr ORDER BY n DESC, addr LIMIT 40"
                ))?;
                let rows = st.query_map([], |r| {
                    Ok(Sender {
                        address: r.get(0)?,
                        name: r.get(1)?,
                        messages: u64::try_from(r.get::<_, i64>(2)?).unwrap_or(0),
                    })
                })?;
                let own: Vec<String> = own.iter().map(|a| a.to_lowercase()).collect();
                for s in rows {
                    let s = s?;
                    if !own.contains(&s.address) {
                        senders.push(s);
                    }
                }
            }
            senders.truncate(TOP_SENDERS);

            let list: Vec<AccountStats> = accounts
                .iter()
                .filter_map(|a| by.remove(a))
                .filter(|a| a.messages + a.spam + a.trash > 0)
                .collect();
            Ok(Stats {
                accounts: list,
                received_per_day,
                sent_per_day,
                top_senders: senders,
            })
        })
    }
}
