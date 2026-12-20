//! Each Account record of docs/adr/0016 D2 builds the right parts, and a missing secret is
//! `Error::Auth`. Nothing here connects: the parts are checked as planned, and the secrets are
//! read before any request.

use hyperbox_auth::{Endpoints, GoogleClient, MICROSOFT, MemorySecrets, OAuth, OAuthClient};
use hyperbox_core::contract::model::{Endpoint, MailSemantics, Security, ServiceConfig, Smtp};
use hyperbox_imap::Server;
use url::Url;

use super::*;

const ADDRESS: &str = "person@example.com";

fn endpoint(host: &str, port: u16, security: Security) -> Endpoint {
    Endpoint {
        host: host.into(),
        port,
        security,
        user: ADDRESS.into(),
    }
}

fn account(
    profile: ProfileId,
    mail: MailBackend,
    submit: SubmitBackend,
    credential: CredentialRef,
) -> Account {
    Account {
        id: AccountId(7),
        address: ADDRESS.into(),
        name: "Personal".into(),
        tone: 1,
        profile,
        identities: Vec::new(),
        mail: ServiceConfig::new(mail, credential.clone()),
        submit: ServiceConfig::new(submit, credential),
        calendar: None,
        semantics: MailSemantics::folders(),
        settings: serde_json::json!({ "sync_days": 30 }),
    }
}

fn google_oauth() -> CredentialRef {
    CredentialRef::OAuth {
        grant: GrantId::Mail,
    }
}

fn gmail_rest() -> Account {
    account(
        ProfileId::Google,
        MailBackend::GmailRest,
        SubmitBackend::GmailRest,
        google_oauth(),
    )
}

/// IMAP and SMTP on `host`, with a password.
fn imap(profile: ProfileId, imap_host: &str, smtp_host: &str, saves_sent: bool) -> Account {
    account(
        profile,
        MailBackend::Imap(endpoint(imap_host, 993, Security::Tls)),
        SubmitBackend::Smtp(Smtp {
            endpoint: endpoint(smtp_host, 587, Security::StartTls),
            saves_sent,
        }),
        CredentialRef::Password,
    )
}

fn google_imap() -> Account {
    // A record whose servers are not Google's: the bearer token still goes only to Google.
    Account {
        mail: ServiceConfig::new(
            MailBackend::Imap(endpoint("imap.example.com", 993, Security::Tls)),
            google_oauth(),
        ),
        submit: ServiceConfig::new(
            SubmitBackend::Smtp(Smtp {
                endpoint: endpoint("smtp.example.com", 587, Security::StartTls),
                saves_sent: true,
            }),
            google_oauth(),
        ),
        ..imap(ProfileId::Google, "", "", true)
    }
}

/// The servers of a password Account, as `ImapSettings`.
fn servers(imap_host: &str, smtp_host: &str, sent_copy: bool) -> ImapSettings {
    ImapSettings {
        imap: Server {
            host: imap_host.into(),
            port: 993,
            security: hyperbox_imap::Security::Tls,
        },
        smtp: Server {
            host: smtp_host.into(),
            port: 587,
            security: hyperbox_imap::Security::StartTls,
        },
        user: ADDRESS.into(),
        sent_copy,
    }
}

fn password_plan(settings: ImapSettings) -> Plan {
    Plan {
        mail: Mail::ImapSmtp {
            settings,
            sign_in: SignIn::Password,
            gmail: false,
            window: SyncWindow::Days(30),
        },
        calendar: None,
    }
}

/// Google on fake endpoints that no test reaches: every secret is read before a request.
fn fake_google() -> Google {
    let client = GoogleClient::new("fake-id.apps.example.com", Some("fake-secret".into())).unwrap();
    let endpoints = Endpoints {
        authorize: Url::parse("https://accounts.example.com/o/oauth2/auth").unwrap(),
        token: Url::parse("https://accounts.example.com/token").unwrap(),
        userinfo: Url::parse("https://accounts.example.com/userinfo").unwrap(),
        revoke: None,
    };
    Google {
        oauth: OAuth::new(client, endpoints).unwrap(),
        api: "https://gmail.example.com".into(),
    }
}

/// Microsoft on fake endpoints that no test reaches, with a fake client id.
fn fake_microsoft() -> Microsoft {
    let client = OAuthClient::new(&MICROSOFT, "fake-microsoft-client", None).unwrap();
    let endpoints = Endpoints {
        authorize: Url::parse("https://login.example.com/authorize").unwrap(),
        token: Url::parse("https://login.example.com/token").unwrap(),
        userinfo: Url::parse("https://login.example.com/userinfo").unwrap(),
        revoke: None,
    };
    Microsoft {
        oauth: OAuth::new(client, endpoints).unwrap(),
    }
}

fn backends(secrets: MemorySecrets) -> Backends {
    Backends::new(Some(Arc::new(secrets)), Some(fake_google())).with_microsoft(fake_microsoft())
}

/// A Microsoft Account over IMAP and SMTP whose record names `imap_host` and `smtp_host`.
fn microsoft_imap(address: &str, imap_host: &str, smtp_host: &str) -> Account {
    let mut account = imap(ProfileId::Microsoft, imap_host, smtp_host, true);
    account.address = address.into();
    account.mail.credential = google_oauth();
    account.submit.credential = google_oauth();
    account
}

fn invalid(account: &Account) -> bool {
    matches!(Plan::of(account), Err(Error::Invalid(_)))
}

#[test]
fn gmail_on_the_rest_api_reads_and_sends_with_it() {
    assert_eq!(
        Plan::of(&gmail_rest()).unwrap(),
        Plan {
            mail: Mail::GmailRest {
                window: SyncWindow::Days(30)
            },
            calendar: None,
        }
    );
}

#[test]
fn google_over_imap_uses_only_googles_servers_and_the_records_sent_copy_rule() {
    let mut want = hyperbox_imap::setup::gmail_settings(ADDRESS);
    want.sent_copy = false;
    let plan = Plan {
        mail: Mail::ImapSmtp {
            settings: want.clone(),
            sign_in: SignIn::Google,
            gmail: true,
            window: SyncWindow::Days(30),
        },
        calendar: None,
    };
    assert_eq!(Plan::of(&google_imap()).unwrap(), plan);
    assert_ne!(want.imap.host, "imap.example.com");
    // An old Google record whose server does not keep the Sent copy: the app appends it.
    let mut old = google_imap();
    if let SubmitBackend::Smtp(smtp) = &mut old.submit.backend {
        smtp.saves_sent = false;
    }
    let Mail::ImapSmtp { settings, .. } = Plan::of(&old).unwrap().mail else {
        panic!("Google over IMAP")
    };
    assert!(settings.sent_copy);
}

#[test]
fn plain_imap_appends_the_sent_copy_only_when_the_server_keeps_none() {
    for saves_sent in [true, false] {
        let account = imap(
            ProfileId::Generic,
            "imap.example.com",
            "smtp.example.com",
            saves_sent,
        );
        assert_eq!(
            Plan::of(&account).unwrap(),
            password_plan(servers("imap.example.com", "smtp.example.com", !saves_sent))
        );
    }
}

