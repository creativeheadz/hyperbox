//! The local database (`hyperbox-store`: rusqlite with FTS5). Local-first: the UI reads only from
//! here, and a user action changes the store first, then goes to the server as an [`Action`].
//!
//! [`Action`]: super::source::Action

use super::Result;
use super::calendar::{
    ActionEnd, CalendarCheckpoint, CalendarCursor, CalendarInfo, CalendarItem, CalendarRange,
    CalendarSync, CalendarUpdate, Conflict, EventAction, FailedCalendar, LocalChange, NextAction,
    ObjectInfo,
};
use super::model::{
    Account, AccountId, Address, AttachmentInfo, Flags, Folder, FolderId, MessageBody, MessageId,
    MessageMeta, ThreadId, ThreadRow, Timestamp,
};
use super::query::Query;
use super::source::{RemoteFolder, SyncCursor};

/// One page of a mail list, newest first. `before` is the last row of the previous page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    pub before: Option<(Timestamp, ThreadId)>,
    pub limit: u32,
}

/// A cached Drafts mailbox entry. Several drafts can belong to one thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftHeader {
    pub remote_id: String,
    pub id: MessageId,
    pub account: AccountId,
    pub message_id: Option<String>,
    pub to: Vec<Address>,
    pub subject: String,
    pub snippet: String,
    pub date: Timestamp,
}

/// How many Threads match a query, and how many of them are unread (contract v9).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Count {
    pub threads: u32,
    /// Threads with any unread Message, as a list row shows them.
    pub unread: u32,
}

/// The last successful server search for one account and parsed query. IDs retain provider
/// order and can include matches whose bodies have not been downloaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedSearch {
    pub remote_ids: Vec<String>,
    /// The maximum number of hits the provider was asked for.
    pub limit: usize,
    pub more: bool,
    /// When this result was fetched, in Unix seconds.
    pub fetched_at: i64,
}

/// The header fields a desktop notification can display, in newest-first order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeMessage {
    pub id: MessageId,
    pub thread: ThreadId,
    pub from: Address,
    pub subject: String,
    pub date: Timestamp,
    /// An Automated Message (`MessageMeta::automated`): "Mail from people" leaves it out.
    pub automated: bool,
}

/// What the attachment cache keeps for one attachment (contract v11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CachedKind {
    /// The attachment's bytes.
    File,
    /// A small PNG of its look (an image, the first page of a PDF), made on this computer.
    Thumbnail,
}

/// One file in the attachment cache (contract v11). The cache folder is the engine's; `path`
/// is relative to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedFile {
    pub message: MessageId,
    pub part: String,
    pub kind: CachedKind,
    pub path: String,
    /// Bytes on disk.
    pub size: u64,
}

/// Which copy of a calendar object [`Store::calendar_object`] reads (contract v16b).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectCopy {
    /// As the person sees it: with every queued change.
    Local,
    /// As the provider has it after the changes sent so far: each row a queued action holds as
    /// it was before the first of them, and the revision the first queued action is based on.
    /// The engine writes the next queued action over it.
    Sent,
}

/// Blocking: the sync engine and the bridge call it from worker threads.
pub trait Store: Send {
    fn begin_calendar_sync(
        &mut self,
        account: AccountId,
        range: CalendarRange,
    ) -> Result<CalendarSync>;

    fn apply_calendar_refresh(
        &mut self,
        sync: &CalendarSync,
        updates: &[CalendarUpdate],
        failed: &[FailedCalendar],
    ) -> Result<bool>;

    /// The published cursor of each of the account's calendars, by remote id (contract v15).
    fn calendar_cursors(
        &self,
        account: AccountId,
    ) -> Result<std::collections::HashMap<String, CalendarCursor>>;

    fn calendar_checkpoint(&self, account: AccountId) -> Result<Option<CalendarCheckpoint>>;

    fn save_calendar_checkpoint(&mut self, checkpoint: &CalendarCheckpoint) -> Result<bool>;

    /// Queues `action` on the local calendar `calendar` and makes its local change, in one
    /// transaction (contract v12b). A request that is already queued changes nothing.
    fn queue_calendar_action(
        &mut self,
        calendar: i64,
        action: &EventAction,
        change: LocalChange,
    ) -> Result<()>;

