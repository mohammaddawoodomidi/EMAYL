// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! The local mail database (SQLite, WAL mode) and its search index (FTS5).
//!
//! Treat everything here as a **cache of what the server has**, in the sense of
//! RFC 4549, with two exceptions that exist only locally and must never be lost:
//! the queue of actions waiting to be sent to the server (`pending_ops`) and
//! nothing else. That is why commits are fully synchronous (`synchronous=FULL`).
//!
//! The database file is ours, but it is still opened defensively (no extension
//! loading, no trusted schema, defensive mode) and every value read from it is
//! validated again where it matters. A damaged database is set aside and
//! rebuilt from the server instead of crashing the program
//! ([`Store::open_or_recover`]).
//!
//! All methods are blocking. Call them from `spawn_blocking` (or a worker
//! thread), never from the interface thread.
//!
//! Not encrypted at rest: use full-disk encryption (BitLocker, LUKS) to protect
//! stored mail. (SQLCipher would pull in OpenSSL, which this project excludes.)

mod contacts;
mod folders;
mod messages;
mod pending;
mod search;
mod stats;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::{Connection, OpenFlags, OptionalExtension};

use crate::fsutil::create_private_dir;
use crate::vault::{MasterKey, Vault};
use crate::{Error, Result};

pub use contacts::{Contact, ContactNote, notes_from_message};
pub use folders::{FolderRow, FolderState, role_name};
pub use messages::{
    FLAG_ANSWERED, FLAG_DELETED, FLAG_DRAFT, FLAG_FLAGGED, FLAG_SEEN, ListScope, MessageRow,
    NewMessage, ThreadRow, flags_from_bits, flags_to_bits,
};
pub use pending::{OpKind, PLACEHOLDER_BASE, PendingOp, is_placeholder};
pub use search::{
    RemoteSearch, SearchHit, SearchQuery, SearchScope, SearchSort, Snippet, mark_ascii,
    merge_copies, remote_key_is_safe,
};
pub use stats::{ACTIVITY_DAYS, AccountStats, Sender, Stats, TOP_SENDERS};

/// 1: everything readable on disk (older versions). 2: content columns sealed by the vault,
/// search index kept in memory only. 3: address book (`contacts`, `meta`) added.
const SCHEMA_VERSION: i32 = 3;
const DB_FILE: &str = "mail.db";

/// Largest message kept in the cache.
pub const MAX_CACHED_MESSAGE_BYTES: usize = 64 * 1024 * 1024;
/// How much of a message's text goes into the search index.
pub const MAX_INDEXED_BODY_BYTES: usize = 100 * 1024;

const SCHEMA_TABLES: &str = "
CREATE TABLE folders (
    id             INTEGER PRIMARY KEY,
    account        TEXT NOT NULL,
    raw_name       TEXT NOT NULL,
    display_name   TEXT NOT NULL,
    delimiter      TEXT,
    role           TEXT NOT NULL,
    selectable     INTEGER NOT NULL,
    uid_validity   INTEGER,
    uid_next       INTEGER,
    highest_modseq INTEGER,
    floor_uid      INTEGER NOT NULL DEFAULT 1,
    last_synced    INTEGER,
    UNIQUE (account, raw_name)
);

CREATE TABLE messages (
    id                INTEGER PRIMARY KEY,
    folder_id         INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    uid               INTEGER NOT NULL,
    message_id        TEXT,
    in_reply_to       TEXT,
    refs              TEXT NOT NULL DEFAULT '',
    thread_key        TEXT NOT NULL,
    subject           TEXT NOT NULL,
    from_name         TEXT NOT NULL,
    from_addr         TEXT NOT NULL,
    to_text           TEXT NOT NULL,
    cc_text           TEXT NOT NULL DEFAULT '',
    date              INTEGER NOT NULL,
    internal_date     INTEGER,
    size              INTEGER,
    flags             INTEGER NOT NULL DEFAULT 0,
    maybe_attachments INTEGER NOT NULL DEFAULT 0,
    has_body          INTEGER NOT NULL DEFAULT 0,
    preview           TEXT NOT NULL DEFAULT '',
    UNIQUE (folder_id, uid)
);
CREATE INDEX messages_by_date   ON messages (folder_id, date DESC, id DESC);
CREATE INDEX messages_by_msgid  ON messages (message_id);
CREATE INDEX messages_by_thread ON messages (thread_key, date);

