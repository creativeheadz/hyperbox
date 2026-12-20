//! The Hyperbox local database. [`SqliteStore`] implements the [`Store`] contract with SQLite:
//! versioned migrations, threading (docs/adr/0006) and full-text search with FTS5.

mod accounts;
pub mod calendar;
pub mod calendar_conflicts;
mod calendar_items;
pub mod calendar_queue;
mod calendar_series;
mod codec;
mod contacts;
mod files;
mod messages;
mod schema;
mod search;
mod text;
mod threading;

pub use contacts::{Correspondent, correspondents_in};
/// The newest schema of the mail database that this build reads and writes.
pub use schema::VERSION as SCHEMA_VERSION;
pub use text::html_to_plain;

#[cfg(test)]
mod tests;

use hyperbox_core::contract::calendar::{
    ActionEnd, CalendarCheckpoint, CalendarCursor, CalendarInfo, CalendarItem, CalendarRange,
    CalendarSync, CalendarUpdate, Conflict, EventAction, FailedCalendar, LocalChange, NextAction,
    ObjectInfo,
};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use hyperbox_core::contract::model::{
    Account, AccountId, AttachmentInfo, Flags, Folder, FolderId, MailBackend, MessageBody,
    MessageId, MessageMeta, ServiceConfig, ThreadId, ThreadRow, Timestamp,
};
use hyperbox_core::contract::query::Query;
use hyperbox_core::contract::source::{RemoteFolder, SyncCursor};
use hyperbox_core::contract::store::{
    CachedFile, CachedKind, CachedSearch, Count, DraftHeader, NoticeMessage, ObjectCopy, Page,
    Store,
};
use hyperbox_core::contract::{Error, Result};
use rusqlite::{Connection, ErrorCode, OptionalExtension, params};

use codec::{Column, Json};

/// The page cache of a connection, in KiB, unless it opens with its own
/// ([`SqliteStore::open_with_cache`]). The app opens five connections, and a 64 MiB cache in each
/// grew to about 350 MB of heap in a long session; opening a thread and the thread list were as
/// fast with 8 MiB, as the system's file cache holds the pages.
pub const CACHE_KIB: u32 = 8192;

/// A [`Store`] in one SQLite database.
pub struct SqliteStore {
    conn: Connection,
}

impl SqliteStore {
    /// Opens the database file at `path`, makes it when it is not there, and brings its schema
    /// up to date.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path).db()?;
        use_wal(&conn)?;
        Self::new(conn)
    }

    /// [`SqliteStore::open`] with a page cache of at most `kib` KiB in place of the default
    /// [`CACHE_KIB`]: for a connection that reads less (SQLite drops its least recently used
    /// pages above it).
    pub fn open_with_cache(path: impl AsRef<Path>, kib: u32) -> Result<Self> {
        let store = Self::open(path)?;
        store
            .conn
            .pragma_update(None, "cache_size", -i64::from(kib))
            .db()?;
        Ok(store)
    }

    /// The most this connection's page cache holds, in KiB.
    pub fn cache_kib(&self) -> Result<u32> {
        let size: i64 = self
            .conn
            .query_row("PRAGMA cache_size", [], |r| r.get(0))
            .db()?;
        // A positive size counts pages, a negative one KiB.
        let page: i64 = self
            .conn
            .query_row("PRAGMA page_size", [], |r| r.get(0))
            .db()?;
        let kib = if size < 0 { -size } else { size * page / 1024 };
        Ok(u32::try_from(kib).unwrap_or(u32::MAX))
    }

    /// A database in memory, for tests.
    pub fn in_memory() -> Result<Self> {
        Self::new(Connection::open_in_memory().db()?)
    }

    /// How many messages the store holds, for the usage report's mailbox size range.
    pub fn message_count(&self) -> Result<u64> {
        self.conn
            .query_row("SELECT COUNT(*) FROM messages", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|n| n.max(0) as u64)
            .db()
    }

    fn new(mut conn: Connection) -> Result<Self> {
        // No `mmap_size`: each connection maps the file again, and a monitor then counts its
        // pages once per connection (1.3 GB for five).
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL;")
            .db()?;
        conn.pragma_update(None, "cache_size", -i64::from(CACHE_KIB))
            .db()?;
        let version = schema::version(&conn).db()?;
        if version > schema::VERSION {
            return Err(Error::Storage(format!(
                "the database has schema {version}, newer than this Hyperbox ({})",
                schema::VERSION
            )));
        }
        schema::migrate(&mut conn)?;
        Ok(Self { conn })
    }

    /// Saves Messages in one transaction: all of them, or none.
    fn save<'a>(
        &mut self,
        messages: impl IntoIterator<Item = (&'a MessageMeta, &'a MessageBody)>,
    ) -> Result<Vec<MessageId>> {
        let tx = self.conn.savepoint().db()?;
        let mut keeps = HashMap::new();
        let mut ids = Vec::new();
        for (meta, body) in messages {
            let keep = match keeps.get(&meta.account) {
                Some(&keep) => keep,
                None => {
                    let keep = keeps_answered(&tx, meta.account)?;
                    keeps.insert(meta.account, keep);
                    keep
                }
            };
            ids.push(messages::upsert(&tx, meta, body, keep)?);
        }
        tx.commit().db()?;
        Ok(ids)
    }
}