    /// The account's first due action, in queue order and one per event (contract v12b).
    fn next_calendar_action(&self, account: AccountId, now_ms: i64) -> Result<NextAction>;

    /// The requests of every queued action of the account, in queue order (contract v16b): a
    /// source that cannot write tells the app of each one that waits.
    fn queued_calendar_requests(&self, account: AccountId) -> Result<Vec<String>>;

    /// Notes a send before it starts: after a crash, the replay knows it may have arrived.
    fn start_calendar_action(&mut self, id: i64) -> Result<()>;

    /// The action waits until `not_before_ms` (Unix milliseconds).
    fn retry_calendar_action(&mut self, id: i64, not_before_ms: i64) -> Result<()>;

    /// Ends the action `id` (contract v16b). Returns the requests that ended with it: the
    /// action alone when applied; with a refusal or a conflict also every later action on its
    /// object.
    fn finish_calendar_action(&mut self, id: i64, end: ActionEnd) -> Result<Vec<String>>;

    /// The object `uid` of the local calendar `calendar` and its items (contract v16b, docs/adr
    /// 0016 D6); `None` when it is not stored, or `Local` and a queued action deleted it. A
    /// deleted occurrence of a master is an EXDATE of the master. A row that does not decode is
    /// `Storage`: a write without it would lose that event.
    fn calendar_object(
        &self,
        calendar: i64,
        uid: &str,
        copy: ObjectCopy,
    ) -> Result<Option<(ObjectInfo, Vec<CalendarItem>)>>;

    /// The account's calendars as the store keeps them (contract v16d): the local id with the
    /// provider's info (remote id, primary, writable). The engine finds the calendar that holds
    /// an object (`calendar_object`) and the account's primary calendar.
    fn account_calendars(&self, account: AccountId) -> Result<Vec<(i64, CalendarInfo)>>;

    /// Both copies of the object `uid` of the local calendar `calendar` while it is a conflict
    /// (contract v16c); `None` when it is not one (the person picked a copy).
    fn calendar_conflict(&self, calendar: i64, uid: &str) -> Result<Option<Conflict>>;

    /// Saves a new Account; `account.id` is ignored. Returns its id. `Error::Invalid` for an
    /// OAuth credential on a profile without an issuer.
    fn add_account(&mut self, account: &Account) -> Result<AccountId>;
    fn accounts(&self) -> Result<Vec<Account>>;
    /// Removes the Account and all its mail.
    fn remove_account(&mut self, id: AccountId) -> Result<()>;
    /// Removes all local calendars, events, sync cursors, and checkpoints for an Account
    /// without removing the Account itself.
    fn clear_account_calendars(&mut self, id: AccountId) -> Result<()>;
    /// Saves the Account's `name`, `tone` and `settings` (contract v9), and its services and
    /// semantics (contract v13). Its provider and address stay. `Error::NotFound` when the
    /// Account is gone; `Error::Invalid` for an OAuth credential on a profile without an issuer.
    fn update_account(&mut self, account: &Account) -> Result<()> {
        self.update_accounts(std::slice::from_ref(account))
    }
    /// Saves every change together. A failed color swap or sync-window change saves none.
    fn update_accounts(&mut self, accounts: &[Account]) -> Result<()>;

    /// Makes the Account's Folders match the server's list. Returns them with their ids.
    fn set_folders(&mut self, account: AccountId, folders: &[RemoteFolder]) -> Result<Vec<Folder>>;
    fn folders(&self, account: AccountId) -> Result<Vec<Folder>>;

