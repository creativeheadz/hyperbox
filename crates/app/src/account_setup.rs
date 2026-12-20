//! `AccountSetup` (QML singleton): adding an IMAP Account. It finds the server settings for an address, tests
//! them with the password before anything is saved, saves the Account with its password in the
//! keyring, and reports the first sync. The password is never logged or kept here.
//!
//! JSON to QML:
//! - `found`: `{address, duplicate, known, name, source, from, settings, fallback_user,
//!   verified, calendar, help, profile}`; `source` is `preset` (a profile: by domain, MX, tenant or
//!   server host), `autoconfig` (the other discovery steps) or `none`; `from` names the step
//!   (`profile`, `mx`, `srv`, `probe`, …); `settings` is
//!   `ImapSettings` (editable host suggestions for `none`); `verified` is false when the servers
//!   came from DNS (docs/adr/0016 D8); `calendar` says the profile has a calendar; `help` holds
//!   the profile's pages (`app_password`, `settings`, `plans`), each a URL or null;
//!   `calendar_host` is the profile's CalDAV host or null; `profile`
//!   is the `ProfileId` the Account is saved with (`generic` without a profile).
//!   An added address is `{address, duplicate: true}`. A Microsoft address (by domain, MX or
//!   tenant) has `profile` `microsoft`: it signs in with Microsoft in the browser.
//! - `checked`: `{ok: true, settings, can_move, has_archive}` or `{ok: false, side, kind}`;
//!   `side` is `imap` or `smtp`, `kind` is `keyring`, `offline`, `password`, `not_found`,
//!   `certificate` (with `reason`: `unknown_issuer`, `expired`, `wrong_name` or `other`) or
//!   `connect`.
//! - `calendarFound`: `{ok: true, home_set, host, discovered, calendars: [{name, color}]}`, or
//!   `{ok: false, kind}` with `kind` `not_found` (nothing found from the address), `not_calendar`
//!   (the typed address has no calendars; with `host`), `other_host` (only a host outside the
//!   address's site; with `host` and `url`), `password` (the password does not open the
//!   calendar), `offline` or `invalid` (the typed text is not an `https` address).
//! - `saved`: `{ok: true, id, name, tone}` or `{ok: false, kind: "failed"}`.
//! - `googleClientRead` and `googleClientSaved`: `{ok: true, file, project}` or
//!   `{ok: false, file, kind}`; `kind` is `notClient`, `web` (a Web application client) or
//!   `unreadable`. The client's secret never reaches QML.
//! - `calendarSignIn`: `state` `browser` (open `url`), `connected`, `cancelled`, `wrongAccount`
//!   or `failed`, and the copy.
//! - `syncing`: `[{name, tone, messages, total}]`, the Accounts in a first (or full) sync;
//!   `total` is about how many Messages it brings, 0 when unknown.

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
        // Real mode with no Account: Main.qml shows first-run setup.
        #[qproperty(bool, needed, READ, NOTIFY)]
        // The Accounts in their first sync, as JSON (module doc).
        #[qproperty(QString, syncing, READ, NOTIFY)]
        // The Google Cloud project of the person's own Google app, when one is imported; empty
        // when sign-ins use Hyperbox's app.
        #[qproperty(QString, google_project, cxx_name = "googleProject", READ, NOTIFY)]
        type AccountSetup = super::AccountSetupRust;

        /// The text looks like a mail address (the Continue button).
        #[qinvokable]
        #[cxx_name = "isAddress"]
        fn is_address(self: &AccountSetup, text: &QString) -> bool;

        /// Looks for the address's settings with the discovery ladder. Answers with `found`.
        #[qinvokable]
        fn find(self: Pin<&mut AccountSetup>, address: &QString);

        /// Tests `request` (`{settings, fallback_user, certificate}`) with the password: the
        /// keyring, then IMAP, then SMTP. With `certificate` (Proton Mail Bridge, the
        /// fingerprint the person trusted), both servers accept only that certificate. Answers
        /// with `stage` per server, then `checked`.
        #[qinvokable]
        fn check(self: Pin<&mut AccountSetup>, request: &QString, password: &QString);

        /// Reads the certificate of Proton Mail Bridge on this computer, with no sign-in
        /// (`settings`: the IMAP and SMTP settings of the Proton profile). Answers with
        /// `bridgeFound`: `{ ok: true, fingerprint, valid_from }` (`valid_from` is
        /// `YYYY-MM-DD` or null) or `{ ok: false }` when Bridge does not answer.
        #[qinvokable]
        #[cxx_name = "findBridge"]
        fn find_bridge(self: Pin<&mut AccountSetup>, settings: &QString);

        /// Checks that the keyring can take a secret now (F12), before a Google sign-in opens
        /// the browser. Answers with `keyringChecked`.
        #[qinvokable]
        #[cxx_name = "checkKeyring"]
        fn check_keyring(self: &AccountSetup);

        /// The color (1 … 4) the Account being added gets.
        #[qinvokable]
        #[cxx_name = "nextTone"]
        fn next_tone(self: &AccountSetup) -> i32;

        /// The swatch of each calendar `calendarFound` listed (`colors`: a JSON list of server
        /// colors or nulls), as the calendar views place them: a JSON list of `#rrggbb` or null
        /// for the account shades. `theme` is `canvas surface surface-hover cal-off-hours`.
        #[qinvokable]
        #[cxx_name = "calendarSwatches"]
        fn calendar_swatches(self: &AccountSetup, colors: &QString, theme: &QString) -> QString;

        /// Reads `needed` again: after an Account was added another way (Google sign-in), or the
        /// last one was removed.
        #[qinvokable]
        fn refresh(self: Pin<&mut AccountSetup>);

        /// Drops the answer of a running `find` or `check` (Back while it runs).
        #[qinvokable]
        fn cancel(self: Pin<&mut AccountSetup>);

        /// Finds the calendar of the Account being added with CalDAV discovery (docs/adr/0016
        /// D8), off the GUI thread. `request` is `{address, user, profile, url}`: `url` is a
        /// calendar address the person typed or a host they said yes to, else the address and
        /// then the profile's CalDAV host are tried. `password` is the mail password, or the
        /// calendar's own. Answers with `calendarFound`.
        #[qinvokable]
        #[cxx_name = "findCalendar"]
        fn find_calendar(self: Pin<&mut AccountSetup>, request: &QString, password: &QString);

        /// Saves the Account (`{address, name, settings, profile, calendar, certificate}` from a
        /// passed check; `calendar` is `{home_set, discovered}` from `calendarFound`, or null;
        /// `certificate` is the Bridge fingerprint the check accepted, or null) and
        /// starts syncing it. `calendar_password` is empty when the mail password opens the
        /// calendar. Answers with `saved`.
        #[qinvokable]
        fn save(
            self: Pin<&mut AccountSetup>,
            request: &QString,
            password: &QString,
            calendar_password: &QString,
        );

        #[qsignal]
        fn found(self: Pin<&mut AccountSetup>, json: QString);
        /// `imap` or `smtp`: the server the test signs in to now.
        #[qsignal]
        fn stage(self: Pin<&mut AccountSetup>, side: QString);
        #[qsignal]
        fn checked(self: Pin<&mut AccountSetup>, json: QString);
        #[qsignal]
        #[cxx_name = "bridgeFound"]
        fn bridge_found(self: Pin<&mut AccountSetup>, json: QString);
        #[qsignal]
        #[cxx_name = "calendarFound"]
        fn calendar_found(self: Pin<&mut AccountSetup>, json: QString);
        #[qsignal]
        fn saved(self: Pin<&mut AccountSetup>, json: QString);
        #[qsignal]
        #[cxx_name = "keyringChecked"]
        fn keyring_checked(self: Pin<&mut AccountSetup>, ready: bool);

        /// Reads a Google client file (`client_secret_….json`, a path or a `file:` URL) and
        /// says what it is. Nothing is kept. Answers with `googleClientRead`.
        #[qinvokable]
        #[cxx_name = "readGoogleClient"]
        fn read_google_client(self: &AccountSetup, file: &QString);
        /// Reads the file again and keeps its client as the profile's `google.env`: every
        /// Google sign-in uses it from then on. Answers with `googleClientSaved`.
        #[qinvokable]
        #[cxx_name = "saveGoogleClient"]
        fn save_google_client(self: &AccountSetup, file: &QString);
        #[qsignal]
        #[cxx_name = "googleClientRead"]
        fn google_client_read(self: Pin<&mut AccountSetup>, json: QString);
        #[qsignal]
        #[cxx_name = "googleClientSaved"]
        fn google_client_saved(self: Pin<&mut AccountSetup>, json: QString);

        /// Adds Google Calendar to a saved Account (an app password Gmail Account): a Google
        /// sign-in for the calendar only. Answers with `calendarSignIn`.
        #[qinvokable]
        #[cxx_name = "addGoogleCalendar"]
        fn add_google_calendar(self: Pin<&mut AccountSetup>, account: f64);
        /// Ends the calendar sign-in that waits (`calendarSignIn` `cancelled`).
        #[qinvokable]
        #[cxx_name = "cancelGoogleCalendar"]
        fn cancel_google_calendar(self: Pin<&mut AccountSetup>);
        #[qsignal]
        #[cxx_name = "calendarSignIn"]
        fn calendar_sign_in(
            self: Pin<&mut AccountSetup>,
            state: QString,
            text: QString,
            url: QString,
        );
        /// Adds or updates a custom CalDAV calendar (for example Radicale). `request` is
        /// `{ account, name, url, user }`: `account < 0` creates a standalone calendar account;
        /// `account >= 0` attaches or edits it on that account. Answers with `caldavCalendarSaved`.
        #[qinvokable]
        #[cxx_name = "saveCaldavCalendar"]
        fn save_caldav_calendar(
            self: Pin<&mut AccountSetup>,
            request: &QString,
            password: &QString,
        );
        #[qsignal]
        #[cxx_name = "caldavCalendarSaved"]
        fn caldav_calendar_saved(self: Pin<&mut AccountSetup>, json: QString);
    }

    impl cxx_qt::Initialize for AccountSetup {}
    impl cxx_qt::Threading for AccountSetup {}
}