#[test]
fn password_profiles_use_the_servers_in_the_record() {
    for (profile, imap_host, smtp_host) in [
        (
            ProfileId::Fastmail,
            "imap.fastmail.com",
            "smtp.fastmail.com",
        ),
        (ProfileId::Icloud, "imap.mail.me.com", "smtp.mail.me.com"),
        (
            ProfileId::Yahoo,
            "imap.mail.yahoo.com",
            "smtp.mail.yahoo.com",
        ),
        // Gmail with an app password: no Gmail extensions, as before contract v13.
        (ProfileId::Google, "imap.gmail.com", "smtp.gmail.com"),
    ] {
        let account = imap(profile, imap_host, smtp_host, false);
        assert_eq!(
            Plan::of(&account).unwrap(),
            password_plan(servers(imap_host, smtp_host, true)),
            "{profile:?}"
        );
    }
}

#[test]
fn a_connected_google_calendar_is_a_part_and_no_calendar_is_none() {
    let with_calendar = Account {
        calendar: Some(ServiceConfig::google_calendar()),
        ..google_imap()
    };
    assert_eq!(
        Plan::of(&with_calendar).unwrap().calendar,
        Some(Calendar::Google)
    );
    assert_eq!(Plan::of(&google_imap()).unwrap().calendar, None);
    let backends = backends(MemorySecrets::new());
    assert!(backends.build(&with_calendar).unwrap().calendar.is_some());
    assert!(backends.build(&google_imap()).unwrap().calendar.is_none());
    // An app password Account with its Google calendar.
    let app_password = Account {
        calendar: Some(ServiceConfig::google_calendar()),
        ..imap(ProfileId::Google, "imap.gmail.com", "smtp.gmail.com", false)
    };
    assert!(backends.build(&app_password).unwrap().calendar.is_some());
    // The demo has no keyring: no calendar loop, and nothing builds.
    let demo = Backends::new(None, Some(fake_google()));
    assert!(demo.calendar(&with_calendar).is_none());
    assert!(matches!(demo.build(&with_calendar), Err(Error::Invalid(_))));
}

