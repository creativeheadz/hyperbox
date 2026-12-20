//! `MailService` (QML singleton): the Accounts, the sync status, the demo's clock, and the user's
//! flag actions on Threads (local-first through the sync engine; archive and trash are on
//! `ThreadListModel`, which takes the row out at once).

pub(crate) mod account_state;
mod fixing;
mod sign_in;

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        // `[{ id, tone, name, address, provider, server, syncWindow }]`, for the account dots and
        // Settings. `provider`: `gmail` for Google sign-in, `imap` for a password account;
        // `server`: "imap host · smtp host" for a password account,
        // else empty; `syncWindow`: days as text, or `all`. It changes when an Account is added,
        // changed or removed.
        #[qproperty(QString, accounts_json, READ, NOTIFY, cxx_name = "accountsJson")]
        // Standalone CalDAV calendar accounts (`MailBackend::None`), as JSON.
        #[qproperty(
            QString,
            calendar_accounts_json,
            READ,
            NOTIFY,
            cxx_name = "calendarAccountsJson"
        )]
        // The demo's fixed "now" in ms for `Format.now`; 0 for real mail.
        #[qproperty(f64, now_ms, READ, CONSTANT, cxx_name = "nowMs")]
        // The list footer's status: "Synced just now", "Syncing…", "Offline", "Sync failed",
        // "Waiting for the server" (it failed or asked to wait; not a failure, triage.md H8),
        // "Sign-in needed".
        #[qproperty(QString, status, READ, NOTIFY)]
        // `["address", …]`: the Accounts that are offline now (their files cannot download).
        #[qproperty(QString, offline_json, READ, NOTIFY, cxx_name = "offlineJson")]
        // Each Account's sync state, for the list's loading, offline and empty states (see
        // `account_state`).
        #[qproperty(
            QString,
            account_states_json,
            READ,
            NOTIFY,
            cxx_name = "accountStatesJson"
        )]
        type MailService = super::MailServiceRust;

        /// A short message for a toast, such as an action the server refused.
        #[qsignal]
        fn notice(self: Pin<&mut MailService>, text: QString);

        /// Syncs every Account that is synced, offline or failed now, without the wait ("Check for
        /// new mail"): a person's refresh, with the IMAP full check (contract v14c).
        #[qinvokable]
        fn retry(self: &MailService);
        /// `retry` for one Account: the list's refresh button in that Account's view.
        #[qinvokable]
        #[cxx_name = "retryAccount"]
        fn retry_account(self: &MailService, account: f64);

        /// Stars the newest Message, or unstars every starred Message of the Thread.
        #[qinvokable]
        #[cxx_name = "setStarred"]
        fn set_starred(self: &MailService, thread: f64, starred: bool);
        /// Unread: the newest Message; read: every Message of the Thread.
        #[qinvokable]
        #[cxx_name = "setUnread"]
        fn set_unread(self: &MailService, thread: f64, unread: bool);

        /// Reads the target without opening it or changing its read state.
        #[qinvokable]
        #[cxx_name = "requestThreadMenu"]
        fn request_thread_menu(self: Pin<&mut MailService>, thread: f64);
        #[qsignal]
        #[cxx_name = "threadMenuReady"]
        fn thread_menu_ready(self: Pin<&mut MailService>, thread: f64, json: QString);
        /// A source of -1 adds only. The engine validates both folder IDs against the thread.
        #[qinvokable]
        #[cxx_name = "moveThread"]
        fn move_thread(self: &MailService, thread: f64, destination: f64, source: f64);
        /// Back to the Inbox after an archive (Undo of "Send and archive"). A refusal is a notice.
        #[qinvokable]
        #[cxx_name = "unarchiveThread"]
        fn unarchive_thread(self: &MailService, thread: f64);
        #[qinvokable]
        #[cxx_name = "markUnreadFrom"]
        fn mark_unread_from(self: &MailService, thread: f64, message: f64);
        #[qsignal]
        #[cxx_name = "actionCompleted"]
        fn action_completed(self: Pin<&mut MailService>, text: QString);

        /// Google sign-in progress, for `addGmailAccount` (`account` -1) and
        /// `reconnectAccount` (the Account's id). `state`: `browser` (open `url` with
        /// `Qt.openUrlExternally`), `waiting`, `done`, `cancelled`, `denied`, `refusedAdmin`
        /// (a Google Workspace admin blocks unverified apps), `partial` (the consent did not
        /// allow mail), `wrongAccount`, `duplicate`, `timedOut`, `noClient`, `badClient`,
        /// `offline`, `keyring` or `failed`. `text` is the copy; `details` the error behind
        /// `failed` and `keyring`, for "Details"; for `refusedAdmin` the Google client ID, for
        /// the admin; for `done` `{ id, ends }`: the Account's id and when Google ends its
        /// sign-in (ms since the epoch, from `refresh_token_expires_in`), or `ends` null.
        #[qsignal]
        #[cxx_name = "googleSignIn"]
        fn google_sign_in(
            self: Pin<&mut MailService>,
            account: f64,
            state: QString,
            text: QString,
            url: QString,
            details: QString,
        );

        /// Microsoft sign-in progress, for `addMicrosoftAccount` and `confirmMicrosoftAccount`
        /// (`account` -1) and `reconnectAccount` (the Account's id). `state`: the states of
        /// `googleSignIn`, `signedIn` ("Add this account?"), and after `reconnectAccount`
        /// `refused`: the sign-in worked, but Microsoft still refused the mail (IMAP off).
        /// `done` after `reconnectAccount` waits for the first sync. `json`:
        /// `{text, url, details}`, and for `signedIn` `{address, mail, sending}` (the servers'
        /// hosts).
        #[qsignal]
        #[cxx_name = "microsoftSignIn"]
        fn microsoft_sign_in(
            self: Pin<&mut MailService>,
            account: f64,
            state: QString,
            json: QString,
        );

        /// Adds a Gmail Account through the browser; progress comes as `googleSignIn`. `hint`:
        /// the address the person typed (Google's page offers it first), or empty.
        #[qinvokable]
        #[cxx_name = "addGmailAccount"]
        fn add_gmail_account(self: &MailService, hint: &QString);
        /// Signs in with Microsoft through the browser; progress comes as `microsoftSignIn`,
        /// up to `signedIn`. Nothing is saved until `confirmMicrosoftAccount`. `hint`: the
        /// address Microsoft's page offers first, or empty.
        #[qinvokable]
        #[cxx_name = "addMicrosoftAccount"]
        fn add_microsoft_account(self: &MailService, hint: &QString);
        /// "Add account" after `signedIn`: saves the Account (`microsoftSignIn` `done`).
        #[qinvokable]
        #[cxx_name = "confirmMicrosoftAccount"]
        fn confirm_microsoft_account(self: &MailService);
        /// "Use another account" or Cancel after `signedIn`: drops the sign-in, saves nothing.
        #[qinvokable]
        #[cxx_name = "discardMicrosoftSignIn"]
        fn discard_microsoft_sign_in(self: &MailService);
        /// Ends the browser sign-in that waits, Google's or Microsoft's (state `cancelled`).
        #[qinvokable]
        #[cxx_name = "cancelSignIn"]
        fn cancel_sign_in(self: &MailService);
        /// Signs an Account in again with the same Google or Microsoft account; progress comes
        /// as `googleSignIn` or `microsoftSignIn`.
        #[qinvokable]
        #[cxx_name = "reconnectAccount"]
        fn reconnect_account(self: &MailService, account: f64);

        /// Saves a new app password for a password Account that the server refused, and syncs
        /// with it at once (the account page's card). Answers with `fixFinished`.
        #[qinvokable]
        #[cxx_name = "changePassword"]
        fn change_password(self: &MailService, account: f64, password: &QString);
        /// "Try again" on the Account's blocked services (`Engine::retry_service`).
        /// Answers with `fixFinished`.
        #[qinvokable]
        #[cxx_name = "retryBlocked"]
        fn retry_blocked(self: &MailService, account: f64);
        /// "Trust the new certificate" of an Account on Proton Mail Bridge
        /// (`Service::trust_new_certificate`). `fingerprint`: the certificate the card
        /// shows (`now` of `bridgeCertificatesFound`). Answers with `fixFinished`; `changed`:
        /// Bridge refused another certificate since, nothing is trusted, and the card reads
        /// the certificates again.
        #[qinvokable]
        #[cxx_name = "trustCertificate"]
        fn trust_certificate(self: &MailService, account: f64, fingerprint: &QString);
        /// "Do not trust": the block stays, and the mail view's banner goes until the next
        /// start (`declined` in `accountStatesJson`).
        #[qinvokable]
        #[cxx_name = "declineCertificate"]
        fn decline_certificate(self: Pin<&mut MailService>, account: f64);
        /// The facts of the Bridge card (`Service::bridge_certificates`). Answers with
        /// `bridgeCertificatesFound`.
        #[qinvokable]
        #[cxx_name = "bridgeCertificates"]
        fn bridge_certificates(self: &MailService, account: f64);
        /// `json`: `{ was, now, launcher }`; `was` and `now` are `{ fingerprint, validFrom }`
        /// or null.
        #[qsignal]
        #[cxx_name = "bridgeCertificatesFound"]
        fn bridge_certificates_found(self: Pin<&mut MailService>, account: f64, json: QString);
        /// Starts Proton Mail Bridge from its desktop entry ("Open Bridge").
        #[qinvokable]
        #[cxx_name = "openBridge"]
        fn open_bridge(self: &MailService);
        /// The end of `changePassword` or `retryBlocked`: `state` is `done` (it syncs again),
        /// `refused` (the provider refused again), `offline` (not checked: no network or the
        /// server failed) or `failed`; `text` says why, for `failed`.
        #[qsignal]
        #[cxx_name = "fixFinished"]
        fn fix_finished(self: Pin<&mut MailService>, account: f64, state: QString, text: QString);

        /// What the account page's Services row needs beyond `accountsJson`. Answers with
        /// `servicesReady`.
        #[qinvokable]
        #[cxx_name = "requestServices"]
        fn request_services(self: &MailService, account: f64);
        /// `json`: `{ calendars }`, the Account's calendars (0 with none or before the first
        /// calendar sync).
        #[qsignal]
        #[cxx_name = "servicesReady"]
        fn services_ready(self: Pin<&mut MailService>, account: f64, json: QString);

        /// Counts the Account's Messages in the Outbox, for the remove dialog. Answers with
        /// `unsentCounted`.
        #[qinvokable]
        #[cxx_name = "countUnsent"]
        fn count_unsent(self: &MailService, account: f64);
        #[qsignal]
        #[cxx_name = "unsentCounted"]
        fn unsent_counted(self: Pin<&mut MailService>, account: f64, count: i32);

        /// Removes the Account with its mail on this computer, its Outbox Messages and its
        /// keyring secrets. Answers with `accountRemoved`.
        #[qinvokable]
        #[cxx_name = "removeAccount"]
        fn remove_account(self: &MailService, account: f64);
        /// `error` is empty when the Account is removed, else why it is not.
        #[qsignal]
        #[cxx_name = "accountRemoved"]
        fn account_removed(self: Pin<&mut MailService>, account: f64, error: QString);

        /// Disconnects a CalDAV calendar from a mail Account and clears its local events and
        /// calendar password. Answers with `accountUpdated`.
        #[qinvokable]
        #[cxx_name = "disconnectCalendar"]
        fn disconnect_calendar(self: &MailService, account: f64);

        /// Saves the Account's name and color (1 … 12); a color in use swaps with that Account.
        /// Answers with `accountUpdated`.
        #[qinvokable]
        #[cxx_name = "updateAccount"]
        fn update_account(self: &MailService, account: f64, name: &QString, tone: i32);
        /// Saves the Account's icon (a name from the icon library; empty: the first letter).
        /// Answers with `accountUpdated`.
        #[qinvokable]
        #[cxx_name = "setAccountIcon"]
        fn set_account_icon(self: &MailService, account: f64, name: &QString);
        /// Saves a custom photo for the Account from a local image file URL or path.
        /// Answers with `accountAvatarResult`.
        #[qinvokable]
        #[cxx_name = "setAccountAvatarFile"]
        fn set_account_avatar_file(self: &MailService, account: f64, file: &QString);
        /// Makes the Account's saved photo its active mark again. Answers with `accountUpdated`.
        #[qinvokable]
        #[cxx_name = "useAccountAvatar"]
        fn use_account_avatar(self: &MailService, account: f64);
        /// Removes the Account's photo so its icon or letter shows again.
        #[qinvokable]
        #[cxx_name = "clearAccountAvatar"]
        fn clear_account_avatar(self: &MailService, account: f64);
        /// Fetches the Account's photo from Gravatar when `gravatar_enabled` is true. Answers
        /// with `accountAvatarResult`.
        #[qinvokable]
        #[cxx_name = "fetchAccountAvatar"]
        fn fetch_account_avatar(self: &MailService, account: f64, gravatar_enabled: bool);
        /// Result of an account avatar change or fetch.
        #[qsignal]
        #[cxx_name = "accountAvatarResult"]
        fn account_avatar_result(
            self: Pin<&mut MailService>,
            account: f64,
            ok: bool,
            message: QString,
        );
        /// Saves whether the Account's mail is in the Unified Inbox and the other unified
        /// mailboxes. Answers with `accountUpdated`.
        #[qinvokable]
        #[cxx_name = "setAccountUnified"]
        fn set_account_unified(self: &MailService, account: f64, on: bool);
        /// Saves the Folder Archive moves to: the remote id `folder`, or Automatic for an empty
        /// one. Answers with `accountUpdated`.
        #[qinvokable]
        #[cxx_name = "setArchiveFolder"]
        fn set_archive_folder(self: &MailService, account: f64, folder: &QString);
        /// The facts of the account's "Archive folder" choice (`Service::archive_folders`).
        /// Answers with `archiveFoldersFound`.
        #[qinvokable]
        #[cxx_name = "archiveFolders"]
        fn archive_folders(self: &MailService, account: f64);
        /// `json` is null when the account's folders could not be read.
        #[qsignal]
        #[cxx_name = "archiveFoldersFound"]
        fn archive_folders_found(self: Pin<&mut MailService>, account: f64, json: QString);
        /// The icons of the library that match `query`, as JSON `[{name, label, path}]`: the
        /// suggested icons for an empty query (`account_icons::search`).
        #[qinvokable]
        #[cxx_name = "searchIcons"]
        fn search_icons(self: &MailService, query: &QString) -> QString;
        /// `error` is empty when the change is saved, else why it is not.
        #[qsignal]
        #[cxx_name = "accountUpdated"]
        fn account_updated(self: Pin<&mut MailService>, account: f64, error: QString);

        /// Saves the name people see with the Account's own address (empty: none). Answers
        /// with `accountUpdated`, as the sending changes below.
        #[qinvokable]
        #[cxx_name = "setSenderName"]
        fn set_sender_name(self: &MailService, account: f64, name: &QString);
        /// Adds the alias `address` with `name`, or renames it.
        #[qinvokable]
        #[cxx_name = "saveIdentity"]
        fn save_identity(self: &MailService, account: f64, address: &QString, name: &QString);
        /// Removes the alias `address` and its signature.
        #[qinvokable]
        #[cxx_name = "removeIdentity"]
        fn remove_identity(self: &MailService, account: f64, address: &QString);
        /// Saves the stored signature of the Account's `address` as it is: `json` is a stored
        /// signature of either form (docs/adr/0025: Undo puts one back); `null` removes it.
        #[qinvokable]
        #[cxx_name = "saveSignature"]
        fn save_signature(self: &MailService, account: f64, address: &QString, json: &QString);
        /// Sets where the signature of the Account's `address` goes: replies and forwards, and
        /// above the quoted mail.
        #[qinvokable]
        #[cxx_name = "setSignatureSwitches"]
        fn set_signature_switches(
            self: &MailService,
            account: f64,
            address: &QString,
            for_replies: bool,
            above_quote: bool,
        );
        /// Reads a Google Account's send-as addresses from Gmail and fills in the name, the
        /// aliases and the signatures that are not set.
        #[qinvokable]
        #[cxx_name = "importGmailIdentities"]
        fn import_gmail_identities(self: &MailService, account: f64);

        /// Saves the sync window of every Account: days as text, or `all`. A running sync keeps
        /// its window until Hyperbox starts again. Answers with `syncWindowSaved`.
        #[qinvokable]
        #[cxx_name = "setSyncWindow"]
        fn set_sync_window(self: &MailService, window: &QString);
        /// `error` is empty when the window is saved, else why it is not.
        #[qsignal]
        #[cxx_name = "syncWindowSaved"]
        fn sync_window_saved(self: Pin<&mut MailService>, error: QString);
    }

    impl cxx_qt::Initialize for MailService {}
    impl cxx_qt::Threading for MailService {}
}

