//! Folder windows and paging of `ThreadListModel`: the server folder pages of each account,
//! the near-end requests that load older mail, and the line at the end of the list.

use std::collections::{HashMap, HashSet};
use std::pin::Pin;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QModelIndex, QString};
use hyperbox_core::contract::Error;
use hyperbox_core::contract::model::{AccountId, ThreadId};
use hyperbox_core::contract::source::SyncCursor;
use hyperbox_core::contract::store::Page;
use hyperbox_sync::AccountState;

use super::rows::{Row, rows};
use super::{PAGE, display, qobject};
use crate::mailbox::Mailbox;
use crate::service::service;

#[derive(Default)]
pub(super) struct FolderWindow {
    opened_on: u64,
    // None means an IMAP virtual view backed by account sync.
    pub(super) remote: Option<String>,
    next: Option<SyncCursor>,
    busy: bool,
    ended: bool,
    error: Option<Error>,
    /// A server that asked to wait: when the next page loads by itself (Unix ms).
    retry_at: Option<i64>,
}

impl FolderWindow {
    fn can_request(&self) -> bool {
        self.remote.is_some() && !self.busy && !self.ended && self.error.is_none()
    }

    pub(super) fn resume(&mut self) -> bool {
        if self.error.as_ref().is_some_and(|error| {
            error.is_transient() || matches!(error, Error::Auth(_))
                || matches!(error, Error::Invalid(message) if message == "The account does not sync.")
        }) {
            self.error = None;
            return true;
        }
        false
    }

