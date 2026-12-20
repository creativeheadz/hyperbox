//! `Migrate` (QML singleton): finds the accounts of other mail apps on this computer, so the
//! person can add them to Hyperbox (docs/adr/0027). It reads only the account settings of the
//! other apps (`hyperbox-migrate`), never a password or a message. The person signs in again in
//! Hyperbox, and the mail comes from the server.
//!
//! JSON to QML, the answer of `scan()` in `scanned(json)`:
//! `[{app, name, install, place, profile_name, accounts: [{address, name, label, kind, sign_in,
//! needs_check, check, added, found}]}]`, one entry per app profile that has an account.
//! - `app` is the client's id (`hyperbox_migrate::App`, "thunderbird"); `name` is the app's own
//!   name ("Claws Mail"); `install` is `flatpak`, `snap`, or empty for the app installed with the
//!   system; `place` is the profile's folder, from `~` when it is in the home folder
//!   ("~/.var/app/org.mozilla.thunderbird/.thunderbird/x.default"); `profile_name` is the
//!   profile's name when the app has several ("default-release"), else empty.
//! - `address`, `name` (the person's name, or empty) and `label` (the other app's name for the
//!   account, "Work") are the other app's values.
//! - `kind` is `imap`, `google` (Hyperbox signs in with Google), `microsoft` (with Microsoft) or
//!   `pop` (Hyperbox does not read POP: the account cannot be added).
//! - `sign_in` is how the other app signs in: `password`, `oauth` or `other`.
//! - `needs_check`: a server has no encryption or a missing value; the person checks the server
//!   settings before the sign-in. `check` says why: `security`, `missing`, or empty.
//! - `added`: the address is already an account of Hyperbox, or an address of one (any case).
//! - `found`: what `AccountSetup.found` gives for a typed address, so `AddAccount.fill()` takes
//!   it unchanged: the same profile, help pages and calendar, with the other app's servers as
//!   `settings` and `verified` true for them. `from` is `profile` when Hyperbox knows the
//!   address's domain, else `app`. `null` for a POP account.
//!
//! The scan runs on a thread of its own, never on the GUI thread. A scan that takes longer than
//! [`SCAN_LIMIT`] (a home on a slow or hung network disk) answers `[]`: the first-run page then
//! shows no card, as with no other app. In the demo the answer is `[]` (except for a fake home,
//! below).
//!
//! Debug builds only: `HYPERBOX_IMPORT_HOME` is a fake home folder that the scan reads in place
//! of the person's (the fixtures of `hyperbox-migrate`), for tests and captures, in the demo too.
//! `HYPERBOX_IMPORT_PLATFORM` (`linux` or `macos`) reads it with that system's folders.
//! A relative path is in the source tree.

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
        type Migrate = super::MigrateRust;

        /// Looks for the accounts of other mail apps (their config files only). Answers with
        /// `scanned`; a new scan drops the answer of an older one.
        #[qinvokable]
        fn scan(self: Pin<&mut Migrate>);

        #[qsignal]
        fn scanned(self: Pin<&mut Migrate>, json: QString);

        /// The account `address` came in from another app: it takes the other app's `label`
        /// as its name and `name` as the sender name, where Hyperbox has none of its own, and
        /// its address when another account has that name (`accounts::kept_names`). Returns
        /// the name the account takes, or empty when it keeps its own or is not saved: the
        /// store changes on a thread, and the page names the account at once.
        #[qinvokable]
        #[cxx_name = "keepNames"]
        fn keep_names(
            self: Pin<&mut Migrate>,
            address: &QString,
            label: &QString,
            name: &QString,
        ) -> QString;
    }

    impl cxx_qt::Threading for Migrate {}
}

mod accounts;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use hyperbox_core::contract::model::AccountId;
use hyperbox_migrate::Roots;

use crate::service::{service, started};

#[derive(Default)]
pub struct MigrateRust {
    /// Counts the scans: the answer of an older one is dropped.
    scans: u64,
    /// The names `keep_names` gave in this import, which the store may not have yet: the
    /// next account of the queue must not take one of them.
    named: HashMap<AccountId, String>,
}

impl qobject::Migrate {
    fn scan(mut self: Pin<&mut Self>) {
        let scan = self.scans + 1;
        self.as_mut().rust_mut().scans = scan;
        // A scan starts a new import: the names given before are in the store, or were
        // changed since in Settings.
        self.as_mut().rust_mut().named.clear();
        let qt = self.qt_thread();
        // The first use of the service waits for the store: never on the GUI thread.
        std::thread::spawn(move || {
            let s = service();
            let (found, home) = match roots() {
                Some((roots, fake)) if fake || !s.is_demo() => {
                    let home = roots.home.clone();
                    (scan_within(roots, SCAN_LIMIT), Some(home))
                }
                _ => (Vec::new(), None),
            };
            let mail_accounts: Vec<_> = s.accounts().into_iter().filter(|a| a.has_mail()).collect();
            let json = accounts::apps_json(&found, home.as_deref(), &mail_accounts);
            let _ = qt.queue(move |migrate| {
                if migrate.scans == scan {
                    migrate.scanned(QString::from(json.to_string().as_str()));
                }
            });
        });
    }
}

