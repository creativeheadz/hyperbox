//! The mail service behind the QML bridge: one tokio runtime and one sync engine for the app.
//!
//! - Real mode (the app): the store and the engine's queue live in the profile's home folder
//!   (`hyperbox_core::profile::home`).
//!   The saved Accounts start syncing at launch; each source reads its password (IMAP) or its
//!   refresh token (Gmail, module `gmail`) from the keyring when it signs in. With no Account,
//!   the app shows first-run setup.
//! - Demo mode (`--demo`, the capture and bench tools, tests): the demo Accounts sync from
//!   `hyperbox-demo` into an in-memory store, so the demo never touches real data.
//! - Dev switches, to test on a copy of real mail: `HYPERBOX_DATA_DIR=<folder>` uses that folder
//!   in place of the home folder; `HYPERBOX_OFFLINE=1` starts no Account loop and reads
//!   no keyring, so nothing reaches a server (actions stay in the copy's queue).
//!
//! The store opens off the GUI thread (`Startup`, [`start_in_background`]); the app makes the
//! bridge objects only once it is open. A store that does not open is an [`OpenFailure`] that the
//! app shows; it never falls back to the demo.
//!
//! The bridge objects call [`service`] and run their work on [`Service::spawn`]; results come
//! back to the GUI thread with cxx-qt `Threading`. Their reads go through [`Service::read`]: in
//! real mode the app's own read connections, so a list or a thread never waits for a sync page
//! to be saved (docs/adr/0008).

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, TryLockError};
use std::time::Duration;

use hyperbox_auth::{Endpoints, MemorySecrets, SecretKind, Secrets};
use hyperbox_backends::Backends;
use hyperbox_core::archive;
use hyperbox_core::contract::model::{
    Account, AccountId, CalendarBackend, CredentialRef, MailBackend, MailSemantics, ProfileId,
    ServiceConfig, SubmitBackend, Timestamp,
};
use hyperbox_core::contract::session::Session;
use hyperbox_core::contract::store::Store;
use hyperbox_core::contract::{Error, Result};
use hyperbox_demo::{DEMO_NOW, DemoSource, demo_accounts};
use hyperbox_imap::ImapSettings;
use hyperbox_store::SqliteStore;
use hyperbox_sync::{DEFAULT_POLL, DEFAULT_UNDO_WINDOW, Engine};
use tokio::runtime::Runtime;

mod adding;
pub(crate) mod booking;
pub mod bridge;
pub(crate) mod caldav;
pub(crate) mod calendar;
mod gmail;
mod graph_move;
mod microsoft;
mod opening;
mod private;
mod senders;
mod sign_in;
pub mod staged;
pub use gmail::{BROWSER_TEXT, WAITING_TEXT};
#[cfg(test)]
pub(crate) use gmail::{gmail_api_account, google_account};
pub use hyperbox_backends::SyncWindow;
pub(crate) use hyperbox_backends::signs_in_with_google;
#[cfg(test)]
pub(crate) use microsoft::microsoft_account;
pub use microsoft::{MICROSOFT_BROWSER_TEXT, MICROSOFT_WAITING_TEXT, SignedInSummary};
pub use opening::{OpenFailure, Problem};
pub use sign_in::{SIGN_IN_TIMEOUT, SignInError, browser_issuer, done_text};

use crate::keyring::Keyring;

/// Where the mail comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// The demo Accounts in memory.
    Demo,
    /// The user's Accounts, with their data in this folder. `offline`: no Account syncs and
    /// the keyring is not used (a copy of real mail, for tests and speed checks).
    Real { data: PathBuf, offline: bool },
}

/// `$XDG_DATA_HOME`, or its place in `$HOME`.
pub fn data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir)
}

impl Mode {
    /// `$HYPERBOX_DATA_DIR`: a folder in place of the data folder (a copy of real mail).
    pub fn chosen_data() -> Option<PathBuf> {
        std::env::var_os("HYPERBOX_DATA_DIR")
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
    }

    /// Real mode in `data` (the profile's home folder), or in
    /// [`Mode::chosen_data`]; offline when `HYPERBOX_OFFLINE=1`.
    pub fn real(data: PathBuf) -> Self {
        Mode::Real {
            data: Self::chosen_data().unwrap_or(data),
            offline: std::env::var_os("HYPERBOX_OFFLINE").is_some_and(|v| v == "1"),
        }
    }
}

/// The app's mail service: the runtime, the engine, and the Accounts it syncs.
pub struct Service {
    runtime: Runtime,
    pub engine: Engine,
    /// The app's read connections (real mode); `None` in the demo, whose store is in memory.
    reads: Option<Arc<Reads>>,
    accounts: tokio::sync::watch::Sender<HashMap<AccountId, Account>>,
    account_changes: tokio::sync::Mutex<()>,
    /// The keyring, for real Accounts; `None` in demo mode.
    secrets: Option<Arc<dyn Secrets>>,
    /// The system keyring behind `secrets` in the app, for the check before an Account is
    /// added; `None` in demo mode and in tests.
    keyring: Option<Arc<Keyring>>,
    /// The browser sign-in (Google or Microsoft) that waits.
    sign_in: sign_in::BrowserSignIn,
    /// What each Account syncs with, and the sessions its sign-ins replace.
    backends: Backends,
    calendar_epoch: std::sync::atomic::AtomicU64,
    /// The demo's fixed "now" (Unix seconds), so times read as the approved screens; `None` for
    /// real mail.
    pub now: Option<Timestamp>,
}

static MODE: OnceLock<Mode> = OnceLock::new();
static SERVICE: OnceLock<Service> = OnceLock::new();
/// Held while the service starts, so a start on the worker and a call to [`service`] never
/// start two.
static STARTING: Mutex<()> = Mutex::new(());
/// Work that waits for the service: it runs once the service has started.
type Started = Box<dyn FnOnce(&'static Service) + Send>;
static WHEN_STARTED: Mutex<Vec<Started>> = Mutex::new(Vec::new());

/// Chooses the mode before the service starts (the app binary calls it first). Without a call,
/// the service runs the demo, so tools and tests never touch real data.
pub fn set_mode(mode: Mode) {
    let _ = MODE.set(mode);
}

/// The app's one service. Before it has started, this starts it and waits: the app opens real
/// mail with [`start_in_background`] first, so only tools and tests wait here.
///
/// # Panics
/// When the store does not open: the app shows an [`OpenFailure`] and makes no object that calls
/// this.
pub fn service() -> &'static Service {
    if let Some(service) = SERVICE.get() {
        return service;
    }
    start_once().unwrap_or_else(|failure| {
        panic!(
            "hyperbox: the mail store in {} did not open: {}",
            failure.folder.display(),
            failure.detail
        )
    })
}

/// The service, when it has started.
pub fn started() -> Option<&'static Service> {
    SERVICE.get()
}

/// Starts the service on a new thread, then calls `done` on that thread. After a failure, a new
/// call tries again.
pub fn start_in_background(
    done: impl FnOnce(std::result::Result<(), OpenFailure>) + Send + 'static,
) {
    std::thread::Builder::new()
        .name("hyperbox-open".into())
        .spawn(move || done(start_once().map(drop)))
        .expect("a thread for the mail store starts");
}

/// Runs `work` once the service has started: at once when it has, else on the thread that
/// starts it.
pub fn when_started(work: impl FnOnce(&'static Service) + Send + 'static) {
    let mut waiting = WHEN_STARTED.lock().unwrap_or_else(PoisonError::into_inner);
    match SERVICE.get() {
        Some(service) => {
            drop(waiting);
            work(service);
        }
        None => waiting.push(Box::new(work)),
    }
}

fn start_once() -> std::result::Result<&'static Service, OpenFailure> {
    let _starting = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(service) = SERVICE.get() {
        return Ok(service);
    }
    let started = match MODE.get().cloned().unwrap_or(Mode::Demo) {
        Mode::Demo => Service::start(&Mode::Demo).expect("the demo mail service starts"),
        mode @ Mode::Real { .. } => Service::open(&mode)?,
    };
    let service = SERVICE.get_or_init(|| started);
    // These need the service's final place.
    service.save_first_certificates();
    if moves_run() {
        service.start_moves();
    }
    let waiting = std::mem::take(&mut *WHEN_STARTED.lock().unwrap_or_else(PoisonError::into_inner));
    for work in waiting {
        work(service);
    }
    Ok(service)
}