use std::collections::HashMap;
use std::pin::Pin;
use std::time::{SystemTime, UNIX_EPOCH};

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use hyperbox_core::contract::Error;
use hyperbox_core::contract::model::{AccountId, FlagChanges, FolderId, MessageId, ThreadId};
use hyperbox_sync::{AccountState, Event, OutboxState};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;

use crate::commands;
use crate::menu_actions;
use crate::service::{Service, SyncWindow, service};
use account_state::{Since, accounts_text, calendar_accounts_text, state_texts};

pub struct MailServiceRust {
    menu_sequence: u64,
    menu_requests: HashMap<ThreadId, u64>,
    accounts_json: QString,
    calendar_accounts_json: QString,
    now_ms: f64,
    status: QString,
    offline_json: QString,
    account_states_json: QString,
}

impl Default for MailServiceRust {
    fn default() -> Self {
        let s = service();
        let mut since = Since::default();
        let (status, states) = state_texts(s, &mut since, now_ms());
        Self {
            menu_sequence: 0,
            menu_requests: HashMap::new(),
            accounts_json: QString::from(accounts_text(s).as_str()),
            calendar_accounts_json: QString::from(calendar_accounts_text(s).as_str()),
            now_ms: s.now.map_or(0.0, |t| t as f64 * 1000.0),
            status: QString::from(status),
            offline_json: QString::from("[]"),
            account_states_json: QString::from(states.as_str()),
        }
    }
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

impl cxx_qt::Initialize for qobject::MailService {
    fn initialize(self: Pin<&mut Self>) {
        let qt = self.qt_thread();
        let s = service();
        let mut events = s.engine.events();
        let mut accounts = s.watch_accounts();
        // An add may complete between this QObject's default snapshot and subscription.
        accounts.mark_changed();
        s.spawn(async move {
            let mut since = Since::default();
            let mut syncing = false;
            loop {
                let event = tokio::select! {
                    changed = accounts.changed() => {
                        if changed.is_err() { return; }
                        None
                    }
                    event = events.recv() => match event {
                        Ok(event) => Some(event),
                        Err(RecvError::Lagged(_)) => None,
                        Err(RecvError::Closed) => return,
                    },
                };
                let membership_changed = event.is_none();
                let sent = match event {
                    Some(Event::ActionFailed { error, .. }) => {
                        let text = format!("Could not apply a change: {error}");
                        qt.queue(move |service| service.notice(QString::from(text.as_str())))
                    }
                    // Refresh on changes to either the configured accounts or their sync states.
                    // A sent Message can have switched its Account to Graph (no event says so).
                    Some(
                        Event::Account { .. }
                        | Event::CalendarState { .. }
                        | Event::CalendarChanged { .. }
                        | Event::SyncActivityChanged { .. }
                        | Event::ServiceBlocked { .. }
                        | Event::Outbox {
                            state: OutboxState::Sent,
                            ..
                        },
                    )
                    | None => {
                        let offline: Vec<String> = s
                            .engine
                            .states()
                            .iter()
                            .filter(|(_, state)| matches!(state, AccountState::Offline(_)))
                            .filter_map(|(id, _)| {
                                s.account(*id).filter(|a| a.has_mail()).map(|a| a.address)
                            })
                            .collect();
                        let offline = serde_json::to_string(&offline).unwrap_or_default();
                        // A sync that ended (the first one of an Account fetches thousands of
                        // messages) left holes in the heap.
                        let was_syncing = std::mem::replace(
                            &mut syncing,
                            s.engine
                                .states()
                                .values()
                                .any(|state| matches!(state, AccountState::Syncing)),
                        );
                        if was_syncing && !syncing {
                            crate::memory::after_burst();
                        }
                        let (text, states) = state_texts(s, &mut since, now_ms());
                        let accounts = membership_changed.then(|| accounts_text(s));
                        let calendar_accounts =
                            membership_changed.then(|| calendar_accounts_text(s));
                        qt.queue(move |mut service| {
                            service.as_mut().set_status(text);
                            service.as_mut().set_offline(offline);
                            service.as_mut().set_account_states(states);
                            if let Some(accounts) = accounts {
                                service.as_mut().set_accounts(accounts);
                            }
                            if let Some(calendar_accounts) = calendar_accounts {
                                service.set_calendar_accounts(calendar_accounts);
                            }
                        })
                    }
                    Some(_) => Ok(()),
                };
                if sent.is_err() {
                    return;
                }
            }
        });
    }
}

impl qobject::MailService {
    fn set_offline(mut self: Pin<&mut Self>, json: String) {
        let json = QString::from(json.as_str());
        if self.offline_json != json {
            self.as_mut().rust_mut().offline_json = json;
            self.offline_json_changed();
        }
    }

