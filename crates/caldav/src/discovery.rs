//! Finds an account's calendar home from its email address (RFC 6764, docs/adr/0016 D8), the
//! way Thunderbird's `CalDavProvider.detectCalendars` does:
//!
//! 1. The known provider of the address's domain (Fastmail, iCloud, Yahoo), first, so a
//!    provider's web site never sees a request.
//! 2. DNS SRV `_caldavs._tcp.<domain>` plus TXT `path=` (no TXT: `/.well-known/caldav` on the
//!    target).
//! 3. `https://<domain>/.well-known/caldav`.
//!
//! Each start point then gives `current-user-principal`, and the principal gives
//! `calendar-home-set`. The home can be on another host of the same site: iCloud answers with
//! its partition host (`pNN-caldav.icloud.com`), which the caller stores.
//!
//! The password goes only to a host that asks for it (a 401) and that the site trusts: the
//! address's domain and the hosts below it, or the known provider's site. The system resolver
//! does not check DNSSEC, so an SRV target outside the site is *unverified*, and so is a
//! redirect out of the site: discovery returns [`Found::Unverified`], and the password goes
//! there only after the person says yes ([`Candidate::confirm`], then
//! [`Discovery::connect`]). A redirect inside the site is followed. An address the person
//! typed ([`Candidate::typed`]) is a yes too.

use std::collections::HashSet;
use std::sync::Arc;

use hyperbox_core::contract::{Error, Result};
use reqwest::header::LOCATION;
use reqwest::{StatusCode, Url};

use crate::Credentials;
use crate::dav::{self, Ask, Dav, Depth};
use crate::error;
use crate::net::Net;
use crate::xml::{Element, Ns};

/// Redirects followed for one request (`.well-known` to the DAV root and so on).
const MAX_REDIRECTS: usize = 5;

/// How a backend works around one server's known faults. The provider table sets it; the
/// caller stores it with the home, as `{"quirks": {…}}` in the calendar service's
/// `discovered` ([`Quirks::from_discovered`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Quirks {
    /// `calendar-multiget` cannot be trusted: fetch objects with one GET at a time (iCloud,
    /// Evolution's "confirmed as of 2017-04-11").
    pub one_get_at_a_time: bool,
    /// A GET of an object that is gone answers 401 or 403, not 404 (iCloud, python-caldav
    /// compatibility hints).
    pub auth_error_for_missing: bool,
    /// `calendar-multiget` leaves out an href that is gone instead of answering 404 for it
    /// (Cyrus: Fastmail, Yahoo). It only saves a request: such an href is skipped without a
    /// PROPFIND, never removed, and the next listing names a real deletion.
    pub multiget_omits_missing: bool,
    /// The server may leave deletions out of `sync-collection` (old Nextcloud). Any server
    /// that is not a known provider may be one, so the caller runs a sync without a cursor
    /// now and then: that whole listing finds them.
    pub may_miss_deletions: bool,
    /// `home` is itself a single `<c:calendar/>` collection URL typed directly by the person,
    /// rather than a `calendar-home-set` parent directory: `calendars()` queries `home` at
    /// `Depth::Zero` so only that collection is listed (without enumerating `.ics` children).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub single_collection: bool,
}

impl Quirks {
    /// The quirks saved in a calendar service's `discovered`. When it holds none (a service
    /// saved before discovery stored them) or they cannot be read: the known provider's for
    /// the home's host, else none.
    pub fn from_discovered(discovered: &serde_json::Value, home: &Url) -> Self {
        discovered
            .get("quirks")
            .and_then(|quirks| serde_json::from_value(quirks.clone()).ok())
            .unwrap_or_else(|| {
                home.host_str()
                    .and_then(provider_of)
                    .map(|p| p.quirks)
                    .unwrap_or_default()
            })
    }
}

/// A provider whose CalDAV host is known.
struct Provider {
    /// Address domains that use it.
    domains: &'static [&'static str],
    host: &'static str,
    /// Hosts in this domain may serve the principal and the home.
    site: &'static str,
    quirks: Quirks,
}

const CYRUS: Quirks = Quirks {
    one_get_at_a_time: false,
    auth_error_for_missing: false,
    multiget_omits_missing: true,
    may_miss_deletions: false,
    single_collection: false,
};