/// Only Accounts whose loops run move to Graph: real mode, not offline.
fn moves_run() -> bool {
    matches!(MODE.get(), Some(Mode::Real { offline: false, .. }))
}

impl Service {
    /// [`Service::start`] for real mail; a failure says which file and why. The failed start's
    /// runtime and connections are closed before the check.
    fn open(mode: &Mode) -> std::result::Result<Self, OpenFailure> {
        Self::start(mode).map_err(|e| {
            let Mode::Real { data, .. } = mode else {
                unreachable!("only real mail opens files")
            };
            let failure = opening::diagnose(data, &e);
            log::error!(
                "the mail store did not open ({}, {}): {}",
                failure.problem.key(),
                failure.file.display(),
                failure.detail
            );
            failure
        })
    }

    fn start(mode: &Mode) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("hyperbox-mail")
            .enable_all()
            .build()
            .map_err(|e| Error::Storage(e.to_string()))?;
        let (parts, keyring, now) = match mode {
            Mode::Demo => (runtime.block_on(Self::demo())?, None, Some(DEMO_NOW)),
            Mode::Real {
                data,
                offline: false,
            } => {
                let keyring = Arc::new(Keyring::default());
                let secrets: Arc<dyn Secrets> = keyring.clone();
                let parts = runtime.block_on(Self::open_real(data, secrets))?;
                (parts, Some(keyring), None)
            }
            Mode::Real {
                data,
                offline: true,
            } => {
                log::info!("offline: no account syncs, the keyring is not used");
                let secrets: Arc<dyn Secrets> = Arc::new(MemorySecrets::new());
                let parts = runtime.block_on(Self::open_offline(data, secrets))?;
                (parts, None, None)
            }
        };
        let files = match mode {
            // The demo store lives in memory: its cache lives with this process.
            Mode::Demo => std::env::temp_dir()
                .join(format!("hyperbox-demo-{}.attachments", std::process::id())),
            Mode::Real { data, .. } => data.join("attachments"),
        };
        if let Err(e) = runtime.block_on(parts.engine.open_files(file_options(files))) {
            log::warn!("the attachment cache did not open: {e}");
        }
        if matches!(mode, Mode::Real { offline: false, .. }) {
            let engine = parts.engine.clone();
            runtime.spawn(hyperbox_desktop::network::watch_network(
                move |metered, online| {
                    engine.set_metered(metered);
                    #[cfg(feature = "updater")]
                    crate::updater::set_metered(metered);
                    if online {
                        engine.network_available();
                    }
                },
            ));
            let engine = parts.engine.clone();
            runtime.spawn(hyperbox_desktop::power::watch_power_saver(move |on| {
                engine.set_power_saver(on);
            }));
        }
        let service = Self {
            runtime,
            engine: parts.engine,
            reads: parts.reads,
            accounts: tokio::sync::watch::Sender::new(parts.accounts),
            account_changes: Default::default(),
            secrets: parts.secrets,
            keyring,
            sign_in: sign_in::BrowserSignIn::system(),
            backends: parts.backends,
            calendar_epoch: Default::default(),
            now,
        };
        Ok(service)
    }

    /// The demo: the three demo Accounts, each synced from its `DemoSource`. With
    /// `HYPERBOX_DEMO_COPIES=n` every Account serves its mail `n` times (speed checks); with
    /// `HYPERBOX_DEMO_STATE` every Account syncs in that state (module `staged`).
    async fn demo() -> Result<Parts> {
        let stage = staged::Stage::from_env();
        let copies = std::env::var("HYPERBOX_DEMO_COPIES")
            .ok()
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|&n| n > 0);
        let store = SqliteStore::in_memory()?;
        // The queue is the engine's own file; the demo keeps it per process, in /tmp.
        let queue =
            std::env::temp_dir().join(format!("hyperbox-demo-{}.queue", std::process::id()));
        let engine = Engine::open(Box::new(store), queue, DEFAULT_UNDO_WINDOW).await?;
        // The demo's mail and its clock (`Format.now`) are at DEMO_NOW: what the person sends
        // there is dated then too, or it would show a month from now.
        engine.date_mail_at(DEMO_NOW);
        let mut accounts = HashMap::new();
        for account in demo_accounts() {
            let account = match stage {
                Some(stage) => stage.account(account),
                None => account,
            };
            let tone = account.tone;
            let id = engine.add_account(account.clone()).await?;
            let session = match (stage, copies) {
                (Some(stage), _) => Session::single(Arc::new(staged::Staged::new(stage, tone))),
                (None, Some(n)) => Session::single(Arc::new(DemoSource::repeated(tone, n))),
                (None, None) => Session::single(Arc::new(DemoSource::new(tone))),
            };
            engine.start(id, session, DEFAULT_POLL)?;
            accounts.insert(id, Account { id, ..account });
        }
        Ok(Parts {
            engine,
            reads: None,
            accounts,
            secrets: None,
            backends: Backends::new(None, None),
        })
    }

    /// Opens the store and queue in `data` (made on first use) and starts every saved Account.
    async fn open_real(data: &Path, secrets: Arc<dyn Secrets>) -> Result<Parts> {
        Self::open_real_with(data, secrets, None, None, true).await
    }

    /// The saved Accounts in `data`, with no loop: nothing reaches a server.
    async fn open_offline(data: &Path, secrets: Arc<dyn Secrets>) -> Result<Parts> {
        Self::open_real_with(data, secrets, None, None, false).await
    }

    /// [`Service::open_real`] with this Google and Microsoft (fake servers in tests; `None`:
    /// from the configuration); `sync`: start the Accounts' loops.
    async fn open_real_with(
        data: &Path,
        secrets: Arc<dyn Secrets>,
        google: Option<hyperbox_backends::Google>,
        microsoft: Option<hyperbox_backends::Microsoft>,
        sync: bool,
    ) -> Result<Parts> {
        let storage =
            |path: &Path, e: std::io::Error| Error::Storage(format!("{}: {e}", path.display()));
        private::private_folder(data).map_err(|e| storage(data, e))?;
        let path = data.join("mail.sqlite");
        let queue = data.join("queue.sqlite");
        for db in [&path, &queue] {
            private::private_database(db).map_err(|e| storage(db, e))?;
        }
        let store = SqliteStore::open(&path)?;
        let engine = Engine::open(Box::new(store), queue, DEFAULT_UNDO_WINDOW).await?;
        let saved = engine.read(|store| store.accounts()).await?;
        let mut backends = Backends::new(Some(Arc::clone(&secrets)), google);
        if let Some(microsoft) = microsoft {
            backends = backends.with_microsoft(microsoft);
        }
        let mut accounts = HashMap::new();
        for account in saved {
            if adding::is_pending(&account) {
                engine.remove_account(account.id).await?;
                for kind in [
                    SecretKind::Password,
                    SecretKind::RefreshToken,
                    SecretKind::CalendarRefreshToken,
                    SecretKind::CalendarWriteRefreshToken,
                    SecretKind::CalendarRefreshTokenClient,
                    SecretKind::CalendarWriteRefreshTokenClient,
                ] {
                    let _ = secrets.delete(account.id, kind).await;
                }
                continue;
            }
            if sync {
                match backends.build(&account) {
                    Ok(session) => engine.start(account.id, session, DEFAULT_POLL)?,
                    Err(e) => log::warn!("account {} does not sync: {e}", account.id.0),
                }
            }
            accounts.insert(account.id, account);
        }
        let reads = Some(Arc::new(Reads::open(&path)?));
        Ok(Parts {
            engine,
            reads,
            accounts,
            secrets: Some(secrets),
            backends,
        })
    }

    /// The keyring can take a password now (journey spec F12). Always true in the demo and in
    /// tests, which keep secrets in memory.
    pub async fn keyring_ready(&self) -> Result<()> {
        match &self.keyring {
            Some(keyring) => keyring.ready().await,
            None => Ok(()),
        }
    }

    /// The Account with this address, if it is already added (F13).
    pub fn account_with_address(&self, address: &str) -> Option<Account> {
        let address = address.trim();
        self.accounts_ref()
            .values()
            .find(|a| a.has_mail() && a.address.eq_ignore_ascii_case(address))
            .cloned()
    }

    /// The color the next added Account gets (setup shows its dot before the save).
    pub fn next_tone(&self) -> u8 {
        let tones: Vec<u8> = self.accounts_ref().values().map(|a| a.tone).collect();
        free_tone(&tones)
    }

    /// Real mode with no mail Account: the app shows first-run setup.
    pub fn needs_setup(&self) -> bool {
        !self.is_demo() && !self.accounts_ref().values().any(Account::has_mail)
    }

    /// Saves a new IMAP Account of `profile` (the chooser's or discovery's provider) with its
    /// password in the keyring and starts syncing it, with the CalDAV calendar that setup found.
    /// Its color is the first one no Account has (else the least used). When the keyring
    /// refuses a password, the Account is removed again, so none is left without one.
    #[allow(clippy::too_many_arguments)]
    pub async fn add_imap_account(
        &self,
        address: &str,
        name: &str,
        profile: ProfileId,
        settings: ImapSettings,
        password: String,
        calendar: Option<NewCalendar>,
        certificate: Option<bridge::Trusted>,
    ) -> Result<Account> {
        let make = |tone| {
            let mut account = password_account(
                address.trim().to_owned(),
                name.to_owned(),
                tone,
                profile,
                &settings,
                calendar.as_ref(),
            );
            // Bridge's certificate that the person trusted in setup: the first sync accepts
            // only it.
            if let Some(trusted) = &certificate {
                bridge::record_trusted(&mut account, trusted);
            }
            account
        };
        let calendar_password = calendar.as_ref().and_then(|c| c.password.clone());
        self.add_password_account(make, password, calendar_password)
            .await
    }

    /// Adds an Account that reads and sends over JMAP with a password, the session at
    /// `session` (found and checked in setup).
    pub async fn add_jmap_account(
        &self,
        address: &str,
        name: &str,
        profile: ProfileId,
        session: String,
        password: String,
        calendar: Option<NewCalendar>,
    ) -> Result<Account> {
        let make = |tone| {
            new_account(
                address.trim().to_owned(),
                name.to_owned(),
                tone,
                profile,
                (
                    ServiceConfig::new(MailBackend::Jmap { session }, CredentialRef::Password),
                    ServiceConfig::new(SubmitBackend::Jmap, CredentialRef::Password),
                ),
                calendar.as_ref(),
            )
        };
        let calendar_password = calendar.as_ref().and_then(|c| c.password.clone());
        self.add_password_account(make, password, calendar_password)
            .await
    }

    /// Adds the Account that `make` builds with a free tone, stores its passwords and starts
    /// it. A password the keyring refuses takes the Account back out.
    async fn add_password_account(
        &self,
        make: impl FnOnce(u8) -> Account,
        password: String,
        calendar_password: Option<String>,
    ) -> Result<Account> {
        let secrets = self
            .secrets
            .clone()
            .ok_or_else(|| Error::Invalid("The demo cannot add accounts.".into()))?;
        let _changing = self.account_changes.lock().await;
        let tones: Vec<u8> = self.accounts_ref().values().map(|a| a.tone).collect();
        let account = make(free_tone(&tones));
        let id = self.engine.add_account(adding::pending(&account)).await?;
        let stored = match secrets.store(id, SecretKind::Password, &password).await {
            Ok(()) => match &calendar_password {
                Some(p) => secrets.store(id, SecretKind::CalendarPassword, p).await,
                None => Ok(()),
            },
            Err(e) => Err(e),
        };
        if let Err(e) = stored {
            if let Err(gone) = secrets.delete(id, SecretKind::Password).await {
                log::warn!("a password of an account not added stays in the keyring: {gone}");
            }
            if let Err(undo) = self.engine.remove_account(id).await {
                log::warn!("the account without a password stays until the next start: {undo}");
            }
            return Err(e);
        }
        let account = Account { id, ..account };
        self.engine.update_account(account.clone()).await?;
        self.engine
            .start(id, self.backends.build(&account)?, DEFAULT_POLL)?;
        self.accounts.send_modify(|map| {
            map.insert(id, account.clone());
        });
        Ok(account)
    }

    /// Saves a new password for a password Account whose server refused the old one (the
    /// account page) and wakes its loop, which signs in with it at once. The old
    /// password no longer works, so nothing is lost when the new one is refused too. The demo
    /// has no keyring: its loop just tries again.
    pub async fn change_password(&self, id: AccountId, password: &str) -> Result<()> {
        let account = self
            .account(id)
            .ok_or_else(|| Error::NotFound("This account is removed.".into()))?;
        if account.mail.credential != CredentialRef::Password {
            return Err(Error::Invalid(
                "This account does not sign in with a password.".into(),
            ));
        }
        if let Some(secrets) = &self.secrets {
            secrets.store(id, SecretKind::Password, password).await?;
        }
        self.engine.wake(id);
        Ok(())
    }

    /// Removes an Account: its Google grants at Google (in the background), its sync loop, its
    /// queued work and Outbox Messages, its mail, and its secrets in the keyring. A keyring that
    /// does not answer leaves the secret (no Account uses it any more); that is not an error.
    pub async fn remove_account(&self, id: AccountId) -> Result<()> {
        let _changing = self.account_changes.lock().await;
        let Some(account) = self.account(id) else {
            return Err(Error::Invalid("This account is already removed.".into()));
        };
        self.revoke_google_grants(&account).await;
        self.engine.remove_account(id).await?;
        self.accounts.send_modify(|map| {
            map.remove(&id);
        });
        self.calendar_changed();
        self.backends.forget(id).await;
        if let Some(secrets) = &self.secrets {
            for kind in [
                SecretKind::Password,
                SecretKind::CalendarPassword,
                SecretKind::RefreshToken,
                SecretKind::CalendarRefreshToken,
                SecretKind::CalendarWriteRefreshToken,
                SecretKind::CalendarRefreshTokenClient,
                SecretKind::CalendarWriteRefreshTokenClient,
            ] {
                if let Err(e) = secrets.delete(id, kind).await {
                    log::warn!("a removed account's secret stays in the keyring: {e}");
                }
            }
        }
        Ok(())
    }

    /// Revokes at Google each Google grant that a removed Account holds: its mail grant when it
    /// signs in with Google, and its calendar grants (always Google's), so the grant ends at
    /// Google too, not only in the keyring. The grants are read before the removal deletes them;
    /// the requests then run in the background, together, so the removal never waits for Google
    /// (up to 10 s each on a network that hangs). A revoke that fails (offline, a grant Google
    /// already ended) is logged without the token.
    async fn revoke_google_grants(&self, account: &Account) {
        let Some(secrets) = &self.secrets else {
            return;
        };
        let mut kinds = vec![
            SecretKind::CalendarRefreshToken,
            SecretKind::CalendarWriteRefreshToken,
        ];
        if hyperbox_backends::signs_in_with_google(account) {
            kinds.insert(0, SecretKind::RefreshToken);
        }
        // The revocation endpoint needs no client: Google's from the profile when no client is
        // set up.
        let endpoints = self
            .backends
            .google()
            .map_or_else(|_| Endpoints::google(), |g| g.oauth.endpoints().clone());
        for kind in kinds {
            let token = match secrets.load(account.id, kind).await {
                Ok(Some(token)) => token,
                Ok(None) => continue,
                Err(e) => {
                    log::warn!("a removed account's grant is not revoked: {e}");
                    continue;
                }
            };
            let endpoints = endpoints.clone();
            self.spawn(async move {
                if let Err(e) = hyperbox_auth::revoke_token(&endpoints, "Google", &token).await {
                    log::warn!("Google did not revoke a removed account's grant: {e}");
                }
            });
        }
    }

    /// Saves an Account's name and mark (Settings, the account page). A mark that another
    /// Account has goes to that Account in exchange.
    pub async fn update_account(&self, id: AccountId, name: &str, tone: u8) -> Result<()> {
        let _changing = self.account_changes.lock().await;
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Invalid("Enter a name.".into()));
        }
        if !(1..=MARKS).contains(&tone) {
            return Err(Error::Invalid(format!("There is no account color {tone}.")));
        }
        let mut account = self
            .account(id)
            .ok_or_else(|| Error::NotFound("This account is removed.".into()))?;
        let swap = self
            .accounts_ref()
            .values()
            .find(|a| account.tone != tone && a.id != id && a.tone == tone)
            .map(|other| Account {
                tone: account.tone,
                ..other.clone()
            });
        account.name = name.to_owned();
        account.tone = tone;
        self.save_accounts(std::iter::once(account).chain(swap).collect())
            .await
    }

    /// Saves the Account's icon: `name` from the icon library, with its path data; empty for none
    /// (the first letter shows). Keeps any saved account photo inactive so the person can switch
    /// back to it.
    pub async fn set_account_icon(&self, id: AccountId, name: &str) -> Result<()> {
        let _changing = self.account_changes.lock().await;
        let mut account = self
            .account(id)
            .ok_or_else(|| Error::NotFound("This account is removed.".into()))?;
        let updated = crate::account_icons::with_icon(&account.settings, name)
            .ok_or_else(|| Error::Invalid(format!("There is no icon named {name}.")))?;
        account.settings = crate::account_avatar::with_avatar_active(&updated, false);
        self.save_accounts(vec![account]).await
    }

    /// Makes the Account's saved photo its active mark again.
    pub async fn use_account_avatar(&self, id: AccountId) -> Result<()> {
        let _changing = self.account_changes.lock().await;
        let mut account = self
            .account(id)
            .ok_or_else(|| Error::NotFound("This account is removed.".into()))?;
        account.settings = crate::account_avatar::with_avatar_active(&account.settings, true);
        self.save_accounts(vec![account]).await
    }

    /// Saves a custom photo for the Account from a local image file into the profile cache.
    pub async fn set_account_avatar_file(&self, id: AccountId, path: &Path) -> Result<()> {
        let dir = self.avatar_dir();
        let path = path.to_path_buf();
        let save_dir = dir.clone();
        let filename = tokio::task::spawn_blocking(move || {
            crate::account_avatar::save_from_file(&save_dir, id, &path)
        })
        .await
        .map_err(|_| Error::Invalid("Hyperbox could not process the selected image.".into()))??;
        let _changing = self.account_changes.lock().await;
        let mut account = self
            .account(id)
            .ok_or_else(|| Error::NotFound("This account is removed.".into()))?;
        let previous = crate::account_avatar::saved_file(&account.settings).map(str::to_owned);
        account.settings = crate::account_avatar::with_avatar_file(&account.settings, &filename);
        self.save_accounts(vec![account]).await?;
        if let Some(old) = previous.filter(|old| old != &filename) {
            crate::account_avatar::remove_cached_file(&dir, &old);
        }
        Ok(())
    }

    /// Removes the Account's stored photo and deletes its cached PNG so its icon or letter shows.
    pub async fn clear_account_avatar(&self, id: AccountId) -> Result<()> {
        let dir = self.avatar_dir();
        let _changing = self.account_changes.lock().await;
        let mut account = self
            .account(id)
            .ok_or_else(|| Error::NotFound("This account is removed.".into()))?;
        let previous = crate::account_avatar::saved_file(&account.settings).map(str::to_owned);
        account.settings = crate::account_avatar::without_avatar(&account.settings);
        self.save_accounts(vec![account]).await?;
        if let Some(old) = previous {
            crate::account_avatar::remove_cached_file(&dir, &old);
        }
        Ok(())
    }

    /// Fetches the Account's photo from Gravatar when the privacy switch is on and the app is
    /// online. Returns `Ok(true)` when a photo was saved, `Ok(false)` when Gravatar has none.
    pub async fn fetch_account_avatar(
        &self,
        id: AccountId,
        gravatar_enabled: bool,
    ) -> Result<bool> {
        if self.is_demo() {
            return Err(Error::Invalid(
                "Hyperbox cannot fetch photos in the demo. Choose an image from your computer."
                    .into(),
            ));
        }
        if matches!(MODE.get(), Some(Mode::Real { offline: true, .. })) {
            return Err(Error::Offline(
                "Hyperbox is offline. Choose an image from your computer.".into(),
            ));
        }
        let dir = self.avatar_dir();
        if !gravatar_enabled {
            return Err(Error::Invalid(
                "Turn on Gravatar photos in Privacy settings to fetch a photo, or choose an image from your computer."
                    .into(),
            ));
        }
        let account = self
            .account(id)
            .ok_or_else(|| Error::NotFound("This account is removed.".into()))?;
        let fetched = crate::account_avatar::fetch_gravatar(&dir, id, &account.address).await?;
        let Some(filename) = fetched else {
            return Ok(false);
        };
        let _changing = self.account_changes.lock().await;
        let mut account = self
            .account(id)
            .ok_or_else(|| Error::NotFound("This account is removed.".into()))?;
        let previous = crate::account_avatar::saved_file(&account.settings).map(str::to_owned);
        account.settings = crate::account_avatar::with_avatar_file(&account.settings, &filename);
        self.save_accounts(vec![account]).await?;
        if let Some(old) = previous.filter(|old| old != &filename) {
            crate::account_avatar::remove_cached_file(&dir, &old);
        }
        Ok(true)
    }

    /// Saves whether the Account's mail is in the unified mailboxes (`mailbox::in_unified`).
    pub async fn set_account_unified(&self, id: AccountId, on: bool) -> Result<()> {
        let _changing = self.account_changes.lock().await;
        let mut account = self
            .account(id)
            .ok_or_else(|| Error::NotFound("This account is removed.".into()))?;
        account.settings = crate::mailbox::with_unified(&account.settings, on);
        self.save_accounts(vec![account]).await
    }

    /// Saves the Folder Archive moves to (Settings › the account › "Archive folder"): the one
    /// with remote id `folder`, or Automatic for `None`. The Folder must be one the account can
    /// archive to (`archive::can_choose`).
    pub async fn set_archive_folder(&self, id: AccountId, folder: Option<String>) -> Result<()> {
        let _changing = self.account_changes.lock().await;
        let mut account = self
            .account(id)
            .ok_or_else(|| Error::NotFound("This account is removed.".into()))?;
        let choice = match folder {
            None => None,
            Some(remote) => {
                let folders = self.read(move |store| store.folders(id)).await?;
                let folder = folders
                    .iter()
                    .find(|f| f.remote_id == remote && archive::can_choose(f))
                    .ok_or_else(|| {
                        Error::Invalid("This folder is not on the server any more.".into())
                    })?;
                Some(archive::Choice {
                    id: folder.remote_id.clone(),
                    name: folder.name.clone(),
                })
            }
        };
        account.settings = archive::with_choice(&account.settings, choice.as_ref());
        self.save_accounts(vec![account]).await
    }

    /// The facts of the "Archive folder" choice, as JSON: `automatic` (the name of the Folder
    /// Hyperbox finds, or empty), `chosen` (`{ id, name }`, or null for Automatic), `gone` (the
    /// chosen one is not on the server) and `folders` (`[{ id, name }]`, the ones a person may
    /// choose, A to Z).
    pub async fn archive_folders(&self, id: AccountId) -> Result<serde_json::Value> {
        let account = self
            .account(id)
            .ok_or_else(|| Error::NotFound("This account is removed.".into()))?;
        let folders = self.read(move |store| store.folders(id)).await?;
        let chosen = archive::choice(&account.settings);
        let gone = archive::target(&account.settings, &folders) == archive::Target::ChosenGone;
        let mut choices: Vec<_> = folders.iter().filter(|f| archive::can_choose(f)).collect();
        choices.sort_by_cached_key(|f| (f.name.to_lowercase(), f.remote_id.clone()));
        Ok(serde_json::json!({
            "automatic": archive::automatic(&folders).map_or("", |f| f.name.as_str()),
            "chosen": chosen.map(|c| serde_json::json!({ "id": c.id, "name": c.name })),
            "gone": gone,
            "folders": choices
                .iter()
                .map(|f| serde_json::json!({ "id": f.remote_id, "name": f.name }))
                .collect::<Vec<_>>(),
        }))
    }

    /// Saves the sync window of every Account. A running loop keeps its window until Hyperbox
    /// starts again. Stops at the first error.
    pub async fn set_sync_window(&self, window: SyncWindow) -> Result<()> {
        let _changing = self.account_changes.lock().await;
        let mut accounts = self.accounts();
        for account in &mut accounts {
            window.apply(&mut account.settings);
        }
        self.save_accounts(accounts).await
    }

    async fn save_accounts(&self, accounts: Vec<Account>) -> Result<()> {
        self.engine.update_accounts(accounts.clone()).await?;
        self.accounts
            .send_modify(|map| map.extend(accounts.into_iter().map(|a| (a.id, a))));
        Ok(())
    }

    /// Runs `work` on the mail runtime.
    pub fn spawn(
        &self,
        work: impl Future<Output = ()> + Send + 'static,
    ) -> tokio::task::AbortHandle {
        self.runtime.spawn(work).abort_handle()
    }

    /// Reads the store on a blocking thread, for the app's lists and the reader: on the app's
    /// read connections in real mode (never behind a sync write), else through the engine.
    pub async fn read<R: Send + 'static>(
        &self,
        f: impl FnOnce(&dyn Store) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        match &self.reads {
            Some(reads) => Arc::clone(reads).call(move |store| f(store)).await,
            None => self.engine.read(f).await,
        }
    }

    /// Reads the store for the mail list on its own connection: a folder or account the
    /// person opens never waits for the sidebar counts, the reader or the calendar.
    pub async fn list_read<R: Send + 'static>(
        &self,
        f: impl FnOnce(&dyn Store) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        match &self.reads {
            Some(reads) => Arc::clone(reads).list(move |store| f(store)).await,
            None => self.engine.read(f).await,
        }
    }

    /// An app query that is not in the `Store` contract, on the read pool. `None` in the demo:
    /// its store is in memory, inside the engine.
    pub(crate) async fn store_read<R: Send + 'static>(
        &self,
        f: impl FnOnce(&SqliteStore) -> Result<R> + Send + 'static,
    ) -> Option<Result<R>> {
        let reads = self.reads.as_ref()?;
        Some(Arc::clone(reads).call(move |store| f(store)).await)
    }

    /// Calendar reads (range layout, the editor draft) on the read pool: never behind a write.
    pub(crate) async fn calendar_read<R: Send + 'static>(
        &self,
        f: impl FnOnce(&SqliteStore) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        if let Some(reads) = &self.reads {
            return Arc::clone(reads).call(move |store| f(store)).await;
        }
        self.calendar_demo(move |store| f(store)).await
    }

    /// Calendar cache writes (sync pages, saved events, the editor draft) on the app's one
    /// calendar writer connection, never on the read pool (docs/adr/0008). Each call is one
    /// blocking task; writes run one at a time.
    pub(crate) async fn calendar_write<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut SqliteStore) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        let result = match &self.reads {
            Some(reads) => Arc::clone(reads).write(f).await,
            None => self.calendar_demo(f).await,
        };
        self.calendar_changed();
        result
    }

    /// Grows after each calendar write: a layout made before it is stale.
    pub(crate) fn calendar_epoch(&self) -> u64 {
        self.calendar_epoch
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub(crate) fn calendar_changed(&self) {
        self.calendar_epoch
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    async fn calendar_demo<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut SqliteStore) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        let accounts = self.accounts();
        tokio::task::spawn_blocking(move || crate::calendar_week::demo::read(&accounts, f))
            .await
            .map_err(|e| Error::Storage(format!("calendar read stopped: {e}")))?
    }

    /// One Account by id.
    pub fn account(&self, id: AccountId) -> Option<Account> {
        self.accounts_ref().get(&id).cloned()
    }

    /// A removed account's cached mail must not be shown again.
    pub(crate) fn has_account(&self, id: AccountId) -> bool {
        self.accounts_ref().contains_key(&id)
    }

    /// Every Account, by tone.
    pub fn accounts(&self) -> Vec<Account> {
        let mut all: Vec<Account> = self.accounts_ref().values().cloned().collect();
        all.sort_by_key(|a| (a.tone, a.id));
        all
    }

    /// Avatar data follows the current mail profile, including when it opens offline.
    pub(crate) fn avatar_profile(&self) -> Option<(&'static Path, bool)> {
        match MODE.get()? {
            Mode::Real { data, offline } if !self.is_demo() => Some((data, *offline)),
            _ => None,
        }
    }

    /// The folder of the Accounts' photos: the profile's cache, or one per process in the demo.
    pub(crate) fn avatar_dir(&self) -> PathBuf {
        match MODE.get() {
            Some(Mode::Real { data, .. }) if !self.is_demo() => {
                crate::account_avatar::cache_dir(data)
            }
            _ => std::env::temp_dir().join(format!("hyperbox-demo-{}.avatars", std::process::id())),
        }
    }

    /// Tools and an explicitly offline profile have no desktop side effects.
    pub(crate) fn desktop_enabled(&self) -> bool {
        matches!(MODE.get(), Some(Mode::Real { offline: false, .. })) && !self.is_demo()
    }

    /// The demo is showing (no real Account, or `--demo`).
    pub fn is_demo(&self) -> bool {
        self.secrets.is_none()
    }

    /// The Account's messages go through Graph, because its tenant turned SMTP AUTH off. The
    /// demo never sends over SMTP: in `fix-smtp` its Microsoft Account is the one that switched.
    pub fn sends_through_graph(&self, id: AccountId) -> bool {
        if self.is_demo() {
            return staged::Stage::from_env() == Some(staged::Stage::Fix(staged::Fix::Smtp))
                && self.tone(id) == staged::Fix::Smtp.tone();
        }
        self.backends.sends_through_graph(id)
    }

    /// The mark (1 … 8) of an Account.
    pub fn tone(&self, account: AccountId) -> u8 {
        self.accounts_ref().get(&account).map_or(1, |a| a.tone)
    }

    fn accounts_ref(&self) -> tokio::sync::watch::Ref<'_, HashMap<AccountId, Account>> {
        self.accounts.borrow()
    }

    pub(crate) fn watch_accounts(
        &self,
    ) -> tokio::sync::watch::Receiver<HashMap<AccountId, Account>> {
        self.accounts.subscribe()
    }

    /// How long a reload waits after a change, so a burst of changes is one reload.
    pub const SETTLE: Duration = Duration::from_millis(30);
    /// The least time between two list reloads: a sync saves several pages a second, and each
    /// reload reads every loaded row.
    pub const BUSY: Duration = Duration::from_millis(200);
}