    fn set_accounts(mut self: Pin<&mut Self>, json: String) {
        let json = QString::from(json.as_str());
        if self.accounts_json != json {
            self.as_mut().rust_mut().accounts_json = json;
            self.accounts_json_changed();
        }
    }

    fn set_calendar_accounts(mut self: Pin<&mut Self>, json: String) {
        let json = QString::from(json.as_str());
        if self.calendar_accounts_json != json {
            self.as_mut().rust_mut().calendar_accounts_json = json;
            self.calendar_accounts_json_changed();
        }
    }

    fn set_account_states(mut self: Pin<&mut Self>, json: String) {
        let json = QString::from(json.as_str());
        if self.account_states_json != json {
            self.as_mut().rust_mut().account_states_json = json;
            self.account_states_json_changed();
        }
    }

    fn retry(&self) {
        Self::wake_accounts(|_| true);
    }

    fn retry_account(&self, account: f64) {
        let id = AccountId(account as i64);
        Self::wake_accounts(|a| a == id);
    }

    fn wake_accounts(wanted: impl Fn(AccountId) -> bool) {
        let s = service();
        for (account, state) in s.engine.states() {
            // "Check for new mail" is a person's refresh: a synced account also syncs now, with
            // the IMAP full check (contract v14c). A running round keeps the wake for one more
            // round, which does the full check if this one is past it. Sign-in and Blocked wait
            // for their own action.
            if wanted(account)
                && matches!(
                    state,
                    AccountState::Idle
                        | AccountState::Syncing
                        | AccountState::Offline(_)
                        | AccountState::Failed(_)
                )
            {
                s.engine.wake(account);
            }
        }
    }