impl Store for SqliteStore {
    fn begin_calendar_sync(
        &mut self,
        account: AccountId,
        range: CalendarRange,
    ) -> Result<CalendarSync> {
        SqliteStore::begin_calendar_sync(self, account, range)
    }

    fn apply_calendar_refresh(
        &mut self,
        sync: &CalendarSync,
        updates: &[CalendarUpdate],
        failed: &[FailedCalendar],
    ) -> Result<bool> {
        SqliteStore::apply_calendar_refresh(self, sync, updates, failed)
    }

    fn calendar_cursors(&self, account: AccountId) -> Result<HashMap<String, CalendarCursor>> {
        calendar::cursors(&self.conn, account)
    }

    fn calendar_checkpoint(&self, account: AccountId) -> Result<Option<CalendarCheckpoint>> {
        self.load_calendar_checkpoint(account)
    }

    fn save_calendar_checkpoint(&mut self, checkpoint: &CalendarCheckpoint) -> Result<bool> {
        self.stage_calendar_checkpoint(checkpoint)
    }

    fn queue_calendar_action(
        &mut self,
        calendar: i64,
        action: &EventAction,
        change: LocalChange,
    ) -> Result<()> {
        SqliteStore::queue_calendar_action(self, calendar, action, change)
    }

    fn next_calendar_action(&self, account: AccountId, now_ms: i64) -> Result<NextAction> {
        SqliteStore::next_calendar_action(self, account, now_ms)
    }

    fn queued_calendar_requests(&self, account: AccountId) -> Result<Vec<String>> {
        SqliteStore::queued_calendar_requests(self, account)
    }

    fn start_calendar_action(&mut self, id: i64) -> Result<()> {
        SqliteStore::start_calendar_action(self, id)
    }

    fn retry_calendar_action(&mut self, id: i64, not_before_ms: i64) -> Result<()> {
        SqliteStore::retry_calendar_action(self, id, not_before_ms)
    }

    fn finish_calendar_action(&mut self, id: i64, end: ActionEnd) -> Result<Vec<String>> {
        SqliteStore::finish_calendar_action(self, id, end)
    }

    fn calendar_conflict(&self, calendar: i64, uid: &str) -> Result<Option<Conflict>> {
        calendar_conflicts::conflict(&self.conn, calendar, uid)
    }

    fn calendar_object(
        &self,
        calendar: i64,
        uid: &str,
        copy: ObjectCopy,
    ) -> Result<Option<(ObjectInfo, Vec<CalendarItem>)>> {
        calendar_items::object(&self.conn, calendar, uid, copy)
    }

    fn account_calendars(&self, account: AccountId) -> Result<Vec<(i64, CalendarInfo)>> {
        let calendars = self.calendars()?.into_iter();
        Ok(calendars
            .filter(|c| c.account == account)
            .map(|c| {
                let info = CalendarInfo {
                    remote_id: c.remote_id,
                    name: c.name,
                    primary: c.primary,
                    writable: c.writable,
                    color: c.color,
                    // The store keeps no zone for a calendar.
                    timezone: None,
                };
                (c.id, info)
            })
            .collect())
    }

    fn add_account(&mut self, account: &Account) -> Result<AccountId> {
        let tx = self.conn.savepoint().db()?;
        let id = tx
            .query_row(
                "INSERT INTO accounts (address, name, tone, settings)
                 VALUES (?, ?, ?, ?) RETURNING id",
                params![
                    account.address,
                    account.name,
                    account.tone,
                    codec::json(&account.settings)?,
                ],
                |r| r.get(0).map(AccountId),
            )
            .db()?;
        accounts::save_services(&tx, id, account)?;
        tx.commit().db()?;
        Ok(id)
    }