/// Records Hyperbox cannot use stop before any connect, with an error that is never retried.
#[test]
fn a_record_without_servers_or_a_known_sign_in_builds_nothing() {
    let mut no_port = imap(
        ProfileId::Generic,
        "imap.example.com",
        "smtp.example.com",
        false,
    );
    if let MailBackend::Imap(imap) = &mut no_port.mail.backend {
        imap.port = 0;
    }
    assert!(invalid(&no_port));
    // An OAuth grant on a profile with no issuer.
    let mut no_issuer = imap(
        ProfileId::Icloud,
        "imap.mail.me.com",
        "smtp.mail.me.com",
        true,
    );
    no_issuer.mail.credential = google_oauth();
    no_issuer.submit.credential = google_oauth();
    assert!(invalid(&no_issuer));
    let mut calendar_grant = google_imap();
    calendar_grant.mail.credential = CredentialRef::OAuth {
        grant: GrantId::CalendarRead,
    };
    assert!(invalid(&calendar_grant));
    let rest_with_a_password = Account {
        mail: ServiceConfig::new(MailBackend::GmailRest, CredentialRef::Password),
        submit: ServiceConfig::new(SubmitBackend::GmailRest, CredentialRef::Password),
        ..gmail_rest()
    };
    assert!(invalid(&rest_with_a_password));
    let rest_with_smtp = Account {
        submit: google_imap().submit,
        ..gmail_rest()
    };
    assert!(invalid(&rest_with_smtp));
    let mut two_sign_ins = google_imap();
    two_sign_ins.submit.credential = CredentialRef::Password;
    assert!(invalid(&two_sign_ins));
    assert!(matches!(
        backends(MemorySecrets::new()).build(&no_issuer),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn microsoft_over_imap_uses_only_microsofts_servers_and_the_records_sent_copy_rule() {
    let server = |host: &str, port, security| Server {
        host: String::from(host),
        port,
        security,
    };
    let imap = server("outlook.office365.com", 993, hyperbox_imap::Security::Tls);
    // Microsoft 365 on its own domain, and Outlook.com by its domain. The records name other
    // servers (Google's, and a stranger's): the bearer token still goes only to Microsoft.
    for (address, smtp_host, record_imap, record_smtp) in [
        (
            ADDRESS,
            "smtp.office365.com",
            "imap.gmail.com",
            "smtp.gmail.com",
        ),
        (
            "person@outlook.com",
            "smtp-mail.outlook.com",
            "imap.example.com",
            "smtp.example.com",
        ),
    ] {
        let account = microsoft_imap(address, record_imap, record_smtp);
        assert_eq!(
            Plan::of(&account).unwrap(),
            Plan {
                mail: Mail::ImapSmtp {
                    settings: ImapSettings {
                        imap: imap.clone(),
                        smtp: server(smtp_host, 587, hyperbox_imap::Security::StartTls),
                        user: address.into(),
                        sent_copy: false,
                    },
                    sign_in: SignIn::Microsoft,
                    gmail: false,
                    window: SyncWindow::Days(30),
                },
                calendar: None,
            },
            "{address}"
        );
    }
    // A Google record that names Microsoft's servers: the Google token goes only to Google.
    let mut google = google_imap();
    google.mail = microsoft_imap(ADDRESS, "outlook.office365.com", "smtp.office365.com").mail;
    let Mail::ImapSmtp { settings, .. } = Plan::of(&google).unwrap().mail else {
        panic!("Google over IMAP")
    };
    assert_eq!(settings.imap.host, "imap.gmail.com");
    // A record whose server keeps no Sent copy: the app appends it.
    let mut old = microsoft_imap(ADDRESS, "outlook.office365.com", "smtp.office365.com");
    if let SubmitBackend::Smtp(smtp) = &mut old.submit.backend {
        smtp.saves_sent = false;
    }
    let Mail::ImapSmtp { settings, .. } = Plan::of(&old).unwrap().mail else {
        panic!("Microsoft over IMAP")
    };
    assert!(settings.sent_copy);
}

#[tokio::test]
async fn a_missing_microsoft_grant_is_auth_and_names_microsoft() {
    let backends = backends(MemorySecrets::new());
    let account = microsoft_imap(ADDRESS, "outlook.office365.com", "smtp.office365.com");
    backends.build(&account).unwrap();
    let tokens = backends.account_tokens(&account, &backends.secrets.clone().unwrap());
    let error = tokens.access_token().await.unwrap_err();
    assert!(
        matches!(&error, Error::Auth(m) if m.contains("Microsoft")),
        "{error:?}"
    );
    // The Google Account next to it reads Google's grant.
    let tokens = backends.account_tokens(&google_imap(), &backends.secrets.clone().unwrap());
    let error = tokens.access_token().await.unwrap_err();
    assert!(
        matches!(&error, Error::Auth(m) if m.contains("Google")),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_missing_password_is_auth() {
    for kind in [SecretKind::Password, SecretKind::CalendarPassword] {
        let password = KeyringPassword {
            secrets: Arc::new(MemorySecrets::new()),
            account: AccountId(7),
            kind,
        };
        assert!(matches!(password.load().await, Err(Error::Auth(_))));
    }
}

const HOME: &str = "https://caldav.fastmail.com/dav/calendars/user/person@example.com/";

fn caldav(credential: CredentialRef) -> Option<ServiceConfig<CalendarBackend>> {
    Some(ServiceConfig::new(
        CalendarBackend::CalDav {
            home_set: HOME.into(),
        },
        credential,
    ))
}

fn caldav_plan(secret: SecretKind) -> Option<Calendar> {
    caldav_plan_with(CalDavSecret::Keyring(secret))
}

fn caldav_plan_with(secret: CalDavSecret) -> Option<Calendar> {
    Some(Calendar::CalDav {
        home: Url::parse(HOME).unwrap(),
        user: ADDRESS.into(),
        secret,
        // No quirks saved: Fastmail's, by the home's host.
        quirks: Quirks {
            multiget_omits_missing: true,
            ..Quirks::default()
        },
    })
}

/// D2 and D4: the calendar password opens the calendar alone; `SameAsMail` takes the mail
/// password.
#[test]
fn each_calendar_record_builds_its_source() {
    let fastmail = |credential| Account {
        calendar: caldav(credential),
        ..imap(
            ProfileId::Fastmail,
            "imap.fastmail.com",
            "smtp.fastmail.com",
            false,
        )
    };
    let google = Account {
        calendar: Some(ServiceConfig::google_calendar()),
        ..google_imap()
    };
    // Discovery's quirks, as the calendar setup saves them in `discovered`.
    let mut saved = fastmail(CredentialRef::CalendarPassword);
    if let Some(calendar) = saved.calendar.as_mut() {
        calendar.discovered =
            serde_json::json!({"quirks": {"one_get_at_a_time": true, "later": 1}});
    }
    let one_get = Some(Calendar::CalDav {
        home: Url::parse(HOME).unwrap(),
        user: ADDRESS.into(),
        secret: CalDavSecret::Keyring(SecretKind::CalendarPassword),
        quirks: Quirks {
            one_get_at_a_time: true,
            ..Quirks::default()
        },
    });
    for (account, want) in [
        (
            fastmail(CredentialRef::CalendarPassword),
            caldav_plan(SecretKind::CalendarPassword),
        ),
        (saved, one_get),
        (
            fastmail(CredentialRef::SameAsMail),
            caldav_plan(SecretKind::Password),
        ),
        (google, Some(Calendar::Google)),
        (fastmail(CredentialRef::Password), None),
        (
            Account {
                calendar: None,
                ..fastmail(CredentialRef::CalendarPassword)
            },
            None,
        ),
    ] {
        let label = format!("{:?}", account.calendar);
        assert_eq!(Plan::of(&account).unwrap().calendar, want, "{label}");
        let session = backends(MemorySecrets::new()).build(&account).unwrap();
        assert_eq!(session.calendar.is_some(), want.is_some(), "{label}");
    }
}

/// A calendar record Hyperbox cannot use builds no calendar part, and the mail still builds.
#[test]
fn an_unusable_caldav_record_builds_mail_without_a_calendar() {
    let with = |home_set: &str, credential| Account {
        calendar: Some(ServiceConfig::new(
            CalendarBackend::CalDav {
                home_set: home_set.into(),
            },
            credential,
        )),
        ..imap(
            ProfileId::Generic,
            "imap.example.com",
            "smtp.example.com",
            false,
        )
    };
    let google_mail = Account {
        calendar: caldav(CredentialRef::SameAsMail),
        ..google_imap()
    };
    for account in [
        with(
            "http://dav.example.com/cal/",
            CredentialRef::CalendarPassword,
        ),
        with("not a url", CredentialRef::CalendarPassword),
        with(
            "webcal://dav.example.com/cal/",
            CredentialRef::CalendarPassword,
        ),
        with(HOME, google_oauth()),
        // A Google token never goes to a CalDAV server.
        google_mail,
    ] {
        let plan = Plan::of(&account).unwrap();
        assert_eq!(plan.calendar, None, "{:?}", account.calendar);
        let session = backends(MemorySecrets::new()).build(&account).unwrap();
        assert!(session.calendar.is_none());
    }
}

/// The CalDAV part reads its own secret, and stops before any request without it.
#[tokio::test]
async fn a_missing_calendar_password_is_auth_and_leaves_the_mail_password_alone() {
    let secrets = MemorySecrets::new();
    secrets
        .store(AccountId(7), SecretKind::Password, "mail-password")
        .await
        .unwrap();
    let account = Account {
        calendar: caldav(CredentialRef::CalendarPassword),
        ..imap(
            ProfileId::Fastmail,
            "imap.fastmail.com",
            "smtp.fastmail.com",
            false,
        )
    };
    // Hosts the fake does not know refuse the connection: no request leaves the machine.
    let fake = Arc::new(hyperbox_conformance::caldav::FakeCalDav::new());
    let session = backends(secrets)
        .with_caldav_net(fake)
        .build(&account)
        .unwrap();
    let error = session.calendar.unwrap().calendars().await.unwrap_err();
    assert!(matches!(&error, Error::Auth(_)), "{error:?}");
    assert!(!error.to_string().contains("mail-password"));
    assert!(!error.to_string().contains("caldav.fastmail.com"));
}

#[tokio::test]
async fn a_missing_google_grant_is_auth_for_mail_and_calendar() {
    let backends = backends(MemorySecrets::new());
    let rest = backends
        .build(&Account {
            calendar: Some(ServiceConfig::google_calendar()),
            ..gmail_rest()
        })
        .unwrap();
    assert!(matches!(rest.mail.folders().await, Err(Error::Auth(_))));
    let calendar = rest.calendar.unwrap();
    assert!(matches!(calendar.calendars().await, Err(Error::Auth(_))));
    let tokens = backends.account_tokens(&google_imap(), &backends.secrets.clone().unwrap());
    assert!(matches!(tokens.access_token().await, Err(Error::Auth(_))));
}

#[test]
fn a_new_sign_in_reaches_only_a_running_loop() {
    let secrets = MemorySecrets::new();
    let backends = backends(secrets);
    let id = google_imap().id;
    let tokens = || Arc::new(Tokens::new(fake_google().oauth, "refresh".into()));
    assert!(!backends.signed_in(id, tokens()));
    backends.build(&google_imap()).unwrap();
    assert!(backends.signed_in(id, tokens()));
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(backends.forget(id));
    assert!(!backends.signed_in(id, tokens()));
}

/// Microsoft gives a new refresh token on each refresh. A refresh in flight when the Account is
/// removed finishes before the caller deletes the secret, so no live refresh token of a removed
/// Account stays in the keyring.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refresh_in_flight_saves_nothing_after_a_remove() {
    use std::time::Duration;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(500))
                .set_body_json(serde_json::json!({
                    "access_token": "access-new",
                    "expires_in": 3599,
                    "refresh_token": "refresh-rotated",
                    "token_type": "Bearer",
                })),
        )
        .mount(&server)
        .await;
    let client = OAuthClient::new(&MICROSOFT, "fake-microsoft-client", None).unwrap();
    let endpoints = Endpoints {
        authorize: Url::parse("https://login.example.com/authorize").unwrap(),
        token: Url::parse(&format!("{}/token", server.uri())).unwrap(),
        userinfo: Url::parse("https://login.example.com/userinfo").unwrap(),
        revoke: None,
    };
    let secrets: Arc<dyn Secrets> = Arc::new(MemorySecrets::new());
    let backends = Backends::new(Some(Arc::clone(&secrets)), None).with_microsoft(Microsoft {
        oauth: OAuth::new(client, endpoints).unwrap(),
    });
    let account = microsoft_imap(ADDRESS, "outlook.office365.com", "smtp.office365.com");
    let id = account.id;
    secrets
        .store(id, SecretKind::RefreshToken, "refresh-old")
        .await
        .unwrap();

    let tokens = backends.account_tokens(&account, &secrets);
    let refresh = tokio::spawn(async move { tokens.access_token().await });
    while server.received_requests().await.unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Remove, as `Service::remove_account` does it: forget, then delete the secret.
    backends.forget(id).await;
    secrets.delete(id, SecretKind::RefreshToken).await.unwrap();

    assert_eq!(refresh.await.unwrap().unwrap(), "access-new");
    assert_eq!(
        secrets.load(id, SecretKind::RefreshToken).await.unwrap(),
        None
    );
}

/// A Microsoft Account over IMAP and SMTP with its Graph calendar, as the sign-in saves it.
fn microsoft_with_calendar() -> Account {
    Account {
        calendar: Some(ServiceConfig::new(
            CalendarBackend::Graph,
            CredentialRef::SameAsMail,
        )),
        ..microsoft_imap(ADDRESS, "outlook.office365.com", "smtp.office365.com")
    }
}

/// D2: `SameAsMail` on a Microsoft sign-in builds the Graph part; a Microsoft token never goes
/// to Graph for an Account that does not sign in with Microsoft, and mail still builds.
#[test]
fn a_graph_record_builds_the_graph_source() {
    let record = microsoft_with_calendar();
    let json = serde_json::to_value(record.calendar.as_ref().unwrap()).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"backend": "graph", "credential": "same_as_mail", "discovered": null})
    );
    assert_eq!(Plan::of(&record).unwrap().calendar, Some(Calendar::Graph));
    let backends = backends(MemorySecrets::new());
    assert!(backends.build(&record).unwrap().calendar.is_some());
    assert!(backends.calendar(&record).is_some());

    let graph = |credential| Some(ServiceConfig::new(CalendarBackend::Graph, credential));
    for account in [
        Account {
            calendar: graph(CredentialRef::OAuth {
                grant: GrantId::CalendarRead,
            }),
            ..microsoft_with_calendar()
        },
        Account {
            calendar: graph(CredentialRef::Password),
            ..microsoft_with_calendar()
        },
        Account {
            calendar: graph(CredentialRef::SameAsMail),
            ..google_imap()
        },
        Account {
            calendar: graph(CredentialRef::SameAsMail),
            ..imap(
                ProfileId::Microsoft,
                "outlook.office365.com",
                "smtp.office365.com",
                true,
            )
        },
    ] {
        let label = format!("{:?} {:?}", account.profile, account.calendar);
        assert_eq!(Plan::of(&account).unwrap().calendar, None, "{label}");
        assert!(
            backends.build(&account).unwrap().calendar.is_none(),
            "{label}"
        );
    }
}

