//! A `Store` that fails on purpose, over a real `SqliteStore`.

use hyperbox_core::contract::calendar::{
    ActionEnd, CalendarCheckpoint, CalendarCursor, CalendarInfo, CalendarItem, CalendarRange,
    CalendarSync, CalendarUpdate, Conflict, EventAction, FailedCalendar, LocalChange, NextAction,
    ObjectInfo,
};
use std::sync::{Arc, Mutex};

use hyperbox_core::contract::model::{
    Account, AccountId, AttachmentInfo, Flags, FolderId, MessageBody, MessageId, MessageMeta,
    ThreadId, ThreadRow, Timestamp,
};
use hyperbox_core::contract::query::Query;
use hyperbox_core::contract::source::{RemoteFolder, SyncCursor};
use hyperbox_core::contract::store::{
    CachedFile, CachedKind, CachedSearch, Count, ObjectCopy, Page, Store,
};
use hyperbox_core::contract::{Error, Result};
use hyperbox_store::SqliteStore;
use tempfile::TempDir;

/// A store that fails on purpose: `set_message_folders` for one `remote_id`, and `message`.
pub struct FailingStore {
    pub inner: SqliteStore,
    pub folders_fail_for: Arc<Mutex<Option<String>>>,
    pub message_fails: Arc<Mutex<bool>>,
    pub flags_fail: Arc<Mutex<bool>>,
    /// Called before and after a successful flags write to simulate abrupt process exit.
    pub flags_write_hook: Option<Box<dyn Fn(Flags, bool) + Send>>,
    pub rename_write_hook: Option<Box<dyn Fn(bool) + Send>>,
    /// The next `remote_ids` fails (a crash before the sweep).
    pub remote_ids_fail_once: Arc<Mutex<bool>>,
    /// `remove_account` fails (a full disk while an Account is removed).
    pub remove_fails: Arc<Mutex<bool>>,
}

impl Default for FailingStore {
    fn default() -> Self {
        Self::new()
    }
}

impl FailingStore {
    pub fn new() -> Self {
        Self {
            inner: SqliteStore::in_memory().unwrap(),
            folders_fail_for: Arc::default(),
            message_fails: Arc::default(),
            flags_fail: Arc::default(),
            flags_write_hook: None,
            rename_write_hook: None,
            remote_ids_fail_once: Arc::default(),
            remove_fails: Arc::default(),
        }
    }

    /// On a database file, for tests that restart.
    pub fn on(path: std::path::PathBuf) -> Self {
        Self {
            inner: SqliteStore::open(path).unwrap(),
            ..Self::new()
        }
    }
}

impl Store for FailingStore {
    fn begin_calendar_sync(
        &mut self,
        account: AccountId,
        range: CalendarRange,
    ) -> Result<CalendarSync> {
        self.inner.begin_calendar_sync(account, range)
    }

    fn apply_calendar_refresh(
        &mut self,
        sync: &CalendarSync,
        updates: &[CalendarUpdate],
        failed: &[FailedCalendar],
    ) -> Result<bool> {
        self.inner.apply_calendar_refresh(sync, updates, failed)
    }

    fn calendar_cursors(
        &self,
        account: AccountId,
    ) -> Result<std::collections::HashMap<String, CalendarCursor>> {
        self.inner.calendar_cursors(account)
    }

    fn calendar_checkpoint(&self, account: AccountId) -> Result<Option<CalendarCheckpoint>> {
        self.inner.calendar_checkpoint(account)
    }

    fn save_calendar_checkpoint(&mut self, checkpoint: &CalendarCheckpoint) -> Result<bool> {
        self.inner.save_calendar_checkpoint(checkpoint)
    }

    fn queue_calendar_action(
        &mut self,
        calendar: i64,
        action: &EventAction,
        change: LocalChange,
    ) -> Result<()> {
        self.inner.queue_calendar_action(calendar, action, change)
    }

    fn next_calendar_action(&self, account: AccountId, now_ms: i64) -> Result<NextAction> {
        self.inner.next_calendar_action(account, now_ms)
    }

    fn queued_calendar_requests(&self, account: AccountId) -> Result<Vec<String>> {
        self.inner.queued_calendar_requests(account)
    }

    fn start_calendar_action(&mut self, id: i64) -> Result<()> {
        self.inner.start_calendar_action(id)
    }

    fn retry_calendar_action(&mut self, id: i64, not_before_ms: i64) -> Result<()> {
        self.inner.retry_calendar_action(id, not_before_ms)
    }

    fn finish_calendar_action(&mut self, id: i64, end: ActionEnd) -> Result<Vec<String>> {
        self.inner.finish_calendar_action(id, end)
    }

