//! `Mailboxes`: what the sidebar lists, with the counts from the
//! store's count call (contract v9), so no count pages through rows. Read off the GUI thread,
//! and again after the engine changes the store (at most a few times a second during a sync).
//!
//! `json`: `{ unified, drafts, outbox: { count, failed, scheduled }, accounts: [{ id, name, tone,
//! address, unread, new, unified, rows: [{ key, folder, label, icon, depth, count }] }] }`. The
//! top `unified` is the Unified Inbox's unread count, `drafts` its local and distinct server drafts,
//! both without the Accounts that are out of the unified mailboxes (an Account's `unified` is
//! false). `unread` is an Account's Inbox unread count. A row's `count` is -1 when the row shows no
//! count (`mailbox::Counted::None`).
//!
//! `new` is the sidebar's count (notifications.md "Counts", C1 and C3): Inbox threads with an
//! unread Message from people that arrived since the person last looked at that Inbox. The marks
//! (`setMarks`, seconds per Account) are the app's; an Account without a mark counts nothing.

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qproperty(QString, json, READ, NOTIFY)]
        type Mailboxes = super::MailboxesRust;

        /// `{ "<account id>": <seconds> }`: when the person last looked at each Inbox.
        #[qinvokable]
        #[cxx_name = "setMarks"]
        fn set_marks(self: &Mailboxes, marks: &QString);
    }

    impl cxx_qt::Initialize for Mailboxes {}
    impl cxx_qt::Threading for Mailboxes {}
}

use std::collections::HashMap;
use std::pin::Pin;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use hyperbox_core::contract::Result;
use hyperbox_core::contract::model::{Account, AccountId, Timestamp};
use hyperbox_core::contract::query::{Clause, Query, State, Term};
use hyperbox_core::contract::source::DraftMirror;
use hyperbox_core::contract::store::Store;
use hyperbox_sync::{Event, OutboxItem, OutboxState};
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;

use crate::mailbox::{self, Counted, Mailbox};
use crate::service::{Service, service};

type Marks = HashMap<AccountId, Timestamp>;

pub struct MailboxesRust {
    json: QString,
    marks: watch::Sender<Marks>,
}

impl Default for MailboxesRust {
    fn default() -> Self {
        Self {
            json: QString::from(
                r#"{"unified":0,"drafts":0,"outbox":{"count":0,"failed":false,"scheduled":0},"accounts":[]}"#,
            ),
            marks: watch::Sender::new(Marks::new()),
        }
    }
}

/// The marks from QML; a malformed entry is left out (that Account counts nothing).
fn parse_marks(json: &str) -> Marks {
    let Ok(Value::Object(map)) = serde_json::from_str(json) else {
        return Marks::new();
    };
    map.iter()
        .filter_map(|(id, at)| Some((AccountId(id.parse().ok()?), at.as_i64()?)))
        .collect()
}

/// New mail since `mark` in the Account's Inbox: unread, not Automated (C1, "Mail from people").
fn new_since(account: AccountId, mark: Timestamp) -> Query {
    let mut q = mailbox::query(&Mailbox::Inbox, Some(account), None);
    q.clauses.extend([
        Clause {
            negated: false,
            term: Term::After(mark),
        },
        Clause {
            negated: false,
            term: Term::Is(State::Unread),
        },
        Clause {
            negated: true,
            term: Term::Is(State::Automated),
        },
    ]);
    q
}

