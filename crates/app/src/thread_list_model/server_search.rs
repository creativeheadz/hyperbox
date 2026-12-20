//! A query owns its in-flight account requests and its ordered result groups.
use super::*;
use hyperbox_sync::CachedMatches;
use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

#[derive(Default)]
pub(super) struct ServerSearch {
    pub(super) eligible: bool,
    // Capture membership before any provider imports its results into the index.
    pub(super) local: Option<Vec<ThreadId>>,
    pub(super) local_limit: usize,
    local_ids: HashSet<ThreadId>,
    remote: Vec<(AccountId, ThreadId)>,
    remote_shown: usize,
    presented: bool,
    accounts: BTreeMap<AccountId, SearchAccount>,
    cancel: Option<watch::Sender<()>>,
    cache_ready: bool,
    requested: bool,
    preparing: bool,
    preparation_error: bool,
}

struct SearchAccount {
    name: String,
    outcome: Option<Result<(), Error>>,
    retry_at: Option<SystemTime>,
    limit: usize,
    full: bool,
    running: bool,
}

impl ServerSearch {
    pub(super) fn reconnect(&self, id: AccountId) -> bool {
        self.requested
            && self
                .accounts
                .get(&id)
                .is_some_and(|a| matches!(a.outcome, Some(Err(Error::Offline(_) | Error::Auth(_)))))
    }

    fn replace_matches(&mut self, account: AccountId, ids: Vec<ThreadId>) {
        // Keep existing rows anchored across account replies and larger pages. A successful
        // refresh removes old matches from this account; failures never enter this path.
        let found: HashSet<_> = ids.iter().copied().collect();
        self.remote
            .retain(|(owner, id)| *owner != account || found.contains(id));
        let mut shown: HashSet<_> = self.remote.iter().map(|(_, id)| *id).collect();
        self.remote.extend(
            ids.into_iter()
                .filter(|id| !self.local_ids.contains(id) && shown.insert(*id))
                .map(|id| (account, id)),
        );
    }
}

// Use the user query here. Implicit scope and Trash/Spam clauses do not qualify a one-letter search.
pub(super) fn eligible(text: &str) -> bool {
    hyperbox_core::contract::query::parse(text).is_ok_and(|query| {
        query.clauses.iter().any(|c| match &c.term {
            Term::Text(word) => word.chars().count() >= 2,
            _ => true,
        })
    })
}

// Recheck flags and real folder membership so actions take effect on an open search.
// The provider alone can check body text, virtual folders and hidden labels on these hits.
fn remote_filters(query: &Query, folders: &[hyperbox_core::contract::model::Folder]) -> Query {
    use hyperbox_core::contract::query::{FolderRef, State};
    let available = |term: &Term| match term {
        Term::In(FolderRef::Role(role)) => folders.iter().any(|f| f.role == Some(*role)),
        Term::In(FolderRef::Name(name)) => {
            folders.iter().any(|f| f.name.eq_ignore_ascii_case(name))
        }
        Term::Is(State::Unread | State::Starred | State::Automated) | Term::Account(_) => true,
        _ => false,
    };
    Query {
        clauses: query
            .clauses
            .iter()
            .filter(|c| available(&c.term))
            .cloned()
            .collect(),
    }
}

impl qobject::ThreadListModel {
    pub(super) fn clear_server_search(mut self: Pin<&mut Self>) {
        // Dropping the sender cancels the old provider futures, including outstanding debounce races.
        self.as_mut().rust_mut().server = ServerSearch::default();
        self.publish_search();
    }