    fn finish(&mut self, result: Result<Option<SyncCursor>, Error>) {
        self.busy = false;
        match result {
            Ok(next) if next.is_some() && next == self.next => {
                self.error = Some(Error::Invalid(
                    "The server returned the same folder page twice.".into(),
                ));
            }
            Ok(next) => {
                self.ended = next.is_none();
                self.next = next;
                self.error = None;
                self.retry_at = None;
            }
            Err(error) => {
                self.retry_at = match error {
                    Error::Server {
                        retry_after: Some(seconds),
                        ..
                    } => Some(
                        now_ms().saturating_add(
                            i64::try_from(seconds)
                                .unwrap_or(i64::MAX)
                                .saturating_mul(1000),
                        ),
                    ),
                    _ => None,
                };
                self.error = Some(error);
            }
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// What the list's end shows (ListEnd README). `loading` while a near-end request runs; else,
/// with no more local rows, the first account (by id) whose older mail failed says why; with
/// every server folder at its end, `end`. `names` gives each account's name and whether it is
/// Gmail; the line names the account only when the list holds several.
fn list_end(
    loading: bool,
    more_local: bool,
    windows: &HashMap<AccountId, FolderWindow>,
    names: &HashMap<AccountId, (String, bool)>,
) -> serde_json::Value {
    let line = |state: &str, account: Option<AccountId>, retry_at: i64| {
        let (name, gmail) = account
            .and_then(|a| names.get(&a))
            .cloned()
            .unwrap_or_default();
        serde_json::json!({
            "state": state,
            "account": if windows.len() > 1 { name.clone() } else { String::new() },
            "signIn": name,
            "accountId": account.map_or(-1, |a| a.0),
            "provider": if gmail { "Gmail".to_string() } else { name },
            "retryAt": retry_at,
        })
    };
    if loading {
        return line("loading", None, 0);
    }
    if more_local {
        return line("", None, 0);
    }
    let failed = windows
        .iter()
        .filter_map(|(id, w)| Some((*id, w.error.as_ref()?, w.retry_at)))
        .min_by_key(|(id, _, _)| *id);
    if let Some((account, error, retry_at)) = failed {
        let state = match error {
            Error::Offline(_) => "offline",
            Error::Auth(_) => "signin",
            Error::Server {
                retry_after: Some(_),
                ..
            } => "busy",
            _ => "error",
        };
        return line(state, Some(account), retry_at.unwrap_or(0));
    }
    // A view without a server folder (IMAP Starred, Archive) holds only synced mail.
    if windows.values().all(|w| w.ended || w.remote.is_none()) {
        return line("end", None, 0);
    }
    line("", None, 0)
}

/// The next step of a near-end request. Progress is counted in conversations displayed,
/// so headers already in the cache, or replies to an existing thread, don't consume it.
#[derive(Debug, PartialEq)]
enum Fill {
    Done,
    Wait,
    Local,
    Remote(Vec<AccountId>),
}

fn next_fill(
    remaining: usize,
    more_local: bool,
    windows: &HashMap<AccountId, FolderWindow>,
) -> Fill {
    if remaining == 0 {
        return Fill::Done;
    }
    if more_local {
        return Fill::Local;
    }
    if windows.values().any(|window| window.busy) {
        return Fill::Wait;
    }
    let accounts: Vec<_> = windows
        .iter()
        .filter(|(_, w)| w.can_request())
        .map(|(&id, _)| id)
        .collect();
    if accounts.is_empty() {
        Fill::Done
    } else {
        Fill::Remote(accounts)
    }
}

impl qobject::ThreadListModel {
    pub(super) fn open_folders(
        mut self: Pin<&mut Self>,
        folders: Vec<(AccountId, Option<String>)>,
        number: u64,
    ) {
        self.as_mut().rust_mut().folders.retain(|id, window| {
            let keep = folders
                .iter()
                .any(|(a, remote)| a == id && remote == &window.remote);
            if !keep && window.remote.is_some() {
                service().engine.select_folder(*id, None);
            }
            keep
        });
        for (id, remote) in folders {
            if self.folders.contains_key(&id) {
                continue;
            }
            let physical = remote.is_some();
            service().engine.select_folder(id, remote.clone());
            self.as_mut().rust_mut().folders.insert(
                id,
                FolderWindow {
                    opened_on: number,
                    remote,
                    ..Default::default()
                },
            );
            if physical {
                self.as_mut().request_folder(id);
            } else {
                // A virtual view uses the account's complete metadata sync. Refresh once per open.
                service().engine.wake(id);
            }
        }
    }

    pub(super) fn retry_folder(mut self: Pin<&mut Self>, account: f64) {
        let requested = (account >= 0.0).then_some(AccountId(account as i64));
        let s = service();
        for a in s.accounts().into_iter().filter(|a| a.has_mail()) {
            if requested.is_some_and(|id| a.id != id)
                || self.view.scope.is_some_and(|id| a.id != id)
            {
                continue;
            }
            if matches!(
                s.engine.account_state(a.id),
                Some(AccountState::Failed(_) | AccountState::Offline(_))
            ) {
                s.engine.wake(a.id);
            }
            if let Some(window) = self.as_mut().rust_mut().folders.get_mut(&a.id)
                && window.error.take().is_some()
            {
                self.as_mut().request_folder(a.id);
            }
        }
        self.reload();
    }

    pub(super) fn request_folder(mut self: Pin<&mut Self>, account: AccountId) {
        let generation = self.generation;
        let mut rust = self.as_mut().rust_mut();
        let Some(folder) = rust.folders.get_mut(&account) else {
            return;
        };
        if !folder.can_request() {
            return;
        }
        let Some(remote) = folder.remote.clone() else {
            return;
        };
        folder.busy = true;
        let opened_on = folder.opened_on;
        let from = folder.next.clone();
        self.as_mut().update_loading();
        let qt = self.qt_thread();
        let s = service();
        s.spawn(async move {
            let result = s.engine.folder_page(account, remote, from).await;
            let _ = qt.queue(move |mut model| {
                if model.generation != generation {
                    return;
                }
                if let Some(folder) = model.as_mut().rust_mut().folders.get_mut(&account)
                    && folder.opened_on == opened_on
                {
                    folder.finish(result);
                    let wait = folder.retry_at;
                    if let Some(at) = wait {
                        model.as_mut().retry_when_allowed(account, opened_on, at);
                    }
                    // The local read publishes these newly saved rows before the skeleton ends.
                    model.reload();
                }
            });
        });
    }

    /// A server that asked to wait (O7): the page loads by itself at `at` (Unix ms), if the
    /// folder is still open and still waits.
    fn retry_when_allowed(self: Pin<&mut Self>, account: AccountId, opened_on: u64, at: i64) {
        let generation = self.generation;
        let qt = self.qt_thread();
        service().spawn(async move {
            let wait = u64::try_from(at.saturating_sub(now_ms())).unwrap_or(0);
            tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
            let _ = qt.queue(move |mut model| {
                if model.generation != generation {
                    return;
                }
                if let Some(folder) = model.as_mut().rust_mut().folders.get_mut(&account)
                    && folder.opened_on == opened_on
                    && folder.retry_at == Some(at)
                {
                    folder.error = None;
                    folder.retry_at = None;
                    model.as_mut().request_folder(account);
                }
            });
        });
    }

    pub(super) fn update_loading(mut self: Pin<&mut Self>) {
        // Per-account foreground requests, including reads of a later page of a warm folder.
        let requests: std::collections::BTreeMap<_, _> = self
            .folders
            .iter()
            .filter(|(_, window)| window.busy)
            .map(|(id, window)| (id.0, window.next.is_some()))
            .collect();
        let requests = QString::from(serde_json::json!(requests).to_string().as_str());
        if requests != self.folder_requests_json {
            self.as_mut().rust_mut().folder_requests_json = requests;
            self.as_mut().folder_requests_json_changed();
        }
        let busy = !self.local_ready
            || self.folders.iter().any(|(id, f)| {
                f.busy
                    || f.remote.is_none()
                        && matches!(
                            service().engine.account_state(*id),
                            None | Some(AccountState::Syncing)
                        )
            });
        let error = self
            .local_error
            .clone()
            .or_else(|| {
                // A later page that failed is the list end's line, not the banner's.
                self.folders
                    .iter()
                    .filter(|(_, f)| f.next.is_none())
                    .filter_map(|(account, f)| Some((account, f.error.as_ref()?)))
                    .min_by_key(|(account, _)| *account)
                    .map(|(_, e)| e.to_string())
            })
            .unwrap_or_default();
        let error = QString::from(error.as_str());
        if self.folder_error != error {
            self.as_mut().rust_mut().folder_error = error;
            self.as_mut().folder_error_changed();
        }
        if busy != self.folder_loading {
            self.as_mut().rust_mut().folder_loading = busy;
            self.as_mut().folder_loading_changed();
        }
        self.update_list_end();
    }

    fn update_list_end(mut self: Pin<&mut Self>) {
        let end = if self.searching || !self.local_ready || self.local_error.is_some() {
            QString::default()
        } else {
            let names = service()
                .accounts()
                .into_iter()
                .map(|a| {
                    (
                        a.id,
                        (a.name.clone(), crate::service::signs_in_with_google(&a)),
                    )
                })
                .collect();
            let loading = self.fetching || self.fill_to > 0;
            let end = list_end(loading, self.more, &self.folders, &names);
            QString::from(end.to_string().as_str())
        };
        if end != self.list_end_json {
            self.as_mut().rust_mut().list_end_json = end;
            self.list_end_json_changed();
        }
    }

    pub(super) fn close_folders(mut self: Pin<&mut Self>) {
        for (id, folder) in &self.folders {
            if folder.remote.is_some() {
                service().engine.select_folder(*id, None);
            }
        }
        let mut rust = self.as_mut().rust_mut();
        rust.folders.clear();
        rust.draft_limit = 0;
        rust.more_drafts = false;
        rust.fill_to = 0;
        rust.fetching = false;
        rust.more = false;
        rust.local_ready = false;
        rust.local_error = None;
        if !rust.draft_headers_json.is_empty() {
            rust.draft_headers_json = QString::default();
            self.draft_headers_json_changed();
        }
    }

    pub(super) fn can_fetch_more(&self, parent: &QModelIndex) -> bool {
        !parent.is_valid() && !self.fetching && self.more && self.query_error.is_empty()
    }

    pub(super) fn load_more_cached(self: Pin<&mut Self>) -> bool {
        if self.fetching {
            return true;
        }
        let parent = QModelIndex::default();
        if !self.can_fetch_more(&parent) {
            return false;
        }
        self.fetch_more(&parent);
        true
    }

    pub(super) fn load_more(mut self: Pin<&mut Self>) {
        if !self.local_ready || self.local_error.is_some() {
            return;
        }
        if self.view.mailbox == Mailbox::Drafts && !self.searching {
            if self.more_drafts {
                let mut rust = self.as_mut().rust_mut();
                rust.draft_limit = rust.draft_limit.max(PAGE).saturating_add(PAGE);
                rust.more_drafts = false;
                rust.local_ready = false;
                self.reload();
            } else {
                let accounts: Vec<_> = self
                    .folders
                    .iter()
                    .filter(|(_, f)| f.can_request())
                    .map(|(id, _)| *id)
                    .collect();
                for account in accounts {
                    self.as_mut().request_folder(account);
                }
            }
            return;
        }
        if self.fill_to == 0 {
            self.as_mut().rust_mut().fill_to = self.rows.len().saturating_add(PAGE as usize);
        }
        self.fill();
    }

    /// A single near-end request can span several server pages when their messages are
    /// already cached or belong to the same conversations. Stop on reaching the requested
    /// count, exhaustion or error; a provider cursor must advance on every continuation.
    pub(super) fn fill(mut self: Pin<&mut Self>) {
        if self.fill_to == 0 || self.fetching || self.local_error.is_some() {
            return;
        }
        let remaining = self.fill_to.saturating_sub(self.rows.len());
        match next_fill(remaining, self.more, &self.folders) {
            Fill::Done => self.as_mut().rust_mut().fill_to = 0,
            Fill::Wait => {}
            Fill::Local => self.as_mut().fetch_more(&QModelIndex::default()),
            Fill::Remote(accounts) => {
                for account in accounts {
                    self.as_mut().request_folder(account);
                }
            }
        }
        self.update_list_end();
    }

    pub(super) fn fetch_more(mut self: Pin<&mut Self>, parent: &QModelIndex) {
        if !self.can_fetch_more(parent) {
            return;
        }
        if self.server.local.is_some() {
            self.as_mut().rust_mut().server.local_limit += PAGE as usize;
            self.as_mut().rust_mut().fetching = true;
            self.reload_search();
            return;
        }
        // Grouped rows are not in date order: the next page starts after the oldest row.
        let Some(last) = self
            .rows
            .iter()
            .max_by(|a, b| display::newest_first(&a.thread, &b.thread))
        else {
            return;
        };
        let before = Some((last.thread.date, last.thread.id));
        let view = self.view.clone();
        let generation = self.generation;
        self.as_mut().rust_mut().fetching = true;
        self.as_mut().update_list_end();
        let qt = self.qt_thread();
        let s = service();
        s.spawn(async move {
            let page = Page {
                before,
                limit: PAGE,
            };
            let read = s
                .list_read(move |store| store.threads(&view.query(store)?, page))
                .await;
            let page = read.map(|threads| rows(s, threads));
            let _ = qt.queue(move |mut model| {
                if model.generation != generation || model.server.local.is_some() {
                    return;
                }
                model.as_mut().rust_mut().fetching = false;
                match page {
                    Ok(page) => model.append(page),
                    Err(e) => {
                        model.as_mut().rust_mut().local_error = Some(e.to_string());
                        model.as_mut().rust_mut().fill_to = 0;
                        model.update_loading();
                    }
                }
            });
        });
    }

    fn append(mut self: Pin<&mut Self>, page: Vec<Row>) {
        let full = page.len() >= PAGE as usize;
        let skip: HashSet<ThreadId> = self
            .rows
            .iter()
            .map(|r| r.thread.id)
            .chain(self.hidden.keys().copied())
            .collect();
        let fresh: Vec<Row> = page
            .into_iter()
            .filter(|r| !skip.contains(&r.thread.id))
            .collect();
        self.as_mut().rust_mut().more = full
            && !fresh.is_empty()
            && self.rows.len() - self.kept.len() + fresh.len() < self.matches;
        if !fresh.is_empty() {
            let mut rows = self.rows.clone();
            rows.extend(fresh);
            self.as_mut().replace_rows(rows);
        }
        self.as_mut().fill();
        self.update_list_end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_end_says_why_no_more_rows_come() {
        let (work, home) = (AccountId(1), AccountId(2));
        let names = HashMap::from([
            (work, ("Work".to_string(), false)),
            (home, ("Home".to_string(), true)),
        ]);
        let window = |ended, error: Option<Error>| FolderWindow {
            remote: Some("INBOX".into()),
            next: Some(SyncCursor("p2".into())),
            ended,
            error,
            ..Default::default()
        };
        let state = |loading, more, windows: &HashMap<_, _>| {
            list_end(loading, more, windows, &names)["state"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let mut windows = HashMap::from([(work, window(false, None))]);
        assert_eq!(state(true, true, &windows), "loading");
        assert_eq!(state(false, true, &windows), "", "local rows still come");
        assert_eq!(state(false, false, &windows), "", "the server has more");
        windows.insert(work, window(true, None));
        assert_eq!(state(false, false, &windows), "end");
        for (error, expected) in [
            (Error::Offline("x".into()), "offline"),
            (Error::Auth("x".into()), "signin"),
            (
                Error::Server {
                    message: "x".into(),
                    retry_after: Some(60),
                },
                "busy",
            ),
            (
                Error::Server {
                    message: "x".into(),
                    retry_after: None,
                },
                "error",
            ),
        ] {
            windows.insert(home, window(false, Some(error)));
            assert_eq!(state(false, false, &windows), expected);
        }
        let line = list_end(false, false, &windows, &names);
        assert_eq!(
            line["account"], "Home",
            "the Unified Inbox names the account"
        );
        assert_eq!(line["provider"], "Gmail");
        windows.remove(&work);
        assert_eq!(list_end(false, false, &windows, &names)["account"], "");
        let virtual_view = HashMap::from([(work, FolderWindow::default())]);
        assert_eq!(state(false, false, &virtual_view), "end");
    }

    #[test]
    fn an_offline_page_resumes_its_cursor_and_an_exhausted_page_stays_done() {
        let mut window = FolderWindow {
            remote: Some("INBOX".into()),
            ..Default::default()
        };
        window.finish(Ok(Some(SyncCursor("page2".into()))));
        window.finish(Err(Error::Offline("lost connection".into())));
        assert!(!window.can_request());
        assert!(window.resume() && window.can_request());
        assert_eq!(window.next, Some(SyncCursor("page2".into())));
        window.finish(Ok(Some(SyncCursor("page2".into()))));
        assert!(
            !window.can_request() && !window.resume(),
            "a repeated cursor cannot spin"
        );
        window.finish(Ok(None));
        assert!(window.error.is_none() && !window.can_request());
    }

    #[test]
    fn a_near_end_request_keeps_paging_past_two_fully_cached_server_pages() {
        let account = AccountId(1);
        let mut folders = HashMap::from([(
            account,
            FolderWindow {
                remote: Some("INBOX".into()),
                ..Default::default()
            },
        )]);
        let loaded = 120;
        let target = loaded + PAGE as usize;
        assert_eq!(next_fill(target - loaded, true, &folders), Fill::Local);
        for token in ["second", "third"] {
            assert_eq!(
                next_fill(target - loaded, false, &folders),
                Fill::Remote(vec![account])
            );
            let folder = folders.get_mut(&account).unwrap();
            folder.busy = true;
            assert_eq!(next_fill(target - loaded, false, &folders), Fill::Wait);
            folders
                .get_mut(&account)
                .unwrap()
                .finish(Ok(Some(SyncCursor(token.into()))));
        }
        assert_eq!(
            next_fill(target - loaded, false, &folders),
            Fill::Remote(vec![account])
        );
        assert_eq!(next_fill(0, true, &folders), Fill::Done);
        folders.get_mut(&account).unwrap().finish(Ok(None));
        assert_eq!(next_fill(7, false, &folders), Fill::Done);
    }
}