/// Microsoft's token endpoint on a fake server: `graph` answers the Graph token requests,
/// `other` the IMAP and SMTP ones.
async fn microsoft_token_server(
    graph: wiremock::ResponseTemplate,
    other: wiremock::ResponseTemplate,
) -> (wiremock::MockServer, Microsoft) {
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .and(body_string_contains("graph.microsoft.com"))
        .respond_with(graph)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(other)
        .with_priority(2)
        .mount(&server)
        .await;
    let client = OAuthClient::new(&MICROSOFT, "fake-microsoft-client", None).unwrap();
    let endpoints = Endpoints {
        authorize: Url::parse("https://login.example.com/authorize").unwrap(),
        token: Url::parse(&format!("{}/token", server.uri())).unwrap(),
        userinfo: Url::parse("https://login.example.com/userinfo").unwrap(),
        revoke: None,
    };
    let microsoft = Microsoft {
        oauth: OAuth::new(client, endpoints).unwrap(),
    };
    (server, microsoft)
}

async fn microsoft_session(microsoft: Microsoft) -> (Backends, Session) {
    let secrets: Arc<dyn Secrets> = Arc::new(MemorySecrets::new());
    secrets
        .store(AccountId(7), SecretKind::RefreshToken, "refresh-fake")
        .await
        .unwrap();
    let backends = Backends::new(Some(secrets), None).with_microsoft(microsoft);
    let session = backends.build(&microsoft_with_calendar()).unwrap();
    (backends, session)
}

/// D4, one secret: Microsoft ended the grant, so mail, sending and the calendar all stop with
/// `Auth` after one token request, and none of them asks Microsoft again.
#[tokio::test]
async fn an_ended_microsoft_grant_pauses_mail_sending_and_calendar_together() {
    let ended = || {
        wiremock::ResponseTemplate::new(400).set_body_json(serde_json::json!({
            "error": "invalid_grant",
            "error_description": "AADSTS70008: The refresh token has expired.",
            "error_codes": [70008],
        }))
    };
    let (server, microsoft) = microsoft_token_server(ended(), ended()).await;
    let (_backends, session) = microsoft_session(microsoft).await;

    let calendar = session.calendar.expect("a Graph part");
    let error = calendar.calendars().await.unwrap_err();
    assert!(matches!(&error, Error::Auth(_)), "{error:?}");
    // Token first, then the connection: no request reaches Microsoft's mail servers.
    let error = session.mail.connect().await.unwrap_err();
    assert!(matches!(&error, Error::Auth(_)), "{error:?}");
    let error = session.submit.send(b"Subject: hi\r\n\r\nhi", None).await;
    assert!(matches!(&error, Err(Error::Auth(_))), "{error:?}");
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

/// D4: the tenant's admin did not approve the calendar. The calendar is `Blocked` with the
/// admin-consent page, and the same refresh token still opens mail and sending.
#[tokio::test]
async fn admin_consent_on_the_calendar_pauses_the_calendar_alone() {
    let consent = wiremock::ResponseTemplate::new(400).set_body_json(serde_json::json!({
        "error": "invalid_grant",
        "error_description": "AADSTS65001: The user or administrator has not consented.",
        "error_codes": [65001],
        "suberror": "consent_required",
    }));
    let mail = wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
        "access_token": "access-mail",
        "expires_in": 3599,
        "token_type": "Bearer",
    }));
    let (server, microsoft) = microsoft_token_server(consent, mail).await;
    let (backends, session) = microsoft_session(microsoft).await;

    let error = session.calendar.unwrap().calendars().await.unwrap_err();
    match &error {
        Error::Blocked {
            reason: hyperbox_core::contract::Blocked::AdminConsent,
            help: Some(help),
        } => assert!(help.contains("adminconsent"), "{help}"),
        other => panic!("{other:?}"),
    }
    // Mail and sending read the account's token source, which still gives a token.
    let tokens = lock(&backends.tokens).get(&AccountId(7)).cloned().unwrap();
    assert_eq!(tokens.access_token().await.unwrap(), "access-mail");
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