/// Account marks: four dots, then four rings in the same colors.
/// The attachment cache (owner decision, 2026-11-12): at most 1 GB; files of
/// 5 MB or less download in the background, never a file that runs a program.
fn file_options(dir: PathBuf) -> hyperbox_sync::FileOptions {
    hyperbox_sync::FileOptions {
        dir,
        cap: 1 << 30,
        prefetch_max: 5 * 1024 * 1024,
        may_prefetch: Box::new(|a| !crate::attachment_files::runs_code(&a.name)),
        quiet_for: Box::new(crate::attachment_files::quiet_for),
    }
}

/// The Account colors, `acct-1` … `acct-12` (AccountMark README).
const MARKS: u8 = 12;

/// The order new Accounts take colors in, the colors that stay apart in every color vision first
/// (AccountMark README): Blue, Orange, Magenta, Green, Brown, Violet, Pink, Yellow, Teal, Red,
/// Amber, Graphite. Store migration 27 gives old rings colors in the same order.
const ORDER: [u8; 12] = [1, 2, 4, 7, 11, 9, 10, 3, 8, 5, 6, 12];

/// The first Account color of [`ORDER`] that no Account has, else the least used one.
fn free_tone(taken: &[u8]) -> u8 {
    ORDER
        .into_iter()
        .min_by_key(|t| taken.iter().filter(|x| *x == t).count())
        .unwrap_or(1)
}