CREATE TABLE bodies (
    message_rowid INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    raw           BLOB NOT NULL,   -- emptied (not the row) when the cache is trimmed
    text          TEXT NOT NULL DEFAULT '',   -- what went into the search index
    fetched_at    INTEGER NOT NULL
);

CREATE TABLE pending_ops (
    id         INTEGER PRIMARY KEY,
    folder_id  INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    uid        INTEGER NOT NULL,
    kind       TEXT NOT NULL,
    arg        TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    attempts   INTEGER NOT NULL DEFAULT 0,
    last_error TEXT
);
CREATE INDEX pending_by_folder ON pending_ops (folder_id, id);
";

/// The address book and a small table of one-off facts. Created for every database, new or old
/// (`IF NOT EXISTS`), so that a version 1 database that is converted later already has them.
const CONTACT_TABLES: &str = "
CREATE TABLE IF NOT EXISTS contacts (
    id       INTEGER PRIMARY KEY,
    account  TEXT NOT NULL,             -- the account the person was met through
    key      TEXT NOT NULL,             -- lookup value of the lowercase address (vault index)
    email    BLOB NOT NULL,             -- sealed
    name     BLOB NOT NULL,             -- sealed
    sent     INTEGER NOT NULL DEFAULT 0,
    received INTEGER NOT NULL DEFAULT 0,
    last_at  INTEGER NOT NULL DEFAULT 0,
    hidden   INTEGER NOT NULL DEFAULT 0,
    UNIQUE (account, key)
);
CREATE INDEX IF NOT EXISTS contacts_by_key ON contacts (key);
CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
";

/// Version 1 kept the search index in the database file, readable by anyone with the file.
/// Version 2 builds it in memory after unlocking (see `attach_index`); this is only still here
/// so that old databases can be recognised and tests can make one.
#[cfg(test)]
const SCHEMA_V1_SEARCH: &str = "
CREATE VIRTUAL TABLE search USING fts5 (
    subject, sender, recipients, body,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);
";

const INDEX_TABLE: &str = "
CREATE VIRTUAL TABLE idx.search USING fts5 (
    subject, sender, recipients, body,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);
";

pub struct Store {
    pub(crate) conn: Mutex<Connection>,
    /// The keys that seal the content columns; locked until [`Self::unlock`].
    vault: Vault,
    /// Filter rules applied to new mail while syncing (kept in `rules.json`, loaded by the program).
    rules: Mutex<Vec<crate::rules::Rule>>,
    /// People just written to, until the sent copy reaches the Sent folder and teaches the
    /// address book itself. Kept in memory only: never written to disk, forgotten on locking.
    recent: Mutex<Vec<contacts::Recent>>,
    path: Option<PathBuf>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// What happened when opening the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recovery {
    /// Opened normally.
    None,
    /// The old file was unusable and was set aside; a fresh, empty database is in
    /// use and everything will be downloaded again. Actions that were waiting
    /// to be sent to the server were lost with it.
    Recreated { backup: PathBuf, reason: String },
}

fn configure(conn: &Connection) -> Result<()> {
    use rusqlite::config::DbConfig;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY, true)?;
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = FULL;
         PRAGMA temp_store = MEMORY;
         PRAGMA secure_delete = ON;
         PRAGMA trusted_schema = OFF;
         PRAGMA cell_size_check = ON;
         PRAGMA journal_size_limit = 67108864;",
    )?;
    Ok(())
}

fn migrate(conn: &mut Connection) -> Result<()> {
    migrate_core(conn)?;
    // The starred list of all accounts reads only starred messages.
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS messages_starred ON messages (folder_id, date DESC, id DESC)
         WHERE (flags & 4) != 0 AND (flags & 8) = 0;
         -- The unread counts beside the folders are counted from this small index alone.
         CREATE INDEX IF NOT EXISTS messages_unread ON messages (folder_id) WHERE (flags & 1) = 0;",
    )?;
    // Earlier versions kept notes for an "open notices" feature that needed a server of the
    // person's own. It is gone; its tables are removed from every database, new or old (a
    // database of a newer version has already been refused). `secure_delete` zeroes what they held.
    conn.execute_batch(
        "DROP TABLE IF EXISTS tracked;
         DROP TABLE IF EXISTS tracking_relay;",
    )?;
    // Read receipts were removed in 0.3.3: the notes of answered requests are deleted too.
    conn.execute("DELETE FROM meta WHERE key LIKE 'receipt:%'", [])?;
    Ok(())
}