    fn set_status(mut self: Pin<&mut Self>, text: &str) {
        let text = QString::from(text);
        if self.status != text {
            self.as_mut().rust_mut().status = text;
            self.status_changed();
        }
    }

    fn set_starred(&self, thread: f64, starred: bool) {
        self.run(thread, move |s, id| async move {
            commands::set_starred(&s.engine, id, starred)
                .await
                .map(drop)
        });
    }

    fn set_unread(&self, thread: f64, unread: bool) {
        self.run(thread, move |s, id| async move {
            commands::set_unread(&s.engine, id, unread).await.map(drop)
        });
    }

    fn request_thread_menu(mut self: Pin<&mut Self>, thread: f64) {
        let id = ThreadId(thread as i64);
        let sequence = self.menu_sequence.wrapping_add(1);
        {
            let mut rust = self.as_mut().rust_mut();
            rust.menu_sequence = sequence;
            rust.menu_requests.insert(id, sequence);
        }
        let s = service();
        let qt = self.qt_thread();
        s.spawn(async move {
            let accounts = s.accounts();
            let result = s
                .read(move |store| menu_actions::context(store, id, &accounts))
                .await;
            let _ = qt.queue(move |mut service| {
                if service.menu_requests.get(&id) != Some(&sequence) {
                    return;
                }
                service.as_mut().rust_mut().menu_requests.remove(&id);
                let context = match result {
                    Ok(context) => context,
                    Err(e) => {
                        service
                            .as_mut()
                            .notice(QString::from(e.to_string().as_str()));
                        Value::Null
                    }
                };
                service.thread_menu_ready(thread, QString::from(context.to_string().as_str()));
            });
        });
    }