    pub(super) fn publish_search(mut self: Pin<&mut Self>) {
        let state = &self.server;
        let accounts: Vec<_> = state
            .accounts
            .iter()
            .filter(|(_,a)| a.running || a.outcome.is_some())
            .map(|(id,a)| {
                let (status, reason) = match &a.outcome {
                    None => ("busy", String::new()),
                    Some(Ok(())) => ("done", String::new()),
                    Some(Err(Error::Offline(_))) => ("offline", String::new()),
                    Some(Err(Error::Auth(_))) => ("auth", String::new()),
                    Some(Err(Error::Rejected(s) | Error::Invalid(s))) => ("unsupported", s.clone()),
                    Some(Err(Error::Server {
                        retry_after: Some(_),
                        ..
                    })) => ("wait", String::new()),
                    Some(Err(_)) => ("failed", String::new()),
                };
                let retry_ms = a.retry_at.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |t| t.as_millis().min(u64::MAX as u128) as u64);
                serde_json::json!({"id":id.0, "name":a.name, "state":status, "reason":reason, "retryAt":retry_ms})
            })
            .collect();
        let json = serde_json::json!({
            "eligible":state.eligible,
            "started":state.requested,
            "settled":state.presented && state.accounts.values().all(|a| a.outcome.is_some()),
            "busy": (state.requested && (!state.cache_ready || state.preparing)) || state.accounts.values().any(|a| a.running),
            "accounts":accounts, "remote":state.remote_shown, "prepareError":state.preparation_error,
            "more":state.accounts.values().any(|a|a.full && a.limit < 200 && matches!(a.outcome,Some(Ok(())))),
            "capped":state.accounts.values().any(|a|a.full && a.limit == 200),
        });
        let new = QString::from(json.to_string().as_str());
        if self.server_search_json != new {
            self.as_mut().rust_mut().server_search_json = new;
            self.server_search_json_changed();
        }
    }

    /// Look up persisted hit IDs as soon as the field changes. Local FTS runs independently.
    /// An uncached query only snapshots the full local membership after its debounce ends.
    pub(super) fn restore_search_cache(mut self: Pin<&mut Self>) {
        let Some(query) = self.view.search.clone() else {
            return;
        };
        let scope = self.view.scope;
        let generation = self.generation;
        let (cancel, mut cancelled) = watch::channel(());
        self.as_mut().rust_mut().server.cancel = Some(cancel);
        let s = service();
        let qt = self.qt_thread();
        s.spawn(async move {
            let mut saved = HashMap::new();
            for a in s
                .accounts()
                .into_iter()
                .filter(|a| a.has_mail() && scope.is_none_or(|id| id == a.id))
            {
                let page = tokio::select! {
                    _ = cancelled.changed() => return,
                    page = s.engine.cached_search(a.id,&query) => page,
                };
                if let Ok(Some(page)) = page {
                    saved.insert(a.id, page);
                }
            }
            let _ = qt.queue(move |mut model| {
                if model.generation != generation {
                    return;
                }
                model.as_mut().rust_mut().server.cache_ready = true;
                if model.server.requested || !saved.is_empty() {
                    model.prepare_search(saved);
                }
            });
        });
    }

    pub(super) fn search_server(mut self: Pin<&mut Self>) {
        if !self.server.eligible || !self.query_error.is_empty() {
            return;
        }
        let retry = self.server.requested;
        self.as_mut().rust_mut().server.requested = true;
        if !self.server.cache_ready || self.server.preparing {
            self.publish_search();
            return;
        }
        if self.server.preparation_error {
            self.as_mut().rust_mut().server.cache_ready = false;
            self.as_mut().rust_mut().server.preparation_error = false;
            self.as_mut().restore_search_cache();
            self.publish_search();
            return;
        }
        if self.server.local.is_none() {
            self.prepare_search(HashMap::new());
            return;
        }
        let start: Vec<_> = self
            .server
            .accounts
            .iter()
            .filter_map(|(&id, a)| {
                let retryable = retry
                    && matches!(&a.outcome,Some(Err(e)) if e.is_transient())
                    && a.retry_at.is_none_or(|at| SystemTime::now() >= at);
                let reconnected =
                    matches!(&a.outcome, Some(Err(Error::Offline(_) | Error::Auth(_))))
                        && matches!(
                            service().engine.account_state(id),
                            Some(AccountState::Syncing | AccountState::Idle)
                        );
                (!a.running && (a.outcome.is_none() || retryable || reconnected)).then_some(id)
            })
            .collect();
        self.as_mut().publish_search();
        for id in start {
            self.as_mut().request_search(id);
        }
    }

    fn prepare_search(mut self: Pin<&mut Self>, mut saved: HashMap<AccountId, CachedMatches>) {
        let view = self.view.clone();
        let generation = self.generation;
        let Some(cancel) = &self.server.cancel else {
            return;
        };
        let mut cancelled = cancel.subscribe();
        let mut rust = self.as_mut().rust_mut();
        rust.server.preparing = true;
        rust.server.preparation_error = false;
        self.as_mut().publish_search();
        let qt = self.qt_thread();
        let s = service();
        s.spawn(async move {
            let local = tokio::select! {
                _ = cancelled.changed() => return,
                result = s.read(move |store| store.search_ids(&view.query(store)?)) => result,
            };
            let _ = qt.queue(move |mut model| {
                if model.generation != generation {
                    return;
                }
                let mut rust = model.as_mut().rust_mut();
                rust.server.preparing = false;
                let Ok(ids) = local else {
                    rust.server.preparation_error = true;
                    model.publish_search();
                    return;
                };
                rust.server.local_limit = if rust.local_ready {
                    rust.rows.len().max(PAGE as usize)
                } else {
                    PAGE as usize
                };
                rust.server.local_ids.extend(ids.iter().copied());
                rust.server.local = Some(ids);
                rust.fetching = false;
                let scope = rust.view.scope;
                let mut start = Vec::new();
                for a in s
                    .accounts()
                    .into_iter()
                    .filter(|a| a.has_mail() && scope.is_none_or(|id| id == a.id))
                {
                    let page = saved.remove(&a.id);
                    let fresh = page
                        .as_ref()
                        .is_some_and(|p| p.fresh && (p.limit >= 25 || !p.more));
                    let limit = page.as_ref().map_or(25, |p| p.limit.clamp(25, 200));
                    let full = page.as_ref().is_some_and(|p| p.more);
                    if let Some(page) = page {
                        rust.server.replace_matches(a.id, page.threads);
                    }
                    let outcome = match s.engine.account_state(a.id) {
                        Some(AccountState::SignInNeeded) => Some(Err(Error::Auth(String::new()))),
                        Some(AccountState::Offline(e) | AccountState::Failed(e)) => Some(Err(e)),
                        None => Some(Err(Error::Offline(String::new()))),
                        _ if fresh => Some(Ok(())),
                        _ => {
                            if rust.server.requested {
                                start.push(a.id);
                            }
                            None
                        }
                    };
                    let retry_at = match &outcome {
                        Some(Err(Error::Server {
                            retry_after: Some(seconds),
                            ..
                        })) => SystemTime::now().checked_add(Duration::from_secs(*seconds)),
                        _ => None,
                    };
                    rust.server.accounts.insert(
                        a.id,
                        SearchAccount {
                            name: a.name,
                            outcome,
                            retry_at,
                            limit,
                            full,
                            running: false,
                        },
                    );
                }
                model.as_mut().publish_search();
                model.as_mut().reload_search();
                for id in start {
                    model.as_mut().request_search(id);
                }
            });
        });
    }

    pub(super) fn more_server_results(mut self: Pin<&mut Self>) {
        let next: Vec<_> = self
            .as_mut()
            .rust_mut()
            .server
            .accounts
            .iter_mut()
            .filter_map(|(&id, a)| {
                if a.full && a.limit < 200 && matches!(a.outcome, Some(Ok(()))) {
                    a.limit = (a.limit * 2).min(200);
                    Some(id)
                } else {
                    None
                }
            })
            .collect();
        for id in next {
            self.as_mut().request_search(id);
        }
    }

    pub(super) fn request_search(mut self: Pin<&mut Self>, id: AccountId) {
        let Some(query) = self.view.search.clone() else {
            return;
        };
        let Some(cancel) = &self.server.cancel else {
            return;
        };
        let mut cancelled = cancel.subscribe();
        let generation = self.generation;
        let mut rust = self.as_mut().rust_mut();
        let Some(account) = rust.server.accounts.get_mut(&id) else {
            return;
        };
        let limit = account.limit;
        account.outcome = None;
        account.running = true;
        account.retry_at = None;
        self.as_mut().publish_search();
        let qt = self.qt_thread();
        let s = service();
        s.spawn(async move {
            let result = tokio::select! {
                _ = cancelled.changed() => return,
                result = s.engine.search_remote(id, &query, limit) => result,
            };
            let _ = qt.queue(move |mut model| {
                if model.generation != generation {
                    return;
                }
                let mut rust = model.as_mut().rust_mut();
                let account = rust
                    .server
                    .accounts
                    .get_mut(&id)
                    .expect("current search account");
                account.running = false;
                if let Err(Error::Server {
                    retry_after: Some(seconds),
                    ..
                }) = &result
                {
                    account.retry_at = SystemTime::now().checked_add(Duration::from_secs(*seconds));
                }
                match result {
                    Ok((ids, full)) => {
                        account.full = full;
                        account.outcome = Some(Ok(()));
                        rust.server.replace_matches(id, ids);
                    }
                    Err(error) => account.outcome = Some(Err(error)),
                }
                // Publish completion after rows reach the GUI, so an empty state cannot flash.
                model.reload_search();
            });
        });
    }

    pub(super) fn reload_search(mut self: Pin<&mut Self>) {
        let Some(local) = self.server.local.as_ref() else {
            return;
        };
        let visible = local.len().min(self.server.local_limit);
        let local_ids = local[..visible].to_vec();
        let remote_ids = self.server.remote.clone();
        let remaining_local = local.len() - visible;
        let Some(query) = self.view.search.clone() else {
            return;
        };
        let query = self.view.only.apply(query);
        let generation = self.generation;
        let number = self.started + 1;
        self.as_mut().rust_mut().started = number;
        let qt = self.qt_thread();
        let s = service();
        s.spawn(async move {
            let result = s
                .list_read(move |store| {
                    let allowed_local: HashSet<_> = store
                        .matching_thread_ids(&query, &local_ids)?
                        .into_iter()
                        .collect();
                    let mut per_account: BTreeMap<AccountId, Vec<ThreadId>> = BTreeMap::new();
                    for &(account, id) in &remote_ids {
                        per_account.entry(account).or_default().push(id);
                    }
                    let mut allowed_remote = HashSet::new();
                    for (account, ids) in per_account {
                        let filters = remote_filters(&query, &store.folders(account)?);
                        allowed_remote.extend(store.matching_thread_ids(&filters, &ids)?);
                    }
                    let ordered: Vec<_> = local_ids
                        .into_iter()
                        .filter(|id| allowed_local.contains(id))
                        .chain(
                            remote_ids
                                .into_iter()
                                .map(|(_, id)| id)
                                .filter(|id| allowed_remote.contains(id)),
                        )
                        .collect();
                    let mut by_id: HashMap<_, _> = store
                        .thread_rows(&ordered)?
                        .into_iter()
                        .map(|r| (r.id, r))
                        .collect();
                    let summaries = ordered
                        .into_iter()
                        .filter_map(|id| by_id.remove(&id))
                        .collect();
                    Ok((summaries, allowed_remote))
                })
                .await
                .map(|(summaries, remote)| {
                    let mut fresh = rows(s, summaries);
                    for row in &mut fresh {
                        row.server = remote.contains(&row.thread.id);
                    }
                    (fresh, remote.len())
                });
            let _ = qt.queue(move |mut model| {
                if model.generation != generation || number <= model.applied {
                    return;
                }
                model.as_mut().rust_mut().fetching = false;
                model.as_mut().rust_mut().local_ready = true;
                match result {
                    Ok((fresh, remote_shown)) => {
                        let counts = Count {
                            threads: u32::try_from(remaining_local + fresh.len())
                                .unwrap_or(u32::MAX),
                            unread: fresh.iter().filter(|r| r.thread.unread).count() as u32,
                        };
                        let mut rust = model.as_mut().rust_mut();
                        rust.server.remote_shown = remote_shown;
                        rust.server.presented = true;
                        rust.local_error = None;
                        rust.matches = counts.threads as usize;
                        rust.kept.clear();
                        model
                            .as_mut()
                            .apply(fresh, counts, remaining_local > 0, number);
                    }
                    Err(error) => {
                        model.as_mut().rust_mut().applied = number;
                        model.as_mut().rust_mut().local_error = Some(error.to_string());
                        model.as_mut().update_loading();
                    }
                }
                model.publish_search();
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperbox_core::contract::model::{Folder, FolderId, FolderRole};
    use hyperbox_core::contract::query::parse;

    #[test]
    fn refreshing_one_account_replaces_only_its_server_matches() {
        let mut state = ServerSearch::default();
        let first = AccountId(1);
        let second = AccountId(2);
        state.local_ids.insert(ThreadId(1));
        state.replace_matches(first, vec![ThreadId(1), ThreadId(2), ThreadId(3)]);
        state.replace_matches(second, vec![ThreadId(4)]);
        state.replace_matches(first, vec![ThreadId(3), ThreadId(5), ThreadId(5)]);
        assert_eq!(
            state.remote,
            [
                (first, ThreadId(3)),
                (second, ThreadId(4)),
                (first, ThreadId(5))
            ]
        );
        state.replace_matches(first, Vec::new());
        assert_eq!(state.remote, [(second, ThreadId(4))]);
    }

    #[test]
    fn cached_search_headers_recheck_only_folders_the_account_exposes() {
        let spam = Folder {
            id: FolderId(1),
            account: AccountId(1),
            remote_id: "SPAM".into(),
            name: "Spam".into(),
            role: Some(FolderRole::Spam),
        };
        let query =
            parse("in:archive in:hidden -in:spam is:unread -is:automated has:attachment invoice")
                .unwrap();
        assert_eq!(
            remote_filters(&query, &[spam]),
            parse("-in:spam is:unread -is:automated").unwrap()
        );
    }
}