const PROVIDERS: &[Provider] = &[
    Provider {
        domains: &["fastmail.com", "fastmail.fm"],
        host: "caldav.fastmail.com",
        site: "fastmail.com",
        quirks: CYRUS,
    },
    Provider {
        domains: &["icloud.com", "me.com", "mac.com"],
        host: "caldav.icloud.com",
        site: "icloud.com",
        quirks: Quirks {
            one_get_at_a_time: true,
            auth_error_for_missing: true,
            multiget_omits_missing: false,
            may_miss_deletions: false,
            single_collection: false,
        },
    },
    Provider {
        domains: &["yahoo.com", "ymail.com", "rocketmail.com"],
        host: "caldav.calendar.yahoo.com",
        site: "yahoo.com",
        quirks: CYRUS,
    },
];

/// Which step found a start point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Srv,
    WellKnown,
    Provider,
    /// The person typed the calendar address.
    Typed,
}

/// A place to start: no password has gone there yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    url: Url,
    from: Step,
    verified: bool,
    /// The principal, the home and a followed redirect must be on this host or below it.
    site: String,
}

impl Candidate {
    pub fn url(&self) -> &Url {
        &self.url
    }

    pub fn from(&self) -> Step {
        self.from
    }

    /// False for a host outside the address's site: ask the person first.
    pub fn verified(&self) -> bool {
        self.verified
    }

    /// The person said yes to sending the password to [`url`](Self::url).
    pub fn confirm(self) -> Confirmed {
        Confirmed(self)
    }

    /// A calendar address the person typed (or said yes to): an `https` URL with a host name,
    /// or a plain `http` URL on loopback (`localhost`, `127.0.0.1`, `[::1]`). Its redirects,
    /// principal and home stay on its host's site, as for an off-site candidate.
    pub fn typed(url: &str) -> Option<Confirmed> {
        let url = Url::parse(url.trim()).ok()?;
        let host = url.host_str()?.to_ascii_lowercase();
        let allowed =
            (url.scheme() == "https" && is_host_name(&host)) || crate::is_loopback_http(&url);
        if !allowed {
            return None;
        }
        Some(Confirmed(Self {
            url,
            from: Step::Typed,
            verified: true,
            site: site_of(&host),
        }))
    }
}

/// A candidate the person said yes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirmed(Candidate);

/// The calendar service of an account: what the caller stores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    /// The calendar home, on the host that serves it (iCloud: the partition host).
    pub home: Url,
    pub principal: Url,
    pub from: Step,
    pub quirks: Quirks,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Service(Service),
    /// Only a host outside the address's site was found (an SRV target, a redirect). Ask the
    /// person before [`Discovery::connect`] sends the password there.
    Unverified(Candidate),
}

pub struct Discovery {
    dav: Dav,
    net: Arc<dyn Net>,
}

/// One PROPFIND that answered: the URL that answered and its multistatus.
enum Reply {
    Answer(Url, Element),
    OffSite(Candidate),
}

impl Discovery {
    pub fn new(net: Arc<dyn Net>, credentials: Credentials) -> Result<Self> {
        Ok(Self {
            dav: Dav::new(Arc::clone(&net), credentials)?,
            net,
        })
    }

    /// Tries each verified start point in order. A 401 from the known provider's host stops
    /// at once: the password is wrong. A 401 from another host (a web host of the domain) does
    /// not: the next step can still work.
    pub async fn find(&self, address: &str) -> Result<Found> {
        let mut unverified = None;
        let mut errors = Vec::new();
        for candidate in self.candidates(address).await? {
            if !candidate.verified {
                unverified.get_or_insert(candidate);
                continue;
            }
            match self.reach(&candidate).await {
                Ok(Found::Service(service)) => return Ok(Found::Service(service)),
                Ok(Found::Unverified(off_site)) => {
                    unverified.get_or_insert(off_site);
                }
                Err(e @ Error::Auth(_)) if candidate.from == Step::Provider => return Err(e),
                Err(e) => errors.push(e),
            }
        }
        if let Some(candidate) = unverified {
            return Ok(Found::Unverified(candidate));
        }
        Err(not_found(errors))
    }

    /// Goes on from a candidate the person said yes to. A redirect out of its site is
    /// unverified again.
    pub async fn connect(&self, confirmed: Confirmed) -> Result<Found> {
        self.reach(&confirmed.0).await
    }

    /// The start points for `address`, best first. Only DNS is asked.
    async fn candidates(&self, address: &str) -> Result<Vec<Candidate>> {
        let domain = domain_of(address)
            .ok_or_else(|| Error::Invalid("enter a full email address".into()))?;
        let provider = PROVIDERS
            .iter()
            .find(|p| p.domains.contains(&&*domain))
            .and_then(|p| {
                Some(Candidate {
                    url: Url::parse(&format!("https://{}/", p.host)).ok()?,
                    from: Step::Provider,
                    verified: true,
                    site: p.site.into(),
                })
            });
        let srv = self.srv(&domain).await;
        let well_known = Url::parse(&format!("https://{domain}/.well-known/caldav"))
            .ok()
            .map(|url| Candidate {
                url,
                from: Step::WellKnown,
                verified: true,
                site: domain,
            });
        Ok(provider.into_iter().chain(srv).chain(well_known).collect())
    }