fn migrate_core(conn: &mut Connection) -> Result<()> {
    let version: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    match version {
        0 => {
            let tx = conn.transaction()?;
            tx.execute_batch(SCHEMA_TABLES)?;
            tx.execute_batch(CONTACT_TABLES)?;
            // A new database has no old mail to learn from.
            tx.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('contacts_rules', ?1)",
                [contacts::RULES],
            )?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
            Ok(())
        }
        // Version 1 holds readable mail: it is converted when the vault is unlocked.
        1 => {
            conn.execute_batch(CONTACT_TABLES)?;
            Ok(())
        }
        // Version 2 only lacks the address book, which is filled in when the vault is unlocked.
        2 => {
            let tx = conn.transaction()?;
            tx.execute_batch(CONTACT_TABLES)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
            Ok(())
        }
        SCHEMA_VERSION => Ok(()),
        v => Err(Error::Database(format!(
            "the database was made by a newer version of this program (format {v}, this one understands {SCHEMA_VERSION})"
        ))),
    }
}

fn lock_err(e: Error) -> rusqlite::Error {
    rusqlite::Error::UserFunctionError(Box::new(e))
}

/// Shown instead of text that fails its integrity check (damaged or tampered file).
const UNREADABLE: &str = "(unreadable)";

/// Makes the vault available inside SQL, so that statements can seal what they write and
/// open what they read: `vseal(label, value)`, `vopen_t(label, sealed)` (text),
/// `vopen_b(label, sealed)` (bytes) and `vidx(label, text)` (lookup value).
fn register_vault_functions(conn: &Connection, vault: &Vault) -> Result<()> {
    use rusqlite::functions::FunctionFlags;
    use rusqlite::types::ValueRef;
    let flags = FunctionFlags::SQLITE_UTF8;
    let label = |ctx: &rusqlite::functions::Context<'_>| -> rusqlite::Result<String> {
        Ok(ctx.get_raw(0).as_str()?.to_owned())
    };
    conn.create_scalar_function(
        "fts_spread",
        1,
        flags | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            Ok(match ctx.get_raw(0) {
                ValueRef::Text(t) => Some(search::spread(&String::from_utf8_lossy(t))),
                _ => None,
            })
        },
    )?;
    let v = vault.clone();
    conn.create_scalar_function("vseal", 2, flags, move |ctx| {
        let l = label(ctx)?;
        let plain: &[u8] = match ctx.get_raw(1) {
            ValueRef::Null => return Ok(None),
            ValueRef::Text(t) | ValueRef::Blob(t) => t,
            _ => {
                return Err(lock_err(Error::Vault(
                    "only text and bytes can be sealed".into(),
                )));
            }
        };
        v.seal(&l, plain).map(Some).map_err(lock_err)
    })?;
    let v = vault.clone();
    conn.create_scalar_function("vopen_t", 2, flags, move |ctx| {
        let l = label(ctx)?;
        let sealed: &[u8] = match ctx.get_raw(1) {
            ValueRef::Null => return Ok(None),
            ValueRef::Text(t) | ValueRef::Blob(t) => t,
            _ => return Ok(Some(UNREADABLE.to_owned())),
        };
        if sealed.is_empty() {
            return Ok(Some(String::new()));
        }
        match v.open(&l, sealed) {
            Ok(b) => Ok(Some(
                String::from_utf8(b).unwrap_or_else(|_| UNREADABLE.to_owned()),
            )),
            Err(Error::Locked) => Err(lock_err(Error::Locked)),
            Err(_) => Ok(Some(UNREADABLE.to_owned())),
        }
    })?;
    let v = vault.clone();
    conn.create_scalar_function("vopen_b", 2, flags, move |ctx| {
        let l = label(ctx)?;
        let sealed: &[u8] = match ctx.get_raw(1) {
            ValueRef::Null => return Ok(None),
            ValueRef::Text(t) | ValueRef::Blob(t) => t,
            _ => return Ok(Some(Vec::new())),
        };
        if sealed.is_empty() {
            return Ok(Some(Vec::new()));
        }
        match v.open(&l, sealed) {
            Ok(b) => Ok(Some(b)),
            Err(Error::Locked) => Err(lock_err(Error::Locked)),
            // Damaged: treated as "not downloaded", so it is fetched again.
            Err(_) => Ok(Some(Vec::new())),
        }
    })?;
    let v = vault.clone();
    conn.create_scalar_function("vidx", 2, flags, move |ctx| {
        let l = label(ctx)?;
        let value = match ctx.get_raw(1) {
            ValueRef::Null => return Ok(None),
            ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
            _ => {
                return Err(lock_err(Error::Vault(
                    "only text has a lookup value".into(),
                )));
            }
        };
        v.index(&l, &value).map(Some).map_err(lock_err)
    })?;
    Ok(())
}