/// The Graph submission of a Microsoft Account asks the Account's refresh token for a Graph
/// token with `Mail.Send` (never the IMAP and SMTP one), and follows a new sign-in. Each build
/// in the process shares one SMTP AUTH switch; a removed Account forgets it.
#[tokio::test]
async fn microsoft_sends_through_graph_with_a_graph_token_and_one_switch_per_process() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "graph-access",
            "expires_in": 3599,
            "token_type": "Bearer",
        })))
        .mount(&server)
        .await;
    let client = OAuthClient::new(&MICROSOFT, "fake-microsoft-client", None).unwrap();
    let endpoints = Endpoints {
        authorize: Url::parse("https://login.example.com/authorize").unwrap(),
        token: Url::parse(&format!("{}/token", server.uri())).unwrap(),
        userinfo: Url::parse("https://login.example.com/userinfo").unwrap(),
        revoke: None,
    };
    let secrets: Arc<dyn Secrets> = Arc::new(MemorySecrets::new());
    let backends = Backends::new(Some(Arc::clone(&secrets)), None).with_microsoft(Microsoft {
        oauth: OAuth::new(client, endpoints).unwrap(),
    });
    let account = microsoft_imap(ADDRESS, "outlook.office365.com", "smtp.office365.com");
    secrets
        .store(account.id, SecretKind::RefreshToken, "refresh")
        .await
        .unwrap();

    let graph = ResourceTokens {
        tokens: backends.account_tokens(&account, &secrets),
        resource: &MICROSOFT_GRAPH,
    };
    assert_eq!(graph.access_token().await.unwrap(), "graph-access");
    let requests = server.received_requests().await.unwrap();
    let form: HashMap<String, String> = url::form_urlencoded::parse(&requests[0].body)
        .into_owned()
        .collect();
    let scopes: Vec<&str> = form["scope"].split(' ').collect();
    assert!(
        scopes.contains(&hyperbox_auth::MICROSOFT_SEND_SCOPE),
        "{scopes:?}"
    );
    assert!(!form["scope"].contains("outlook.office.com"), "{scopes:?}");
    // A grant from before the move to Graph has no consent for it (`graph_resource`).
    assert!(
        !scopes.contains(&hyperbox_auth::MICROSOFT_MAIL_SCOPE),
        "{scopes:?}"
    );

    backends.build(&account).unwrap();
    backends.build(&account).unwrap();
    assert_eq!(lock(&backends.smtp_off).len(), 1);
    backends.build(&google_imap()).unwrap();
    assert_eq!(lock(&backends.smtp_off).len(), 1);
    // The app reads the switch that the fallback sets (`fallback.rs`).
    assert!(!backends.sends_through_graph(account.id));
    lock(&backends.smtp_off)[&account.id].store(true, Ordering::Relaxed);
    assert!(backends.sends_through_graph(account.id));
    backends.forget(account.id).await;
    assert!(lock(&backends.smtp_off).is_empty());
    assert!(!backends.sends_through_graph(account.id));
}

/// The engine's Graph calendar and a week read of the same Account at the same time stay at
/// Microsoft's 4 requests in flight per mailbox (one limit per Account), so FakeGraph never
/// answers 429. The week read is its own source: it never shares the engine's memory of series
/// A removed Account forgets its limit.
#[tokio::test]
async fn the_engine_calendar_and_a_week_read_share_four_requests_in_flight() {
    use hyperbox_conformance::graph::{FakeGraph, MAX_IN_FLIGHT, TOKEN};
    use hyperbox_core::contract::calendar::CalendarRange;

    let fake = FakeGraph::start().await;
    fake.state().delay = std::time::Duration::from_millis(200);
    let token = wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
        "access_token": TOKEN,
        "expires_in": 3599,
        "token_type": "Bearer",
    }));
    let (_server, microsoft) = microsoft_token_server(token.clone(), token).await;
    let secrets: Arc<dyn Secrets> = Arc::new(MemorySecrets::new());
    let account = microsoft_with_calendar();
    secrets
        .store(account.id, SecretKind::RefreshToken, "refresh-fake")
        .await
        .unwrap();
    let backends = Backends::new(Some(secrets), None)
        .with_microsoft(microsoft)
        .with_graph_origin(&fake.uri());
    let engine = backends.build(&account).unwrap().calendar.unwrap();
    let week = backends.calendar(&account).unwrap();
    assert!(!Arc::ptr_eq(&engine, &week));

    let window = CalendarRange {
        start_ms: 1_790_000_000_000,
        end_ms: 1_800_000_000_000,
        start_date: String::new(),
        end_date: String::new(),
    };
    let mut reads = tokio::task::JoinSet::new();
    for source in [
        &engine, &week, &engine, &week, &engine, &week, &engine, &week,
    ] {
        let (source, window) = (Arc::clone(source), window.clone());
        reads.spawn(async move { source.changes("cal-main", &window, None).await });
    }
    while let Some(page) = reads.join_next().await {
        page.unwrap().unwrap();
    }
    assert_eq!(fake.peak_in_flight(), MAX_IN_FLIGHT);

    assert_eq!(lock(&backends.graph_limits).len(), 1);
    backends.forget(account.id).await;
    assert!(lock(&backends.graph_limits).is_empty());
}

/// A password Account with both servers on 127.0.0.1 (Proton Bridge's record).
pub(crate) fn proton_like() -> Account {
    imap(ProfileId::Generic, "127.0.0.1", "127.0.0.1", true)
}

/// A new Microsoft Account as the sign-in saves it since the move to Graph: mail and sending on Graph,
/// and the calendar on Graph with the same refresh token.
fn microsoft_graph(address: &str) -> Account {
    Account {
        address: address.into(),
        calendar: Some(ServiceConfig::new(
            CalendarBackend::Graph,
            CredentialRef::SameAsMail,
        )),
        ..account(
            ProfileId::Microsoft,
            MailBackend::Graph,
            SubmitBackend::Graph,
            google_oauth(),
        )
    }
}

/// Graph for mail and sending builds one Graph mail part and the Graph calendar. A
/// record half on Graph and half on IMAP or SMTP, or Graph without a Microsoft sign-in, builds
/// nothing.
#[test]
fn a_graph_mail_record_reads_sends_and_reads_its_calendar_on_graph() {
    let record = microsoft_graph(ADDRESS);
    assert_eq!(
        Plan::of(&record).unwrap(),
        Plan {
            mail: Mail::Graph {
                window: SyncWindow::Days(30)
            },
            calendar: Some(Calendar::Graph),
        }
    );
    // The Account's sync window reaches the Graph mail source.
    let mut all = record.clone();
    SyncWindow::All.apply(&mut all.settings);
    assert_eq!(
        Plan::of(&all).unwrap().mail,
        Mail::Graph {
            window: SyncWindow::All
        }
    );
    let session = backends(MemorySecrets::new()).build(&record).unwrap();
    assert!(session.calendar.is_some());

    let smtp = SubmitBackend::Smtp(Smtp {
        endpoint: endpoint("smtp.office365.com", 587, Security::StartTls),
        saves_sent: true,
    });
    let imap = MailBackend::Imap(endpoint("outlook.office365.com", 993, Security::Tls));
    for account in [
        Account {
            submit: ServiceConfig::new(smtp, google_oauth()),
            ..microsoft_graph(ADDRESS)
        },
        Account {
            mail: ServiceConfig::new(imap, google_oauth()),
            ..microsoft_graph(ADDRESS)
        },
        Account {
            profile: ProfileId::Google,
            ..microsoft_graph(ADDRESS)
        },
        Account {
            mail: ServiceConfig::new(MailBackend::Graph, CredentialRef::Password),
            submit: ServiceConfig::new(SubmitBackend::Graph, CredentialRef::Password),
            ..microsoft_graph(ADDRESS)
        },
    ] {
        assert!(invalid(&account), "{:?} {:?}", account.mail, account.submit);
    }
}