    fn move_thread(&self, thread: f64, destination: f64, source: f64) {
        let qt = self.qt_thread();
        self.run(thread, move |s, id| async move {
            let target = FolderId(destination as i64);
            let name = s
                .read(move |store| menu_actions::destination_name(store, id, target))
                .await?;
            // Choosing the source again must never remove it.
            let remove = (source > 0.0 && source != destination).then_some(FolderId(source as i64));
            commands::move_to(&s.engine, id, vec![target], remove.into_iter().collect()).await?;
            let _ = qt.queue(move |service| {
                service.action_completed(QString::from(format!("Moved to {name}").as_str()))
            });
            Ok(())
        });
    }

    fn unarchive_thread(&self, thread: f64) {
        self.run(thread, |s, id| async move {
            commands::unarchive(&s.engine, id).await.map(drop)
        });
    }

    fn mark_unread_from(&self, thread: f64, message: f64) {
        let qt = self.qt_thread();
        self.run(thread, move |s, id| async move {
            let targets = s
                .read(move |store| {
                    menu_actions::unread_targets(&store.thread(id)?, MessageId(message as i64))
                })
                .await?;
            for target in targets {
                s.engine
                    .set_flags(
                        target,
                        FlagChanges {
                            seen: Some(false),
                            ..Default::default()
                        },
                    )
                    .await?;
            }
            let _ = qt.queue(|service| {
                service.action_completed(QString::from("Marked as unread from here"))
            });
            Ok(())
        });
    }