    fn accounts(&self) -> Result<Vec<Account>> {
        accounts::all(&self.conn)
    }

    fn remove_account(&mut self, id: AccountId) -> Result<()> {
        let tx = self.conn.savepoint().db()?;
        require_account(&tx, id)?;
        tx.execute(
            "DELETE FROM message_fts WHERE rowid IN (SELECT id FROM messages WHERE account = ?)",
            [id.0],
        )
        .db()?;
        tx.execute("DELETE FROM messages WHERE account = ?", [id.0])
            .db()?;
        tx.execute("DELETE FROM accounts WHERE id = ?", [id.0])
            .db()?;
        tx.commit().db()
    }

    fn clear_account_calendars(&mut self, account: AccountId) -> Result<()> {
        let tx = self.conn.savepoint().db()?;
        tx.execute(
            "DELETE FROM calendar_seen_horizons WHERE calendar IN (SELECT id FROM calendars WHERE account = ?)",
            [account.0],
        )
        .db()?;
        tx.execute("DELETE FROM calendars WHERE account = ?", [account.0])
            .db()?;
        tx.execute(
            "DELETE FROM calendar_checkpoints WHERE account = ?",
            [account.0],
        )
        .db()?;
        tx.commit().db()
    }

    fn update_accounts(&mut self, accounts: &[Account]) -> Result<()> {
        let tx = self.conn.savepoint().db()?;
        for account in accounts {
            let changed = tx
                .execute(
                    "UPDATE accounts SET name = ?, tone = ?, settings = ? WHERE id = ?",
                    params![
                        account.name,
                        account.tone,
                        codec::json(&account.settings)?,
                        account.id.0
                    ],
                )
                .db()?;
            if changed == 0 {
                return Err(Error::NotFound(format!("account {}", account.id.0)));
            }
            accounts::save_services(&tx, account.id, account)?;
        }
        tx.commit().db()
    }

    fn set_folders(&mut self, account: AccountId, folders: &[RemoteFolder]) -> Result<Vec<Folder>> {
        let tx = self.conn.savepoint().db()?;
        require_account(&tx, account)?;
        let mut saved = Vec::with_capacity(folders.len());
        {
            let mut upsert = tx
                .prepare_cached(
                    "INSERT INTO folders (account, remote_id, name, role) VALUES (?, ?, ?, ?)
                     ON CONFLICT (account, remote_id)
                     DO UPDATE SET name = excluded.name, role = excluded.role
                     RETURNING id",
                )
                .db()?;
            for f in folders {
                let id = upsert
                    .query_row(
                        params![account.0, f.remote_id, f.name, f.role.map(codec::role)],
                        |r| r.get(0),
                    )
                    .db()?;
                saved.push(Folder {
                    id: FolderId(id),
                    account,
                    remote_id: f.remote_id.clone(),
                    name: f.name.clone(),
                    role: f.role,
                });
            }
        }
        let keep: Vec<i64> = saved.iter().map(|f| f.id.0).collect();
        tx.execute(
            "DELETE FROM folders WHERE account = ? AND id NOT IN (SELECT value FROM json_each(?))",
            params![account.0, codec::json(&keep)?],
        )
        .db()?;
        tx.commit().db()?;
        Ok(saved)
    }