    /// Saves a Message (new, or replaces the one with the same `remote_id` in its Account) and
    /// puts it in a Thread: the provider thread when there is one, else by Message-ID,
    /// In-Reply-To and References (docs/adr/0006). Indexes it for search.
    ///
    /// A `body` with [`MessageBody::missing`] (contract v8) saves the Message with its body not
    /// fetched; when the store has its body already, that body and its attachments stay.
    fn upsert_message(&mut self, meta: &MessageMeta, body: &MessageBody) -> Result<MessageId>;
    /// [`Store::upsert_message`] for many Messages in one transaction (a sync batch): all are
    /// saved, or none. Returns the ids in the same order.
    fn upsert_messages(
        &mut self,
        messages: &[(MessageMeta, MessageBody)],
    ) -> Result<Vec<MessageId>>;
    /// Saves the body of a Message saved without one, with the attachments that only the body
    /// shows, and indexes the body for search (contract v8). Saving it again replaces it.
    /// `Error::NotFound` when the Message is gone; `Error::Invalid` for a `missing` body.
    fn set_body(
        &mut self,
        account: AccountId,
        remote_id: &str,
        attachments: &[AttachmentInfo],
        body: &MessageBody,
    ) -> Result<()>;
    /// The Account's Messages without a body, newest first, at most `limit`: their `remote_id`
    /// and size in bytes (contract v8).
    fn missing_bodies(&self, account: AccountId, limit: u32) -> Result<Vec<(String, u64)>>;
    /// Missing bodies in this thread, optionally restricted to visible IDs. No body bytes are read.
    fn missing_thread_bodies(
        &self,
        thread: ThreadId,
        ids: Option<&[MessageId]>,
    ) -> Result<Vec<(MessageId, AccountId, String)>>;
    /// Whether this stored Message still needs a body. A removed Message needs no download.
    fn body_missing(&self, account: AccountId, remote_id: &str) -> Result<bool> {
        Ok(self
            .missing_bodies(account, u32::MAX)?
            .iter()
            .any(|(id, _)| id == remote_id))
    }
    /// The newest cached message IDs in a provider folder, for revalidating its visible head.
    fn folder_head(&self, account: AccountId, folder: &str, limit: u32) -> Result<Vec<String>>;
    /// As `missing_bodies`, restricted to the selected folder's remote id.
    fn missing_folder_bodies(
        &self,
        account: AccountId,
        folder: &str,
        limit: u32,
    ) -> Result<Vec<(String, u64)>>;
    /// Current flags and folder membership by provider ID, without loading the message body.
    /// An IMAP move can collide with a destination row that a foreground read already saved.
    fn message_state(
        &self,
        account: AccountId,
        remote: &str,
    ) -> Result<Option<(Flags, Vec<FolderId>)>>;
    fn set_flags(&mut self, account: AccountId, remote_id: &str, flags: Flags) -> Result<()>;
    fn set_message_folders(
        &mut self,
        account: AccountId,
        remote_id: &str,
        folders: &[FolderId],
    ) -> Result<()>;
    fn delete_message(&mut self, account: AccountId, remote_id: &str) -> Result<()>;
    /// The server gave a Message a new `remote_id` (an IMAP move). If a sync already saved the
    /// new id as its own row, the old row goes and the new one stays.
    fn rename_message(&mut self, account: AccountId, old: &str, new: &str) -> Result<()>;