    fn count_unsent(&self, account: f64) {
        let qt = self.qt_thread();
        let s = service();
        let id = AccountId(account as i64);
        s.spawn(async move {
            let count = match s.engine.outbox().await {
                Ok(items) => items.iter().filter(|i| i.account == id).count() as i32,
                Err(e) => {
                    log::warn!("the outbox did not load: {e}");
                    0
                }
            };
            let _ = qt.queue(move |service| service.unsent_counted(account, count));
        });
    }

    fn remove_account(&self, account: f64) {
        let qt = self.qt_thread();
        let s = service();
        let id = AccountId(account as i64);
        s.spawn(async move {
            let _ = match s.remove_account(id).await {
                Ok(_) => {
                    let mut since = Since::default();
                    let (text, states) = state_texts(s, &mut since, now_ms());
                    qt.queue(move |mut service| {
                        service.as_mut().set_status(text);
                        service.as_mut().set_account_states(states);
                        service.account_removed(account, QString::default());
                    })
                }
                Err(e) => {
                    let text = e.to_string();
                    qt.queue(move |service| {
                        service.account_removed(account, QString::from(text.as_str()))
                    })
                }
            };
        });
    }

    fn disconnect_calendar(&self, account: f64) {
        let qt = self.qt_thread();
        let s = service();
        let id = AccountId(account as i64);
        s.spawn(async move {
            let text = s
                .disconnect_caldav_calendar(id)
                .await
                .err()
                .map(|e| e.to_string())
                .unwrap_or_default();
            let _ = qt.queue(move |service| {
                service.account_updated(account, QString::from(text.as_str()))
            });
        });
    }