/// Read connections to the store file for the app (docs/adr/0008). SQLite in WAL mode lets
/// them read while the engine's connection writes. The mail list has its own connection, so a
/// folder opens at once even while the sidebar counts or the calendar read; the other reads
/// share two. The calendar cache has its own writer connection beside them.
struct Reads {
    list: Mutex<SqliteStore>,
    connections: [Mutex<SqliteStore>; 2],
    /// One permit per free shared connection: a read waits here, not on one busy connection.
    free: Arc<tokio::sync::Semaphore>,
    calendar_writer: Mutex<SqliteStore>,
}

/// The page cache of each shared read connection and of the calendar writer, in KiB. They read
/// counts, one thread, calendar items: a few pages each, which the system's file cache holds too.
/// The engine's writer and the list keep the store's default (`hyperbox_store::CACHE_KIB`,
/// 8 MiB), so the store's page cache stays under 22 MiB (it was 40 MiB, and held 24 MB after a
/// first sync of real mail, 2026-12-09). SQLite sizes one page cache for all the connections of
/// the process by the sum of their budgets.
const SMALL_READ_CACHE_KIB: u32 = 2048;

impl Reads {
    fn open(path: &Path) -> Result<Self> {
        let small = || SqliteStore::open_with_cache(path, SMALL_READ_CACHE_KIB).map(Mutex::new);
        Ok(Self {
            list: Mutex::new(SqliteStore::open(path)?),
            connections: [small()?, small()?],
            free: Arc::new(tokio::sync::Semaphore::new(2)),
            calendar_writer: small()?,
        })
    }

