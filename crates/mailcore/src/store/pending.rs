// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Actions the person took that still have to reach the server (RFC 4549 style
//! "disconnected operations"). The local copy is changed at once so the
//! interface feels instant; the server catches up when it can.

use rusqlite::{OptionalExtension, params};

use super::Store;
use super::messages::{
    FLAG_ANSWERED, FLAG_DELETED, FLAG_DRAFT, FLAG_FLAGGED, FLAG_SEEN, delete_rows, now_secs,
};
use crate::{Error, Result};

/// A message that is being moved is shown in its new folder at once, under a number that cannot
/// be a real UID (real ones are far lower). The folder's next sync swaps it for the real message.
pub const PLACEHOLDER_BASE: u32 = 0xF000_0000;

/// True for the stand-in number of a message that is still being moved.
pub fn is_placeholder(uid: u32) -> bool {
    uid >= PLACEHOLDER_BASE
}

/// The stand-in number for the move with this id.
fn placeholder_for(op_id: i64) -> u32 {
    PLACEHOLDER_BASE + u32::try_from(op_id & 0x0FFF_FFFF).unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpKind {
    /// Set a flag on the server.
    AddFlag,
    /// Clear a flag on the server.
    RemoveFlag,
    /// Move to another folder (`arg` is its raw name).
    Move,
    /// Delete for good.
    Expunge,
}

impl OpKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::AddFlag => "flag+",
            Self::RemoveFlag => "flag-",
            Self::Move => "move",
            Self::Expunge => "expunge",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "flag+" => Self::AddFlag,
            "flag-" => Self::RemoveFlag,
            "move" => Self::Move,
            "expunge" => Self::Expunge,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingOp {
    pub id: i64,
    pub folder_id: i64,
    pub uid: u32,
    pub kind: OpKind,
    /// Flag name (`\Seen`) or destination folder name.
    pub arg: String,
    pub attempts: u32,
    pub last_error: Option<String>,
}

fn system_flag_bit(flag: &str) -> Option<u32> {
    match flag.to_ascii_lowercase().as_str() {
        "\\seen" => Some(FLAG_SEEN),
        "\\answered" => Some(FLAG_ANSWERED),
        "\\flagged" => Some(FLAG_FLAGGED),
        "\\deleted" => Some(FLAG_DELETED),
        "\\draft" => Some(FLAG_DRAFT),
        _ => None,
    }
}

/// Only the five standard flags can be sent to the server.
fn valid_flag(flag: &str) -> bool {
    system_flag_bit(flag).is_some()
}

/// A move that is dropped never happened: its stand-in leaves the destination folder (the
/// message is still in its own folder on the server and comes back there at the next sync).
fn remove_placeholder_of(tx: &rusqlite::Transaction<'_>, op_id: i64) -> Result<()> {
    let dest: Option<i64> = tx
        .query_row(
            "SELECT d.id FROM pending_ops p JOIN folders s ON s.id = p.folder_id
             JOIN folders d ON d.account = s.account AND d.raw_name = p.arg
             WHERE p.id = ?1 AND p.kind = 'move'",
            [op_id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(dest) = dest {
        delete_rows(tx, dest, &[placeholder_for(op_id)])?;
    }
    Ok(())
}

impl Store {
    /// Records "set/clear this flag" and applies it locally right away.
    /// A newer choice about the same flag replaces an older one that was not sent yet.
    pub fn queue_flag(&self, folder_id: i64, uid: u32, flag: &str, on: bool) -> Result<()> {
        if !valid_flag(flag) {
            return Err(Error::InvalidField {
                field: "flag",
                reason: "not an allowed flag name",
            });
        }
        if is_placeholder(uid) {
            return Err(Error::InvalidState("that message is still being moved"));
        }
        let kind = if on {
            OpKind::AddFlag
        } else {
            OpKind::RemoveFlag
        };
        self.with(|c| {
            let tx = c.transaction()?;
            let exists: bool = tx
                .query_row("SELECT 1 FROM messages WHERE folder_id = ?1 AND uid = ?2", params![folder_id, uid], |_| Ok(()))
                .optional()?
                .is_some();
            if !exists {
                return Err(Error::NotFound(format!("message {uid}")));
            }
            let moving: bool = tx
                .query_row(
                    "SELECT 1 FROM pending_ops WHERE folder_id = ?1 AND uid = ?2 AND kind IN ('move','expunge')",
                    params![folder_id, uid],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if moving {
                return Ok(());
            }
            tx.execute(
                "DELETE FROM pending_ops WHERE folder_id = ?1 AND uid = ?2 AND kind IN ('flag+','flag-') AND lower(arg) = lower(?3)",
                params![folder_id, uid, flag],
            )?;
            tx.execute(
                "INSERT INTO pending_ops (folder_id, uid, kind, arg, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![folder_id, uid, kind.as_str(), flag, now_secs()],
            )?;
            if let Some(bit) = system_flag_bit(flag) {
                if on {
                    tx.execute("UPDATE messages SET flags = flags | ?3 WHERE folder_id = ?1 AND uid = ?2", params![folder_id, uid, bit])?;
                } else {
                    tx.execute("UPDATE messages SET flags = flags & ~?3 WHERE folder_id = ?1 AND uid = ?2", params![folder_id, uid, bit])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Records a move and removes the message from this folder's list at once.
    /// (It shows up in the destination folder at that folder's next sync.)
    pub fn queue_move(&self, folder_id: i64, uid: u32, destination_raw_name: &str) -> Result<()> {
        if destination_raw_name.is_empty()
            || destination_raw_name.len() > 512
            || destination_raw_name.chars().any(char::is_control)
        {
            return Err(Error::InvalidField {
                field: "folder",
                reason: "not a usable folder name",
            });
        }
        self.queue_removal(folder_id, uid, OpKind::Move, destination_raw_name)
    }

    /// Records a permanent delete and removes the message locally at once.
    pub fn queue_expunge(&self, folder_id: i64, uid: u32) -> Result<()> {
        self.queue_removal(folder_id, uid, OpKind::Expunge, "")
    }

    fn queue_removal(&self, folder_id: i64, uid: u32, kind: OpKind, arg: &str) -> Result<()> {
        if is_placeholder(uid) {
            return Err(Error::InvalidState("that message is still being moved"));
        }
        self.with(|c| {
            let tx = c.transaction()?;
            let exists: bool = tx
                .query_row("SELECT 1 FROM messages WHERE folder_id = ?1 AND uid = ?2", params![folder_id, uid], |_| Ok(()))
                .optional()?
                .is_some();
            if !exists {
                return Err(Error::NotFound(format!("message {uid}")));
            }
            // A move into a folder we know shows the message there at once (the same row, so
            // its text and marks come along). Anything else just leaves this folder.
            let target: Option<i64> = if kind == OpKind::Move {
                tx.query_row(
                    "SELECT d.id FROM folders d JOIN folders s ON s.account = d.account
                     WHERE s.id = ?1 AND d.raw_name = ?2 AND d.selectable = 1",
                    params![folder_id, arg],
                    |r| r.get(0),
                )
                .optional()?
                .filter(|d| *d != folder_id)
            } else {
                None
            };
            // Marks set before a move (read, starred) still have to reach the server, and they
            // go first (the queue is in order), so the moved message arrives with them. For a
            // delete for good they are pointless.
            let kept: Vec<(String, String, i64)> = if kind == OpKind::Move {
                let mut st = tx.prepare(
                    "SELECT kind, arg, created_at FROM pending_ops
                     WHERE folder_id = ?1 AND uid = ?2 AND kind IN ('flag+','flag-') ORDER BY id",
                )?;
                st.query_map(params![folder_id, uid], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?
                .collect::<rusqlite::Result<_>>()?
            } else {
                Vec::new()
            };
            tx.execute(
                "DELETE FROM pending_ops WHERE folder_id = ?1 AND uid = ?2",
                params![folder_id, uid],
            )?;
            if target.is_none() {
                // (This also clears every waiting action for the uid, so it comes first.)
                delete_rows(&tx, folder_id, &[uid])?;
            }
            for (k, a, at) in &kept {
                tx.execute(
                    "INSERT INTO pending_ops (folder_id, uid, kind, arg, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![folder_id, uid, k, a, at],
                )?;
            }
            tx.execute(
                "INSERT INTO pending_ops (folder_id, uid, kind, arg, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![folder_id, uid, kind.as_str(), arg, now_secs()],
            )?;
            if let Some(dest) = target {
                let op_id = tx.last_insert_rowid();
                tx.execute(
                    "UPDATE messages SET folder_id = ?3, uid = ?4 WHERE folder_id = ?1 AND uid = ?2",
                    params![folder_id, uid, dest, placeholder_for(op_id)],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Removes the stand-ins of moves that are over (done, or refused) from a folder. Called
    /// after the folder was synced, when the real messages are in. A stand-in whose move is
    /// still waiting stays.
    pub fn clear_finished_placeholders(&self, folder_id: i64) -> Result<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            let uids: Vec<u32> = {
                let mut st = tx.prepare(
                    "SELECT m.uid FROM messages m
                     WHERE m.folder_id = ?1 AND m.uid >= ?2
                       AND NOT EXISTS (SELECT 1 FROM pending_ops p
                                       WHERE p.kind = 'move' AND (?2 + (p.id & 268435455)) = m.uid)",
                )?;
                let raw = st
                    .query_map(params![folder_id, i64::from(PLACEHOLDER_BASE)], |r| {
                        r.get::<_, i64>(0)
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                raw.into_iter().filter_map(|u| u32::try_from(u).ok()).collect()
            };
            if !uids.is_empty() {
                delete_rows(&tx, folder_id, &uids)?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Waiting actions for one folder, oldest first.
    pub fn pending_for_folder(&self, folder_id: i64) -> Result<Vec<PendingOp>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT id, folder_id, uid, kind, arg, attempts, last_error FROM pending_ops WHERE folder_id = ?1 ORDER BY id",
            )?;
            let rows = st
                .query_map([folder_id], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, Option<String>>(6)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows
                .into_iter()
                .filter_map(|(id, folder_id, uid, kind, arg, attempts, last_error)| {
                    Some(PendingOp {
                        id,
                        folder_id,
                        uid: u32::try_from(uid).ok()?,
                        kind: OpKind::parse(&kind)?,
                        arg,
                        attempts: u32::try_from(attempts).unwrap_or(u32::MAX),
                        last_error,
                    })
                })
                .collect())
        })
    }

    /// Folders of the account that have waiting actions.
    pub fn folders_with_pending(&self, account: &str) -> Result<Vec<i64>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT DISTINCT p.folder_id FROM pending_ops p JOIN folders f ON f.id = p.folder_id
                 WHERE f.account = ?1 ORDER BY p.folder_id",
            )?;
            Ok(st
                .query_map([account], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    pub fn pending_count(&self, account: &str) -> Result<usize> {
        self.with(|c| {
            let n: i64 = c.query_row(
                "SELECT COUNT(*) FROM pending_ops p JOIN folders f ON f.id = p.folder_id WHERE f.account = ?1",
                [account],
                |r| r.get(0),
            )?;
            Ok(usize::try_from(n).unwrap_or(0))
        })
    }

    /// The server has it: forget the action.
    pub fn complete_op(&self, id: i64) -> Result<()> {
        self.with(|c| {
            c.execute("DELETE FROM pending_ops WHERE id = ?1", [id])?;
            Ok(())
        })
    }

    /// The attempt failed. Returns `true` if the action was dropped for failing
    /// `drop_after` times.
    pub fn fail_op(&self, id: i64, error: &str, drop_after: u32) -> Result<bool> {
        let short: String = error.chars().take(300).collect();
        self.with(|c| {
            c.execute(
                "UPDATE pending_ops SET attempts = attempts + 1, last_error = ?2 WHERE id = ?1",
                params![id, short],
            )?;
            let attempts: Option<i64> = c
                .query_row(
                    "SELECT attempts FROM pending_ops WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .optional()?;
            if attempts.is_some_and(|a| a >= i64::from(drop_after)) {
                let tx = c.transaction()?;
                remove_placeholder_of(&tx, id)?;
                tx.execute("DELETE FROM pending_ops WHERE id = ?1", [id])?;
                tx.commit()?;
                return Ok(true);
            }
            Ok(false)
        })
    }

    /// Remembers that the provider refused to make an archive folder (or forgets it again).
    /// While it is remembered, archiving is not offered for the account.
    pub fn set_archive_blocked(&self, account: &str, blocked: bool) -> Result<()> {
        let key = format!("archive_blocked:{account}");
        self.with(|c| {
            if blocked {
                c.execute(
                    "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
                    params![key, now_secs().to_string()],
                )?;
            } else {
                c.execute("DELETE FROM meta WHERE key = ?1", params![key])?;
            }
            Ok(())
        })
    }

    /// True when archiving cannot work for the account (the provider has no archive folder and
    /// refused to make one). Checked again after a week, in case the provider changed.
    pub fn archive_blocked(&self, account: &str) -> Result<bool> {
        let key = format!("archive_blocked:{account}");
        self.with(|c| {
            let since: Option<String> = c
                .query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| {
                    r.get(0)
                })
                .optional()?;
            Ok(since
                .and_then(|v| v.parse::<i64>().ok())
                .is_some_and(|t| now_secs() - t < 7 * 24 * 3600))
        })
    }

    /// Drops an action regardless of attempts (e.g. the server said the message is gone).
    pub fn drop_op(&self, id: i64) -> Result<()> {
        self.complete_op(id)
    }
}