use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::Arc;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use hyperbox_caldav::{CalDav, Candidate, Credentials, Found as DavFound, Net, Quirks, SystemNet};
use hyperbox_core::contract::BoxFuture;
use hyperbox_core::contract::Error;
use hyperbox_core::contract::model::{AccountId, FolderRole, ProfileId};
use hyperbox_core::contract::source::PasswordSource;
use hyperbox_imap::setup::{self, CertificateReason, Problem, ProblemKind, Side};
use hyperbox_imap::{Fingerprint, ImapSettings, Security, Server};
use hyperbox_providers::discovery::{self, Cancel, Discovery, Found, Ladder, Step};
use hyperbox_providers::{CalendarService, Profile};
use hyperbox_sync::{AccountState, Event};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::file_url::local_path;
use crate::service::bridge::Trusted;
use crate::service::calendar::ConsentError;
use crate::service::{NewCalendar, service};

pub struct AccountSetupRust {
    needed: bool,
    syncing: QString,
    google_project: QString,
    /// Ends the calendar sign-in that waits.
    calendar_consent: Option<tokio::sync::oneshot::Sender<()>>,
    /// Counts `find`, `check` and `cancel` calls: an answer for an older call is dropped.
    run: u64,
    /// Stops the running `find` when a new run starts.
    cancel: Cancel,
}

impl Default for AccountSetupRust {
    fn default() -> Self {
        Self {
            needed: service().needs_setup(),
            syncing: QString::from("[]"),
            google_project: QString::default(),
            calendar_consent: None,
            run: 0,
            cancel: Cancel::new(),
        }
    }
}

/// What `check` and `save` get from QML.
#[derive(Deserialize)]
struct Request {
    #[serde(default)]
    address: String,
    #[serde(default)]
    name: String,
    settings: ImapSettings,
    #[serde(default)]
    fallback_user: Option<String>,
    /// The `profile` of the `found` answer: the provider discovery found.
    #[serde(default)]
    profile: Option<ProfileId>,
    /// The calendar `calendarFound` gave, or none.
    #[serde(default)]
    calendar: Option<FoundCalendar>,
    /// The Bridge certificate the person trusted (`bridgeFound`'s answer), or none.
    #[serde(default)]
    certificate: Option<TrustedCertificate>,
    /// The JMAP session URL: in `check`, the one `found` gave, tried before IMAP; in `save`,
    /// the one `checked` passed, and the Account then reads and sends over JMAP.
    #[serde(default)]
    jmap: Option<String>,
}

#[derive(Deserialize)]
struct TrustedCertificate {
    /// 64 hex digits.
    fingerprint: String,
    #[serde(default)]
    valid_from: Option<String>,
}

impl Request {
    /// The trusted Bridge certificate; a fingerprint that does not read is an error.
    fn certificate(&self) -> Result<Option<Trusted>, ()> {
        self.certificate
            .as_ref()
            .map(|c| {
                Ok(Trusted {
                    fingerprint: Fingerprint::parse(&c.fingerprint).ok_or(())?,
                    valid_from: c.valid_from.clone(),
                })
            })
            .transpose()
    }
}

#[derive(Deserialize)]
struct FoundCalendar {
    home_set: String,
    discovered: Value,
}

/// What `findCalendar` gets from QML.
#[derive(Deserialize)]
struct CalendarRequest {
    address: String,
    /// The mail login name (or a custom CalDAV login when `custom_user` is true).
    user: String,
    #[serde(default)]
    custom_user: bool,
    #[serde(default)]
    profile: Option<ProfileId>,
    #[serde(default)]
    url: Option<String>,
}

/// What `saveCaldavCalendar` gets from QML.
#[derive(Deserialize)]
struct CustomCaldavRequest {
    account: f64,
    #[serde(default)]
    name: String,
    url: String,
    user: String,
}

impl cxx_qt::Initialize for qobject::AccountSetup {
    /// Follows the first syncs: `SyncProgress` counts, and any other state of the Account ends
    /// its entry. An Account's state also means the Account list may have changed (an Account
    /// added another way, such as Google sign-in), so `needed` is read again.
    fn initialize(self: Pin<&mut Self>) {
        let qt = self.qt_thread();
        let s = service();
        let project_qt = self.qt_thread();
        std::thread::spawn(move || {
            let project = hyperbox_auth::own_google_project(&hyperbox_core::profile::home());
            let _ = project_qt.queue(move |setup| setup.set_project(project.unwrap_or_default()));
        });
        let mut events = s.engine.events();
        s.spawn(async move {
            // Messages saved so far, and about how many the sync brings.
            let mut counts: BTreeMap<AccountId, (u64, Option<u64>)> = BTreeMap::new();
            loop {
                let changed = match events.recv().await {
                    Ok(Event::SyncProgress {
                        account,
                        messages,
                        total,
                    }) => {
                        counts.insert(account, (messages, total));
                        true
                    }
                    Ok(Event::Account { account, state }) => {
                        if !s.needs_setup() && qt.queue(|setup| setup.set_done()).is_err() {
                            return;
                        }
                        state != AccountState::Syncing && counts.remove(&account).is_some()
                    }
                    Ok(_) | Err(RecvError::Lagged(_)) => false,
                    Err(RecvError::Closed) => return,
                };
                if !changed {
                    continue;
                }
                let list: Vec<Value> = counts
                    .iter()
                    .filter_map(|(id, &(messages, total))| {
                        let a = s.account(*id)?;
                        // An estimate: never below the count.
                        let total = total.map_or(0, |t| t.max(messages));
                        Some(json!({
                            "id": id.0, "name": a.name, "tone": a.tone, "messages": messages, "total": total,
                        }))
                    })
                    .collect();
                let text = Value::Array(list).to_string();
                if qt.queue(move |setup| setup.set_syncing_text(text)).is_err() {
                    return;
                }
            }
        });
    }
}

impl qobject::AccountSetup {
    fn is_address(&self, text: &QString) -> bool {
        hyperbox_providers::is_address(&text.to_string())
    }

    /// A new run; answers of earlier runs are dropped and a running `find` stops.
    fn next_run(mut self: Pin<&mut Self>) -> u64 {
        let run = self.run + 1;
        let mut this = self.as_mut().rust_mut();
        this.run = run;
        std::mem::replace(&mut this.cancel, Cancel::new()).cancel();
        run
    }

    fn cancel(self: Pin<&mut Self>) {
        self.next_run();
    }

