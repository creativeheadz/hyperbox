//! The calendar of a saved IMAP Account turned on later, on FakeCalDav: the mail password, a
//! refused mail password and then a calendar password, offline, no calendar, and a stop at any
//! point (the calendar is fully on or fully off).
use super::*;
use crate::service::sign_in;
use hyperbox_auth::{MemorySecrets, Secrets};
use hyperbox_backends::Backends;
use hyperbox_conformance::caldav::{DavState, FakeCalDav, PASSWORD};
use hyperbox_core::contract::BoxFuture;
use hyperbox_core::contract::model::{Endpoint, ProfileId, Security};
use hyperbox_core::contract::store::Store;
use hyperbox_store::SqliteStore;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const USER: &str = "lina@fastmail.com";
const HOME: &str = "https://caldav.fastmail.com/dav/calendars/user/lina@fastmail.com/";
const MAIL_ONLY: &str = "mail-only-password";

/// Runs a fixture step (the fake servers run on their own threads).
fn block_on<F: std::future::Future>(work: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(work)
}

fn imap(address: &str, host: &str, profile: ProfileId) -> Account {
    let mut account = hyperbox_conformance::engine::imap_account();
    account.address = address.into();
    account.profile = profile;
    account.mail.backend = MailBackend::Imap(Endpoint {
        host: host.into(),
        port: 993,
        security: Security::Tls,
        user: address.into(),
    });
    account
}

fn fastmail() -> Account {
    imap(USER, "imap.fastmail.com", ProfileId::Fastmail)
}

/// The saved Account in `dir` (the store's id) with this mail password in `secrets`.
fn save(dir: &Path, account: &Account, secrets: &MemorySecrets, mail: &str) -> AccountId {
    let id = SqliteStore::open(dir.join("mail.sqlite"))
        .unwrap()
        .add_account(account)
        .unwrap();
    block_on(secrets.store(id, SecretKind::Password, mail)).unwrap();
    id
}

/// The service on the store in `dir`, with no loop (nothing reaches a real server) and its
/// CalDAV on `net`. A new one on the same `dir` is a restart.
fn open(dir: &Path, secrets: Arc<dyn Secrets>, net: Arc<FakeCalDav>) -> Service {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let parts = runtime
        .block_on(Service::open_real_with(
            dir,
            Arc::clone(&secrets),
            None,
            None,
            false,
        ))
        .unwrap();
    Service {
        runtime,
        engine: parts.engine,
        reads: parts.reads,
        accounts: tokio::sync::watch::Sender::new(parts.accounts),
        account_changes: Default::default(),
        secrets: Some(Arc::clone(&secrets)),
        keyring: None,
        sign_in: sign_in::BrowserSignIn::system(),
        backends: Backends::new(Some(secrets), None).with_caldav_net(net),
        calendar_epoch: Default::default(),
        now: None,
    }
}

/// The calendar in the store: what a restart sees.
fn stored_calendar(service: &Service, id: AccountId) -> Option<ServiceConfig<CalendarBackend>> {
    service
        .runtime
        .block_on(service.engine.read(|store| store.accounts()))
        .unwrap()
        .into_iter()
        .find(|a| a.id == id)
        .unwrap()
        .calendar
}

/// The calendar in the service's list and in the store: both, the same, or neither.
fn saved_calendar(service: &Service, id: AccountId) -> Option<ServiceConfig<CalendarBackend>> {
    let stored = stored_calendar(service, id);
    assert_eq!(
        service.account(id).unwrap().calendar,
        stored,
        "the list and the store disagree"
    );
    stored
}

/// The error text names no password and no address.
fn clean(error: &Error) {
    let text = error.to_string();
    for secret in [PASSWORD, MAIL_ONLY, "lina@", "north.example"] {
        assert!(!text.contains(secret), "{text}");
    }
}

/// The mail password opens the calendar: the home and the quirks are saved with `SameAsMail`,
/// no calendar password is kept, and after a restart the calendar opens with it.
#[test]
fn the_mail_password_turns_the_calendar_on() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::new());
    let id = save(dir.path(), &fastmail(), &secrets, PASSWORD);
    let fake = Arc::new(block_on(FakeCalDav::fastmail(USER)));
    let service = open(dir.path(), secrets.clone(), fake.clone());
    assert!(can_connect(&service.account(id).unwrap()));
    service
        .runtime
        .block_on(service.connect_caldav_calendar(id, None))
        .unwrap();
    let calendar = saved_calendar(&service, id).expect("the calendar is on");
    assert_eq!(
        calendar.backend,
        CalendarBackend::CalDav {
            home_set: HOME.into()
        }
    );
    assert_eq!(calendar.credential, CredentialRef::SameAsMail);
    assert_eq!(
        calendar.discovered["quirks"]["multiget_omits_missing"],
        true
    );
    assert!(!can_connect(&service.account(id).unwrap()));
    let kept = block_on(secrets.load(id, SecretKind::CalendarPassword));
    assert_eq!(kept.unwrap(), None);
    drop(service);

    let restarted = open(dir.path(), secrets, fake);
    let account = restarted.account(id).unwrap();
    assert_eq!(account.calendar, Some(calendar));
    let source = restarted
        .backends
        .calendar(&account)
        .expect("a calendar source");
    let names: Vec<String> = restarted
        .runtime
        .block_on(source.calendars())
        .unwrap()
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert!(names.iter().any(|n| n == "Holidays"), "{names:?}");
}