    async fn write<R: Send + 'static>(
        self: Arc<Self>,
        f: impl FnOnce(&mut SqliteStore) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        tokio::task::spawn_blocking(move || {
            let mut store = self
                .calendar_writer
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            f(&mut store)
        })
        .await
        .map_err(|e| Error::Storage(format!("a calendar write stopped: {e}")))?
    }

    /// Runs `f` on a blocking thread with the first shared connection that is free.
    async fn call<R: Send + 'static>(
        self: Arc<Self>,
        f: impl FnOnce(&mut SqliteStore) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        let permit = Arc::clone(&self.free)
            .acquire_owned()
            .await
            .map_err(|e| Error::Storage(format!("a read task stopped: {e}")))?;
        tokio::task::spawn_blocking(move || {
            // The permit says one connection is free.
            let _permit = permit;
            let free = self.connections.iter().find_map(|c| match c.try_lock() {
                Ok(guard) => Some(guard),
                Err(TryLockError::Poisoned(p)) => Some(p.into_inner()),
                Err(TryLockError::WouldBlock) => None,
            });
            let mut store = free.unwrap_or_else(|| {
                self.connections[0]
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
            });
            f(&mut store)
        })
        .await
        .map_err(|e| Error::Storage(format!("a read task stopped: {e}")))?
    }

    /// Runs `f` on a blocking thread with the mail list's own connection.
    async fn list<R: Send + 'static>(
        self: Arc<Self>,
        f: impl FnOnce(&mut SqliteStore) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        tokio::task::spawn_blocking(move || {
            let mut store = self.list.lock().unwrap_or_else(PoisonError::into_inner);
            f(&mut store)
        })
        .await
        .map_err(|e| Error::Storage(format!("a list read stopped: {e}")))?
    }
}

