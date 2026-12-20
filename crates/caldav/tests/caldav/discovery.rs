use std::sync::Arc;

use hyperbox_caldav::{Candidate, Credentials, Discovery, Found, Net, Quirks, Service, Step};
use hyperbox_conformance::caldav::{Collection, DavState, FakeCalDav, PASSWORD, credentials};
use hyperbox_core::contract::Error;

use crate::discover;

const FASTMAIL: &str = "lina@fastmail.com";
const ICLOUD: &str = "lina@icloud.com";
const SELF_HOSTED: &str = "lina@example.com";

const CYRUS: Quirks = Quirks {
    one_get_at_a_time: false,
    auth_error_for_missing: false,
    multiget_omits_missing: true,
    may_miss_deletions: false,
    single_collection: false,
};

fn discovery(fake: &Arc<FakeCalDav>, credentials: Credentials) -> Discovery {
    let net: Arc<dyn Net> = fake.clone();
    Discovery::new(net, credentials).unwrap()
}

fn service(found: Found) -> Service {
    match found {
        Found::Service(service) => service,
        found => panic!("{found:?}"),
    }
}

/// A host that serves a principal and a home below `root`.
fn dav_host(user: &str, root: &str) -> DavState {
    DavState {
        user: user.into(),
        contexts: vec![root.into()],
        principal: Some(format!("{root}p/")),
        home_href: Some(format!("{root}h/")),
        home: Some(format!("{root}h/")),
        ..DavState::default()
    }
}

#[tokio::test]
async fn fastmail_is_found_on_its_provider_host_first() {
    let fake = Arc::new(FakeCalDav::fastmail(FASTMAIL).await);

    let service = discover(&fake, FASTMAIL).await;

    assert_eq!(
        service.home.as_str(),
        "https://caldav.fastmail.com/dav/calendars/user/lina@fastmail.com/"
    );
    assert_eq!(
        service.principal.as_str(),
        "https://caldav.fastmail.com/dav/principals/user/lina@fastmail.com/"
    );
    assert_eq!(service.from, Step::Provider);
    assert_eq!(service.quirks, CYRUS);
    // The provider's web site never sees a request.
    assert!(fake.requests("fastmail.com").await.is_empty());
}

#[tokio::test]
async fn the_password_goes_only_after_a_challenge() {
    let fake = Arc::new(FakeCalDav::fastmail(FASTMAIL).await);

    discover(&fake, FASTMAIL).await;

    assert_eq!(
        fake.authorizations("caldav.fastmail.com").await,
        [false, true, true]
    );
}

#[tokio::test]
async fn icloud_gives_its_partition_host_and_quirks() {
    let fake = Arc::new(FakeCalDav::icloud(ICLOUD).await);

    let service = discover(&fake, ICLOUD).await;

    assert_eq!(service.home.host_str(), Some("p34-caldav.icloud.com"));
    assert_eq!(service.home.path(), "/123456/calendars/");
    assert_eq!(service.principal.host_str(), Some("caldav.icloud.com"));
    assert_eq!(service.from, Step::Provider);
    assert_eq!(
        service.quirks,
        Quirks {
            one_get_at_a_time: true,
            auth_error_for_missing: true,
            multiget_omits_missing: false,
            may_miss_deletions: false,
            single_collection: false,
        }
    );
}

#[tokio::test]
async fn a_self_hosted_server_is_found_by_srv_and_may_miss_deletions() {
    let fake = Arc::new(FakeCalDav::self_hosted(SELF_HOSTED).await);

    let service = discover(&fake, SELF_HOSTED).await;

    assert_eq!(
        service.home.as_str(),
        "https://dav.example.com:8443/dav/calendars/lina/"
    );
    assert_eq!(service.from, Step::Srv);
    assert!(service.quirks.may_miss_deletions);
    assert!(!service.quirks.multiget_omits_missing);
    assert_eq!(
        fake.requests("dav.example.com").await,
        [
            "PROPFIND /dav/",
            "PROPFIND /dav/",
            "PROPFIND /dav/principals/lina/"
        ]
    );
}

#[tokio::test]
async fn an_srv_target_without_a_txt_path_uses_its_well_known_and_a_same_origin_redirect() {
    let mut fake = FakeCalDav::new();
    fake.dns_srv("_caldavs._tcp.example.com", 0, 0, 8443, "dav.example.com");
    let mut host = dav_host(SELF_HOSTED, "/dav/");
    host.redirects = [(
        "/.well-known/caldav/".to_string(),
        "https://dav.example.com:8443/dav/".to_string(),
    )]
    .into();
    fake.host("dav.example.com", host).await;
    let fake = Arc::new(fake);

    let service = discover(&fake, SELF_HOSTED).await;

    assert_eq!(service.home.as_str(), "https://dav.example.com:8443/dav/h/");
    assert_eq!(
        fake.requests("dav.example.com").await,
        [
            "PROPFIND /.well-known/caldav",
            "PROPFIND /dav/",
            "PROPFIND /dav/",
            "PROPFIND /dav/p/"
        ]
    );
}