    fn refresh(self: Pin<&mut Self>) {
        // Both ways: an Account added another way ends first-run setup, and removing the last one
        // starts it again.
        let needed = service().needs_setup();
        self.set_needed(needed);
    }

    fn check_keyring(&self) {
        let qt = self.qt_thread();
        let s = service();
        s.spawn(async move {
            let ready = s.keyring_ready().await.is_ok();
            let _ = qt.queue(move |setup| setup.keyring_checked(ready));
        });
    }

    fn next_tone(&self) -> i32 {
        i32::from(service().next_tone())
    }

    fn calendar_swatches(&self, colors: &QString, theme: &QString) -> QString {
        let colors: Vec<Option<String>> =
            serde_json::from_str(&colors.to_string()).unwrap_or_default();
        let json = json!(swatches(&colors, &theme.to_string()));
        QString::from(json.to_string().as_str())
    }

    fn find(mut self: Pin<&mut Self>, address: &QString) {
        let run = self.as_mut().next_run();
        let address = address.to_string().trim().to_owned();
        let cancel = self.cancel.clone();
        let qt = self.qt_thread();
        let s = service();
        s.spawn(async move {
            let json = if s.account_with_address(&address).is_some() {
                json!({ "address": address, "duplicate": true })
            } else if s.is_demo() {
                // The demo (tools, tests) never goes on the network: profiles by domain only.
                found_json(&address, discovery::by_profile(&address).ok())
            } else {
                let found = match Ladder::system() {
                    Some(ladder) => ladder.find(&address, &cancel).await.ok(),
                    None => None,
                };
                found_json(&address, found)
            };
            let _ = qt.queue(move |setup| {
                if setup.run == run {
                    setup.found(QString::from(json.to_string().as_str()));
                }
            });
        });
    }

    fn check(mut self: Pin<&mut Self>, request: &QString, password: &QString) {
        let run = self.as_mut().next_run();
        let request: Request = match serde_json::from_str(&request.to_string()) {
            Ok(r) => r,
            Err(_) => {
                let failed = failure(Side::Imap, ProblemKind::CannotConnect);
                self.checked(QString::from(failed.to_string().as_str()));
                return;
            }
        };
        let s = service();
        // The demo never connects to Bridge (`find_bridge`): the tests send its answers.
        if s.is_demo() && request.certificate.is_some() {
            return;
        }
        let password = secret(password);
        let qt = self.qt_thread();
        s.spawn(async move {
            let answer = |json: Value| {
                let _ = qt.queue(move |setup| {
                    if setup.run == run {
                        setup.checked(QString::from(json.to_string().as_str()));
                    }
                });
            };
            if s.keyring_ready().await.is_err() {
                answer(json!({ "ok": false, "side": "imap", "kind": "keyring" }));
                return;
            }
            let stage = |side: Side| {
                let name = QString::from(side_name(side));
                let _ = qt.queue(move |setup| {
                    if setup.run == run {
                        setup.stage(name);
                    }
                });
            };
            // A JMAP server reads, sends and pushes over one connection: it goes first. When it
            // refuses (a server that takes the password over IMAP only) or cannot be reached,
            // IMAP and SMTP are next.
            let mut jmap_problem = None;
            if let (Some(session), None) = (&request.jmap, &request.certificate) {
                stage(Side::Imap);
                // The saved Account signs in with its address (`hyperbox-backends`), so the
                // check does too: a server that takes only another login fails here and gets
                // IMAP, never an Account that cannot sign in after setup.
                let user = request.address.trim();
                match check_jmap(session, user, &password).await {
                    Ok(has_archive) => {
                        let mut settings = request.settings.clone();
                        settings.user = user.to_owned();
                        answer(json!({
                            "ok": true,
                            "settings": settings,
                            "jmap": session,
                            "can_move": true,
                            "has_archive": has_archive,
                        }));
                        return;
                    }
                    Err(kind) => jmap_problem = Some(kind),
                }
            }
            let fallback = request.fallback_user.as_deref();
            let result = match request.certificate() {
                Ok(None) => setup::check(&request.settings, fallback, &password, stage).await,
                Ok(Some(trusted)) => {
                    let fingerprint = trusted.fingerprint;
                    setup::check_bridge(&request.settings, &password, fingerprint, stage).await
                }
                Err(()) => Err(Problem {
                    side: Side::Imap,
                    kind: ProblemKind::Certificate(CertificateReason::Other),
                }),
            };
            answer(match result {
                Ok(c) => json!({
                    "ok": true,
                    "settings": c.settings,
                    "can_move": c.can_move,
                    "has_archive": c.has_archive,
                }),
                // No IMAP server there: what JMAP said is the problem.
                Err(Problem {
                    kind: ProblemKind::NotFound | ProblemKind::CannotConnect,
                    ..
                }) if jmap_problem.is_some() => failure(Side::Imap, jmap_problem.unwrap()),
                Err(Problem { side, kind }) => failure(side, kind),
            });
        });
    }