/// The search index lives in memory only: its words would otherwise sit in the database
/// file, readable. It is filled after unlocking and emptied when locking.
fn attach_index(conn: &Connection) -> Result<()> {
    conn.execute_batch("ATTACH DATABASE ':memory:' AS idx;")?;
    conn.execute_batch(INDEX_TABLE)?;
    Ok(())
}

impl Store {
    /// Replaces the rules used for new mail.
    pub fn set_rules(&self, rules: Vec<crate::rules::Rule>) {
        *self
            .rules
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = rules;
    }

    pub fn rules(&self) -> Vec<crate::rules::Rule> {
        self.rules
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn from_connection(mut conn: Connection, path: Option<PathBuf>) -> Result<Self> {
        configure(&conn)?;
        // The list of conversations keeps one statement per inbox open at once; the default
        // cache (16) would compile them again on every refresh with more accounts than that.
        conn.set_prepared_statement_cache_capacity(256);
        migrate(&mut conn)?;
        let vault = Vault::locked();
        register_vault_functions(&conn, &vault)?;
        attach_index(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            vault,
            rules: Mutex::new(Vec::new()),
            recent: Mutex::new(Vec::new()),
            path,
        })
    }

    /// The keys of this store (shared: locking one locks all holders). Other sealed files
    /// - drafts, the outbox, saved replies and rules - use the same ones.
    pub fn vault(&self) -> Vault {
        self.vault.clone()
    }

    /// Whether the keys are in memory.
    pub fn is_unlocked(&self) -> bool {
        self.vault.is_unlocked()
    }

    /// Makes the mail readable: loads the keys, converts an older readable database to the
    /// sealed form (once), and builds the in-memory search index.
    pub fn unlock(&self, master: &MasterKey) -> Result<()> {
        self.vault.unlock(master)?;
        let result = self.finish_unlock();
        if result.is_err() {
            self.lock();
        }
        result
    }

    /// Forgets the keys and empties the in-memory search index.
    pub fn lock(&self) {
        self.vault.lock();
        self.forget_recent_contacts();
        let _ = self.with(|c| {
            c.execute_batch("DROP TABLE IF EXISTS idx.search;")?;
            c.execute_batch(INDEX_TABLE)?;
            c.execute_batch("PRAGMA shrink_memory;")?;
            Ok(())
        });
    }

    fn finish_unlock(&self) -> Result<()> {
        self.convert_readable_database()?;
        self.verify_key()?;
        self.rebuild_contacts_if_stale()?;
        messages::rebuild_search(self)
    }