    /// The Threads that match `query` (a View, the Unified Inbox, or a search), newest first.
    /// A Thread matches when any of its Messages matches.
    fn threads(&self, query: &Query, page: Page) -> Result<Vec<ThreadRow>>;
    /// Local search membership in newest-first order without loading summaries or bodies.
    fn search_ids(&self, query: &Query) -> Result<Vec<ThreadId>>;
    /// Load the previous server page, including a successful empty result.
    fn cached_search(&self, account: AccountId, query: &Query) -> Result<Option<CachedSearch>>;
    /// Store a successful response. Keep at most the 32 most recently fetched searches per account.
    fn save_search(&mut self, account: AccountId, query: &Query, page: &CachedSearch)
    -> Result<()>;
    /// Distinct IDs from this input that still identify a stored message in this account.
    fn existing_remote_ids(&self, account: AccountId, ids: &[String]) -> Result<Vec<String>>;
    /// Revalidate a set of visible thread identities against the local index.
    fn matching_thread_ids(&self, query: &Query, ids: &[ThreadId]) -> Result<Vec<ThreadId>>;
    /// Summary rows for known local identities, newest first, ignoring since-removed threads.
    fn thread_rows(&self, ids: &[ThreadId]) -> Result<Vec<ThreadRow>>;
    /// Map a page of provider message IDs to distinct cached thread IDs, newest first.
    fn threads_for_remote(&self, account: AccountId, ids: &[String]) -> Result<Vec<ThreadId>>;
    /// How many Threads [`Store::threads`] would list for `query`, without reading the rows
    /// (contract v9): the mailbox counts and the list footer.
    fn count(&self, query: &Query) -> Result<Count>;
    /// Server drafts per account, excluding proven Hyperbox copies. A proof contains
    /// the Account, the complete RFC Message-ID and its immutable provider location.
    /// An empty Message-ID identifies the exact foreign location an editor imported.
    fn draft_counts(&self, copies: &[(AccountId, String, String)])
    -> Result<Vec<(AccountId, u32)>>;
    /// The newest locally cached messages in a Drafts folder, without their bodies.
    fn draft_headers(&self, account: Option<AccountId>, limit: u32) -> Result<Vec<DraftHeader>>;
    /// A Thread's Messages, oldest first.
    fn thread(&self, id: ThreadId) -> Result<Vec<(MessageMeta, MessageBody)>>;
    /// From these arrivals, select unread mail still in this account's Inbox, people and
    /// Automated Messages. Exclude drafts, own addresses, spam and trash. Never read message bodies.
    fn notification_mail(
        &self,
        account: AccountId,
        ids: &[MessageId],
    ) -> Result<Vec<NoticeMessage>>;
    /// One Message and the Thread it is in.
    fn message(&self, id: MessageId) -> Result<(ThreadId, MessageMeta, MessageBody)>;

    /// Every `remote_id` stored for the Account: after a full sync, the engine deletes the ones
    /// the sync did not see (a changed IMAP UIDVALIDITY renames every Message).
    fn remote_ids(&self, account: AccountId) -> Result<Vec<String>>;
    /// [`Store::remote_ids`] of the Messages dated `since` or later (contract v8): the sweep
    /// after a full sync that covers only a window of days.
    fn remote_ids_since(&self, account: AccountId, since: Timestamp) -> Result<Vec<String>>;

    fn cursor(&self, account: AccountId) -> Result<Option<SyncCursor>>;
    fn set_cursor(&mut self, account: AccountId, cursor: &SyncCursor) -> Result<()>;

    /// The cached file of an attachment, marked as used at `now` (contract v11). `None` when
    /// the cache does not have it. Records go with their Message and their Account.
    fn cached_file(
        &mut self,
        message: MessageId,
        part: &str,
        kind: CachedKind,
        now: Timestamp,
    ) -> Result<Option<CachedFile>>;
    /// Records a file the cache wrote, used at `now`; it replaces the record of the same
    /// message, part and kind. `Error::NotFound` when the Message is gone: the caller then
    /// deletes the file.
    fn add_cached_file(&mut self, file: &CachedFile, now: Timestamp) -> Result<()>;
    /// Forgets a record whose file is gone. Nothing happens when there is no record.
    fn forget_cached_file(
        &mut self,
        message: MessageId,
        part: &str,
        kind: CachedKind,
    ) -> Result<()>;
    /// Forgets the least recently used records until the cache holds at most `cap` bytes, and
    /// returns their paths for the caller to delete. The files of `keep` (a message and part)
    /// stay, even when they alone are larger than `cap`.
    fn evict_cached_files(&mut self, cap: u64, keep: (MessageId, &str)) -> Result<Vec<String>>;
    /// Every path the cache has a record of. A file in the cache folder without a record is
    /// left from a removed Message or Account, or from an interrupted write: the caller
    /// deletes it.
    fn cached_paths(&self) -> Result<Vec<String>>;
    /// Attachments to download ahead of need (contract v11): of the Account's Messages dated
    /// `since` or later, the files (not inline parts) of at most `max_size` bytes with no
    /// cached file, newest Message first, at most `limit`.
    fn uncached_attachments(
        &self,
        account: AccountId,
        since: Timestamp,
        max_size: u64,
        limit: u32,
    ) -> Result<Vec<(MessageId, AttachmentInfo)>>;
}