/// An Account on Graph asks Microsoft for a Graph token with `Mail.ReadWrite` (its
/// sign-in allowed it), for its mail and for its calendar.
#[tokio::test]
async fn a_graph_mail_account_asks_for_mail_read_write() {
    let token = wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
        "access_token": "graph-access",
        "expires_in": 3599,
        "token_type": "Bearer",
    }));
    let (server, microsoft) = microsoft_token_server(token.clone(), token).await;
    let secrets: Arc<dyn Secrets> = Arc::new(MemorySecrets::new());
    let account = microsoft_graph(ADDRESS);
    secrets
        .store(account.id, SecretKind::RefreshToken, "refresh-fake")
        .await
        .unwrap();
    let backends = Backends::new(Some(Arc::clone(&secrets)), None).with_microsoft(microsoft);
    let (tokens, _) = backends.graph_parts(&account, backends.account_tokens(&account, &secrets));
    assert_eq!(tokens.access_token().await.unwrap(), "graph-access");
    let requests = server.received_requests().await.unwrap();
    let form: HashMap<String, String> = url::form_urlencoded::parse(&requests[0].body)
        .into_owned()
        .collect();
    let scopes: Vec<&str> = form["scope"].split(' ').collect();
    for scope in [
        hyperbox_auth::MICROSOFT_MAIL_SCOPE,
        hyperbox_auth::MICROSOFT_SEND_SCOPE,
        hyperbox_auth::MICROSOFT_CALENDAR_SCOPE,
    ] {
        assert!(scopes.contains(&scope), "{scope} not in {scopes:?}");
    }
    assert!(!form["scope"].contains("outlook.office.com"), "{scopes:?}");
}

/// The mail sync, the engine's calendar and a week read of one Graph Account at the same
/// time stay at Microsoft's 4 requests in flight per mailbox: one `MailboxLimit` for all.
#[tokio::test]
async fn graph_mail_and_calendar_share_four_requests_in_flight() {
    use hyperbox_conformance::graph::{FakeGraph, MAX_IN_FLIGHT, TOKEN};
    use hyperbox_core::contract::calendar::CalendarRange;

    let fake = FakeGraph::start().await;
    fake.state().delay = std::time::Duration::from_millis(200);
    let token = wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
        "access_token": TOKEN,
        "expires_in": 3599,
        "token_type": "Bearer",
    }));
    let (_server, microsoft) = microsoft_token_server(token.clone(), token).await;
    let secrets: Arc<dyn Secrets> = Arc::new(MemorySecrets::new());
    let account = microsoft_graph(ADDRESS);
    secrets
        .store(account.id, SecretKind::RefreshToken, "refresh-fake")
        .await
        .unwrap();
    let backends = Backends::new(Some(secrets), None)
        .with_microsoft(microsoft)
        .with_graph_origin(&fake.uri());
    let session = backends.build(&account).unwrap();
    let calendar = session.calendar.unwrap();
    let week = backends.calendar(&account).unwrap();

    let window = CalendarRange {
        start_ms: 1_790_000_000_000,
        end_ms: 1_800_000_000_000,
        start_date: String::new(),
        end_date: String::new(),
    };
    let mut reads = tokio::task::JoinSet::new();
    for _ in 0..4 {
        for source in [&calendar, &week] {
            let (source, window) = (Arc::clone(source), window.clone());
            reads.spawn(async move {
                let _ = source.changes("cal-main", &window, None).await;
            });
        }
        // The calendar fake has no mail: each answer is an error, but each request counts.
        let mail = Arc::clone(&session.mail);
        reads.spawn(async move {
            let _ = mail.folders().await;
        });
    }
    reads.join_all().await;
    assert!(
        fake.peak_in_flight() <= MAX_IN_FLIGHT,
        "{}",
        fake.peak_in_flight()
    );
    assert!(
        fake.state()
            .seen
            .iter()
            .any(|s| s.path.contains("mailFolders"))
    );
    assert_eq!(lock(&backends.graph_limits).len(), 1);
}

/// Graph refuses a send because the token has no `Mail.Send` (403
/// `ErrorAccessDenied`). A work account's admin may have to approve Hyperbox: `Blocked` with the
/// admin-consent page. A personal account has no admin: `Auth`, a new sign-in fixes it.
/// The `tid` of the token's `id_token` says "personal", whatever the address (a
/// Microsoft account on its own domain or on gmail.com); without a `tid`, the address does.
#[tokio::test]
async fn a_send_without_consent_asks_the_admin_at_work_and_a_sign_in_at_home() {
    use base64::Engine;
    use hyperbox_conformance::graph_mail::{FakeGraphMail, NO_SEND_TOKEN};

    const CONSUMER: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";
    const WORK_TENANT: &str = "00000000-0000-0000-0000-0000000000aa";
    let fake = FakeGraphMail::start().await;
    let raw = b"From: person@example.com\r\nTo: sam@example.com\r\nSubject: hi\r\n\
Message-ID: <hb-258@example.com>\r\n\r\nhi\r\n";
    for (address, tid, work) in [
        ("person@work.example.com", None, true),
        ("person@outlook.com", None, false),
        ("person@example.com", Some(CONSUMER), false),
        ("person@gmail.com", Some(CONSUMER), false),
        ("person@outlook.com", Some(WORK_TENANT), true),
    ] {
        let mut answer = serde_json::json!({
            "access_token": NO_SEND_TOKEN,
            "expires_in": 3599,
            "token_type": "Bearer",
        });
        if let Some(tid) = tid {
            let claims = serde_json::json!({
                "aud": "fake-microsoft-client",
                "email": address,
                "tid": tid,
            });
            let payload =
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string());
            answer["id_token"] = format!("e30.{payload}.c2ln").into();
        }
        let token = wiremock::ResponseTemplate::new(200).set_body_json(answer);
        let (_server, microsoft) = microsoft_token_server(token.clone(), token).await;
        let secrets: Arc<dyn Secrets> = Arc::new(MemorySecrets::new());
        let account = microsoft_graph(address);
        secrets
            .store(account.id, SecretKind::RefreshToken, "refresh-fake")
            .await
            .unwrap();
        let backends = Backends::new(Some(secrets), None)
            .with_microsoft(microsoft)
            .with_graph_origin(&fake.uri());
        let error = backends
            .build(&account)
            .unwrap()
            .submit
            .send(raw, None)
            .await
            .unwrap_err();
        match (work, &error) {
            (
                true,
                Error::Blocked {
                    reason: hyperbox_core::contract::Blocked::AdminConsent,
                    help: Some(help),
                },
            ) => assert!(help.contains("adminconsent"), "{help}"),
            (false, Error::Auth(_)) => {}
            _ => panic!("{address} {tid:?}: {error:?}"),
        }
    }
    assert!(fake.state().sent.is_empty());
}