    fn folders(&self, account: AccountId) -> Result<Vec<Folder>> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT id, remote_id, name, role FROM folders WHERE account = ? ORDER BY id",
            )
            .db()?;
        stmt.query_map([account.0], |r| {
            Ok(Folder {
                id: FolderId(r.get(0)?),
                account,
                remote_id: r.get(1)?,
                name: r.get(2)?,
                role: r.get::<_, Option<Column<_>>>(3)?.map(|c| c.0),
            })
        })
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
    }

    fn upsert_message(&mut self, meta: &MessageMeta, body: &MessageBody) -> Result<MessageId> {
        Ok(self.save(std::iter::once((meta, body)))?[0])
    }

    fn upsert_messages(
        &mut self,
        messages: &[(MessageMeta, MessageBody)],
    ) -> Result<Vec<MessageId>> {
        self.save(messages.iter().map(|(meta, body)| (meta, body)))
    }

    fn set_body(
        &mut self,
        account: AccountId,
        remote_id: &str,
        attachments: &[AttachmentInfo],
        body: &MessageBody,
    ) -> Result<()> {
        let tx = self.conn.savepoint().db()?;
        if !messages::set_body(&tx, account, remote_id, attachments, body)? {
            return Err(not_found(remote_id));
        }
        tx.commit().db()
    }

    fn missing_bodies(&self, account: AccountId, limit: u32) -> Result<Vec<(String, u64)>> {
        messages::recent_messages(&self.conn, account, None, limit, true)
    }
    fn missing_thread_bodies(
        &self,
        thread: ThreadId,
        ids: Option<&[MessageId]>,
    ) -> Result<Vec<(MessageId, AccountId, String)>> {
        let ids = ids.map(codec::json).transpose()?;
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT id, account, remote_id FROM messages WHERE thread=?1 AND body_missing
             AND (?2 IS NULL OR id IN (SELECT value FROM json_each(?2))) ORDER BY date, id",
            )
            .db()?;
        stmt.query_map(params![thread.0, ids], |r| {
            Ok((MessageId(r.get(0)?), AccountId(r.get(1)?), r.get(2)?))
        })
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
    }
    fn body_missing(&self, account: AccountId, remote_id: &str) -> Result<bool> {
        self.conn.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE account = ? AND remote_id = ? AND body_missing)",
        ).db()?.query_row(params![account.0, remote_id], |row| row.get(0)).db()
    }
    fn folder_head(&self, account: AccountId, folder: &str, limit: u32) -> Result<Vec<String>> {
        Ok(
            messages::recent_messages(&self.conn, account, Some(folder), limit, false)?
                .into_iter()
                .map(|(id, _)| id)
                .collect(),
        )
    }
    fn missing_folder_bodies(
        &self,
        account: AccountId,
        folder: &str,
        limit: u32,
    ) -> Result<Vec<(String, u64)>> {
        messages::recent_messages(&self.conn, account, Some(folder), limit, true)
    }

    fn message_state(
        &self,
        account: AccountId,
        remote: &str,
    ) -> Result<Option<(Flags, Vec<FolderId>)>> {
        let row = self
            .conn
            .query_row(
                "SELECT id, seen, starred, answered, draft FROM messages
            WHERE account = ? AND remote_id = ?",
                params![account.0, remote],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        Flags {
                            seen: r.get(1)?,
                            starred: r.get(2)?,
                            answered: r.get(3)?,
                            draft: r.get(4)?,
                        },
                    ))
                },
            )
            .optional()
            .db()?;
        let Some((id, flags)) = row else {
            return Ok(None);
        };
        let folders = self
            .conn
            .prepare_cached("SELECT folder FROM message_folders WHERE message = ? ORDER BY folder")
            .db()?
            .query_map([id], |r| r.get(0).map(FolderId))
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()?;
        Ok(Some((flags, folders)))
    }

    fn set_flags(&mut self, account: AccountId, remote_id: &str, flags: Flags) -> Result<()> {
        let tx = self.conn.savepoint().db()?;
        // An Account on the Gmail API or Graph keeps a saved answered flag (`keeps_answered`).
        let thread = tx
            .query_row(
                "UPDATE messages SET seen = ?1, starred = ?2, draft = ?4,
                     answered = ?3 OR (answered AND (SELECT json_extract(mail, '$.backend')
                         FROM accounts WHERE id = ?5) IN ('gmail_rest', 'graph'))
                 WHERE account = ?5 AND remote_id = ?6 RETURNING thread",
                params![
                    flags.seen,
                    flags.starred,
                    flags.answered,
                    flags.draft,
                    account.0,
                    remote_id
                ],
                |r| r.get(0).map(ThreadId),
            )
            .optional()
            .db()?
            .ok_or_else(|| not_found(remote_id))?;
        threading::refresh(&tx, thread)?;
        tx.commit().db()
    }

    fn set_message_folders(
        &mut self,
        account: AccountId,
        remote_id: &str,
        folders: &[FolderId],
    ) -> Result<()> {
        let tx = self.conn.savepoint().db()?;
        let (id, _) =
            messages::find(&tx, account, remote_id)?.ok_or_else(|| not_found(remote_id))?;
        messages::set_folders(&tx, account, id, folders)?;
        tx.commit().db()
    }

    fn delete_message(&mut self, account: AccountId, remote_id: &str) -> Result<()> {
        let tx = self.conn.savepoint().db()?;
        let (id, thread) =
            messages::find(&tx, account, remote_id)?.ok_or_else(|| not_found(remote_id))?;
        messages::delete(&tx, id)?;
        threading::refresh(&tx, thread)?;
        tx.commit().db()
    }

    fn rename_message(&mut self, account: AccountId, old: &str, new: &str) -> Result<()> {
        let tx = self.conn.savepoint().db()?;
        let (id, thread) = messages::find(&tx, account, old)?.ok_or_else(|| not_found(old))?;
        if old == new {
            return Ok(());
        }
        if let Some((dest, _)) = messages::find(&tx, account, new)? {
            // A foreground folder read can see the new UID before the move returns.
            // Keep its flags and folders, and fill only the body it has not downloaded.
            let needs_body: bool = tx
                .query_row(
                    "SELECT body_missing FROM messages WHERE id = ?",
                    [dest.0],
                    |r| r.get(0),
                )
                .db()?;
            if needs_body
                && let Some((_, meta, body)) = messages::by_id(&tx, id)?
                && !body.missing
            {
                messages::set_body(&tx, account, new, &meta.attachments, &body)?;
            }
            messages::delete(&tx, id)?;
            threading::refresh(&tx, thread)?;
        } else {
            tx.execute(
                "UPDATE messages SET remote_id = ? WHERE id = ?",
                params![new, id.0],
            )
            .db()?;
        }
        tx.commit().db()
    }

    fn search_ids(&self, q: &Query) -> Result<Vec<ThreadId>> {
        search::ids(&self.conn, q)
    }
    fn cached_search(&self, account: AccountId, query: &Query) -> Result<Option<CachedSearch>> {
        self.conn
            .prepare_cached(
                "SELECT remote_ids, result_limit, more, fetched_at FROM server_searches
             WHERE account = ? AND query = ?",
            )
            .db()?
            .query_row(params![account.0, codec::json(query)?], |row| {
                let limit = row.get::<_, i64>(1)?;
                Ok(CachedSearch {
                    remote_ids: row.get::<_, Json<Vec<String>>>(0)?.0,
                    limit: usize::try_from(limit)
                        .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(1, limit))?,
                    more: row.get(2)?,
                    fetched_at: row.get(3)?,
                })
            })
            .optional()
            .db()
    }

    fn save_search(
        &mut self,
        account: AccountId,
        query: &Query,
        page: &CachedSearch,
    ) -> Result<()> {
        let tx = self.conn.savepoint().db()?;
        // Replacing gives refreshed pages a new rowid for timestamp ties. A slow older
        // response must not overwrite a newer result. Prefer the wider page when two
        // requests for the same query share a timestamp.
        tx.execute(
            "INSERT OR REPLACE INTO server_searches
                 (account, query, remote_ids, result_limit, more, fetched_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE NOT EXISTS (
                 SELECT 1 FROM server_searches WHERE account = ?1 AND query = ?2
                 AND (fetched_at > ?6 OR (fetched_at = ?6 AND result_limit > ?4))
             )",
            params![
                account.0,
                codec::json(query)?,
                codec::json(&page.remote_ids)?,
                i64::try_from(page.limit)
                    .map_err(|_| Error::Invalid("Search result limit is too large.".into()))?,
                page.more,
                page.fetched_at
            ],
        )
        .db()?;
        tx.execute(
            "DELETE FROM server_searches WHERE rowid IN (
                 SELECT rowid FROM server_searches WHERE account = ?1
                 ORDER BY fetched_at DESC, rowid DESC LIMIT -1 OFFSET 32
             )",
            [account.0],
        )
        .db()?;
        tx.commit().db()
    }

    fn existing_remote_ids(&self, account: AccountId, ids: &[String]) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT remote_id FROM messages WHERE account = ?1
             AND remote_id IN (SELECT value FROM json_each(?2))",
            )
            .db()?;
        stmt.query_map(params![account.0, codec::json(ids)?], |r| r.get(0))
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()
    }

    fn matching_thread_ids(&self, q: &Query, ids: &[ThreadId]) -> Result<Vec<ThreadId>> {
        search::matching_ids(&self.conn, q, ids)
    }
    fn thread_rows(&self, ids: &[ThreadId]) -> Result<Vec<ThreadRow>> {
        search::by_id(&self.conn, ids)
    }
    fn threads_for_remote(&self, account: AccountId, ids: &[String]) -> Result<Vec<ThreadId>> {
        search::for_remote(&self.conn, account, ids)
    }
    fn threads(&self, query: &Query, page: Page) -> Result<Vec<ThreadRow>> {
        search::threads(&self.conn, query, page)
    }

    fn count(&self, query: &Query) -> Result<Count> {
        search::count(&self.conn, query)
    }

    fn thread(&self, id: ThreadId) -> Result<Vec<(MessageMeta, MessageBody)>> {
        let messages = messages::in_thread(&self.conn, id)?;
        if messages.is_empty() {
            return Err(Error::NotFound(format!("thread {}", id.0)));
        }
        Ok(messages)
    }

    fn remote_ids(&self, account: AccountId) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT remote_id FROM messages WHERE account = ? ORDER BY id")
            .db()?;
        stmt.query_map([account.0], |r| r.get(0))
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()
    }

    fn remote_ids_since(&self, account: AccountId, since: Timestamp) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT remote_id FROM messages WHERE account = ? AND date >= ? ORDER BY id",
            )
            .db()?;
        stmt.query_map(params![account.0, since], |r| r.get(0))
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()
    }

    fn draft_counts(
        &self,
        copies: &[(AccountId, String, String)],
    ) -> Result<Vec<(AccountId, u32)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT m.account, COUNT(*) FROM messages m WHERE m.id IN (
                SELECT mf.message FROM folders f JOIN message_folders mf ON mf.folder=f.id
                WHERE f.role='drafts'
             ) AND (m.account, COALESCE(m.message_id,''), m.remote_id) NOT IN (
                SELECT json_extract(value,'$[0]'), json_extract(value,'$[1]'), json_extract(value,'$[2]')
                FROM json_each(?1)
             ) AND (m.account,m.remote_id) NOT IN (
                SELECT json_extract(value,'$[0]'), json_extract(value,'$[2]')
                FROM json_each(?1) WHERE json_extract(value,'$[1]')=''
             ) GROUP BY m.account"
        ).db()?;
        stmt.query_map([codec::json(copies)?], |r| {
            Ok((AccountId(r.get(0)?), r.get(1)?))
        })
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
    }

    fn draft_headers(&self, account: Option<AccountId>, limit: u32) -> Result<Vec<DraftHeader>> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT m.id, m.account, m.message_id, m.to_list, m.subject, m.snippet, m.date, m.remote_id
             FROM messages m WHERE m.id IN (
                 SELECT mf.message FROM folders f JOIN message_folders mf ON mf.folder = f.id
                 WHERE f.role = 'drafts' AND (?1 IS NULL OR f.account = ?1)
             ) ORDER BY m.date DESC, m.id DESC LIMIT ?2",
            )
            .db()?;
        stmt.query_map(params![account.map(|id| id.0), limit], |r| {
            Ok(DraftHeader {
                remote_id: r.get(7)?,
                id: MessageId(r.get(0)?),
                account: AccountId(r.get(1)?),
                message_id: r.get(2)?,
                to: r.get::<_, codec::Json<_>>(3)?.0,
                subject: r.get(4)?,
                snippet: r.get(5)?,
                date: r.get(6)?,
            })
        })
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
    }

    fn notification_mail(
        &self,
        account: AccountId,
        ids: &[MessageId],
    ) -> Result<Vec<NoticeMessage>> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT m.id, m.thread, m.sender, m.subject, m.date, m.automated FROM messages m
             WHERE m.id IN (SELECT value FROM json_each(?2)) AND m.account = ?1
               AND NOT (m.seen OR m.draft)
               AND NOT EXISTS (SELECT 1 FROM accounts a
                    WHERE a.address = json_extract(m.sender, '$.email') COLLATE NOCASE)
               AND EXISTS (SELECT 1 FROM message_folders mf JOIN folders f ON f.id = mf.folder
                    WHERE mf.message = m.id AND f.role = 'inbox')
               AND NOT EXISTS (SELECT 1 FROM message_folders mf JOIN folders f ON f.id = mf.folder
                    WHERE mf.message = m.id AND f.role IN ('spam', 'trash'))
             ORDER BY m.date DESC, m.id DESC",
            )
            .db()?;
        stmt.query_map(params![account.0, codec::json(&ids)?], |row| {
            Ok(NoticeMessage {
                id: MessageId(row.get(0)?),
                thread: ThreadId(row.get(1)?),
                from: row.get::<_, Json<_>>(2)?.0,
                subject: row.get(3)?,
                date: row.get(4)?,
                automated: row.get(5)?,
            })
        })
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
    }

    fn message(&self, id: MessageId) -> Result<(ThreadId, MessageMeta, MessageBody)> {
        messages::by_id(&self.conn, id)?.ok_or_else(|| Error::NotFound(format!("message {}", id.0)))
    }

    fn cursor(&self, account: AccountId) -> Result<Option<SyncCursor>> {
        self.conn
            .query_row(
                "SELECT cursor FROM accounts WHERE id = ?",
                [account.0],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .db()?
            .ok_or_else(|| account_not_found(account))
            .map(|c| c.map(SyncCursor))
    }

    fn set_cursor(&mut self, account: AccountId, cursor: &SyncCursor) -> Result<()> {
        let changed = self
            .conn
            .execute(
                "UPDATE accounts SET cursor = ? WHERE id = ?",
                params![cursor.0, account.0],
            )
            .db()?;
        if changed == 0 {
            return Err(account_not_found(account));
        }
        Ok(())
    }

    fn cached_file(
        &mut self,
        message: MessageId,
        part: &str,
        kind: CachedKind,
        now: Timestamp,
    ) -> Result<Option<CachedFile>> {
        files::get(&self.conn, message, part, kind, now)
    }

    fn add_cached_file(&mut self, file: &CachedFile, now: Timestamp) -> Result<()> {
        files::add(&self.conn, file, now)
    }

    fn forget_cached_file(
        &mut self,
        message: MessageId,
        part: &str,
        kind: CachedKind,
    ) -> Result<()> {
        files::forget(&self.conn, message, part, kind)
    }

    fn evict_cached_files(&mut self, cap: u64, keep: (MessageId, &str)) -> Result<Vec<String>> {
        let tx = self.conn.savepoint().db()?;
        let gone = files::evict(&tx, cap, keep)?;
        tx.commit().db()?;
        Ok(gone)
    }

    fn cached_paths(&self) -> Result<Vec<String>> {
        files::paths(&self.conn)
    }

    fn uncached_attachments(
        &self,
        account: AccountId,
        since: Timestamp,
        max_size: u64,
        limit: u32,
    ) -> Result<Vec<(MessageId, AttachmentInfo)>> {
        files::uncached(&self.conn, account, since, max_size, limit)
    }
}