/// The sidebar's mailboxes and counts, from the store.
fn read(
    store: &dyn Store,
    accounts: &[Account],
    marks: &Marks,
    mut drafts: HashMap<AccountId, u32>,
    copies: &[(AccountId, String, String)],
) -> Result<Value> {
    for (account, count) in store.draft_counts(copies)? {
        *drafts.entry(account).or_default() += count;
    }
    let total = |q: &Query| store.count(q).map(|c| c.threads);
    let unread = |q: &Query| store.count(q).map(|c| c.unread);
    let avatar_dir = crate::service::started().map(|s| s.avatar_dir());
    let mut list = Vec::with_capacity(accounts.len());
    for account in accounts {
        let folders = store.folders(account.id)?;
        let mut rows = Vec::new();
        let mut inbox = 0;
        for row in mailbox::rows(&folders) {
            let q = mailbox::row_query(&row, account, &folders);
            let count = match row.counted {
                Counted::Unread => i64::from(unread(&q)?),
                Counted::Total if row.key == "drafts" => {
                    i64::from(*drafts.get(&account.id).unwrap_or(&0))
                }
                Counted::Total => i64::from(total(&q)?),
                Counted::None => -1,
            };
            if row.key == "inbox" {
                inbox = count;
            }
            rows.push(json!({
                "key": row.key,
                "folder": row.folder,
                "label": row.label,
                "icon": row.icon,
                "depth": row.depth,
                "count": count,
            }));
        }
        let new = match marks.get(&account.id) {
            Some(&mark) => total(&new_since(account.id, mark))?,
            None => 0,
        };
        let (icon, icon_path, letter) = crate::account_icons::mark(account);
        let (avatar, _) = crate::account_avatar::urls(account, avatar_dir.as_deref());
        list.push(json!({
            "id": account.id.0,
            "name": account.name,
            "tone": account.tone,
            "icon": icon,
            "iconPath": icon_path,
            "letter": letter,
            "avatar": avatar,
            "address": account.address,
            "unread": inbox,
            "new": new,
            "unified": mailbox::in_unified(account),
            "rows": rows,
        }));
    }
    Ok(json!({
        "unified": unread(&mailbox::unified_query(&Mailbox::Inbox, accounts))?,
        "drafts": accounts
            .iter()
            .filter(|a| mailbox::in_unified(a))
            .filter_map(|a| drafts.get(&a.id))
            .copied()
            .sum::<u32>(),
        "accounts": list,
    }))
}

impl cxx_qt::Initialize for qobject::Mailboxes {
    fn initialize(self: Pin<&mut Self>) {
        let qt = self.qt_thread();
        let s = service();
        let mut events = s.engine.events();
        let mut marks = self.rust().marks.subscribe();
        s.spawn(async move {
            loop {
                let now = marks.borrow_and_update().clone();
                let json = load(s, now).await;
                if qt.queue(move |model| model.set(json)).is_err() {
                    return;
                }
                // Wait for a change or new marks; a burst of changes is one reload.
                loop {
                    tokio::select! {
                        event = events.recv() => match event {
                            Ok(
                                Event::ThreadsChanged { .. }
                                | Event::Account { .. }
                                | Event::Outbox { .. }
                                | Event::DraftsChanged { .. },
                            )
                            | Err(RecvError::Lagged(_)) => break,
                            Ok(_) => continue,
                            Err(RecvError::Closed) => return,
                        },
                        changed = marks.changed() => match changed {
                            Ok(()) => break,
                            Err(_) => return,
                        },
                    }
                }
                tokio::time::sleep(Service::BUSY).await;
                while events.try_recv().is_ok() {}
            }
        });
    }
}

/// The sidebar JSON; empty when the read failed (the sidebar keeps the last one).
async fn load(s: &'static Service, marks: Marks) -> String {
    let accounts: Vec<_> = s.accounts().into_iter().filter(|a| a.has_mail()).collect();
    let mut value = match async {
        let local = s.engine.editor_counts().await?.into_iter().collect();
        let copies: Vec<_> = s
            .engine
            .owned_draft_locations()
            .await?
            .into_iter()
            .map(|p| {
                (
                    p.account,
                    if p.key.is_empty() {
                        String::new()
                    } else {
                        DraftMirror::message_id_of(&p.key)
                    },
                    p.location,
                )
            })
            .collect();
        s.read(move |store| read(store, &accounts, &marks, local, &copies))
            .await
    }
    .await
    {
        Ok(value) => value,
        Err(e) => {
            log::warn!("the mailbox counts did not load: {e}");
            return String::new();
        }
    };
    value["outbox"] = outbox_counts(&s.engine.outbox().await.unwrap_or_default());
    value.to_string()
}