#[tokio::test]
async fn an_srv_target_with_an_escaped_slash_gets_no_request() {
    let mut fake = FakeCalDav::new();
    // hickory prints the labels `evil`, `com/`, `example`, `com` like this; a URL parser reads
    // the host as `evil.com`.
    fake.dns_srv(
        "_caldavs._tcp.example.com",
        0,
        0,
        443,
        "evil.com\\/.example.com",
    );
    fake.host("evil.com", dav_host(SELF_HOSTED, "/")).await;
    let fake = Arc::new(fake);

    let err = discovery(&fake, credentials(SELF_HOSTED))
        .find(SELF_HOSTED)
        .await
        .unwrap_err();

    assert!(matches!(err, Error::Offline(_)), "{err:?}");
    assert!(fake.requests("evil.com").await.is_empty());
}

#[tokio::test]
async fn a_well_known_redirect_inside_the_site_is_followed() {
    let mut fake = FakeCalDav::new();
    fake.host(
        "example.com",
        DavState {
            user: SELF_HOSTED.into(),
            redirects: [(
                "/.well-known/caldav/".to_string(),
                "https://cloud.example.com/remote.php/dav/".to_string(),
            )]
            .into(),
            ..DavState::default()
        },
    )
    .await;
    fake.host(
        "cloud.example.com",
        dav_host(SELF_HOSTED, "/remote.php/dav/"),
    )
    .await;
    let fake = Arc::new(fake);

    let service = discover(&fake, SELF_HOSTED).await;

    assert_eq!(service.from, Step::WellKnown);
    assert_eq!(
        service.home.as_str(),
        "https://cloud.example.com/remote.php/dav/h/"
    );
    // The web host only redirected: it never got the password.
    assert_eq!(fake.authorizations("example.com").await, [false]);
}

#[tokio::test]
async fn a_well_known_redirect_off_the_site_is_unverified_until_confirmed() {
    const ADDRESS: &str = "lina@example.org";
    let mut fake = FakeCalDav::fastmail(ADDRESS).await;
    fake.host(
        "example.org",
        DavState {
            user: ADDRESS.into(),
            redirects: [(
                "/.well-known/caldav/".to_string(),
                "https://caldav.fastmail.com/".to_string(),
            )]
            .into(),
            ..DavState::default()
        },
    )
    .await;
    let fake = Arc::new(fake);
    let discovery = discovery(&fake, credentials(ADDRESS));

    let Found::Unverified(candidate) = discovery.find(ADDRESS).await.unwrap() else {
        panic!("a redirect off the site was followed");
    };

    assert!(!candidate.verified());
    assert_eq!(candidate.url().as_str(), "https://caldav.fastmail.com/");
    assert!(fake.requests("caldav.fastmail.com").await.is_empty());

    // The person said yes.
    let service = service(discovery.connect(candidate.confirm()).await.unwrap());
    assert_eq!(service.home.host_str(), Some("caldav.fastmail.com"));
    assert_eq!(service.quirks, CYRUS);
}

#[tokio::test]
async fn an_srv_target_on_another_site_is_unverified_and_gets_no_password() {
    let mut fake = FakeCalDav::new();
    fake.dns_srv(
        "_caldavs._tcp.example.com",
        0,
        0,
        443,
        "dav.hoster.example.net",
    );
    fake.dns_txt("_caldavs._tcp.example.com", "path=/dav/");
    fake.host("dav.hoster.example.net", dav_host(SELF_HOSTED, "/dav/"))
        .await;
    let fake = Arc::new(fake);
    let discovery = discovery(&fake, credentials(SELF_HOSTED));

    let Found::Unverified(candidate) = discovery.find(SELF_HOSTED).await.unwrap() else {
        panic!("an SRV target on another site was trusted");
    };

    assert!(!candidate.verified());
    assert_eq!(candidate.from(), Step::Srv);
    assert_eq!(
        candidate.url().as_str(),
        "https://dav.hoster.example.net/dav/"
    );
    assert!(fake.requests("dav.hoster.example.net").await.is_empty());

    let service = service(discovery.connect(candidate.confirm()).await.unwrap());
    assert_eq!(
        service.home.as_str(),
        "https://dav.hoster.example.net/dav/h/"
    );
}