/// Switches the database to WAL. SQLite does not wait for the lock this needs, so while another
/// connection makes the same new database, it tries again for up to 5 s (rusqlite's busy
/// timeout).
fn use_wal(conn: &Connection) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0)) {
            Err(e)
                if e.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            result => return result.map(drop).db(),
        }
    }
}

fn require_account(conn: &Connection, id: AccountId) -> Result<()> {
    conn.prepare_cached("SELECT 1 FROM accounts WHERE id = ?")
        .db()?
        .query_row([id.0], |_| Ok(()))
        .optional()
        .db()?
        .ok_or_else(|| account_not_found(id))
}

/// Whether the Account's source reports no answered state, so the store keeps the local one
/// (set when a reply is sent): the Gmail API (`Flags::answered`) and Graph, whose v1.0 message
/// has no such field.
fn keeps_answered(conn: &Connection, id: AccountId) -> Result<bool> {
    conn.prepare_cached("SELECT mail FROM accounts WHERE id = ?")
        .db()?
        .query_row([id.0], |r| r.get::<_, Json<ServiceConfig<MailBackend>>>(0))
        .optional()
        .db()?
        .map(|mail| matches!(mail.0.backend, MailBackend::GmailRest | MailBackend::Graph))
        .ok_or_else(|| account_not_found(id))
}

fn account_not_found(id: AccountId) -> Error {
    Error::NotFound(format!("account {}", id.0))
}

fn not_found(remote_id: &str) -> Error {
    Error::NotFound(format!("message {remote_id}"))
}

/// SQLite errors as [`Error::Storage`].
trait Db<T> {
    fn db(self) -> Result<T>;
}

impl<T> Db<T> for rusqlite::Result<T> {
    fn db(self) -> Result<T> {
        self.map_err(|e| Error::Storage(e.to_string()))
    }
}