    fn update_account(&self, account: f64, name: &QString, tone: i32) {
        let qt = self.qt_thread();
        let s = service();
        let id = AccountId(account as i64);
        let name = name.to_string();
        let tone = u8::try_from(tone).unwrap_or(0);
        s.spawn(async move {
            let error = match s.update_account(id, &name, tone).await {
                Ok(()) => String::new(),
                Err(e) => e.to_string(),
            };
            let _ = qt.queue(move |service| {
                service.account_updated(account, QString::from(error.as_str()));
            });
        });
    }

    fn set_account_icon(&self, account: f64, name: &QString) {
        let name = name.to_string();
        self.change_sending(account, move |s| async move {
            s.set_account_icon(AccountId(account as i64), &name).await
        });
    }

    fn set_account_avatar_file(&self, account: f64, file: &QString) {
        let qt = self.qt_thread();
        let s = service();
        let path = crate::file_url::local_path(&file.to_string());
        s.spawn(async move {
            let (ok, message) = match s
                .set_account_avatar_file(AccountId(account as i64), &path)
                .await
            {
                Ok(()) => (true, String::new()),
                Err(e) => (false, e.to_string()),
            };
            let _ = qt.queue(move |service| {
                service.account_avatar_result(account, ok, QString::from(message.as_str()));
            });
        });
    }

    fn use_account_avatar(&self, account: f64) {
        self.change_sending(account, move |s| async move {
            s.use_account_avatar(AccountId(account as i64)).await
        });
    }

    fn clear_account_avatar(&self, account: f64) {
        self.change_sending(account, move |s| async move {
            s.clear_account_avatar(AccountId(account as i64)).await
        });
    }

    fn fetch_account_avatar(&self, account: f64, gravatar_enabled: bool) {
        let qt = self.qt_thread();
        let s = service();
        s.spawn(async move {
            let (ok, message) = match s
                .fetch_account_avatar(AccountId(account as i64), gravatar_enabled)
                .await
            {
                Ok(true) => (true, String::new()),
                Ok(false) => (
                    false,
                    "Hyperbox found no photo for this address. Choose an image from your computer."
                        .into(),
                ),
                Err(e) => (false, e.to_string()),
            };
            let _ = qt.queue(move |service| {
                service.account_avatar_result(account, ok, QString::from(message.as_str()));
            });
        });
    }

    fn set_account_unified(&self, account: f64, on: bool) {
        self.change_sending(account, move |s| async move {
            s.set_account_unified(AccountId(account as i64), on).await
        });
    }

