//! Remembers which read-receipt requests have been answered (or declined), so that the question is
//! asked once per message and never again.

use rusqlite::{OptionalExtension, params};

use super::Store;
use crate::Result;

/// Answered requests are forgotten after this many seconds (a message is not opened again for
/// a receipt that long afterwards in practice, and the table stays small).
const KEEP_SECS: i64 = 400 * 24 * 3600;

fn key(account: &str, message_id: &str) -> Option<String> {
    (!message_id.is_empty() && message_id.len() <= 255 && account.len() <= 64)
        .then(|| format!("receipt:{account}:{message_id}"))
}

impl Store {
    /// True when this message's receipt request was already answered or declined.
    pub fn receipt_answered(&self, account: &str, message_id: &str) -> Result<bool> {
        let Some(k) = key(account, message_id) else {
            return Ok(true);
        };
        self.with(|c| {
            Ok(
                c.query_row("SELECT 1 FROM meta WHERE key = ?1", params![k], |_| Ok(()))
                    .optional()?
                    .is_some(),
            )
        })
    }

    /// Remembers the answer (`now` in seconds) and forgets very old ones.
    pub fn mark_receipt_answered(&self, account: &str, message_id: &str, now: i64) -> Result<()> {
        let Some(k) = key(account, message_id) else {
            return Ok(());
        };
        self.with(|c| {
            c.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
                params![k, now.to_string()],
            )?;
            c.execute(
                "DELETE FROM meta WHERE key LIKE 'receipt:%' AND CAST(value AS INTEGER) < ?1",
                params![now - KEEP_SECS],
            )?;
            Ok(())
        })
    }
}