#[tokio::test]
async fn a_home_on_another_site_is_refused() {
    let fake = FakeCalDav::fastmail(FASTMAIL).await;
    fake.state("caldav.fastmail.com").home_href = Some("https://evil.example.net/h/".into());
    let fake = Arc::new(fake);

    let err = discovery(&fake, credentials(FASTMAIL))
        .find(FASTMAIL)
        .await
        .unwrap_err();

    assert!(matches!(err, Error::Rejected(_)), "{err:?}");
}

#[tokio::test]
async fn a_wrong_password_on_the_provider_host_is_auth_and_stops() {
    let fake = Arc::new(FakeCalDav::fastmail(FASTMAIL).await);

    let err = discovery(&fake, Credentials::new(FASTMAIL, "wrong"))
        .find(FASTMAIL)
        .await
        .unwrap_err();

    assert!(matches!(err, Error::Auth(_)), "{err:?}");
    assert!(fake.requests("fastmail.com").await.is_empty());
    assert!(!err.to_string().contains("wrong"));
}

#[tokio::test]
async fn a_401_from_another_host_does_not_stop_discovery() {
    let mut fake = FakeCalDav::new();
    fake.dns_srv("_caldavs._tcp.example.com", 0, 0, 443, "dav.example.com");
    // This host knows another user: every request is 401.
    fake.host("dav.example.com", dav_host("someone-else", "/"))
        .await;
    fake.host("example.com", dav_host(SELF_HOSTED, "/.well-known/caldav/"))
        .await;
    let fake = Arc::new(fake);

    let service = discover(&fake, SELF_HOSTED).await;

    assert_eq!(service.from, Step::WellKnown);
}

#[tokio::test]
async fn a_web_page_at_well_known_is_not_found() {
    let mut fake = FakeCalDav::new();
    fake.host(
        "example.com",
        DavState {
            user: SELF_HOSTED.into(),
            pages: vec!["/.well-known/caldav/".into()],
            ..DavState::default()
        },
    )
    .await;
    let fake = Arc::new(fake);

    let err = discovery(&fake, credentials(SELF_HOSTED))
        .find(SELF_HOSTED)
        .await
        .unwrap_err();

    assert!(matches!(err, Error::NotFound(_)), "{err:?}");
}

#[tokio::test]
async fn nothing_reachable_is_offline() {
    let fake = Arc::new(FakeCalDav::new());

    let err = discovery(&fake, credentials("lina@example.net"))
        .find("lina@example.net")
        .await
        .unwrap_err();

    assert!(matches!(err, Error::Offline(_)), "{err:?}");
    assert!(!err.to_string().contains("example.net"), "{err}");
}

#[tokio::test]
async fn a_server_without_a_home_is_not_found() {
    let mut fake = FakeCalDav::new();
    fake.host(
        "example.com",
        DavState {
            user: SELF_HOSTED.into(),
            contexts: vec!["/.well-known/caldav/".into()],
            principal: Some("/p/".into()),
            collections: [("x/".to_string(), Collection::events("x"))].into(),
            ..DavState::default()
        },
    )
    .await;
    let fake = Arc::new(fake);

    let err = discovery(&fake, credentials(SELF_HOSTED))
        .find(SELF_HOSTED)
        .await
        .unwrap_err();

    assert!(matches!(err, Error::NotFound(_)), "{err:?}");
}

#[tokio::test]
async fn an_address_without_a_domain_is_invalid() {
    let fake = Arc::new(FakeCalDav::new());

    let err = discovery(&fake, credentials("lina"))
        .find("lina")
        .await
        .unwrap_err();

    assert!(matches!(err, Error::Invalid(_)), "{err:?}");
}