    /// The principal and the home from one start point.
    async fn reach(&self, candidate: &Candidate) -> Result<Found> {
        let mut challenged = HashSet::new();
        let (context, answer) = match self
            .follow(
                &candidate.url,
                "<d:current-user-principal/><d:resourcetype/>",
                candidate,
                &mut challenged,
            )
            .await?
        {
            Reply::Answer(url, answer) => (url, answer),
            Reply::OffSite(next) => return Ok(Found::Unverified(next)),
        };
        if candidate.from == Step::Typed
            && let Some(cal_response) = dav::responses(&answer).find(|r| {
                dav::prop(r, Ns::Dav, "resourcetype")
                    .and_then(|rt| rt.child(Ns::CalDav, "calendar"))
                    .is_some()
            })
        {
            let mut home = match dav::href(cal_response) {
                Some(href) => in_site(&context, href, &candidate.site)?,
                None => context.clone(),
            };
            if !home.path().ends_with('/') {
                home.set_path(&format!("{}/", home.path()));
            }
            let principal = match dav::responses(&answer)
                .find_map(|r| dav::prop_href(r, Ns::Dav, "current-user-principal"))
            {
                Some(href) => in_site(&context, href, &candidate.site)?,
                None => home.clone(),
            };
            let mut quirks = home.host_str().and_then(provider_of).map_or(
                Quirks {
                    may_miss_deletions: true,
                    ..Quirks::default()
                },
                |p| p.quirks,
            );
            quirks.single_collection = true;
            return Ok(Found::Service(Service {
                home,
                principal,
                from: candidate.from,
                quirks,
            }));
        }
        let principal = match dav::responses(&answer)
            .find_map(|r| dav::prop_href(r, Ns::Dav, "current-user-principal"))
        {
            Some(href) => in_site(&context, href, &candidate.site)?,
            // A server without the property: ask the start point itself for the home.
            None => context,
        };
        let (principal, answer) = match self
            .follow(
                &principal,
                "<c:calendar-home-set/>",
                candidate,
                &mut challenged,
            )
            .await?
        {
            Reply::Answer(url, answer) => (url, answer),
            Reply::OffSite(next) => return Ok(Found::Unverified(next)),
        };
        let home = dav::responses(&answer)
            .find_map(|r| dav::prop_href(r, Ns::CalDav, "calendar-home-set"))
            .ok_or_else(|| Error::NotFound("the account has no calendar home".into()))?;
        let home = in_site(&principal, home, &candidate.site)?;
        let quirks = home.host_str().and_then(provider_of).map_or(
            Quirks {
                may_miss_deletions: true,
                ..Quirks::default()
            },
            |p| p.quirks,
        );
        Ok(Found::Service(Service {
            home,
            principal,
            from: candidate.from,
            quirks,
        }))
    }

    async fn srv(&self, domain: &str) -> Option<Candidate> {
        let mut records = self.net.srv(&format!("_caldavs._tcp.{domain}")).await;
        // RFC 2782: the lowest priority first, the highest weight first among equals.
        records.sort_by_key(|r| (r.priority, std::cmp::Reverse(r.weight)));
        let record = records.into_iter().next()?;
        // A target of "." (empty here) or port 0: the domain has no CalDAV service.
        if record.port == 0 || !is_host_name(&record.target) {
            return None;
        }
        let path = self
            .net
            .txt(&format!("_caldavs._tcp.{domain}"))
            .await
            .iter()
            .find_map(|t| t.strip_prefix("path=").map(str::to_owned))
            .filter(|p| p.starts_with('/'))
            .unwrap_or_else(|| "/.well-known/caldav".into());
        let url = Url::parse(&format!("https://{}:{}{path}", record.target, record.port)).ok()?;
        // The check runs on the host the request goes to, not on the record's text.
        let host = url.host_str()?.to_owned();
        let verified = below(&host, domain);
        Some(Candidate {
            url,
            from: Step::Srv,
            verified,
            site: if verified {
                domain.into()
            } else {
                site_of(&host)
            },
        })
    }