/// A mail password made for mail only: `Auth`, nothing saved. A wrong calendar password: the
/// same. The right one turns the calendar on with `CalendarPassword`, kept in the keyring.
#[test]
fn a_refused_mail_password_asks_for_a_calendar_password() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::new());
    let id = save(dir.path(), &fastmail(), &secrets, MAIL_ONLY);
    let fake = Arc::new(block_on(FakeCalDav::fastmail(USER)));
    let service = open(dir.path(), secrets.clone(), fake);
    for password in [None, Some("not-the-app-password")] {
        let refused = service
            .runtime
            .block_on(service.connect_caldav_calendar(id, password.map(str::to_owned)))
            .unwrap_err();
        assert!(matches!(refused, Error::Auth(_)), "{refused:?}");
        clean(&refused);
        assert_eq!(saved_calendar(&service, id), None);
        let kept = block_on(secrets.load(id, SecretKind::CalendarPassword));
        assert_eq!(kept.unwrap(), None);
    }
    service
        .runtime
        .block_on(service.connect_caldav_calendar(id, Some(PASSWORD.into())))
        .unwrap();
    let calendar = saved_calendar(&service, id).expect("the calendar is on");
    assert_eq!(calendar.credential, CredentialRef::CalendarPassword);
    let kept = block_on(secrets.load(id, SecretKind::CalendarPassword));
    assert_eq!(kept.unwrap().as_deref(), Some(PASSWORD));
    let mail = block_on(secrets.load(id, SecretKind::Password));
    assert_eq!(
        mail.unwrap().as_deref(),
        Some(MAIL_ONLY),
        "the mail password stays"
    );
}

/// No network: `Offline`, nothing saved; the same call works when the network is back.
#[test]
fn offline_leaves_the_calendar_off() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::new());
    let id = save(dir.path(), &fastmail(), &secrets, PASSWORD);
    let service = open(dir.path(), secrets, Arc::new(FakeCalDav::new()));
    let offline = service
        .runtime
        .block_on(service.connect_caldav_calendar(id, None))
        .unwrap_err();
    assert!(matches!(offline, Error::Offline(_)), "{offline:?}");
    clean(&offline);
    assert_eq!(saved_calendar(&service, id), None);
}

/// A provider Hyperbox does not know, whose domain answers but has no CalDAV: `NotFound`.
/// A known provider without CalDAV (Proton) cannot connect at all.
#[test]
fn an_account_without_a_calendar_is_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::new());
    let address = "lina@north.example";
    let account = imap(address, "imap.north.example", ProfileId::Generic);
    let id = save(dir.path(), &account, &secrets, PASSWORD);
    let mut web = FakeCalDav::new();
    block_on(web.host(
        "north.example",
        DavState {
            user: address.into(),
            ..DavState::default()
        },
    ));
    let service = open(dir.path(), secrets, Arc::new(web));
    assert!(can_connect(&service.account(id).unwrap()));
    let none = service
        .runtime
        .block_on(service.connect_caldav_calendar(id, None))
        .unwrap_err();
    assert!(matches!(none, Error::NotFound(_)), "{none:?}");
    clean(&none);
    assert_eq!(saved_calendar(&service, id), None);

    let proton = imap("lina@proton.me", "127.0.0.1", ProfileId::Proton);
    assert!(!can_connect(&proton));
    let gmx = imap("lina@gmx.net", "imap.gmx.net", ProfileId::Generic);
    assert_eq!(
        hyperbox_providers::of_account(&gmx).key,
        hyperbox_providers::GMX_NET.key
    );
    assert!(can_connect(&gmx));
}

/// Secrets that refuse the calendar password, as a locked keyring does.
struct NoCalendarPassword(MemorySecrets);