    fn set_archive_folder(&self, account: f64, folder: &QString) {
        let folder = Some(folder.to_string()).filter(|f| !f.is_empty());
        self.change_sending(account, move |s| async move {
            s.set_archive_folder(AccountId(account as i64), folder)
                .await
        });
    }

    fn archive_folders(&self, account: f64) {
        let qt = self.qt_thread();
        let s = service();
        s.spawn(async move {
            let json = s
                .archive_folders(AccountId(account as i64))
                .await
                .unwrap_or(serde_json::Value::Null)
                .to_string();
            let _ = qt.queue(move |service| {
                service.archive_folders_found(account, QString::from(json.as_str()));
            });
        });
    }

    fn search_icons(&self, query: &QString) -> QString {
        QString::from(
            crate::account_icons::search(&query.to_string())
                .to_string()
                .as_str(),
        )
    }

    /// Runs a change of the Account's sending on the mail runtime and answers with
    /// `accountUpdated`.
    fn change_sending<F>(&self, account: f64, change: impl FnOnce(&'static Service) -> F)
    where
        F: Future<Output = Result<(), Error>> + Send + 'static,
    {
        let qt = self.qt_thread();
        let work = change(service());
        service().spawn(async move {
            let error = work.await.err().map(|e| e.to_string()).unwrap_or_default();
            let _ = qt.queue(move |service| {
                service.account_updated(account, QString::from(error.as_str()));
            });
        });
    }

    fn set_sender_name(&self, account: f64, name: &QString) {
        let name = name.to_string();
        self.change_sending(account, move |s| async move {
            s.set_sender_name(AccountId(account as i64), &name).await
        });
    }

    fn save_identity(&self, account: f64, address: &QString, name: &QString) {
        let (address, name) = (address.to_string(), name.to_string());
        self.change_sending(account, move |s| async move {
            s.save_identity(AccountId(account as i64), &address, &name)
                .await
        });
    }

    fn remove_identity(&self, account: f64, address: &QString) {
        let address = address.to_string();
        self.change_sending(account, move |s| async move {
            s.remove_identity(AccountId(account as i64), &address).await
        });
    }

    fn save_signature(&self, account: f64, address: &QString, json: &QString) {
        let address = address.to_string();
        let stored = serde_json::from_str::<serde_json::Value>(&json.to_string());
        self.change_sending(account, move |s| async move {
            let id = AccountId(account as i64);
            match stored {
                Ok(serde_json::Value::Null) => s.remove_signature(id, &address).await,
                Ok(stored) => s.save_stored_signature(id, &address, stored).await,
                Err(_) => Err(Error::Invalid("Could not read the signature.".into())),
            }
        });
    }

    fn set_signature_switches(
        &self,
        account: f64,
        address: &QString,
        for_replies: bool,
        above_quote: bool,
    ) {
        let address = address.to_string();
        self.change_sending(account, move |s| async move {
            s.set_signature_switches(
                AccountId(account as i64),
                &address,
                for_replies,
                above_quote,
            )
            .await
        });
    }

    fn import_gmail_identities(&self, account: f64) {
        self.change_sending(account, move |s| async move {
            s.import_gmail_identities(AccountId(account as i64)).await
        });
    }

    fn set_sync_window(&self, window: &QString) {
        let qt = self.qt_thread();
        let s = service();
        let window = SyncWindow::parse(&window.to_string());
        s.spawn(async move {
            let error = match window {
                Some(window) => s.set_sync_window(window).await.err(),
                None => Some(Error::Invalid("This sync window is not valid.".into())),
            }
            .map_or_else(String::new, |e| e.to_string());
            let _ = qt.queue(move |service| {
                service.sync_window_saved(QString::from(error.as_str()));
            });
        });
    }

    /// Runs an action on the mail runtime; a failure becomes a `notice`.
    fn run<F, Fut>(&self, thread: f64, action: F)
    where
        F: FnOnce(&'static Service, ThreadId) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = hyperbox_core::contract::Result<()>> + Send + 'static,
    {
        if thread < 0.0 {
            return;
        }
        let id = ThreadId(thread as i64);
        let qt = self.qt_thread();
        let s = service();
        s.spawn(async move {
            if let Err(e) = action(s, id).await {
                let text = e.to_string();
                let _ = qt.queue(move |service| service.notice(QString::from(text.as_str())));
            }
        });
    }
}