    /// A key that does not match the stored mail would show every item as unreadable;
    /// better to say so at once.
    fn verify_key(&self) -> Result<()> {
        let sample: Option<Vec<u8>> = self.with(|c| {
            Ok(c.query_row(
                "SELECT subject FROM messages WHERE typeof(subject) = 'blob' AND length(subject) > 0 LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        if let Some(s) = sample
            && self.vault.open("subject", &s).is_err()
        {
            return Err(Error::Vault(
                "the key does not match the stored mail (the key was replaced or the files are damaged)".into(),
            ));
        }
        Ok(())
    }

    /// Version 1 databases keep mail readable. Seals everything in one transaction, removes
    /// the old on-disk search index and compacts the file so that the old readable pages do
    /// not stay behind in unused space.
    fn convert_readable_database(&self) -> Result<()> {
        let version: i32 =
            self.with(|c| Ok(c.pragma_query_value(None, "user_version", |r| r.get(0))?))?;
        if version != 1 {
            return Ok(());
        }
        self.with(|c| {
            let tx = c.transaction()?;
            tx.execute_batch("DROP TABLE IF EXISTS main.search;")?;
            tx.execute_batch(
                "UPDATE messages SET
                    message_id  = vidx('message_id', message_id),
                    in_reply_to = vseal('in_reply_to', in_reply_to),
                    refs        = vseal('refs', refs),
                    thread_key  = vidx('thread', thread_key),
                    subject     = vseal('subject', subject),
                    from_name   = vseal('from_name', from_name),
                    from_addr   = vseal('from_addr', from_addr),
                    to_text     = vseal('to_text', to_text),
                    cc_text     = vseal('cc_text', cc_text),
                    preview     = vseal('preview', preview);
                 UPDATE bodies SET
                    raw  = vseal('body_raw', raw),
                    text = vseal('body_text', text);",
            )?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
            Ok(())
        })?;
        self.with(|c| {
            c.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")?;
            Ok(())
        })
    }

    /// Opens (creating if needed) the database inside `dir`.
    pub fn open(dir: &Path) -> Result<Self> {
        create_private_dir(dir)?;
        let path = dir.join(DB_FILE);
        create_private_file_if_missing(&path)?;
        let conn = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let me = Self::from_connection(conn, Some(path))?;
        me.quick_check()?;
        Ok(me)
    }

    /// Like [`Self::open`], but a damaged database is moved aside and replaced by
    /// a new empty one (all mail is cached data and can be downloaded again).
    /// A database from a *newer* program version is never touched: that is an error.
    pub fn open_or_recover(dir: &Path) -> Result<(Self, Recovery)> {
        match Self::open(dir) {
            Ok(s) => Ok((s, Recovery::None)),
            Err(Error::Database(msg)) if msg.contains("newer version") => Err(Error::Database(msg)),
            Err(Error::Database(reason)) => {
                let path = dir.join(DB_FILE);
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let backup = dir.join(format!("{DB_FILE}.damaged-{stamp}"));
                std::fs::rename(&path, &backup).map_err(|e| crate::fsutil::io_err(&path, e))?;
                for ext in ["-wal", "-shm"] {
                    let side = dir.join(format!("{DB_FILE}{ext}"));
                    let _ = std::fs::remove_file(side);
                }
                let fresh = Self::open(dir)?;
                Ok((fresh, Recovery::Recreated { backup, reason }))
            }
            Err(e) => Err(e),
        }
    }

    /// A throw-away database in memory (tests).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let me = Self::from_connection(conn, None)?;
        me.unlock(&MasterKey::random()?)?;
        Ok(me)
    }

    pub(crate) fn with<R>(&self, f: impl FnOnce(&mut Connection) -> Result<R>) -> Result<R> {
        let mut g = self
            .conn
            .lock()
            .map_err(|_| Error::Database("database lock poisoned".into()))?;
        f(&mut g)
    }

    /// Fast structural check. Errors mean the file is damaged.
    pub fn quick_check(&self) -> Result<()> {
        self.with(|c| {
            let res: String = c.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
            if res == "ok" {
                Ok(())
            } else {
                Err(Error::Database(format!("integrity check failed: {res}")))
            }
        })
    }

    /// Full check including the search index. Slow on large databases.
    pub fn full_check(&self) -> Result<()> {
        self.with(|c| {
            let res: String = c.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
            if res != "ok" {
                return Err(Error::Database(format!("integrity check failed: {res}")));
            }
            c.execute("INSERT INTO search(search) VALUES ('integrity-check')", [])
                .map_err(|e| Error::Database(format!("search index damaged: {e}")))?;
            Ok(())
        })
    }

    /// Rebuilds the search index from the stored messages' own fields (body text
    /// is re-read from cached bodies).
    pub fn rebuild_search_index(&self) -> Result<()> {
        messages::rebuild_search(self)
    }

    /// Housekeeping for shutdown or idle time: refresh statistics and shrink the WAL file.
    pub fn maintain(&self) -> Result<()> {
        self.with(|c| {
            c.execute_batch("PRAGMA optimize; PRAGMA wal_checkpoint(TRUNCATE);")?;
            Ok(())
        })
    }

    /// Version of the SQLite library in use.
    pub fn sqlite_version(&self) -> Result<String> {
        self.with(|c| Ok(c.query_row("SELECT sqlite_version()", [], |r| r.get(0))?))
    }
}

#[cfg(unix)]
fn create_private_file_if_missing(path: &Path) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    if !path.exists() {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| crate::fsutil::io_err(path, e))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn create_private_file_if_missing(_path: &Path) -> Result<()> {
    // On Windows the file inherits the user-profile folder's access rights.
    Ok(())
}