impl Secrets for NoCalendarPassword {
    fn store<'a>(
        &'a self,
        id: AccountId,
        kind: SecretKind,
        secret: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        if kind == SecretKind::CalendarPassword {
            return Box::pin(async { Err(Error::Storage("the keyring is locked".into())) });
        }
        self.0.store(id, kind, secret)
    }
    fn load(&self, id: AccountId, kind: SecretKind) -> BoxFuture<'_, Result<Option<String>>> {
        self.0.load(id, kind)
    }
    fn delete(&self, id: AccountId, kind: SecretKind) -> BoxFuture<'_, Result<()>> {
        self.0.delete(id, kind)
    }
}

/// A stop at any point of the connection (the app quits, the task is dropped) leaves the
/// calendar fully on (with its password) or fully off after a restart, and the list never shows
/// it on while the store has it off. A keyring that refuses the calendar password leaves it
/// fully off, in the list, the store and after a restart. A later try then works.
#[test]
fn a_stop_in_the_middle_leaves_the_calendar_on_or_off_never_half() {
    let fake = Arc::new(block_on(FakeCalDav::fastmail(USER)));
    let mut cuts = Vec::new();
    for cut in [0, 1, 2, 3, 5, 8, 13, 21, 34, 55] {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemorySecrets::new());
        let id = save(dir.path(), &fastmail(), &secrets, MAIL_ONLY);
        let service = open(dir.path(), secrets.clone(), fake.clone());
        let stopped = service.runtime.block_on(async {
            tokio::time::timeout(
                Duration::from_millis(cut),
                service.connect_caldav_calendar(id, Some(PASSWORD.into())),
            )
            .await
        });
        cuts.push(stopped.is_ok());
        match stopped {
            Ok(result) => {
                result.unwrap();
                assert_eq!(
                    saved_calendar(&service, id).map(|c| c.credential),
                    Some(CredentialRef::CalendarPassword)
                );
            }
            // The engine ends a save it started on its own thread: after a stop in the save the
            // store can have the calendar while the list, set after the save, does not.
            Err(_) => {
                let listed = service.account(id).unwrap().calendar;
                assert!(
                    listed.is_none() || listed == stored_calendar(&service, id),
                    "a stop at {cut} ms listed a calendar the store does not have"
                );
            }
        }
        drop(service);
        let restarted = open(dir.path(), secrets.clone(), fake.clone());
        let after = saved_calendar(&restarted, id);
        if let Some(calendar) = &after {
            assert_eq!(calendar.credential, CredentialRef::CalendarPassword);
            let kept = block_on(secrets.load(id, SecretKind::CalendarPassword));
            assert_eq!(
                kept.unwrap().as_deref(),
                Some(PASSWORD),
                "on without its password"
            );
        }
        restarted
            .runtime
            .block_on(restarted.connect_caldav_calendar(id, Some(PASSWORD.into())))
            .unwrap();
        assert!(saved_calendar(&restarted, id).is_some());
    }
    // The cuts stopped some connections and let others end.
    assert!(cuts.contains(&false) && cuts.contains(&true), "{cuts:?}");

    let dir = tempfile::tempdir().unwrap();
    let inner = MemorySecrets::new();
    let id = save(dir.path(), &fastmail(), &inner, MAIL_ONLY);
    let locked: Arc<dyn Secrets> = Arc::new(NoCalendarPassword(inner));
    let service = open(dir.path(), locked.clone(), fake.clone());
    let refused = service
        .runtime
        .block_on(service.connect_caldav_calendar(id, Some(PASSWORD.into())))
        .unwrap_err();
    assert!(matches!(refused, Error::Storage(_)), "{refused:?}");
    assert_eq!(saved_calendar(&service, id), None);
    drop(service);
    assert_eq!(saved_calendar(&open(dir.path(), locked, fake), id), None);
}

/// Builds a fake Radicale server with a non-email login (`admin`), 301 from `/.well-known/caldav`
/// to `/`, and two event collections under `/admin/<uuid>/`.
async fn fake_radicale(user: &str) -> FakeCalDav {
    use hyperbox_conformance::caldav::Collection;
    let mut fake = FakeCalDav::new();
    fake.host(
        "chronos.example.com",
        DavState {
            user: user.into(),
            contexts: vec!["/".into()],
            redirects: [("/.well-known/caldav/".into(), "/".into())].into(),
            principal: Some(format!("/{user}/")),
            home_href: Some(format!("/{user}/")),
            home: Some(format!("/{user}/")),
            collections: [
                (
                    "11111111-1111-1111-1111-111111111111/".into(),
                    Collection::events("Personal"),
                ),
                (
                    "22222222-2222-2222-2222-222222222222/".into(),
                    Collection::events("Family"),
                ),
            ]
            .into(),
            ..DavState::default()
        },
    )
    .await;
    fake
}