/// A mail sync or a calendar read that the tenant refused (403 `ErrorAccessDenied`)
/// is `Blocked(AdminConsent)` with the admin-consent page for a work account, as a send is.
/// A personal account has no admin: no page.
#[tokio::test]
async fn a_refused_sync_and_calendar_give_the_admin_page_at_work_only() {
    use hyperbox_conformance::graph_mail::{FakeGraphMail, TOKEN};

    let fake = FakeGraphMail::start().await;
    let token = wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
        "access_token": TOKEN,
        "expires_in": 3599,
        "token_type": "Bearer",
    }));
    let (_server, microsoft) = microsoft_token_server(token.clone(), token).await;
    for (address, work) in [
        ("person@work.example.com", true),
        ("person@outlook.com", false),
    ] {
        let secrets: Arc<dyn Secrets> = Arc::new(MemorySecrets::new());
        let account = microsoft_graph(address);
        secrets
            .store(account.id, SecretKind::RefreshToken, "refresh-fake")
            .await
            .unwrap();
        let backends = Backends::new(Some(secrets), None)
            .with_microsoft(microsoft.clone())
            .with_graph_origin(&fake.uri());
        let session = backends.build(&account).unwrap();
        fake.fault(403, None, Some("ErrorAccessDenied"));
        let mail = session.mail.sync(None, 10).await.unwrap_err();
        fake.fault(403, None, Some("ErrorAccessDenied"));
        let calendar = session
            .calendar
            .as_ref()
            .unwrap()
            .calendars()
            .await
            .unwrap_err();
        for error in [mail, calendar] {
            match (work, &error) {
                (
                    true,
                    Error::Blocked {
                        reason: hyperbox_core::contract::Blocked::AdminConsent,
                        help: Some(help),
                    },
                ) => assert!(help.contains("adminconsent"), "{help}"),
                (
                    false,
                    Error::Blocked {
                        reason: hyperbox_core::contract::Blocked::AdminConsent,
                        help: None,
                    },
                ) => {}
                _ => panic!("{address}: {error:?}"),
            }
        }
    }
}

/// The move client of a Microsoft Account still on IMAP reads Graph mail with its own
/// Graph token, which asks for `Mail.ReadWrite`; any other Account has no move client.
#[tokio::test]
async fn the_move_of_an_imap_microsoft_account_reads_graph_mail() {
    use hyperbox_conformance::graph_mail::{FakeGraphMail, INBOX, TOKEN};

    let fake = FakeGraphMail::start().await;
    fake.deliver(INBOX, "g1", "Gate", "2026-11-09T09:00:00Z");
    let token = wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
        "access_token": TOKEN,
        "expires_in": 3599,
        "token_type": "Bearer",
    }));
    let (server, microsoft) = microsoft_token_server(token.clone(), token).await;
    let secrets: Arc<dyn Secrets> = Arc::new(MemorySecrets::new());
    let on_imap = Account {
        address: ADDRESS.into(),
        ..account(
            ProfileId::Microsoft,
            MailBackend::Imap(endpoint("outlook.office365.com", 993, Security::Tls)),
            SubmitBackend::Smtp(Smtp {
                endpoint: endpoint("smtp.office365.com", 587, Security::StartTls),
                saves_sent: true,
            }),
            google_oauth(),
        )
    };
    secrets
        .store(on_imap.id, SecretKind::RefreshToken, "refresh-fake")
        .await
        .unwrap();
    let backends = Backends::new(Some(secrets), None)
        .with_microsoft(microsoft)
        .with_graph_origin(&fake.uri());
    assert!(moves_to_graph(&on_imap));
    let mail = backends.graph_move(&on_imap).unwrap();
    let page = mail.message_keys(None).await.unwrap();
    assert!(page.keys.iter().any(|k| k.remote_id == "g1"));
    let requests = server.received_requests().await.unwrap();
    let form: HashMap<String, String> = url::form_urlencoded::parse(&requests[0].body)
        .into_owned()
        .collect();
    assert!(
        form["scope"].contains(hyperbox_auth::MICROSOFT_MAIL_SCOPE),
        "{}",
        form["scope"]
    );

    for other in [microsoft_graph(ADDRESS), gmail_rest()] {
        assert!(!moves_to_graph(&other));
        assert!(matches!(
            backends.graph_move(&other),
            Err(Error::Invalid(_))
        ));
    }
}

const FASTMAIL_REGISTRATION: &str = "https://auth.example.com/oauth/register";

/// A Fastmail Account signed in with OAuth, as the sign-in saves it: the record names other
/// servers, and its mail service keeps the client that this device registered.
fn fastmail_oauth(calendar: Option<ServiceConfig<CalendarBackend>>) -> Account {
    let mut account = imap(
        ProfileId::Fastmail,
        "imap.example.com",
        "smtp.example.com",
        true,
    );
    account.mail.credential = google_oauth();
    account.submit.credential = google_oauth();
    account.mail.discovered = serde_json::json!({
        "oauth_client": {"registration": FASTMAIL_REGISTRATION, "client_id": "fake-fm-client"},
    });
    account.calendar = calendar;
    account
}

/// Fastmail on a fake authorization server at `token`.
fn fake_fastmail(token: &str) -> Fastmail {
    Fastmail {
        endpoints: Endpoints {
            authorize: Url::parse("https://auth.example.com/oauth/authorize").unwrap(),
            token: Url::parse(token).unwrap(),
            userinfo: Url::parse("https://auth.example.com/userinfo").unwrap(),
            revoke: None,
        },
        registration: Url::parse(FASTMAIL_REGISTRATION).unwrap(),
    }
}

/// One Fastmail token opens IMAP and SMTP (OAUTHBEARER) on Fastmail's own servers,
/// and CalDAV only on Fastmail's CalDAV host. The app password path does not change.
#[test]
fn fastmail_oauth_opens_only_fastmails_servers_with_one_token() {
    let plan = Plan::of(&fastmail_oauth(caldav(CredentialRef::SameAsMail))).unwrap();
    assert_eq!(
        plan.mail,
        Mail::ImapSmtp {
            settings: ImapSettings {
                imap: Server {
                    host: "imap.fastmail.com".into(),
                    port: 993,
                    security: hyperbox_imap::Security::Tls,
                },
                smtp: Server {
                    host: "smtp.fastmail.com".into(),
                    port: 465,
                    security: hyperbox_imap::Security::Tls,
                },
                user: ADDRESS.into(),
                sent_copy: false,
            },
            sign_in: SignIn::Fastmail,
            gmail: false,
            window: SyncWindow::Days(30),
        }
    );
    assert_eq!(plan.calendar, caldav_plan_with(CalDavSecret::MailToken));
    assert_eq!(SignIn::Fastmail.sasl(), Some(Sasl::OAuthBearer));
    for other in [SignIn::Google, SignIn::Microsoft] {
        assert_eq!(other.sasl(), Some(Sasl::XOAuth2));
    }
    assert_eq!(SignIn::Password.sasl(), None);
    // The token never goes to another CalDAV host, nor to Fastmail's on another port.
    for home_set in [
        "https://dav.example.com/dav/calendars/user/person@example.com/",
        "https://caldav.fastmail.com:8443/dav/calendars/user/person@example.com/",
    ] {
        let calendar = Some(ServiceConfig::new(
            CalendarBackend::CalDav {
                home_set: home_set.into(),
            },
            CredentialRef::SameAsMail,
        ));
        assert_eq!(
            Plan::of(&fastmail_oauth(calendar)).unwrap().calendar,
            None,
            "{home_set}"
        );
    }
    // Nor does another issuer's token go to Fastmail's CalDAV host.
    let google = Account {
        calendar: caldav(CredentialRef::SameAsMail),
        ..google_imap()
    };
    assert_eq!(Plan::of(&google).unwrap().calendar, None);
}

