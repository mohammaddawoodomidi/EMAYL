//! Storage for the opt-in open tracking (see `crate::tracking`): the person's relay and the
//! messages being followed.
//!
//! The relay's address and secret are sealed like mail content. A followed message is found
//! again through the keyed lookup value of its Message-ID, so no readable id is kept.

use rusqlite::{OptionalExtension, params};
use zeroize::Zeroizing;

use super::Store;
use crate::tracking::{FOLLOW_SECS, Opened, Relay};
use crate::{Error, Result};

pub(super) const TRACKING_TABLES: &str = "
CREATE TABLE IF NOT EXISTS tracking_relay (
    id     INTEGER PRIMARY KEY CHECK (id = 1),
    base   BLOB NOT NULL,                -- sealed
    secret BLOB NOT NULL                 -- sealed
);
CREATE TABLE IF NOT EXISTS tracked (
    token      TEXT PRIMARY KEY,
    account    TEXT NOT NULL,
    msg_key    TEXT NOT NULL,            -- lookup value of the Message-ID (vault index)
    created    INTEGER NOT NULL,
    first_open INTEGER NOT NULL DEFAULT 0,
    last_open  INTEGER NOT NULL DEFAULT 0,
    opens      INTEGER NOT NULL DEFAULT 0,
    automatic  INTEGER NOT NULL DEFAULT 0,
    told       INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS tracked_by_message ON tracked (account, msg_key);
";

/// Followed messages are forgotten after this long.
const KEEP_SECS: i64 = 90 * 24 * 3600;

/// What is known about one followed message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Followed {
    pub created: i64,
    pub first_open: i64,
    pub last_open: i64,
    pub opens: u32,
    /// True when every fetch so far looked automatic.
    pub automatic: bool,
}