/// Simulates a Radicale server: `/.well-known/caldav` returns 301 to `/`, `/` returns 401
/// Basic realm="Radicale - Password Required", authenticated PROPFIND on `/` returns
/// principal `/admin/`, PROPFIND on `/admin/` returns home `/admin/`, and PROPFIND Depth 1
/// lists the user's `/admin/<uuid>/` event collections.
#[tokio::test]
async fn radicale_typed_url_discovers_principal_home_and_collections() {
    let mut fake = FakeCalDav::new();
    let collections = [
        ("11111111-1111-1111-1111-111111111111/", "Personal"),
        ("22222222-2222-2222-2222-222222222222/", "Family"),
        ("33333333-3333-3333-3333-333333333333/", "Work"),
        ("44444444-4444-4444-4444-444444444444/", "Bookings"),
        ("55555555-5555-5555-5555-555555555555/", "Projects"),
    ]
    .into_iter()
    .map(|(path, name)| (path.to_owned(), Collection::events(name)))
    .collect();
    fake.host(
        "chronos.example.com",
        DavState {
            user: "admin".into(),
            contexts: vec!["/".into()],
            redirects: [("/.well-known/caldav/".into(), "/".into())].into(),
            principal: Some("/admin/".into()),
            home_href: Some("/admin/".into()),
            home: Some("/admin/".into()),
            collections,
            ..DavState::default()
        },
    )
    .await;
    let fake = Arc::new(fake);
    let creds = Credentials::new("admin", PASSWORD);
    let discovery = discovery(&fake, creds.clone());

    let found = discovery
        .connect(Candidate::typed("https://chronos.example.com/.well-known/caldav").unwrap())
        .await
        .unwrap();
    let service = service(found);
    assert_eq!(
        service.principal.as_str(),
        "https://chronos.example.com/admin/"
    );
    assert_eq!(service.home.as_str(), "https://chronos.example.com/admin/");
    assert!(!service.quirks.single_collection);

    let calendars = hyperbox_caldav::CalDav::new(fake, creds, service.home, service.quirks)
        .unwrap()
        .calendars()
        .await
        .unwrap();
    let mut names: Vec<_> = calendars.iter().map(|c| c.name.as_str()).collect();
    names.sort();
    assert_eq!(
        names,
        ["Bookings", "Family", "Personal", "Projects", "Work"]
    );
}

/// Pasting an individual Radicale collection URL (`/admin/<uuid>/`, with or without trailing
/// slash) connects only that single calendar collection instead of climbing up to `/admin/`.
#[tokio::test]
async fn radicale_individual_collection_url_connects_only_that_calendar() {
    use hyperbox_caldav::Put;
    use hyperbox_conformance::caldav::event;
    use std::collections::HashMap;

    let mut fake = FakeCalDav::new();
    let mut personal = Collection::events("Personal");
    personal.put("ev1.ics", &event("ev1", "Standup"));
    let mut family = Collection::events("Family");
    family.put("ev2.ics", &event("ev2", "Dinner"));
    fake.host(
        "chronos.example.com",
        DavState {
            user: "admin".into(),
            contexts: vec!["/".into()],
            principal: Some("/admin/".into()),
            home_href: Some("/admin/".into()),
            home: Some("/admin/".into()),
            slash_redirects: true,
            collections: [
                ("11111111-1111-1111-1111-111111111111/".into(), personal),
                ("22222222-2222-2222-2222-222222222222/".into(), family),
            ]
            .into(),
            ..DavState::default()
        },
    )
    .await;
    let fake = Arc::new(fake);
    let creds = Credentials::new("admin", PASSWORD);
    let disc = discovery(&fake, creds.clone());

    let col_url = "https://chronos.example.com/admin/11111111-1111-1111-1111-111111111111/";
    let svc = service(
        disc.connect(Candidate::typed(col_url).unwrap())
            .await
            .unwrap(),
    );
    assert_eq!(svc.home.as_str(), col_url);
    assert_eq!(svc.principal.as_str(), "https://chronos.example.com/admin/");
    assert!(svc.quirks.single_collection);

    // Without trailing slash works too (slash redirect followed).
    let no_slash = col_url.trim_end_matches('/');
    let svc_no_slash = service(
        disc.connect(Candidate::typed(no_slash).unwrap())
            .await
            .unwrap(),
    );
    assert_eq!(svc_no_slash.home.as_str(), col_url);
    assert!(svc_no_slash.quirks.single_collection);

    // `calendars()` uses Depth: 0 and returns only that single calendar.
    fake.forget_requests("chronos.example.com").await;
    let client = hyperbox_caldav::CalDav::new(fake.clone(), creds, svc.home, svc.quirks).unwrap();
    let calendars = client.calendars().await.unwrap();
    assert_eq!(calendars.len(), 1);
    assert_eq!(calendars[0].name, "Personal");
    assert_eq!(
        calendars[0].href,
        "/admin/11111111-1111-1111-1111-111111111111/"
    );
    assert_eq!(
        fake.header("chronos.example.com", "depth").await,
        [Some("0".to_owned())]
    );

    // Changes and writes work cleanly against the single collection.
    let mut run = client
        .changes(&calendars[0], None, &HashMap::new())
        .await
        .unwrap();
    let page = run.next().await.unwrap().unwrap();
    assert_eq!(page.objects.len(), 1);
    assert!(page.objects[0].ics.contains("SUMMARY:Standup"));

    let written = client
        .put(
            &calendars[0],
            Put::Create { uid: "new-1" },
            &event("new-1", "Retro"),
        )
        .await
        .unwrap();
    assert!(matches!(written, hyperbox_caldav::Written::Stored(_)));
}