    /// A PROPFIND Depth 0 that follows redirects inside the candidate's site. The password
    /// goes to an origin only after it answered 401 (Thunderbird does the same).
    async fn follow(
        &self,
        url: &Url,
        props: &str,
        candidate: &Candidate,
        challenged: &mut HashSet<String>,
    ) -> Result<Reply> {
        let mut url = url.clone();
        let mut redirects = 0;
        loop {
            let origin = url.origin().ascii_serialization();
            let password = challenged.contains(&origin);
            let answer = self
                .dav
                .propfind(&url, Depth::Zero, props, Ask::discovery(password))
                .await?;
            if answer.status == StatusCode::UNAUTHORIZED && !password {
                challenged.insert(origin);
                continue;
            }
            if answer.status.is_redirection() {
                redirects += 1;
                if redirects > MAX_REDIRECTS {
                    return Err(error::moved());
                }
                let next = answer
                    .headers
                    .get(LOCATION)
                    .and_then(|l| l.to_str().ok())
                    .and_then(|l| url.join(l).ok())
                    .filter(|n| {
                        n.scheme() == "https"
                            || (crate::is_loopback_http(&url) && n.origin() == url.origin())
                    })
                    .ok_or_else(error::moved)?;
                let host = next.host_str().unwrap_or_default().to_owned();
                if next.origin() == url.origin() || below(&host, &candidate.site) {
                    url = next;
                    continue;
                }
                return Ok(Reply::OffSite(Candidate {
                    url: next,
                    from: candidate.from,
                    verified: false,
                    site: site_of(&host),
                }));
            }
            if !answer.is_success() {
                return Err(dav::failure(&answer));
            }
            // A web page (a 200 with HTML) is not a CalDAV server: try the next step.
            return match dav::multistatus(&answer) {
                Ok(multistatus) => Ok(Reply::Answer(url, multistatus)),
                Err(_) => Err(Error::NotFound("no CalDAV server answered here".into())),
            };
        }
    }
}

fn provider_of(host: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| below(host, p.site))
}

/// The site a host outside the address's site may use: its provider's site, else itself.
fn site_of(host: &str) -> String {
    provider_of(host).map_or_else(|| host.to_owned(), |p| p.site.to_owned())
}

/// `href` on `base`, if it is HTTPS on `site` or a host below it (or same-origin loopback HTTP).
fn in_site(base: &Url, href: &str, site: &str) -> Result<Url> {
    let url = base.join(href).map_err(|_| error::unreadable())?;
    let loopback_ok = crate::is_loopback_http(base) && url.origin() == base.origin();
    let https_ok = url.scheme() == "https" && url.host_str().is_some_and(|h| below(h, site));
    if !https_ok && !loopback_ok {
        return Err(error::other_host());
    }
    Ok(url)
}

/// `host` is `site` or a name below it.
fn below(host: &str, site: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host == site || host.strip_suffix(site).is_some_and(|h| h.ends_with('.'))
}