impl qobject::Migrate {
    fn keep_names(
        mut self: Pin<&mut Self>,
        address: &QString,
        label: &QString,
        name: &QString,
    ) -> QString {
        // The account was just saved, so the service runs: its accounts are in memory.
        let Some(s) = started() else {
            return QString::default();
        };
        let address = address.to_string();
        let accounts: Vec<_> = s.accounts().into_iter().filter(|a| a.has_mail()).collect();
        let Some(account) = accounts
            .iter()
            .find(|a| a.address.trim().eq_ignore_ascii_case(address.trim()))
        else {
            return QString::default();
        };
        // The other accounts' names: the one just given, which the store may not have yet,
        // else the saved one.
        let named = &self.rust().named;
        let taken: Vec<String> = accounts
            .iter()
            .filter(|a| a.id != account.id)
            .map(|a| named.get(&a.id).unwrap_or(&a.name).clone())
            .collect();
        let (label, sender) =
            accounts::kept_names(account, &taken, &label.to_string(), &name.to_string());
        let (id, tone) = (account.id, account.tone);
        let kept = label.clone().unwrap_or_default();
        if let Some(label) = &label {
            self.as_mut().rust_mut().named.insert(id, label.clone());
        }
        s.spawn(async move {
            if let Some(label) = label
                && let Err(e) = s.update_account(id, &label, tone).await
            {
                log::warn!("the account name from the other app was not saved: {e}");
            }
            if let Some(sender) = sender
                && let Err(e) = s.set_sender_name(id, &sender).await
            {
                log::warn!("the sender name from the other app was not saved: {e}");
            }
        });
        QString::from(kept.as_str())
    }
}

/// The longest a scan may take. A scan reads a few small files and ends in milliseconds; a
/// home on a network disk that does not answer must not hold the card back for good.
const SCAN_LIMIT: Duration = Duration::from_secs(3);

/// A scan thread runs. A scan that did not end (a home on a disk that does not answer) can
/// stay blocked for good: each visit to the first-run page must not add another blocked thread.
static SCANNING: AtomicBool = AtomicBool::new(false);

/// Ends the running scan when it goes: after the scan, in the unwind of a panic, or with a
/// thread that did not start. A scan that never ends keeps it.
struct ScanEnds;

impl Drop for ScanEnds {
    fn drop(&mut self) {
        SCANNING.store(false, Ordering::Release);
    }
}

/// The scan, or nothing when it takes longer than `limit`. A scan that runs (two pages ask at
/// once) is waited for, in the same limit.
fn scan_within(roots: Roots, limit: Duration) -> Vec<hyperbox_migrate::FoundApp> {
    let deadline = Instant::now() + limit;
    while SCANNING.swap(true, Ordering::AcqRel) {
        if Instant::now() >= deadline {
            log::warn!("the last scan for other mail apps has not ended");
            return Vec::new();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let ends = ScanEnds;
    let scan = move || {
        let _ends = ends;
        hyperbox_migrate::scan(&roots)
    };
    let Some(found) = within(deadline.saturating_duration_since(Instant::now()), scan) else {
        log::warn!("the scan for other mail apps took longer than {limit:?}");
        return Vec::new();
    };
    for app in &found {
        for problem in &app.problems {
            log::info!("{}: {problem:?}", app.app.name);
        }
    }
    found
}

/// `work` on a thread of its own, or `None` when it takes longer than `limit`. Late work goes
/// on until it ends (it may never end); its answer is dropped.
fn within<T: Send + 'static>(
    limit: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (send, answer) = mpsc::channel();
    std::thread::Builder::new()
        .name("migrate-scan".into())
        .spawn(move || {
            let _ = send.send(work());
        })
        .ok()?;
    answer.recv_timeout(limit).ok()
}

/// The roots a scan reads, and whether they are a fake home: this user's, or
/// `HYPERBOX_IMPORT_HOME` in a debug build.
fn roots() -> Option<(Roots, bool)> {
    let platform = crate::platform::current().mail_apps_platform()?;
    let fake = cfg!(debug_assertions)
        .then(|| std::env::var_os("HYPERBOX_IMPORT_HOME"))
        .flatten()
        .filter(|home| !home.is_empty());
    match fake {
        // A relative home is in the source tree, as the tests name it: the QML tests run from
        // the workspace (`hb.py qmltest`) or from this crate (`cargo test`).
        Some(home) => Some((
            Roots::under(
                &source_tree().join(home),
                fake_platform().unwrap_or(platform),
            ),
            true,
        )),
        None => Roots::from_env(platform).map(|roots| (roots, false)),
    }
}

/// The system whose folders a fake home has (`HYPERBOX_IMPORT_PLATFORM`: `linux` or `macos`), so
/// a test reads its fixture home the same way on every system.
fn fake_platform() -> Option<hyperbox_migrate::Platform> {
    match std::env::var("HYPERBOX_IMPORT_PLATFORM").ok()?.as_str() {
        "linux" => Some(hyperbox_migrate::Platform::Linux),
        "macos" => Some(hyperbox_migrate::Platform::MacOs),
        _ => None,
    }
}

/// The workspace this debug build was made from.
fn source_tree() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