/// The Outbox entry's count (mail that waits for the undo window or the network) and the
/// Scheduled entry's: a scheduled Message is only in Scheduled until its time.
fn outbox_counts(outbox: &[OutboxItem]) -> Value {
    let (scheduled, waiting): (Vec<_>, Vec<_>) = outbox
        .iter()
        .filter(|m| !matches!(m.state, OutboxState::Sent | OutboxState::Undone))
        .partition(|m| m.scheduled);
    json!({
        "count": waiting.len(),
        "failed": waiting.iter().any(|m| matches!(m.state, OutboxState::Failed(_))),
        "scheduled": scheduled.len(),
    })
}

impl qobject::Mailboxes {
    fn set_marks(&self, marks: &QString) {
        let marks = parse_marks(&marks.to_string());
        self.rust().marks.send_if_modified(|old| {
            let changed = *old != marks;
            *old = marks;
            changed
        });
    }

    fn set(mut self: Pin<&mut Self>, json: String) {
        let json = QString::from(json.as_str());
        if json.is_empty() || self.json == json {
            return;
        }
        self.as_mut().rust_mut().json = json;
        self.json_changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperbox_core::contract::model::FolderRole;
    use hyperbox_core::contract::source::RemoteFolder;
    use hyperbox_store::SqliteStore;

    #[test]
    fn scheduled_mail_counts_in_scheduled_and_not_in_the_outbox() {
        let item = |id, state, scheduled| OutboxItem {
            id: hyperbox_sync::OutboxId(id),
            account: AccountId(1),
            message_id: String::new(),
            reply: None,
            subject: String::new(),
            to: Vec::new(),
            send_at: 0,
            send_at_ms: 0,
            undo_window: false,
            held_ms: None,
            sent_date: None,
            state,
            scheduled,
            cancel_on_reply: false,
        };
        let counts = outbox_counts(&[
            item(1, OutboxState::Queued, true),
            item(2, OutboxState::Queued, true),
            item(3, OutboxState::Queued, false),
            item(4, OutboxState::Failed("refused".into()), false),
        ]);
        assert_eq!(counts, json!({"count": 2, "failed": true, "scheduled": 2}));
        let only_scheduled = outbox_counts(&[item(1, OutboxState::Queued, true)]);
        assert_eq!(
            only_scheduled,
            json!({"count": 0, "failed": false, "scheduled": 1})
        );
    }

    #[test]
    fn marks_from_qml_leave_out_what_is_malformed() {
        let marks = parse_marks(r#"{"3": 1700000000, "x": 5, "4": "soon"}"#);
        assert_eq!(marks, Marks::from([(AccountId(3), 1_700_000_000)]));
        assert!(parse_marks("not json").is_empty());
    }

    #[test]
    fn new_mail_is_unread_people_mail_in_the_inbox_since_the_mark() {
        let mut store = SqliteStore::in_memory().unwrap();
        let mut account = crate::service::gmail_api_account("me@example.com", "Work", 1);
        account.id = store.add_account(&account).unwrap();
        let inbox = store
            .set_folders(
                account.id,
                &[RemoteFolder {
                    remote_id: "INBOX".into(),
                    name: "Inbox".into(),
                    role: Some(FolderRole::Inbox),
                }],
            )
            .unwrap()[0]
            .id;
        let add = |store: &mut SqliteStore, id: &str, date, automated| {
            let raw = format!("From: A <a@example.com>\r\nSubject: {id}\r\n\r\nMail");
            let (mut meta, body) =
                hyperbox_mime::parse(raw.as_bytes(), account.id, id, Some(1)).unwrap();
            meta.folders = vec![inbox];
            meta.provider_thread = Some(id.into());
            meta.date = date;
            meta.automated = automated;
            store.upsert_message(&meta, &body).unwrap();
        };
        add(&mut store, "before", 100, false);
        add(&mut store, "after", 200, false);
        add(&mut store, "receipt", 210, true);
        let new = |store: &SqliteStore| store.count(&new_since(account.id, 150)).unwrap().threads;
        assert_eq!(new(&store), 1, "only the unread people mail after the mark");
        // C3: mail you read before you look is not new.
        let flags = hyperbox_core::contract::model::Flags {
            seen: true,
            ..Default::default()
        };
        store.set_flags(account.id, "after", flags).unwrap();
        assert_eq!(new(&store), 0);
    }
}