/// What a mode starts: the engine and its Accounts.
struct Parts {
    engine: Engine,
    reads: Option<Arc<Reads>>,
    accounts: HashMap<AccountId, Account>,
    secrets: Option<Arc<dyn Secrets>>,
    backends: Backends,
}

/// A new IMAP Account with a password (id 0 until the store saves it). Gmail servers typed
/// in the form give the Google profile, without Gmail labels, as before contract v13.
/// The CalDAV calendar of a new Account, as setup found it.
pub struct NewCalendar {
    /// The calendar home (`CalendarBackend::CalDav`).
    pub home_set: String,
    /// What the backend reads back: the server's quirks (`account_setup::caldav_discovered`).
    pub discovered: serde_json::Value,
    /// The calendar's own app password, when the mail password does not open it; else the
    /// calendar uses the mail password (`SameAsMail`).
    pub password: Option<String>,
}

fn password_account(
    address: String,
    name: String,
    tone: u8,
    profile: ProfileId,
    imap: &ImapSettings,
    calendar: Option<&NewCalendar>,
) -> Account {
    let google = ["imap.gmail.com", "imap.googlemail.com"]
        .iter()
        .any(|host| imap.imap.host.eq_ignore_ascii_case(host));
    let profile = match profile {
        ProfileId::Generic if google => ProfileId::Google,
        profile => profile,
    };
    let services = imap.services(CredentialRef::Password);
    new_account(address, name, tone, profile, services, calendar)
}