/// Letters, digits, `-` and dots between labels: nothing a URL parser reads as a path or a
/// port.
fn is_host_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .split('.')
            .all(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

fn domain_of(address: &str) -> Option<String> {
    let (_, domain) = address.trim().rsplit_once('@')?;
    let domain = domain.trim_end_matches('.').to_ascii_lowercase();
    (domain.contains('.') && is_host_name(&domain)).then_some(domain)
}

/// The error when no start point gave a home: `Offline` when nothing answered; else `Auth`
/// when a host refused the password; else the first refusal that says why; else `NotFound`.
fn not_found(errors: Vec<Error>) -> Error {
    if !errors.is_empty() && errors.iter().all(|e| matches!(e, Error::Offline(_))) {
        return errors.into_iter().next().unwrap_or_else(none_found);
    }
    if let Some(auth) = errors.iter().find(|e| matches!(e, Error::Auth(_))) {
        return auth.clone();
    }
    errors
        .into_iter()
        .find(|e| !matches!(e, Error::Offline(_) | Error::NotFound(_)))
        .unwrap_or_else(none_found)
}

fn none_found() -> Error {
    Error::NotFound("no CalDAV server found for this address".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn below_matches_the_site_and_its_subdomains_only() {
        assert!(below("icloud.com", "icloud.com"));
        assert!(below("p34-caldav.icloud.com", "icloud.com"));
        assert!(below("P34-CALDAV.ICLOUD.COM", "icloud.com"));
        assert!(!below("evilicloud.com", "icloud.com"));
        assert!(!below("icloud.com.evil.test", "icloud.com"));
        assert!(!below("com", "icloud.com"));
    }

    #[test]
    fn a_domain_comes_only_from_a_full_address() {
        assert_eq!(
            domain_of(" Lina@Example.COM ").as_deref(),
            Some("example.com")
        );
        assert_eq!(domain_of("lina"), None);
        assert_eq!(domain_of("lina@localhost"), None);
        assert_eq!(domain_of("lina@exa mple.com"), None);
        assert_eq!(domain_of("lina@example.com/x"), None);
    }

    #[test]
    fn a_typed_address_is_https_on_a_host_name_and_keeps_its_site() {
        let typed = |url: &str| Candidate::typed(url).map(|c| (c.0.url.to_string(), c.0.site));
        assert_eq!(
            typed(" https://dav.north.example/cal/ "),
            Some((
                "https://dav.north.example/cal/".into(),
                "dav.north.example".into()
            ))
        );
        // A provider's host keeps the provider's site: iCloud's home is on a partition host.
        assert_eq!(
            typed("https://caldav.icloud.com").map(|t| t.1),
            Some("icloud.com".into())
        );
        for refused in [
            "http://dav.north.example/",
            "dav.north.example",
            "https://user@/",
            "",
            "webcal://x.example/",
        ] {
            assert_eq!(typed(refused), None, "{refused}");
        }
    }

    #[test]
    fn a_host_name_has_no_url_syntax() {
        assert!(is_host_name("dav.example.com"));
        assert!(is_host_name("p34-caldav.icloud.com"));
        assert!(!is_host_name(""));
        assert!(!is_host_name("evil.com\\/.example.com"));
        assert!(!is_host_name("evil.com:443.example.com"));
        assert!(!is_host_name("a..example.com"));
        assert!(!is_host_name("user@example.com"));
    }

    #[test]
    fn an_href_outside_the_site_or_on_plain_http_is_refused() {
        let base = Url::parse("https://caldav.icloud.com/").unwrap();
        let home = in_site(
            &base,
            "https://p34-caldav.icloud.com:443/1/calendars/",
            "icloud.com",
        );
        assert_eq!(home.unwrap().host_str(), Some("p34-caldav.icloud.com"));
        assert!(in_site(&base, "/1/principal/", "icloud.com").is_ok());
        assert!(in_site(&base, "https://evil.example.net/", "icloud.com").is_err());
        assert!(in_site(&base, "http://p34-caldav.icloud.com/", "icloud.com").is_err());
    }

    /// A service saved before discovery stored its quirks gets the provider's by the home's
    /// host: an iCloud calendar reads with one GET at a time, not with a multiget (a 500).
    #[test]
    fn quirks_missing_from_discovered_come_from_the_home_host() {
        let icloud = Url::parse("https://p34-caldav.icloud.com/1234/calendars/").unwrap();
        let other = Url::parse("https://dav.example.com/calendars/").unwrap();
        let none = serde_json::json!({});
        let quirks = Quirks::from_discovered(&none, &icloud);
        assert!(quirks.one_get_at_a_time && quirks.auth_error_for_missing);
        assert_eq!(Quirks::from_discovered(&none, &other), Quirks::default());
        let unreadable = serde_json::json!({"quirks": "multiget"});
        assert!(Quirks::from_discovered(&unreadable, &icloud).one_get_at_a_time);
        let saved = serde_json::json!({"quirks": {"may_miss_deletions": true}});
        let quirks = Quirks::from_discovered(&saved, &icloud);
        assert!(quirks.may_miss_deletions && !quirks.one_get_at_a_time);
    }

    #[test]
    fn loopback_http_is_allowed_for_local_radicale_only() {
        for url in [
            "http://localhost:5232/",
            "http://127.0.0.1:5232/admin/",
            "http://[::1]:5232/",
            "https://chronos.example.com/",
            "https://chronos.example.com:5232/admin/",
        ] {
            assert!(Candidate::typed(url).is_some(), "expected ok: {url}");
        }
        assert!(crate::is_loopback_http(
            &Url::parse("http://127.0.0.1:5232/").unwrap()
        ));
        assert!(crate::is_loopback_http(
            &Url::parse("http://localhost:5232/").unwrap()
        ));
        assert!(crate::is_loopback_http(
            &Url::parse("http://[::1]:5232/").unwrap()
        ));
        assert!(!crate::is_loopback_http(
            &Url::parse("http://dav.north.example/").unwrap()
        ));
        assert!(!crate::is_loopback_http(
            &Url::parse("https://127.0.0.1:5232/").unwrap()
        ));
        let base = Url::parse("http://127.0.0.1:5232/").unwrap();
        assert!(in_site(&base, "/admin/", "127.0.0.1").is_ok());
        assert!(in_site(&base, "http://127.0.0.1:9999/admin/", "127.0.0.1").is_err());
        assert!(in_site(&base, "http://evil.example.net/admin/", "127.0.0.1").is_err());
    }
}