    fn find_bridge(mut self: Pin<&mut Self>, settings: &QString) {
        let run = self.as_mut().next_run();
        let s = service();
        // The demo never goes on the network: the tests and the capture driver send its
        // answers.
        if s.is_demo() {
            return;
        }
        let Ok(settings) = serde_json::from_str::<ImapSettings>(&settings.to_string()) else {
            self.bridge_found(QString::from(r#"{"ok":false}"#));
            return;
        };
        let qt = self.qt_thread();
        s.spawn(async move {
            let json = bridge_json(setup::bridge_certificate(&settings.imap).await);
            let _ = qt.queue(move |setup| {
                if setup.run == run {
                    setup.bridge_found(QString::from(json.to_string().as_str()));
                }
            });
        });
    }

    fn find_calendar(mut self: Pin<&mut Self>, request: &QString, password: &QString) {
        let run = self.as_mut().next_run();
        let s = service();
        // The demo has no calendar server and never goes on the network: the tests and the
        // capture driver send its answers.
        if s.is_demo() {
            return;
        }
        let answer = match serde_json::from_str::<CalendarRequest>(&request.to_string()) {
            Ok(request) => request,
            Err(_) => {
                self.calendar_found(QString::from(r#"{"ok":false,"kind":"not_found"}"#));
                return;
            }
        };
        let password = secret(password);
        let qt = self.qt_thread();
        s.spawn(async move {
            let json = find_calendar(Arc::new(SystemNet::new()), &answer, &password).await;
            let _ = qt.queue(move |setup| {
                if setup.run == run {
                    setup.calendar_found(QString::from(json.to_string().as_str()));
                }
            });
        });
    }

    fn save(
        self: Pin<&mut Self>,
        request: &QString,
        password: &QString,
        calendar_password: &QString,
    ) {
        let qt = self.qt_thread();
        let request: Request = match serde_json::from_str(&request.to_string()) {
            Ok(r) => r,
            Err(_) => {
                self.saved(QString::from(r#"{"ok":false,"kind":"failed"}"#));
                return;
            }
        };
        let password = secret(password);
        let calendar_password = secret(calendar_password);
        let s = service();
        s.spawn(async move {
            let Ok(certificate) = request.certificate() else {
                let _ = qt.queue(|setup| {
                    setup.saved(QString::from(r#"{"ok":false,"kind":"failed"}"#));
                });
                return;
            };
            let Request {
                address,
                name,
                settings,
                profile,
                calendar,
                jmap,
                ..
            } = request;
            let profile = profile.unwrap_or(ProfileId::Generic);
            let calendar = calendar.map(|c| NewCalendar {
                home_set: c.home_set,
                discovered: c.discovered,
                password: (!calendar_password.is_empty()).then_some(calendar_password),
            });
            let result = match jmap {
                Some(session) => {
                    s.add_jmap_account(&address, &name, profile, session, password, calendar)
                        .await
                }
                None => {
                    s.add_imap_account(
                        &address,
                        &name,
                        profile,
                        settings,
                        password,
                        calendar,
                        certificate,
                    )
                    .await
                }
            };
            let json = match result {
                Ok(account) => {
                    json!({ "ok": true, "id": account.id.0, "name": account.name, "tone": account.tone })
                }
                // The demo refuses on purpose (`Invalid`); anything else is worth a log line.
                Err(e) => {
                    if !matches!(e, Error::Invalid(_)) {
                        log::error!("the account was not saved: {e}");
                    }
                    json!({ "ok": false, "kind": "failed" })
                }
            };
            // `saved` first: the first-run screen goes away when `needed` turns false.
            let _ = qt.queue(move |mut setup| {
                setup
                    .as_mut()
                    .saved(QString::from(json.to_string().as_str()));
                if json["ok"] == true {
                    setup.set_done();
                }
            });
        });
    }

    fn read_google_client(&self, file: &QString) {
        let file = local_path(&file.to_string());
        let qt = self.qt_thread();
        std::thread::spawn(move || {
            let json = client_json(&file, read_client(&file).map(|c| c.project_id));
            let _ = qt.queue(move |setup| setup.google_client_read(QString::from(json.as_str())));
        });
    }

    fn save_google_client(&self, file: &QString) {
        let file = local_path(&file.to_string());
        let qt = self.qt_thread();
        std::thread::spawn(move || {
            let saved = read_client(&file).and_then(|client| {
                hyperbox_auth::save_google_client(&client, &hyperbox_core::profile::home())
                    .map(|()| client.project_id)
                    .map_err(|e| {
                        log::warn!("cannot keep the Google client file: {e}");
                        "unreadable"
                    })
            });
            let project = saved.clone().unwrap_or_default();
            let json = client_json(&file, saved);
            let _ = qt.queue(move |mut setup| {
                if !project.is_empty() {
                    setup.as_mut().set_project(project);
                }
                setup.google_client_saved(QString::from(json.as_str()))
            });
        });
    }

    fn add_google_calendar(mut self: Pin<&mut Self>, account: f64) {
        let (cancel, cancelled) = tokio::sync::oneshot::channel();
        // A new sign-in ends the one that waits.
        if let Some(old) = self.as_mut().rust_mut().calendar_consent.replace(cancel) {
            let _ = old.send(());
        }
        let qt = self.qt_thread();
        let browser_qt = self.qt_thread();
        let s = service();
        s.spawn(async move {
            let browser = move |url: &str| {
                let url = QString::from(url);
                let _ = browser_qt.queue(move |setup| {
                    setup.calendar_sign_in(QString::from("browser"), QString::default(), url)
                });
            };
            let result = s
                .authorize_calendar(AccountId(account as i64), browser, cancelled)
                .await;
            let (state, text) = match result {
                Ok(true) => ("connected", String::new()),
                Ok(false) => ("cancelled", String::new()),
                Err(e @ ConsentError::WrongAccount { .. }) => ("wrongAccount", e.text()),
                Err(e) => ("failed", e.text()),
            };
            let _ = qt.queue(move |mut setup| {
                setup.as_mut().rust_mut().calendar_consent = None;
                setup.calendar_sign_in(
                    QString::from(state),
                    QString::from(text.as_str()),
                    QString::default(),
                )
            });
        });
    }

    fn cancel_google_calendar(mut self: Pin<&mut Self>) {
        if let Some(cancel) = self.as_mut().rust_mut().calendar_consent.take() {
            let _ = cancel.send(());
        }
    }

    fn save_caldav_calendar(self: Pin<&mut Self>, request: &QString, password: &QString) {
        let request: CustomCaldavRequest = match serde_json::from_str(&request.to_string()) {
            Ok(r) => r,
            Err(_) => {
                self.caldav_calendar_saved(QString::from(r#"{"ok":false,"kind":"invalid"}"#));
                return;
            }
        };
        let password = secret(password);
        let qt = self.qt_thread();
        let s = service();
        s.spawn(async move {
            let result = if request.account < 0.0 {
                s.add_caldav_account(&request.name, &request.url, &request.user, password)
                    .await
            } else {
                s.connect_custom_caldav(
                    AccountId(request.account as i64),
                    &request.url,
                    &request.user,
                    password,
                )
                .await
            };
            let json = match result {
                Ok((account, calendars)) => json!({
                    "ok": true,
                    "id": account.id.0,
                    "name": account.name,
                    "calendars": calendars,
                }),
                Err(problem) => problem.json(),
            };
            let _ = qt.queue(move |setup| {
                setup.caldav_calendar_saved(QString::from(json.to_string().as_str()))
            });
        });
    }

    fn set_project(mut self: Pin<&mut Self>, project: String) {
        let project = QString::from(project.as_str());
        if self.google_project != project {
            self.as_mut().rust_mut().google_project = project;
            self.google_project_changed();
        }
    }

    fn set_syncing_text(mut self: Pin<&mut Self>, text: String) {
        let text = QString::from(text.as_str());
        if self.syncing != text {
            self.as_mut().rust_mut().syncing = text;
            self.syncing_changed();
        }
    }

    fn set_done(self: Pin<&mut Self>) {
        self.set_needed(false);
    }

    fn set_needed(mut self: Pin<&mut Self>, needed: bool) {
        if self.needed != needed {
            self.as_mut().rust_mut().needed = needed;
            self.needed_changed();
        }
    }
}

/// A client file is a few hundred bytes; reading stops past this.
const MAX_CLIENT_FILE: u64 = 64 * 1024;

/// Reads a Google client file; the error is the `kind` QML gets.
fn read_client(file: &std::path::Path) -> Result<hyperbox_auth::ImportedClient, &'static str> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(file)
        .and_then(|f| f.take(MAX_CLIENT_FILE + 1).read_to_end(&mut bytes))
        .map_err(|_| "unreadable")?;
    hyperbox_auth::read_google_client(&bytes).map_err(|e| match e {
        hyperbox_auth::ImportError::NotClient => "notClient",
        hyperbox_auth::ImportError::WebClient => "web",
    })
}

/// The answer of `readGoogleClient` and `saveGoogleClient`: the file's name and its project.
fn client_json(file: &std::path::Path, read: Result<String, &'static str>) -> String {
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match read {
        Ok(project) => json!({ "ok": true, "file": name, "project": project }),
        Err(kind) => json!({ "ok": false, "file": name, "kind": kind }),
    }
    .to_string()
}

fn side_name(side: Side) -> &'static str {
    match side {
        Side::Imap => "imap",
        Side::Smtp => "smtp",
    }
}

/// A typed password without the spaces and line breaks at its ends: a copy from a web page
/// often brings one, and the server then refuses a correct password.
pub(crate) fn secret(text: &QString) -> String {
    text.to_string().trim().to_owned()
}

fn failure(side: Side, kind: ProblemKind) -> Value {
    let side = side_name(side);
    let kind = match kind {
        ProblemKind::Offline => "offline",
        ProblemKind::WrongPassword => "password",
        ProblemKind::NotFound => "not_found",
        ProblemKind::CannotConnect => "connect",
        ProblemKind::Certificate(reason) => {
            let reason = match reason {
                CertificateReason::UnknownIssuer => "unknown_issuer",
                CertificateReason::Expired => "expired",
                CertificateReason::WrongName => "wrong_name",
                CertificateReason::Changed => "changed",
                CertificateReason::Other => "other",
            };
            return json!({ "ok": false, "side": side, "kind": "certificate", "reason": reason });
        }
    };
    json!({ "ok": false, "side": side, "kind": kind })
}

/// The `bridgeFound` answer.
fn bridge_json(found: Result<setup::BridgeCertificate, ProblemKind>) -> Value {
    match found {
        Ok(c) => json!({
            "ok": true,
            "fingerprint": c.fingerprint.to_string(),
            "valid_from": c.valid_from_text(),
        }),
        Err(_) => json!({ "ok": false }),
    }
}

/// The `calendarFound` answer (module doc). A typed address (`url`) is tried alone. Else the
/// address's own discovery runs first; when it finds no home, the profile's CalDAV host is
/// tried: the person picked that provider, or setup found it and the mail already uses it. A
/// found home is listed once, so the calendar names show before the first sync.
async fn find_calendar(net: Arc<dyn Net>, request: &CalendarRequest, password: &str) -> Value {
    let credentials = || Credentials::new(request.user.as_str(), password);
    let Ok(discovery) = hyperbox_caldav::Discovery::new(Arc::clone(&net), credentials()) else {
        return json!({ "ok": false, "kind": "not_found" });
    };
    let typed = request.url.as_deref();
    let found = match typed {
        Some(url) => match Candidate::typed(url) {
            Some(confirmed) => discovery.connect(confirmed).await,
            None => return json!({ "ok": false, "kind": "invalid" }),
        },
        None => {
            let host = request
                .profile
                .map(|id| calendar_profile(id, &request.address))
                .and_then(caldav_host);
            find_home(&discovery, &request.address, host).await
        }
    };
    let typed_host = || {
        typed
            .and_then(|u| url::Url::parse(u.trim()).ok())
            .and_then(|u| u.host_str().map(str::to_owned))
    };
    let not_found = || match typed {
        Some(_) => json!({ "ok": false, "kind": "not_calendar", "host": typed_host() }),
        None => json!({ "ok": false, "kind": "not_found" }),
    };
    let failure = |e: &Error| match e {
        Error::Auth(_) => json!({ "ok": false, "kind": "password" }),
        Error::Offline(_) => json!({ "ok": false, "kind": "offline" }),
        _ => not_found(),
    };
    let service = match found {
        Ok(DavFound::Service(service)) => service,
        Ok(DavFound::Unverified(candidate)) => {
            return json!({
                "ok": false, "kind": "other_host",
                "host": candidate.url().host_str(), "url": candidate.url().as_str(),
            });
        }
        Err(e) => return failure(&e),
    };
    let listed = match CalDav::new(net, credentials(), service.home.clone(), service.quirks) {
        Ok(caldav) => caldav.calendars().await,
        Err(e) => Err(e),
    };
    let calendars = match listed {
        Ok(calendars) => calendars,
        Err(e) => return failure(&e),
    };
    if calendars.is_empty() && typed.is_some() {
        return not_found();
    }
    let calendars: Vec<Value> = calendars
        .iter()
        .map(|c| json!({ "name": c.name, "color": c.color }))
        .collect();
    let mut discovered = caldav_discovered(&service.quirks);
    if request.custom_user && !request.user.trim().is_empty() {
        discovered["user"] = json!(request.user.trim());
    }
    json!({
        "ok": true,
        "home_set": service.home.as_str(),
        "host": service.home.host_str(),
        "discovered": discovered,
        "calendars": calendars,
    })
}

/// The provider profile whose CalDAV host a calendar check may ask. Several providers share
/// `ProfileId::Generic` (AOL, GMX, web.de, Yandex, Zoho): for it only the address's own provider
/// counts, so an account on another domain never sends its password to one of their servers.
fn calendar_profile(id: ProfileId, address: &str) -> &'static Profile {
    match id {
        ProfileId::Generic => hyperbox_providers::by_address(address),
        id => hyperbox_providers::by_id(id),
    }
}

/// The CalDAV host of a provider profile, if its calendar is on CalDAV.
pub(crate) fn caldav_host(profile: &Profile) -> Option<&'static str> {
    match profile.calendar.as_ref()?.service {
        CalendarService::CalDav(url) => Some(url),
        _ => None,
    }
}

/// The calendar home of `address`: its own discovery first; when that finds no home, the
/// provider's CalDAV `host`. The provider's host decides about the password; its other failures
/// leave the address's own answer.
pub(crate) async fn find_home(
    discovery: &hyperbox_caldav::Discovery,
    address: &str,
    host: Option<&str>,
) -> hyperbox_core::contract::Result<DavFound> {
    let found = discovery.find(address).await;
    match (found, host.and_then(Candidate::typed)) {
        (Ok(DavFound::Service(s)), _) => Ok(DavFound::Service(s)),
        (found, Some(hint)) => match discovery.connect(hint).await {
            Ok(DavFound::Service(s)) => Ok(DavFound::Service(s)),
            Err(e @ Error::Auth(_)) => Err(e),
            _ => found,
        },
        (found, None) => found,
    }
}

/// The swatch of each calendar by the CalendarColors rule (`hyperbox_tokens::calendar`): the
/// server colors separated in the server's order, toned for the theme. A new account comes last
/// in the calendar views, so its colors are placed the same way there, unless another account
/// already holds a near color.
fn swatches(colors: &[Option<String>], theme: &str) -> Vec<Option<String>> {
    use hyperbox_tokens::calendar::{self as rule, Grounds, Source};
    let parts: Vec<&str> = theme.split(' ').collect();
    let Some(grounds) = (parts.len() == 4)
        .then(|| Grounds::from_hex(parts[0], parts[1], parts[2], parts[3]))
        .flatten()
    else {
        return vec![None; colors.len()];
    };
    let sources: Vec<Source> = colors
        .iter()
        .map(|c| {
            c.as_deref()
                .and_then(rule::read)
                .map_or(Source::None, Source::Server)
        })
        .collect();
    rule::separate(&sources)
        .into_iter()
        .map(|placed| placed.map(|p| rule::tone(p, &grounds).bar.to_rgba().to_qml()))
        .collect()
}

/// The CalDAV calendar's `discovered` facts: the server's quirks, under the field names of
/// `hyperbox_caldav::Quirks`, for the backend to read back (docs/adr/0016 D2).
pub fn caldav_discovered(quirks: &Quirks) -> Value {
    let mut q = json!({
        "one_get_at_a_time": quirks.one_get_at_a_time,
        "auth_error_for_missing": quirks.auth_error_for_missing,
        "multiget_omits_missing": quirks.multiget_omits_missing,
        "may_miss_deletions": quirks.may_miss_deletions,
    });
    if quirks.single_collection {
        q["single_collection"] = json!(true);
    }
    json!({ "quirks": q })
}

/// The `found` answer for what discovery found. Without settings, suggest conventional
/// hostnames in the editable form; the source "none" tells the UI they are unverified.
pub(crate) fn found_json(address: &str, found: Option<Found>) -> Value {
    let domain = address
        .rsplit_once('@')
        .map_or("", |(_, d)| d)
        .to_lowercase();
    let proposal = found.as_ref().and_then(|f| Some((f, setup::proposal(f)?)));
    // The check sends the password to the JMAP server before IMAP. Beside IMAP settings, only
    // a verified session goes: the page asks the person to confirm an unverified server only
    // when the IMAP one is. Alone, the first session goes and sets the page's `verified`.
    let jmap = found
        .as_ref()
        .and_then(|f| f.jmap.iter().find(|c| c.verified || proposal.is_none()))
        .map(|c| c.value.clone());
    let source = match &proposal {
        Some((f, _)) if f.profile.is_some() => "preset",
        Some(_) => "autoconfig",
        // A JMAP server alone: found, with no IMAP settings to show.
        None if jmap.is_some() => "autoconfig",
        None => "none",
    };
    let from = found.as_ref().map_or("none", |f| step_name(f.from));
    let (profile, settings, fallback_user, verified) = match proposal {
        Some((f, p)) => (f.profile, p.settings, p.fallback_user, f.verified),
        None => {
            let suggested = |service: &str, port| Server {
                host: if service.len() + 1 + domain.len() <= 253 {
                    format!("{service}.{domain}")
                } else {
                    String::new()
                },
                port,
                security: Security::Tls,
            };
            let settings = ImapSettings {
                imap: suggested("imap", 993),
                smtp: suggested("smtp", 465),
                user: address.to_owned(),
                sent_copy: true,
            };
            let verified = jmap.is_some() && found.as_ref().is_some_and(|f| f.verified);
            (None, settings, None, verified)
        }
    };
    let mut json = profile_json(profile);
    json["name"] = json!(profile.map_or(domain, |p| p.name.to_owned()));
    json["address"] = json!(address);
    json["source"] = json!(source);
    json["from"] = json!(from);
    json["settings"] = json!(settings);
    json["fallback_user"] = json!(fallback_user);
    json["verified"] = json!(verified);
    json["jmap"] = json!(jmap);
    json
}

/// Signs in to the JMAP session at `session` and lists its folders. `Ok` with whether it has
/// an Archive folder; the problem to show when the server is not one Hyperbox can use: it
/// cannot send, refuses the password or cannot be reached.
async fn check_jmap(session: &str, user: &str, password: &str) -> Result<bool, ProblemKind> {
    let sign_in = hyperbox_jmap::SignIn::Password {
        user: user.to_owned(),
        password: Arc::new(Typed(password.to_owned())),
    };
    // Setup tries IMAP next, so the log keeps why JMAP did not pass (the error text names no
    // URL, user or token).
    let kind = |e: Error| {
        log::warn!("the JMAP check failed, setup tries IMAP next: {e}");
        match e {
            Error::Auth(_) => ProblemKind::WrongPassword,
            Error::Offline(_) => ProblemKind::Offline,
            _ => ProblemKind::CannotConnect,
        }
    };
    let jmap = hyperbox_jmap::Jmap::new(sign_in, session, &[]).map_err(kind)?;
    let check = async {
        if !jmap.connect().await.map_err(kind)?.submission {
            log::warn!("the JMAP account cannot send, setup tries IMAP next");
            return Err(ProblemKind::CannotConnect);
        }
        let folders = jmap.folders().await.map_err(kind)?;
        Ok(folders.iter().any(|f| f.role == Some(FolderRole::Archive)))
    };
    tokio::time::timeout(setup::CHECK_TIMEOUT, check)
        .await
        .unwrap_or_else(|_| {
            log::warn!("the JMAP check timed out, setup tries IMAP next");
            Err(ProblemKind::CannotConnect)
        })
}

/// The password the person typed, for a check before it is in the keyring.
struct Typed(String);

impl PasswordSource for Typed {
    fn password(&self) -> BoxFuture<'_, Result<String, Error>> {
        Box::pin(async move { Ok(self.0.clone()) })
    }
}

/// What the setup cards know of a profile (or of no profile): its id, whether it has a
/// calendar, its help pages, and the `ProfileId` the save keeps.
fn profile_json(profile: Option<&'static Profile>) -> Value {
    let help = profile.map(|p| p.help);
    json!({
        "duplicate": false,
        "known": profile.map_or("", preset_id),
        "name": profile.map_or("", |p| p.name),
        "profile": profile.map_or(ProfileId::Generic, |p| p.id),
        "calendar": profile.is_some_and(|p| p.calendar.is_some()),
        "calendar_host": profile
            .and_then(|p| p.calendar.as_ref())
            .and_then(|c| match c.service {
                CalendarService::CalDav(url) => url::Url::parse(url).ok()?.host_str().map(str::to_owned),
                _ => None,
            }),
        "help": {
            "app_password": help.and_then(|h| h.app_password),
            "settings": help.and_then(|h| h.settings),
            "plans": help.and_then(|h| h.plans),
        },
    })
}

fn step_name(step: Step) -> &'static str {
    match step {
        Step::Profile => "profile",
        Step::DomainAutoconfig | Step::WellKnownAutoconfig | Step::Ispdb => "autoconfig",
        Step::MxProfile | Step::MxIspdb => "mx",
        Step::MicrosoftTenant => "tenant",
        Step::Srv => "srv",
        Step::Probe => "probe",
        Step::Jmap => "jmap",
    }
}

/// The preset's id in `AddAccount.qml` (its help words); it names the Google preset `gmail`.
fn preset_id(profile: &Profile) -> &'static str {
    match profile.id {
        ProfileId::Google => "gmail",
        _ => profile.key,
    }
}

#[cfg(test)]
mod tests {

    /// The file dialog's URL reads as a path, and the answer names the file and the project,
    /// or why the file is not a client; the secret never reaches QML.
    #[test]
    fn a_client_file_is_read_without_its_secret() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("client secret.json");
        let desktop = r#"{"installed":{"client_id":"1-fake.apps.googleusercontent.com","client_secret":"GOCSPX-fake","project_id":"hyperbox-me-48213"}}"#;
        std::fs::write(&file, desktop).unwrap();
        let url = url::Url::from_file_path(&file).unwrap().to_string();
        assert!(url.contains("%20"));
        assert_eq!(local_path(&url), file);
        assert_eq!(local_path(file.to_str().unwrap()), file);

        let read = read_client(&local_path(&url)).map(|c| c.project_id);
        let answer: Value = serde_json::from_str(&client_json(&file, read)).unwrap();
        assert_eq!(
            answer,
            json!({ "ok": true, "file": "client secret.json", "project": "hyperbox-me-48213" })
        );
        assert!(!answer.to_string().contains("GOCSPX"));

        std::fs::write(
            &file,
            r#"{"web":{"client_id":"1-web.apps.googleusercontent.com"}}"#,
        )
        .unwrap();
        assert_eq!(read_client(&file).err(), Some("web"));
        std::fs::write(&file, "notes").unwrap();
        assert_eq!(read_client(&file).err(), Some("notClient"));
        assert_eq!(
            read_client(&dir.path().join("gone.json")).err(),
            Some("unreadable")
        );
    }

    use super::*;

    #[test]
    fn found_json_for_a_preset_and_for_nothing() {
        let gmail = found_json(
            "lina@gmail.com",
            discovery::by_profile("lina@gmail.com").ok(),
        );
        assert_eq!(gmail["source"], "preset");
        assert_eq!(gmail["known"], "gmail");
        assert_eq!(gmail["name"], "Gmail");
        assert_eq!(gmail["settings"]["sent_copy"], false);
        assert_eq!(gmail["settings"]["imap"]["host"], "imap.gmail.com");
        assert_eq!(gmail["verified"], true);

        let other = found_json("lina@Example.com", None);
        assert_eq!(other["source"], "none");
        assert_eq!(other["name"], "example.com");
        assert_eq!(other["settings"]["imap"]["host"], "imap.example.com");
        assert_eq!(other["settings"]["smtp"]["host"], "smtp.example.com");
        assert_eq!(other["settings"]["imap"]["port"], 993);
        assert_eq!(other["settings"]["smtp"]["port"], 465);
        assert_eq!(other["settings"]["user"], "lina@Example.com");
        assert_eq!(other["verified"], false);
        // The form sends the same settings back.
        let request: Request = serde_json::from_value(json!({ "settings": other["settings"] }))
            .expect("the settings JSON round-trips");
        assert_eq!(request.settings.imap.port, 993);
    }

    /// The preset ids and names that `AddAccount.qml` knows, as before profiles.
    #[test]
    fn found_json_names_each_preset_as_before() {
        for (address, known, name) in [
            ("lina@googlemail.com", "gmail", "Gmail"),
            ("lina@fastmail.com", "fastmail", "Fastmail"),
            ("lina@icloud.com", "icloud", "iCloud"),
            ("lina@yahoo.com", "yahoo", "Yahoo"),
        ] {
            let json = found_json(address, discovery::by_profile(address).ok());
            assert_eq!(
                (json["known"].as_str(), json["name"].as_str()),
                (Some(known), Some(name))
            );
            assert_eq!(json["source"], "preset", "{address}");
        }
    }

    /// A JMAP session found beside IMAP rides along in `jmap`; one found alone is a found
    /// server (not "none"), verified when the domain's own HTTPS gave it.
    #[test]
    fn found_json_carries_the_jmap_session() {
        use hyperbox_providers::discovery::Candidate;
        let session = "https://mail.example.org/jmap/session";
        let jmap = |verified| Candidate {
            value: session.to_owned(),
            verified,
        };
        let mut found = discovery::by_profile("lina@fastmail.com").unwrap();
        found.jmap = vec![jmap(true)];
        let json = found_json("lina@fastmail.com", Some(found.clone()));
        assert_eq!(
            (&json["jmap"], &json["source"]),
            (&json!(session), &json!("preset"))
        );
        // Beside IMAP settings, an unverified session (an SRV target off the site) never gets
        // the password: the check would send it there with no confirmation.
        found.jmap = vec![jmap(false)];
        assert_eq!(
            found_json("lina@fastmail.com", Some(found.clone()))["jmap"],
            Value::Null
        );
        let other = "https://other.example.org/jmap/session";
        found.jmap = vec![
            Candidate {
                value: other.to_owned(),
                verified: false,
            },
            jmap(true),
        ];
        assert_eq!(
            found_json("lina@fastmail.com", Some(found))["jmap"],
            json!(session)
        );

        let alone = Found {
            profile: None,
            mail: Vec::new(),
            submit: Vec::new(),
            calendar: Vec::new(),
            jmap: vec![jmap(true)],
            auth: vec![hyperbox_core::contract::model::CredentialRef::Password],
            from: Step::Jmap,
            verified: true,
        };
        let json = found_json("lina@example.org", Some(alone.clone()));
        assert_eq!(
            (
                &json["jmap"],
                &json["source"],
                &json["from"],
                &json["verified"]
            ),
            (
                &json!(session),
                &json!("autoconfig"),
                &json!("jmap"),
                &json!(true)
            )
        );
        let unverified = Found {
            jmap: vec![jmap(false)],
            verified: false,
            ..alone
        };
        assert_eq!(
            found_json("lina@example.org", Some(unverified))["verified"],
            false
        );
        assert_eq!(found_json("lina@example.org", None)["jmap"], Value::Null);
    }

    /// A custom domain found by MX or by the tenant lookup: the provider's preset, unverified;
    /// Microsoft 365 and Outlook.com have the `microsoft` profile (the browser sign-in).
    #[test]
    fn found_json_for_custom_domains() {
        use discovery::{Candidate, Step};
        use hyperbox_core::contract::model::Endpoint;
        use hyperbox_providers::{FASTMAIL, MICROSOFT_365};

        let found = |p: &'static Profile, from| {
            let server = |s: hyperbox_providers::Server| Candidate {
                value: Endpoint {
                    host: s.host.into(),
                    port: s.port,
                    security: s.security,
                    user: "lina@example.org".into(),
                },
                verified: false,
            };
            Found {
                profile: Some(p),
                mail: vec![server(p.mail.unwrap())],
                submit: vec![server(p.submit.unwrap())],
                calendar: Vec::new(),
                jmap: Vec::new(),
                auth: p.credentials.to_vec(),
                from,
                verified: false,
            }
        };
        let json = found_json("lina@example.org", Some(found(&FASTMAIL, Step::MxProfile)));
        assert_eq!(
            (&json["source"], &json["known"], &json["name"]),
            (&json!("preset"), &json!("fastmail"), &json!("Fastmail"))
        );
        assert_eq!(json["settings"]["imap"]["host"], "imap.fastmail.com");
        assert_eq!(json["settings"]["smtp"]["host"], "smtp.fastmail.com");
        assert_eq!(json["verified"], false);
        assert_eq!(json["from"], "mx");

        let json = found_json(
            "lina@example.org",
            Some(found(&MICROSOFT_365, Step::MicrosoftTenant)),
        );
        assert_eq!(
            (&json["profile"], &json["name"], &json["from"]),
            (
                &json!("microsoft"),
                &json!("Microsoft 365"),
                &json!("tenant")
            )
        );
        let outlook = found_json(
            "lina@outlook.com",
            discovery::by_profile("lina@outlook.com").ok(),
        );
        assert_eq!(
            (&outlook["profile"], &outlook["name"], &outlook["from"]),
            (&json!("microsoft"), &json!("Outlook"), &json!("profile"))
        );
    }

    /// The save request carries the profile of the `found` answer (as `AddAccount.qml` sends
    /// it): Fastmail for a Fastmail address, Generic for an unknown domain.
    #[test]
    fn the_save_request_carries_the_profile() {
        let saved = |found: Value| {
            let request: Request = serde_json::from_value(json!({
                "address": found["address"], "name": found["name"],
                "settings": found["settings"], "profile": found["profile"],
            }))
            .expect("the save request parses");
            request.profile
        };
        let fastmail = found_json(
            "lina@fastmail.com",
            discovery::by_profile("lina@fastmail.com").ok(),
        );
        assert_eq!(saved(fastmail), Some(ProfileId::Fastmail));
        let icloud = found_json(
            "lina@icloud.com",
            discovery::by_profile("lina@icloud.com").ok(),
        );
        assert_eq!(saved(icloud), Some(ProfileId::Icloud));
        assert_eq!(
            saved(found_json("lina@example.org", None)),
            Some(ProfileId::Generic)
        );
        // AOL has a profile the contract does not name yet.
        let aol = found_json("lina@aol.com", discovery::by_profile("lina@aol.com").ok());
        assert_eq!(saved(aol), Some(ProfileId::Generic));
    }

    /// A Proton address is Proton Mail Bridge on this computer, saved as `Proton` with the
    /// certificate the person trusted; a damaged certificate value is refused, never dropped.
    #[test]
    fn proton_is_bridge_with_the_trusted_certificate() {
        let found = found_json("lina@pm.me", discovery::by_profile("lina@pm.me").ok());
        assert_eq!(
            (&found["known"], &found["profile"], &found["calendar"]),
            (&json!("proton"), &json!("proton"), &json!(false))
        );
        assert_eq!(found["settings"]["imap"]["host"], "127.0.0.1");
        assert_eq!(found["settings"]["smtp"]["port"], 1025);
        let trusted = Fingerprint::of(b"bridge");
        let request = |fingerprint: Value| -> Request {
            let certificate = match fingerprint {
                Value::Null => Value::Null,
                f => json!({ "fingerprint": f, "valid_from": "2026-11-18" }),
            };
            serde_json::from_value(json!({
                "address": "lina@pm.me", "settings": found["settings"], "profile": "proton",
                "certificate": certificate,
            }))
            .expect("the request parses")
        };
        let saved = request(json!(trusted.to_string()));
        assert_eq!(saved.profile, Some(ProfileId::Proton));
        let expected = Trusted {
            fingerprint: trusted,
            valid_from: Some("2026-11-18".into()),
        };
        assert_eq!(saved.certificate(), Ok(Some(expected)));
        assert_eq!(request(Value::Null).certificate(), Ok(None));
        assert_eq!(request(json!("not a fingerprint")).certificate(), Err(()));
    }

    #[test]
    fn bridge_answers_name_the_certificate_or_nothing() {
        let fingerprint = Fingerprint::of(b"bridge");
        let found = bridge_json(Ok(setup::BridgeCertificate {
            fingerprint,
            valid_from: None,
        }));
        assert_eq!(
            found,
            json!({ "ok": true, "fingerprint": fingerprint.to_string(), "valid_from": null })
        );
        assert_eq!(
            bridge_json(Err(ProblemKind::CannotConnect)),
            json!({ "ok": false })
        );
        let changed = failure(
            Side::Imap,
            ProblemKind::Certificate(CertificateReason::Changed),
        );
        assert_eq!(changed["reason"], "changed");
    }

    #[test]
    fn a_pasted_password_loses_the_spaces_at_its_ends() {
        let pasted = QString::from(" abcd-efgh-ijkl-mnop \n");
        assert_eq!(secret(&pasted), "abcd-efgh-ijkl-mnop");
        assert_eq!(secret(&QString::from("a b")), "a b");
    }

    #[test]
    fn failures_name_the_server_and_the_kind() {
        let f = failure(Side::Smtp, ProblemKind::WrongPassword);
        assert_eq!(
            f,
            json!({ "ok": false, "side": "smtp", "kind": "password" })
        );
        let expired = ProblemKind::Certificate(CertificateReason::Expired);
        let f = failure(Side::Imap, expired);
        assert_eq!(
            (&f["kind"], &f["reason"]),
            (&json!("certificate"), &json!("expired"))
        );
    }

    mod calendar {
        use std::sync::Arc;

        use hyperbox_caldav::Net;
        use hyperbox_conformance::caldav::{DavState, FakeCalDav, PASSWORD};
        use hyperbox_core::contract::model::ProfileId;
        use serde_json::{Value, json};

        use super::super::{CalendarRequest, find_calendar};

        async fn find(
            fake: FakeCalDav,
            address: &str,
            profile: ProfileId,
            url: Option<&str>,
            password: &str,
        ) -> Value {
            let net: Arc<dyn Net> = Arc::new(fake);
            let request = CalendarRequest {
                address: address.into(),
                user: address.into(),
                custom_user: false,
                profile: Some(profile),
                url: url.map(str::to_owned),
            };
            find_calendar(net, &request, password).await
        }

        fn names(json: &Value) -> Vec<&str> {
            json["calendars"].as_array().map_or(Vec::new(), |list| {
                list.iter().filter_map(|c| c["name"].as_str()).collect()
            })
        }

        /// Fastmail and iCloud: the home on the host that serves it, the provider's quirks in
        /// `discovered` under the `Quirks` field names, and the event calendar names (no task
        /// list).
        #[tokio::test]
        async fn a_found_calendar_answers_its_home_quirks_and_names() {
            let address = "lina@fastmail.com";
            let fastmail = find(
                FakeCalDav::fastmail(address).await,
                address,
                ProfileId::Fastmail,
                None,
                PASSWORD,
            )
            .await;
            assert_eq!(fastmail["ok"], true, "{fastmail}");
            assert_eq!(
                fastmail["home_set"],
                "https://caldav.fastmail.com/dav/calendars/user/lina@fastmail.com/"
            );
            assert_eq!(fastmail["host"], "caldav.fastmail.com");
            assert_eq!(
                fastmail["discovered"],
                json!({ "quirks": {
                    "one_get_at_a_time": false, "auth_error_for_missing": false,
                    "multiget_omits_missing": true, "may_miss_deletions": false,
                } })
            );
            let found = names(&fastmail);
            assert!(
                found.contains(&"Personal & family") && found.contains(&"Holidays"),
                "{found:?}"
            );
            assert!(
                !found.contains(&"Tasks"),
                "a task list is no event calendar"
            );

            let address = "lina@icloud.com";
            let icloud = find(
                FakeCalDav::icloud(address).await,
                address,
                ProfileId::Icloud,
                None,
                PASSWORD,
            )
            .await;
            assert_eq!(
                icloud["home_set"], "https://p34-caldav.icloud.com/123456/calendars/",
                "{icloud}"
            );
            assert_eq!(icloud["discovered"]["quirks"]["one_get_at_a_time"], true);
            assert_eq!(
                icloud["discovered"]["quirks"]["auth_error_for_missing"],
                true
            );
            assert!(names(&icloud).contains(&"Personal & family"));
        }

        /// A hosted domain on Fastmail has no CalDAV of its own: the profile's host finds it.
        #[tokio::test]
        async fn a_custom_domain_finds_its_calendar_on_the_profile_host() {
            let address = "lina@north.example";
            let mut fake = FakeCalDav::fastmail(address).await;
            fake.host(
                "north.example",
                DavState {
                    user: address.into(),
                    ..DavState::default()
                },
            )
            .await;
            let json = find(fake, address, ProfileId::Fastmail, None, PASSWORD).await;
            assert_eq!(json["ok"], true, "{json}");
            assert_eq!(json["host"], "caldav.fastmail.com");
        }

        /// Several providers share `ProfileId::Generic` (AOL, GMX, web.de, Yandex, Zoho). An
        /// address on another domain, such as an IMAP account from another mail app, asks none
        /// of their servers: AOL's host once got such an account's password, refused it, and the
        /// page said the password was for mail only. An AOL address still asks AOL's host.
        #[tokio::test]
        async fn a_generic_profile_asks_only_the_address_providers_host() {
            let aol = || DavState {
                user: "lina@aol.com".into(),
                ..DavState::default()
            };
            let mut fake = FakeCalDav::new();
            fake.host("caldav.aol.com", aol()).await;
            fake.host(
                "north.example",
                DavState {
                    user: "lina@north.example".into(),
                    ..DavState::default()
                },
            )
            .await;
            let fake = Arc::new(fake);
            let request = CalendarRequest {
                address: "lina@north.example".into(),
                user: "lina@north.example".into(),
                custom_user: false,
                profile: Some(ProfileId::Generic),
                url: None,
            };
            let json = find_calendar(fake.clone(), &request, PASSWORD).await;
            assert_eq!(json, json!({ "ok": false, "kind": "not_found" }));
            assert_eq!(fake.requests("caldav.aol.com").await, Vec::<String>::new());

            let mut fake = FakeCalDav::new();
            fake.host("caldav.aol.com", aol()).await;
            let fake = Arc::new(fake);
            let request = CalendarRequest {
                address: "lina@aol.com".into(),
                user: "lina@aol.com".into(),
                custom_user: false,
                profile: Some(ProfileId::Generic),
                url: None,
            };
            find_calendar(fake.clone(), &request, PASSWORD).await;
            assert!(!fake.requests("caldav.aol.com").await.is_empty());
        }

        /// The states the cards show: a refused password, nothing found, an unverified host, a
        /// typed address with no calendars or not https, offline. No answer holds the password
        /// or the login name.
        #[tokio::test]
        async fn each_failure_names_its_card_and_never_the_secrets() {
            let address = "lina@fastmail.com";
            let refused = find(
                FakeCalDav::fastmail(address).await,
                address,
                ProfileId::Fastmail,
                None,
                "mail-only-password",
            )
            .await;
            assert_eq!(refused, json!({ "ok": false, "kind": "password" }));

            let address = "lina@north.example";
            let mut web = FakeCalDav::new();
            web.host(
                "north.example",
                DavState {
                    user: address.into(),
                    ..DavState::default()
                },
            )
            .await;
            let none = find(web, address, ProfileId::Generic, None, PASSWORD).await;
            assert_eq!(none, json!({ "ok": false, "kind": "not_found" }));

            let mut srv = FakeCalDav::new();
            srv.dns_srv(
                "_caldavs._tcp.north.example",
                0,
                0,
                443,
                "dav.hosting.example",
            );
            srv.host(
                "dav.hosting.example",
                DavState {
                    user: address.into(),
                    contexts: vec!["/.well-known/caldav".into()],
                    principal: Some("/p/".into()),
                    home_href: Some("/h/".into()),
                    home: Some("/h/".into()),
                    ..DavState::default()
                },
            )
            .await;
            let other = find(srv, address, ProfileId::Generic, None, PASSWORD).await;
            assert_eq!(other["kind"], "other_host", "{other}");
            assert_eq!(other["host"], "dav.hosting.example");

            let mut empty = FakeCalDav::new();
            empty
                .host(
                    "www.north.example",
                    DavState {
                        user: address.into(),
                        ..DavState::default()
                    },
                )
                .await;
            let typed = find(
                empty,
                address,
                ProfileId::Generic,
                Some("https://www.north.example/"),
                PASSWORD,
            )
            .await;
            assert_eq!(
                typed,
                json!({ "ok": false, "kind": "not_calendar", "host": "www.north.example" })
            );

            let http = find(
                FakeCalDav::new(),
                address,
                ProfileId::Generic,
                Some("http://dav.north.example/"),
                PASSWORD,
            )
            .await;
            assert_eq!(http, json!({ "ok": false, "kind": "invalid" }));

            let offline = find(
                FakeCalDav::new(),
                address,
                ProfileId::Generic,
                Some("https://dav.north.example/"),
                PASSWORD,
            )
            .await;
            assert_eq!(offline, json!({ "ok": false, "kind": "offline" }));

            for answer in [refused, none, other, typed, http, offline] {
                let text = answer.to_string();
                assert!(
                    !text.contains(PASSWORD)
                        && !text.contains("mail-only-password")
                        && !text.contains("lina@"),
                    "{text}"
                );
            }
        }

        /// Swatches: a server color is toned for the theme, a calendar without one (or with a
        /// color the rule cannot read) keeps the account shades, and no theme gives no swatch.
        #[test]
        fn swatches_follow_the_calendar_colors_rule() {
            use super::super::swatches;
            let colors = [
                Some("#3a87ad".to_owned()),
                None,
                Some("not a color".to_owned()),
            ];
            let dark = swatches(&colors, "#0a0a0c #111114 #19191d #0d0d10");
            assert!(
                dark[0].as_deref().is_some_and(|c| c.starts_with('#')),
                "{dark:?}"
            );
            assert_eq!(&dark[1..], [None, None]);
            // Navy has no 3:1 on a dark grid: the swatch is lighter than the server's color.
            let navy = swatches(
                &[Some("#000080".to_owned())],
                "#0a0a0c #111114 #19191d #0d0d10",
            );
            assert!(
                navy[0].as_deref().is_some_and(|c| c != "#000080"),
                "{navy:?}"
            );
            assert_eq!(swatches(&colors, "no theme"), [None, None, None]);
        }

        /// The person said yes to the other host (or typed its address): its calendars.
        #[tokio::test]
        async fn a_typed_or_confirmed_address_connects() {
            let address = "lina@north.example";
            let mut fake = FakeCalDav::new();
            fake.host(
                "dav.hosting.example",
                DavState {
                    user: address.into(),
                    contexts: vec!["/".into()],
                    principal: Some("/p/".into()),
                    home_href: Some("/h/".into()),
                    home: Some("/h/".into()),
                    collections: [(
                        "work/".to_string(),
                        hyperbox_conformance::caldav::Collection::events("Work"),
                    )]
                    .into(),
                    ..DavState::default()
                },
            )
            .await;
            let json = find(
                fake,
                address,
                ProfileId::Generic,
                Some("https://dav.hosting.example/"),
                PASSWORD,
            )
            .await;
            assert_eq!(json["ok"], true, "{json}");
            assert_eq!(names(&json), ["Work"]);
            // A server Hyperbox does not know may miss deletions: the backend lists it now and then.
            assert_eq!(json["discovered"]["quirks"]["may_miss_deletions"], true);
        }
    }
}