#[test]
fn standalone_radicale_account_adds_restarts_rejects_duplicate_and_removes() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::new());
    let fake = Arc::new(block_on(fake_radicale("admin")));
    let service = open(dir.path(), secrets.clone(), fake.clone());

    let (account, calendars) = service
        .runtime
        .block_on(service.add_caldav_account(
            "Radicale",
            "https://chronos.example.com/.well-known/caldav",
            "admin",
            PASSWORD.into(),
        ))
        .unwrap();
    assert!(!account.has_mail());
    assert_eq!(account.name, "Radicale");
    assert_eq!(calendars.len(), 2);
    assert_eq!(
        caldav_info(&account),
        Some((
            "https://chronos.example.com/admin/".into(),
            "chronos.example.com".into(),
            "admin".into(),
        ))
    );
    assert_eq!(
        block_on(secrets.load(account.id, SecretKind::CalendarPassword))
            .unwrap()
            .as_deref(),
        Some(PASSWORD)
    );
    // Adding the same home twice is refused as Duplicate.
    let dup = service
        .runtime
        .block_on(service.add_caldav_account(
            "Radicale copy",
            "https://chronos.example.com/",
            "admin",
            PASSWORD.into(),
        ))
        .unwrap_err();
    assert_eq!(dup, CaldavProblem::Duplicate);
    // The standalone account does not satisfy `needs_setup` for mail.
    assert!(service.needs_setup());
    assert!(service.account_with_address(&account.address).is_none());

    drop(service);
    let restarted = open(dir.path(), secrets.clone(), fake);
    let stored = restarted.account(account.id).expect("persisted");
    assert!(!stored.has_mail());
    assert_eq!(caldav_user(&stored), "admin");

    restarted
        .runtime
        .block_on(restarted.remove_account(account.id))
        .unwrap();
    assert!(restarted.account(account.id).is_none());
    assert_eq!(
        block_on(secrets.load(account.id, SecretKind::CalendarPassword)).unwrap(),
        None
    );
}

#[test]
fn custom_caldav_attaches_edits_and_disconnects_on_imap_account() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::new());
    let mail = imap("me@example.com", "imap.example.com", ProfileId::Generic);
    let id = save(dir.path(), &mail, &secrets, "mail-pass");
    let fake = Arc::new(block_on(fake_radicale("admin")));
    let service = open(dir.path(), secrets.clone(), fake);

    let (attached, cals) = service
        .runtime
        .block_on(service.connect_custom_caldav(
            id,
            "https://chronos.example.com/",
            "admin",
            PASSWORD.into(),
        ))
        .unwrap();
    assert_eq!(cals.len(), 2);
    assert_eq!(caldav_user(&attached), "admin");
    assert_eq!(
        block_on(secrets.load(id, SecretKind::CalendarPassword))
            .unwrap()
            .as_deref(),
        Some(PASSWORD)
    );
    assert_eq!(
        block_on(secrets.load(id, SecretKind::Password))
            .unwrap()
            .as_deref(),
        Some("mail-pass")
    );

    service
        .runtime
        .block_on(service.disconnect_caldav_calendar(id))
        .unwrap();
    assert_eq!(saved_calendar(&service, id), None);
    assert_eq!(
        block_on(secrets.load(id, SecretKind::CalendarPassword)).unwrap(),
        None
    );
    assert_eq!(
        block_on(secrets.load(id, SecretKind::Password))
            .unwrap()
            .as_deref(),
        Some("mail-pass")
    );
}

#[test]
fn multiple_individual_radicale_collection_urls_add_separately_without_colliding() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::new());
    let fake = Arc::new(block_on(fake_radicale("admin")));
    let service = open(dir.path(), secrets, fake);

    let url1 = "https://chronos.example.com/admin/11111111-1111-1111-1111-111111111111/";
    let url2 = "https://chronos.example.com/admin/22222222-2222-2222-2222-222222222222/";

    let (first, cals1) = service
        .runtime
        .block_on(service.add_caldav_account("", url1, "admin", PASSWORD.into()))
        .unwrap();
    assert_eq!(first.name, "Personal");
    assert_eq!(cals1.len(), 1);
    assert_eq!(
        first.calendar.as_ref().unwrap().discovered["quirks"]["single_collection"],
        true
    );

    let (second, cals2) = service
        .runtime
        .block_on(service.add_caldav_account("", url2, "admin", PASSWORD.into()))
        .unwrap();
    assert_ne!(first.id, second.id);
    assert_eq!(second.name, "Family");
    assert_eq!(cals2.len(), 1);

    let dup = service
        .runtime
        .block_on(service.add_caldav_account("", url1, "admin", PASSWORD.into()))
        .unwrap_err();
    assert_eq!(dup, CaldavProblem::Duplicate);
}