/// A new password Account with its mail and sending services, and its CalDAV calendar.
fn new_account(
    address: String,
    name: String,
    tone: u8,
    profile: ProfileId,
    (mail, submit): (ServiceConfig<MailBackend>, ServiceConfig<SubmitBackend>),
    calendar: Option<&NewCalendar>,
) -> Account {
    Account {
        id: AccountId(0),
        address,
        name,
        tone,
        profile,
        identities: Vec::new(),
        mail,
        submit,
        calendar: calendar.map(|c| ServiceConfig {
            backend: CalendarBackend::CalDav {
                home_set: c.home_set.clone(),
            },
            credential: if c.password.is_some() {
                CredentialRef::CalendarPassword
            } else {
                CredentialRef::SameAsMail
            },
            discovered: c.discovered.clone(),
        }),
        semantics: MailSemantics::folders(),
        settings: serde_json::json!({}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperbox_auth::MemorySecrets;
    use hyperbox_core::contract::BoxFuture;
    use hyperbox_imap::{Security, Server};

    fn imap_account() -> Account {
        let settings = ImapSettings {
            imap: Server {
                host: "127.0.0.1".into(),
                port: 1,
                security: Security::Tls,
            },
            smtp: Server {
                host: "127.0.0.1".into(),
                port: 1,
                security: Security::Tls,
            },
            user: "me@example.com".into(),
            sent_copy: true,
        };
        password_account(
            "me@example.com".into(),
            "Example".into(),
            2,
            ProfileId::Generic,
            &settings,
            None,
        )
    }

    /// The read connections keep their page cache budgets: the list the store's default, the
    /// shared reads and the calendar writer the small one.
    #[test]
    fn read_connections_keep_their_cache_budgets() {
        let dir = tempfile::tempdir().unwrap();
        let reads = Reads::open(&dir.path().join("mail.sqlite")).unwrap();
        let kib = |store: &Mutex<SqliteStore>| store.lock().unwrap().cache_kib().unwrap();
        assert_eq!(kib(&reads.list), hyperbox_store::CACHE_KIB);
        for connection in &reads.connections {
            assert_eq!(kib(connection), SMALL_READ_CACHE_KIB);
        }
        assert_eq!(kib(&reads.calendar_writer), SMALL_READ_CACHE_KIB);
    }

    /// The Account keeps the profile setup gives it; Gmail servers typed for an unknown
    /// provider still give Google.
    #[test]
    fn a_password_account_keeps_its_profile() {
        let mut settings = ImapSettings::from_account(&imap_account()).unwrap();
        let account = |profile, settings: &ImapSettings| {
            password_account(
                "me@example.org".into(),
                "M".into(),
                1,
                profile,
                settings,
                None,
            )
            .profile
        };
        assert_eq!(account(ProfileId::Generic, &settings), ProfileId::Generic);
        assert_eq!(account(ProfileId::Fastmail, &settings), ProfileId::Fastmail);
        settings.imap.host = "IMAP.gmail.com".into();
        assert_eq!(account(ProfileId::Generic, &settings), ProfileId::Google);
        assert_eq!(account(ProfileId::Yahoo, &settings), ProfileId::Yahoo);
    }

    /// Real data lives on disk: an Account and its password come back after a restart, and the
    /// password is in the keyring, not in the store.
    #[test]
    fn real_accounts_survive_a_restart() {
        let dir =
            std::env::temp_dir().join(format!("hyperbox-service-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let secrets: Arc<dyn Secrets> = Arc::new(MemorySecrets::new());
        let runtime = tokio::runtime::Runtime::new().unwrap();

        let id = runtime.block_on(async {
            let parts = Service::open_real(&dir, Arc::clone(&secrets))
                .await
                .unwrap();
            assert!(parts.accounts.is_empty());
            let id = parts.engine.add_account(imap_account()).await.unwrap();
            secrets
                .store(id, SecretKind::Password, "app-password")
                .await
                .unwrap();
            parts.engine.shutdown().await;
            id
        });

        runtime.block_on(async {
            let parts = Service::open_real(&dir, Arc::clone(&secrets))
                .await
                .unwrap();
            assert_eq!(parts.accounts.len(), 1);
            assert_eq!(parts.accounts[&id].address, "me@example.com");
            let stored = std::fs::read(dir.join("mail.sqlite")).unwrap();
            assert!(
                !stored.windows(12).any(|w| w == b"app-password"),
                "no password in the store"
            );
            assert_eq!(
                secrets
                    .load(id, SecretKind::Password)
                    .await
                    .unwrap()
                    .as_deref(),
                Some("app-password")
            );
            parts.engine.shutdown().await;
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_account_takes_the_first_free_color() {
        assert_eq!(free_tone(&[]), 1);
        assert_eq!(free_tone(&[1, 3]), 2);
        // The order, not the number: Magenta (4) comes before Yellow (3).
        assert_eq!(free_tone(&[1, 2]), 4);
        assert_eq!(free_tone(&[1, 2, 3, 4, 1, 3]), 7);
        // Past twelve, the least used color.
        let all: Vec<u8> = (1..=12).chain([1]).collect();
        assert_eq!(free_tone(&all), 2);
    }

    /// The "Archive folder" choice: the list leaves out the Folders with another job, a choice
    /// saves next to the other settings, Automatic removes it, and a Folder that is not on the
    /// server or has another job (the Inbox) is refused with nothing saved.
    #[test]
    fn the_archive_folder_choice_saves_and_refuses_what_it_cannot_use() {
        let service = Service::start(&Mode::Demo).unwrap();
        let id = service.accounts()[0].id;
        let facts = || {
            service
                .runtime
                .block_on(service.archive_folders(id))
                .unwrap()
        };
        let listed = facts();
        let names: Vec<&str> = listed["folders"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f["name"].as_str())
            .collect();
        assert!(names.contains(&"Travel"), "{names:?}");
        for other in [
            "Inbox",
            "Sent",
            "Drafts",
            "Trash",
            "Spam",
            "Starred",
            "Important",
        ] {
            assert!(!names.contains(&other), "{other} is in {names:?}");
        }
        assert_eq!(listed["chosen"], serde_json::Value::Null);

        let travel = listed["folders"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == "Travel")
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let set = |folder: Option<&str>| {
            service
                .runtime
                .block_on(service.set_archive_folder(id, folder.map(str::to_owned)))
        };
        set(Some(&travel)).unwrap();
        assert_eq!(facts()["chosen"]["name"], "Travel");
        assert_eq!(facts()["gone"], false);
        assert_eq!(
            service.account(id).unwrap().settings["demo"],
            true,
            "other settings stay"
        );

        for refused in ["INBOX", "Nowhere"] {
            assert!(
                matches!(set(Some(refused)), Err(Error::Invalid(_))),
                "{refused}"
            );
        }
        assert_eq!(
            facts()["chosen"]["name"],
            "Travel",
            "a refused choice saves nothing"
        );

        set(None).unwrap();
        assert_eq!(facts()["chosen"], serde_json::Value::Null);
        assert_eq!(
            archive::choice(&service.account(id).unwrap().settings),
            None
        );
    }

    /// A rename and a new mark save to the store; a mark in use swaps; the sync window goes to
    /// every Account; nothing is saved for an empty name or an unknown mark.
    #[test]
    fn the_account_page_saves_the_name_mark_and_window() {
        let service = Service::start(&Mode::Demo).unwrap();
        let accounts = service.accounts();
        let (first, second) = (accounts[0].clone(), accounts[1].clone());

        service
            .runtime
            .block_on(service.update_account(first.id, "  Work ", second.tone))
            .unwrap();
        service
            .runtime
            .block_on(service.set_sync_window(SyncWindow::All))
            .unwrap();

        let stored = service
            .runtime
            .block_on(service.engine.read(|s| s.accounts()))
            .unwrap();
        let find = |id| stored.iter().find(|a| a.id == id).unwrap();
        assert_eq!(
            (find(first.id).name.as_str(), find(first.id).tone),
            ("Work", second.tone)
        );
        assert_eq!(find(second.id).tone, first.tone, "the two marks swap");
        assert_eq!(service.account(second.id).unwrap().tone, first.tone);
        assert!(stored.iter().all(|a| SyncWindow::of(a) == SyncWindow::All));
        assert!(stored.iter().all(|a| a.settings["demo"] == true));
        for (name, tone) in [(" ", 1), ("Work", 0), ("Work", 13)] {
            assert!(matches!(
                service
                    .runtime
                    .block_on(service.update_account(first.id, name, tone)),
                Err(Error::Invalid(_))
            ));
        }
        assert_eq!(
            service
                .runtime
                .block_on(service.engine.read(|s| s.accounts()))
                .unwrap(),
            stored
        );
        // The icon: saved with its path data next to the other settings, refused when the library
        // has no such icon, and removed with an empty name.
        service
            .runtime
            .block_on(service.set_account_icon(first.id, "house"))
            .unwrap();
        let saved = service.account(first.id).unwrap().settings;
        assert_eq!(saved["icon"]["name"], "house");
        assert!(
            saved["icon"]["path"]
                .as_str()
                .is_some_and(|p| p.starts_with('M'))
        );
        assert_eq!(saved["demo"], true);
        assert!(matches!(
            service
                .runtime
                .block_on(service.set_account_icon(first.id, "no-such-icon")),
            Err(Error::Invalid(_))
        ));
        service
            .runtime
            .block_on(service.set_account_icon(first.id, ""))
            .unwrap();
        assert!(
            service
                .account(first.id)
                .unwrap()
                .settings
                .get("icon")
                .is_none()
        );
        service.runtime.block_on(service.engine.shutdown());
    }

    /// A keyring that refuses every secret.
    struct Refusing;

    impl Secrets for Refusing {
        fn store<'a>(
            &'a self,
            _: AccountId,
            _: SecretKind,
            _: &'a str,
        ) -> BoxFuture<'a, Result<()>> {
            Box::pin(async { Err(Error::Storage("the keyring failed: locked".into())) })
        }
        fn load(&self, _: AccountId, _: SecretKind) -> BoxFuture<'_, Result<Option<String>>> {
            Box::pin(async { Ok(None) })
        }
        fn delete(&self, _: AccountId, _: SecretKind) -> BoxFuture<'_, Result<()>> {
            Box::pin(async { Ok(()) })
        }
    }

    /// A real-mode service on a store in `dir` with these secrets.
    fn real_service(dir: &Path, secrets: Arc<dyn Secrets>) -> Service {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let parts = runtime.block_on(Service::open_real(dir, secrets)).unwrap();
        Service {
            runtime,
            engine: parts.engine,
            reads: parts.reads,
            accounts: tokio::sync::watch::Sender::new(parts.accounts),
            account_changes: Default::default(),
            secrets: parts.secrets,
            keyring: None,
            sign_in: sign_in::BrowserSignIn::system(),
            backends: parts.backends,
            calendar_epoch: Default::default(),
            now: None,
        }
    }

    /// The worst stop while adding: the Account is saved but its password never reached the
    /// keyring. Recovery removes only that row, even when another Account has the same address.
    #[test]
    fn a_stop_between_saving_and_the_keyring_is_undone_at_the_next_start() {
        let dir = std::env::temp_dir().join(format!("hyperbox-stop-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let secrets = Arc::new(MemorySecrets::new());
        let settings = ImapSettings::from_account(&imap_account()).unwrap();

        let before = real_service(&dir, secrets.clone());
        let kept = before
            .runtime
            .block_on(before.add_imap_account(
                "kept@example.com",
                "Kept",
                ProfileId::Generic,
                settings,
                "app-password".into(),
                None,
                None,
            ))
            .unwrap();
        before.runtime.block_on(async {
            // The interrupted add has the same address, but a different database ID.
            let mut pending = imap_account();
            pending.address = kept.address.clone();
            before
                .engine
                .add_account(adding::pending(&pending))
                .await
                .unwrap();
            before.engine.shutdown().await;
        });
        drop(before);

        let after = real_service(&dir, secrets);
        let stored = after
            .runtime
            .block_on(after.engine.read(|store| store.accounts()))
            .unwrap();
        let addresses: Vec<&str> = stored.iter().map(|a| a.address.as_str()).collect();
        assert_eq!(addresses, ["kept@example.com"]);
        assert_eq!(after.accounts().len(), 1);
        assert_eq!(after.accounts()[0].id, kept.id);
        after.runtime.block_on(after.engine.shutdown());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn account_list_publishes_after_each_membership_change() {
        let dir = tempfile::tempdir().unwrap();
        let service = real_service(dir.path(), Arc::new(MemorySecrets::new()));
        service.runtime.block_on(async {
            let mut list = service.watch_accounts();
            let mut ids = Vec::new();
            for address in ["one@example.com", "two@example.com"] {
                let mut settings = ImapSettings::from_account(&imap_account()).unwrap();
                settings.user = address.into();
                let account = service
                    .add_imap_account(
                        address,
                        address,
                        ProfileId::Generic,
                        settings,
                        "test".into(),
                        None,
                        None,
                    )
                    .await
                    .unwrap();
                tokio::time::timeout(Duration::from_secs(1), list.changed())
                    .await
                    .unwrap()
                    .unwrap();
                ids.push(account.id);
                let map = list.borrow_and_update();
                assert_eq!(map.len(), ids.len());
                assert_eq!(map[&account.id].address, address);
            }
            service.remove_account(ids[0]).await.unwrap();
            tokio::time::timeout(Duration::from_secs(1), list.changed())
                .await
                .unwrap()
                .unwrap();
            assert!(!list.borrow_and_update().contains_key(&ids[0]));
            assert!(list.borrow().contains_key(&ids[1]));
            service.engine.shutdown().await;
        });
    }

    /// A CalDAV calendar from setup: the home and the quirks in the record, with `SameAsMail`
    /// when the mail password opened it, else `CalendarPassword` and that secret in the
    /// keyring. Removing the Account removes the calendar secret too.
    #[test]
    fn a_caldav_calendar_is_saved_with_its_credential_and_quirks() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemorySecrets::new());
        let service = real_service(dir.path(), secrets.clone());
        // On a port that refuses: the calendar sync started here goes nowhere.
        let home = "https://127.0.0.1:1/dav/calendars/user/me@example.com/";
        let discovered = serde_json::json!({ "quirks": { "multiget_omits_missing": true } });
        service.runtime.block_on(async {
            for (address, own) in [
                ("same@example.com", None),
                ("own@example.com", Some("calendar-app-password")),
            ] {
                let mut settings = ImapSettings::from_account(&imap_account()).unwrap();
                settings.user = address.into();
                let calendar = NewCalendar {
                    home_set: home.into(),
                    discovered: discovered.clone(),
                    password: own.map(str::to_owned),
                };
                let account = service
                    .add_imap_account(
                        address,
                        address,
                        ProfileId::Fastmail,
                        settings,
                        "mail-app-password".into(),
                        Some(calendar),
                        None,
                    )
                    .await
                    .unwrap();
                let stored = service.engine.read(|store| store.accounts()).await.unwrap();
                let stored = stored.iter().find(|a| a.id == account.id).unwrap();
                let calendar = stored.calendar.as_ref().expect("the calendar is saved");
                assert_eq!(
                    calendar.backend,
                    CalendarBackend::CalDav {
                        home_set: home.into()
                    }
                );
                assert_eq!(calendar.discovered, discovered);
                let expected = if own.is_some() {
                    CredentialRef::CalendarPassword
                } else {
                    CredentialRef::SameAsMail
                };
                assert_eq!(calendar.credential, expected, "{address}");
                let kept = secrets
                    .load(account.id, SecretKind::CalendarPassword)
                    .await
                    .unwrap();
                assert_eq!(kept.as_deref(), own, "{address}");
                assert_eq!(
                    secrets
                        .load(account.id, SecretKind::Password)
                        .await
                        .unwrap()
                        .as_deref(),
                    Some("mail-app-password")
                );
                if own.is_some() {
                    service.remove_account(account.id).await.unwrap();
                    assert_eq!(
                        secrets
                            .load(account.id, SecretKind::CalendarPassword)
                            .await
                            .unwrap(),
                        None
                    );
                }
            }
            service.engine.shutdown().await;
        });
    }

    /// The Account is saved with its password in the keyring only; when the keyring refuses
    /// the password, no Account is left behind. Without its last Account, the app needs setup.
    #[test]
    fn adding_an_account_needs_the_keyring() {
        let dir = std::env::temp_dir().join(format!("hyperbox-add-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let settings = ImapSettings::from_account(&imap_account()).unwrap();

        let refused = real_service(&dir, Arc::new(Refusing));
        assert!(refused.needs_setup());
        let result = refused.runtime.block_on(refused.add_imap_account(
            "me@example.com",
            "example.com",
            ProfileId::Generic,
            settings.clone(),
            "app-password".into(),
            None,
            None,
        ));
        assert!(matches!(result, Err(Error::Storage(_))));
        assert!(refused.needs_setup());
        let stored = refused
            .runtime
            .block_on(refused.engine.read(|store| store.accounts()))
            .unwrap();
        assert!(stored.is_empty(), "no account without a password");
        refused.runtime.block_on(refused.engine.shutdown());

        let secrets = Arc::new(MemorySecrets::new());
        let service = real_service(&dir, secrets.clone());
        let account = service
            .runtime
            .block_on(service.add_imap_account(
                " me@example.com ",
                "example.com",
                ProfileId::Fastmail,
                settings,
                "app-password".into(),
                None,
                None,
            ))
            .unwrap();
        assert_eq!(
            (account.address.as_str(), account.tone),
            ("me@example.com", 1)
        );
        // The store keeps the profile (Settings shows "· Fastmail").
        let stored = service
            .runtime
            .block_on(service.engine.read(|store| store.accounts()))
            .unwrap();
        assert_eq!(stored[0].profile, ProfileId::Fastmail);
        assert!(!service.needs_setup());
        assert!(service.account_with_address("ME@example.com").is_some());
        let password = service
            .runtime
            .block_on(secrets.load(account.id, SecretKind::Password))
            .unwrap();
        assert_eq!(password.as_deref(), Some("app-password"));

        // Removing the last Account needs first-run setup again (`AccountSetup.refresh`).
        service
            .runtime
            .block_on(service.remove_account(account.id))
            .unwrap();
        assert!(service.needs_setup());
        service.runtime.block_on(service.engine.shutdown());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