    fn calendar_conflict(&self, calendar: i64, uid: &str) -> Result<Option<Conflict>> {
        self.inner.calendar_conflict(calendar, uid)
    }

    fn account_calendars(&self, account: AccountId) -> Result<Vec<(i64, CalendarInfo)>> {
        self.inner.account_calendars(account)
    }

    fn calendar_object(
        &self,
        calendar: i64,
        uid: &str,
        copy: ObjectCopy,
    ) -> Result<Option<(ObjectInfo, Vec<CalendarItem>)>> {
        self.inner.calendar_object(calendar, uid, copy)
    }

    fn add_account(&mut self, a: &Account) -> Result<AccountId> {
        self.inner.add_account(a)
    }
    fn accounts(&self) -> Result<Vec<Account>> {
        self.inner.accounts()
    }
    fn remove_account(&mut self, id: AccountId) -> Result<()> {
        if *self.remove_fails.lock().unwrap() {
            return Err(Error::Storage("disk full".into()));
        }
        self.inner.remove_account(id)
    }
    fn clear_account_calendars(&mut self, id: AccountId) -> Result<()> {
        self.inner.clear_account_calendars(id)
    }
    fn update_accounts(&mut self, a: &[Account]) -> Result<()> {
        self.inner.update_accounts(a)
    }
    fn set_folders(
        &mut self,
        a: AccountId,
        f: &[RemoteFolder],
    ) -> Result<Vec<hyperbox_core::contract::model::Folder>> {
        self.inner.set_folders(a, f)
    }
    fn folders(&self, a: AccountId) -> Result<Vec<hyperbox_core::contract::model::Folder>> {
        self.inner.folders(a)
    }
    fn upsert_message(
        &mut self,
        m: &MessageMeta,
        b: &hyperbox_core::contract::model::MessageBody,
    ) -> Result<MessageId> {
        self.inner.upsert_message(m, b)
    }
    fn upsert_messages(
        &mut self,
        m: &[(MessageMeta, hyperbox_core::contract::model::MessageBody)],
    ) -> Result<Vec<MessageId>> {
        self.inner.upsert_messages(m)
    }
    fn set_body(
        &mut self,
        a: AccountId,
        r: &str,
        files: &[AttachmentInfo],
        b: &MessageBody,
    ) -> Result<()> {
        self.inner.set_body(a, r, files, b)
    }
    fn missing_thread_bodies(
        &self,
        thread: ThreadId,
        ids: Option<&[MessageId]>,
    ) -> Result<Vec<(MessageId, AccountId, String)>> {
        self.inner.missing_thread_bodies(thread, ids)
    }
    fn missing_bodies(&self, a: AccountId, limit: u32) -> Result<Vec<(String, u64)>> {
        self.inner.missing_bodies(a, limit)
    }
    fn folder_head(&self, account: AccountId, folder: &str, limit: u32) -> Result<Vec<String>> {
        self.inner.folder_head(account, folder, limit)
    }
    fn missing_folder_bodies(
        &self,
        a: AccountId,
        folder: &str,
        limit: u32,
    ) -> Result<Vec<(String, u64)>> {
        self.inner.missing_folder_bodies(a, folder, limit)
    }
    fn remote_ids_since(&self, a: AccountId, since: Timestamp) -> Result<Vec<String>> {
        self.inner.remote_ids_since(a, since)
    }
    fn set_flags(&mut self, a: AccountId, r: &str, f: Flags) -> Result<()> {
        if *self.flags_fail.lock().unwrap() {
            return Err(Error::Storage("disk full".into()));
        }
        if let Some(hook) = &self.flags_write_hook {
            hook(f, false);
        }
        self.inner.set_flags(a, r, f)?;
        if let Some(hook) = &self.flags_write_hook {
            hook(f, true);
        }
        Ok(())
    }
    fn set_message_folders(&mut self, a: AccountId, r: &str, f: &[FolderId]) -> Result<()> {
        if self.folders_fail_for.lock().unwrap().as_deref() == Some(r) {
            return Err(Error::Storage("disk full".into()));
        }
        self.inner.set_message_folders(a, r, f)
    }
    fn delete_message(&mut self, a: AccountId, r: &str) -> Result<()> {
        self.inner.delete_message(a, r)
    }
    fn rename_message(&mut self, a: AccountId, old: &str, new: &str) -> Result<()> {
        if let Some(hook) = &self.rename_write_hook {
            hook(false);
        }
        self.inner.rename_message(a, old, new)?;
        if let Some(hook) = &self.rename_write_hook {
            hook(true);
        }
        Ok(())
    }
    fn search_ids(&self, q: &Query) -> Result<Vec<ThreadId>> {
        self.inner.search_ids(q)
    }
    fn cached_search(&self, account: AccountId, query: &Query) -> Result<Option<CachedSearch>> {
        self.inner.cached_search(account, query)
    }
    fn save_search(
        &mut self,
        account: AccountId,
        query: &Query,
        page: &CachedSearch,
    ) -> Result<()> {
        self.inner.save_search(account, query, page)
    }
    fn existing_remote_ids(&self, account: AccountId, ids: &[String]) -> Result<Vec<String>> {
        self.inner.existing_remote_ids(account, ids)
    }
    fn matching_thread_ids(&self, q: &Query, ids: &[ThreadId]) -> Result<Vec<ThreadId>> {
        self.inner.matching_thread_ids(q, ids)
    }
    fn thread_rows(&self, ids: &[ThreadId]) -> Result<Vec<ThreadRow>> {
        self.inner.thread_rows(ids)
    }
    fn threads_for_remote(&self, account: AccountId, ids: &[String]) -> Result<Vec<ThreadId>> {
        self.inner.threads_for_remote(account, ids)
    }
    fn threads(&self, q: &Query, p: Page) -> Result<Vec<ThreadRow>> {
        self.inner.threads(q, p)
    }
    fn count(&self, q: &Query) -> Result<Count> {
        self.inner.count(q)
    }
    fn thread(
        &self,
        id: ThreadId,
    ) -> Result<Vec<(MessageMeta, hyperbox_core::contract::model::MessageBody)>> {
        self.inner.thread(id)
    }
    fn draft_counts(
        &self,
        copies: &[(AccountId, String, String)],
    ) -> Result<Vec<(AccountId, u32)>> {
        self.inner.draft_counts(copies)
    }
    fn draft_headers(
        &self,
        account: Option<AccountId>,
        limit: u32,
    ) -> Result<Vec<hyperbox_core::contract::store::DraftHeader>> {
        self.inner.draft_headers(account, limit)
    }
    fn notification_mail(
        &self,
        account: AccountId,
        ids: &[MessageId],
    ) -> Result<Vec<hyperbox_core::contract::store::NoticeMessage>> {
        self.inner.notification_mail(account, ids)
    }
    fn message(
        &self,
        id: MessageId,
    ) -> Result<(
        ThreadId,
        MessageMeta,
        hyperbox_core::contract::model::MessageBody,
    )> {
        if *self.message_fails.lock().unwrap() {
            return Err(Error::Storage("disk full".into()));
        }
        self.inner.message(id)
    }
    fn message_state(
        &self,
        account: AccountId,
        remote: &str,
    ) -> Result<Option<(Flags, Vec<FolderId>)>> {
        self.inner.message_state(account, remote)
    }
    fn remote_ids(&self, a: AccountId) -> Result<Vec<String>> {
        if std::mem::take(&mut *self.remote_ids_fail_once.lock().unwrap()) {
            return Err(Error::Storage("crash before sweep".into()));
        }
        self.inner.remote_ids(a)
    }
    fn cursor(&self, a: AccountId) -> Result<Option<SyncCursor>> {
        self.inner.cursor(a)
    }
    fn set_cursor(&mut self, a: AccountId, c: &SyncCursor) -> Result<()> {
        self.inner.set_cursor(a, c)
    }
    fn cached_file(
        &mut self,
        m: MessageId,
        part: &str,
        kind: CachedKind,
        now: Timestamp,
    ) -> Result<Option<CachedFile>> {
        self.inner.cached_file(m, part, kind, now)
    }
    fn add_cached_file(&mut self, file: &CachedFile, now: Timestamp) -> Result<()> {
        self.inner.add_cached_file(file, now)
    }
    fn forget_cached_file(&mut self, m: MessageId, part: &str, kind: CachedKind) -> Result<()> {
        self.inner.forget_cached_file(m, part, kind)
    }
    fn evict_cached_files(&mut self, cap: u64, keep: (MessageId, &str)) -> Result<Vec<String>> {
        self.inner.evict_cached_files(cap, keep)
    }
    fn cached_paths(&self) -> Result<Vec<String>> {
        self.inner.cached_paths()
    }
    fn uncached_attachments(
        &self,
        a: AccountId,
        since: Timestamp,
        max_size: u64,
        limit: u32,
    ) -> Result<Vec<(MessageId, AttachmentInfo)>> {
        self.inner.uncached_attachments(a, since, max_size, limit)
    }
}

/// Opens a file store, for tests that restart the engine.
pub fn file_store(dir: &TempDir) -> Box<dyn Store> {
    Box::new(SqliteStore::open(dir.path().join("mail.sqlite3")).unwrap())
}