impl Store {
    /// The person's relay, when one is set up (needs the vault unlocked).
    pub fn tracking_relay(&self) -> Result<Option<Relay>> {
        let row: Option<(String, String)> = self.with(|c| {
            Ok(c.query_row(
                "SELECT vopen_t('track_base', base), vopen_t('track_secret', secret)
                 FROM tracking_relay WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        })?;
        let Some((base, secret)) = row else {
            return Ok(None);
        };
        let secret = Zeroizing::new(secret);
        Ok(crate::tracking::parse_secret(&secret).and_then(|s| Relay::new(&base, s)))
    }

    /// The relay's secret, for showing to the person once and for keeping it when only the
    /// address changes.
    pub fn tracking_secret(&self) -> Result<Option<Zeroizing<[u8; 32]>>> {
        let text: Option<String> = self.with(|c| {
            Ok(c.query_row(
                "SELECT vopen_t('track_secret', secret) FROM tracking_relay WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        Ok(text.and_then(|t| crate::tracking::parse_secret(&Zeroizing::new(t))))
    }

    /// Saves (or replaces) the relay.
    pub fn set_tracking_relay(&self, base: &str, secret: &[u8; 32]) -> Result<()> {
        let base = crate::tracking::parse_base(base)
            .ok_or_else(|| Error::Database("the relay address is not usable".into()))?;
        let secret = Zeroizing::new(crate::tracking::secret_text(secret));
        self.with(|c| {
            c.execute(
                "INSERT OR REPLACE INTO tracking_relay (id, base, secret)
                 VALUES (1, vseal('track_base', ?1), vseal('track_secret', ?2))",
                params![base, &*secret],
            )?;
            Ok(())
        })
    }

    /// Forgets the relay and everything followed through it.
    pub fn clear_tracking(&self) -> Result<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM tracking_relay", [])?;
            tx.execute("DELETE FROM tracked", [])?;
            tx.commit()?;
            c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
            Ok(())
        })
    }

    /// Starts following a sent message.
    pub fn follow_message(
        &self,
        account: &str,
        message_id: &str,
        token: &str,
        now: i64,
    ) -> Result<()> {
        if message_id.is_empty()
            || message_id.len() > 255
            || token.len() != crate::tracking::TOKEN_CHARS
        {
            return Ok(());
        }
        self.with(|c| {
            c.execute(
                "INSERT OR IGNORE INTO tracked (token, account, msg_key, created)
                 VALUES (?1, ?2, vidx('message_id', ?3), ?4)",
                params![token, account, message_id, now],
            )?;
            Ok(())
        })
    }

    /// What is known about a message, when it is being followed.
    pub fn followed(&self, account: &str, message_id: &str) -> Result<Option<Followed>> {
        if message_id.is_empty() || message_id.len() > 255 {
            return Ok(None);
        }
        self.with(|c| {
            Ok(c.query_row(
                "SELECT created, first_open, last_open, opens, automatic FROM tracked
                 WHERE account = ?1 AND msg_key = vidx('message_id', ?2)",
                params![account, message_id],
                |r| {
                    Ok(Followed {
                        created: r.get(0)?,
                        first_open: r.get(1)?,
                        last_open: r.get(2)?,
                        opens: r.get::<_, i64>(3)?.clamp(0, i64::from(u32::MAX)) as u32,
                        automatic: r.get::<_, i64>(4)? != 0,
                    })
                },
            )
            .optional()?)
        })
    }

    /// The same, found through the store's own lookup value of the message (`MessageRow::message_id`).
    pub fn followed_by_key(&self, account: &str, msg_key: &str) -> Result<Option<Followed>> {
        if msg_key.is_empty() || msg_key.len() > 255 {
            return Ok(None);
        }
        self.with(|c| {
            Ok(c.query_row(
                "SELECT created, first_open, last_open, opens, automatic FROM tracked
                 WHERE account = ?1 AND msg_key = ?2",
                params![account, msg_key],
                |r| {
                    Ok(Followed {
                        created: r.get(0)?,
                        first_open: r.get(1)?,
                        last_open: r.get(2)?,
                        opens: r.get::<_, i64>(3)?.clamp(0, i64::from(u32::MAX)) as u32,
                        automatic: r.get::<_, i64>(4)? != 0,
                    })
                },
            )
            .optional()?)
        })
    }

    /// The tokens still worth asking the relay about, newest first.
    pub fn tokens_to_follow(&self, now: i64) -> Result<Vec<String>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT token FROM tracked WHERE created >= ?1 ORDER BY created DESC LIMIT 200",
            )?;
            Ok(st
                .query_map(params![now - FOLLOW_SECS], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Records what the relay said. Returns how many messages have new opens that are worth
    /// telling the person about (automatic-looking ones are shown on the message but never
    /// announced). Very old entries are forgotten.
    pub fn record_opens(&self, opened: &[Opened], now: i64) -> Result<u32> {
        self.with(|c| {
            let tx = c.transaction()?;
            let mut news = 0;
            for o in opened {
                let before: Option<(i64, i64)> = tx
                    .query_row(
                        "SELECT opens, told FROM tracked WHERE token = ?1",
                        params![o.token],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((_, told)) = before else { continue };
                let count = i64::from(o.count);
                tx.execute(
                    "UPDATE tracked SET first_open = ?2, last_open = ?3, opens = MAX(opens, ?4),
                        automatic = ?5 WHERE token = ?1",
                    params![o.token, o.first, o.last, count, i64::from(o.automatic)],
                )?;
                if !o.automatic && count > told {
                    tx.execute(
                        "UPDATE tracked SET told = ?2 WHERE token = ?1",
                        params![o.token, count],
                    )?;
                    news += 1;
                }
            }
            tx.execute(
                "DELETE FROM tracked WHERE created < ?1",
                params![now - KEEP_SECS],
            )?;
            tx.commit()?;
            Ok(news)
        })
    }

    /// Part of removing an account.
    pub(super) fn forget_tracked_of(tx: &rusqlite::Transaction<'_>, account: &str) -> Result<()> {
        tx.execute("DELETE FROM tracked WHERE account = ?1", params![account])?;
        Ok(())
    }
}