/// A record without this device's client cannot refresh: sign in again, with no request.
#[tokio::test]
async fn a_fastmail_account_without_its_client_is_auth_and_names_fastmail() {
    let backends = backends(MemorySecrets::new())
        .with_fastmail(fake_fastmail("https://auth.example.com/oauth/refresh"));
    let mut account = fastmail_oauth(None);
    account.mail.discovered = serde_json::Value::Null;
    backends.build(&account).unwrap();
    let tokens = backends.account_tokens(&account, &backends.secrets.clone().unwrap());
    let error = tokens.access_token().await.unwrap_err();
    assert!(
        matches!(&error, Error::Auth(m) if m.contains("Fastmail")),
        "{error:?}"
    );
}

/// The calendar refreshes with the registered client and reads CalDAV with `Bearer`. A refused
/// token is refreshed once and the request sent again.
#[tokio::test]
async fn fastmail_caldav_reads_with_the_mail_token_and_refreshes_a_refused_one() {
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let answer = |access: &str| {
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": access,
            "expires_in": 3599,
            "token_type": "Bearer",
        }))
    };
    Mock::given(method("POST"))
        .and(path("/oauth/refresh"))
        .and(body_string_contains("client_id=fake-fm-client"))
        .respond_with(answer("fm-old"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/oauth/refresh"))
        .and(body_string_contains("client_id=fake-fm-client"))
        .respond_with(answer("fm-new"))
        .mount(&server)
        .await;
    let fake = Arc::new(hyperbox_conformance::caldav::FakeCalDav::fastmail(ADDRESS).await);
    fake.state("caldav.fastmail.com").bearer = Some("fm-new".into());
    let secrets = MemorySecrets::new();
    secrets
        .store(AccountId(7), SecretKind::RefreshToken, "fm-refresh")
        .await
        .unwrap();
    let session = backends(secrets)
        .with_fastmail(fake_fastmail(&format!("{}/oauth/refresh", server.uri())))
        .with_caldav_net(fake)
        .build(&fastmail_oauth(caldav(CredentialRef::SameAsMail)))
        .unwrap();
    let calendars = session.calendar.unwrap().calendars().await.unwrap();
    assert!(!calendars.is_empty());
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

const JMAP_SESSION: &str = "https://mail.example.com/jmap/session";

fn jmap(credential: CredentialRef) -> Account {
    account(
        ProfileId::Generic,
        MailBackend::Jmap {
            session: JMAP_SESSION.into(),
        },
        SubmitBackend::Jmap,
        credential,
    )
}

#[test]
fn jmap_with_a_password_reads_and_sends_on_its_session() {
    assert_eq!(
        Plan::of(&jmap(CredentialRef::Password)).unwrap(),
        Plan {
            mail: Mail::Jmap {
                session: JMAP_SESSION.into(),
                window: SyncWindow::Days(30),
            },
            calendar: None,
        }
    );
    assert!(
        backends(MemorySecrets::new())
            .build(&jmap(CredentialRef::Password))
            .is_ok()
    );
}

#[test]
fn a_jmap_record_that_does_not_fit_builds_nothing() {
    // A token from an issuer goes only to that issuer's servers, never to a session URL.
    assert!(invalid(&jmap(google_oauth())));
    // JMAP mail with SMTP sending, or SMTP mail with JMAP sending.
    let half = Account {
        submit: imap(
            ProfileId::Generic,
            "imap.example.com",
            "smtp.example.com",
            false,
        )
        .submit,
        ..jmap(CredentialRef::Password)
    };
    assert!(invalid(&half));
    // A session that is not HTTPS never connects.
    let mut plain = jmap(CredentialRef::Password);
    plain.mail.backend = MailBackend::Jmap {
        session: "http://mail.example.com/jmap/session".into(),
    };
    assert!(matches!(
        backends(MemorySecrets::new()).build(&plain),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn a_standalone_caldav_account_builds_with_custom_user() {
    let account = Account {
        id: AccountId(7),
        address: "admin@chronos.example.com".into(),
        name: "Radicale".into(),
        tone: 3,
        profile: ProfileId::Generic,
        identities: Vec::new(),
        mail: ServiceConfig::new(MailBackend::None, CredentialRef::CalendarPassword),
        submit: ServiceConfig::new(SubmitBackend::None, CredentialRef::CalendarPassword),
        calendar: Some(ServiceConfig {
            backend: CalendarBackend::CalDav {
                home_set: "https://chronos.example.com/admin/".into(),
            },
            credential: CredentialRef::CalendarPassword,
            discovered: serde_json::json!({ "user": "admin" }),
        }),
        semantics: MailSemantics::folders(),
        settings: serde_json::json!({}),
    };
    let plan = Plan::of(&account).expect("standalone CalDAV plan");
    assert_eq!(plan.mail, Mail::None);
    assert!(matches!(
        plan.calendar,
        Some(Calendar::CalDav { ref user, .. }) if user == "admin"
    ));
    let session = backends(MemorySecrets::new())
        .build(&account)
        .expect("standalone CalDAV session");
    assert!(session.calendar.is_some());

    // Localhost HTTP Radicale also builds cleanly.
    let mut local = account.clone();
    local.calendar.as_mut().unwrap().backend = CalendarBackend::CalDav {
        home_set: "http://127.0.0.1:5232/admin/".into(),
    };
    assert!(backends(MemorySecrets::new()).build(&local).is_ok());

    // Standalone account without a calendar is refused.
    let mut missing = account;
    missing.calendar = None;
    assert!(invalid(&missing));
}

#[test]
fn an_imap_account_prefers_discovered_caldav_user() {
    let mut account = imap(
        ProfileId::Generic,
        "imap.example.com",
        "smtp.example.com",
        false,
    );
    account.calendar = Some(ServiceConfig {
        backend: CalendarBackend::CalDav {
            home_set: "https://chronos.example.com/admin/".into(),
        },
        credential: CredentialRef::CalendarPassword,
        discovered: serde_json::json!({ "user": "radicale-admin" }),
    });
    let plan = Plan::of(&account).expect("IMAP + custom CalDAV plan");
    assert!(matches!(
        plan.calendar,
        Some(Calendar::CalDav { ref user, .. }) if user == "radicale-admin"
    ));
}
