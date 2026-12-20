//! The WebDAV layer: one HTTPS request on this crate's `Http`, with Basic auth (or an OAuth
//! bearer token) when the caller asks for it (discovery asks only after a 401), the multistatus
//! answer as a tree, and the helpers that read its responses.

use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;

pub use hyperbox_core::contract::source::PasswordSource;
use hyperbox_core::contract::source::TokenSource;
use hyperbox_core::contract::{Error, Result};
use hyperbox_net::{Answer, Budget, ErrorStatusHook, Gate, Http, Lane, Limiter};
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue, IF_MATCH, IF_NONE_MATCH, LOCATION};
use reqwest::{Method, StatusCode, Url};

use crate::error;
use crate::net::Net;
use crate::xml::{self, Element, Ns};

/// No CalDAV provider publishes a quota; this keeps one account to a polite rate.
const BUDGET: Budget = Budget {
    rate: 10.0,
    min_rate: 2.0,
    burst: 20.0,
};

/// The user name and the app password (or the OAuth token source). This crate never logs or
/// shows either.
#[derive(Clone)]
pub struct Credentials {
    user: String,
    password: Password,
}

#[derive(Clone)]
enum Password {
    /// The password a person typed for discovery.
    Typed(String),
    /// Read before each request that sends it, and never kept (ADR 0016 D7).
    Source(Arc<dyn PasswordSource>),
    /// An access token for each request, sent as `Bearer` (Fastmail).
    Bearer(Arc<dyn TokenSource>),
}

/// What one request sends.
enum Secret<'a> {
    Basic(Cow<'a, str>),
    Bearer(String),
}

impl Credentials {
    pub fn new(user: impl Into<String>, password: impl Into<String>) -> Self {
        Self {
            user: user.into(),
            password: Password::Typed(password.into()),
        }
    }

    /// A stored account: the password is read from `source` for each request.
    pub fn from_source(user: impl Into<String>, source: Arc<dyn PasswordSource>) -> Self {
        Self {
            user: user.into(),
            password: Password::Source(source),
        }
    }

    /// A stored account that signs in with OAuth: each request gets an access token from
    /// `tokens`.
    pub fn bearer(user: impl Into<String>, tokens: Arc<dyn TokenSource>) -> Self {
        Self {
            user: user.into(),
            password: Password::Bearer(tokens),
        }
    }

    async fn secret(&self) -> Result<Secret<'_>> {
        match &self.password {
            Password::Typed(password) => Ok(Secret::Basic(Cow::Borrowed(password))),
            Password::Source(source) => source.password().await.map(|p| Secret::Basic(p.into())),
            Password::Bearer(tokens) => tokens.access_token().await.map(Secret::Bearer),
        }
    }
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credentials { .. }")
    }
}

/// The body limit of a discovery or calendar-list answer.
const SMALL: usize = 1 << 20;
/// The body limit of an answer that grows with the calendar: a listing, a sync answer, a
/// page of 100 objects.
const LARGE: usize = 32 << 20;

/// How one request goes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ask {
    lane: Lane,
    /// Send the password. Discovery sends it only after a challenge.
    password: bool,
    max: usize,
}

impl Ask {
    /// A discovery request: a person waits.
    pub(crate) const fn discovery(password: bool) -> Self {
        Self {
            lane: Lane::Now,
            password,
            max: SMALL,
        }
    }

    /// A sync request whose answer stays small (the calendar list, a ctag, one href).
    pub(crate) const SMALL: Self = Self {
        lane: Lane::Sync,
        password: true,
        max: SMALL,
    };

    /// A sync request whose answer grows with the calendar.
    pub(crate) const LARGE: Self = Self {
        lane: Lane::Sync,
        password: true,
        max: LARGE,
    };

    /// A write a person made, and the small read that settles it (an etag).
    pub(crate) const WRITE: Self = Self {
        lane: Lane::Now,
        password: true,
        max: SMALL,
    };

    /// The server's copy of one object after a write: it can hold inline attachments.
    pub(crate) const COPY: Self = Self {
        lane: Lane::Now,
        password: true,
        max: LARGE,
    };
}

/// The precondition of a write (RFC 7232).
#[derive(Debug, Clone, Copy)]
pub(crate) enum Condition<'a> {
    /// `If-None-Match: *`: no object may be at the href.
    Absent,
    /// `If-Match`: the object's etag is still this one.
    Matches(&'a str),
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Depth {
    Zero,
    One,
}

pub(crate) struct Dav {
    http: Http,
    net: Arc<dyn Net>,
    credentials: Credentials,
    gate: Gate,
}

impl Dav {
    /// The user name the account signs in with: its address on the providers this crate knows.
    pub(crate) fn user(&self) -> &str {
        &self.credentials.user
    }

    pub(crate) fn new(net: Arc<dyn Net>, credentials: Credentials) -> Result<Self> {
        // HTTPS-or-loopback is checked in `send_with` before any request leaves the process, so
        // local loopback Radicale instances work over plain HTTP while remote hosts stay HTTPS.
        let http = Http::builder()
            .https_only(false)
            .build(Arc::new(Limiter::new(BUDGET)), ErrorStatusHook(error::busy))
            .map_err(error::from_transport)?;
        Ok(Self {
            http,
            net,
            credentials,
            gate: Gate::default(),
        })
    }

    /// One request. Every whole answer is `Ok`, whatever its status. `Http` sends HTTPS only:
    /// the password never goes in plain text. A same-origin redirect that only adds the
    /// trailing slash of a collection is followed once.
    pub(crate) async fn send(
        &self,
        method: Method,
        url: &Url,
        depth: Option<Depth>,
        body: Option<String>,
        ask: Ask,
    ) -> Result<Answer> {
        let mut headers = HeaderMap::new();
        if let Some(depth) = depth {
            let value = match depth {
                Depth::Zero => "0",
                Depth::One => "1",
            };
            headers.insert("Depth", HeaderValue::from_static(value));
        }
        let body = body.map(|b| ("application/xml; charset=utf-8", b));
        let answer = self
            .send_once(method.clone(), url, headers.clone(), body.clone(), ask)
            .await?;
        if let Some(slashed) = slash_redirect(url, &answer) {
            return self.send_once(method, &slashed, headers, body, ask).await;
        }
        Ok(answer)
    }

    /// A PUT or a DELETE of one object under `condition`. It follows no redirect: a write is
    /// sent once.
    pub(crate) async fn write(
        &self,
        method: Method,
        url: &Url,
        condition: Condition<'_>,
        ics: Option<&str>,
    ) -> Result<Answer> {
        let mut headers = HeaderMap::new();
        match condition {
            Condition::Absent => {
                headers.insert(IF_NONE_MATCH, HeaderValue::from_static("*"));
            }
            Condition::Matches(etag) => {
                let etag = HeaderValue::from_str(etag).map_err(|_| error::bad_etag())?;
                headers.insert(IF_MATCH, etag);
            }
        }
        let body = ics.map(|ics| ("text/calendar; charset=utf-8", ics.to_owned()));
        self.send_once(method, url, headers, body, Ask::WRITE).await
    }

    /// One request. A refused access token is refreshed once through the account's [`Gate`]
    /// (`TokenSource::invalidate`); a second 401 is invalidated and returned.
    async fn send_once(
        &self,
        method: Method,
        url: &Url,
        headers: HeaderMap,
        body: Option<(&'static str, String)>,
        ask: Ask,
    ) -> Result<Answer> {
        let pass = self.gate.pass().await;
        let secret = if ask.password {
            Some(self.credentials.secret().await?)
        } else {
            None
        };
        let answer = self
            .send_with(
                method.clone(),
                url,
                headers.clone(),
                body.clone(),
                ask,
                secret.as_ref(),
            )
            .await?;
        match (secret, &self.credentials.password) {
            (Some(Secret::Bearer(token)), Password::Bearer(tokens)) if answer.refresh => {
                let fresh = self
                    .gate
                    .refresh(pass, || tokens.invalidate(&token), || tokens.access_token())
                    .await?;
                let second = self
                    .send_with(
                        method,
                        url,
                        headers,
                        body,
                        ask,
                        Some(&Secret::Bearer(fresh.clone())),
                    )
                    .await?;
                if second.refresh {
                    tokens.invalidate(&fresh);
                }
                Ok(second)
            }
            _ => Ok(answer),
        }
    }

    /// One request with the resolved secret.
    async fn send_with(
        &self,
        method: Method,
        url: &Url,
        headers: HeaderMap,
        body: Option<(&'static str, String)>,
        ask: Ask,
        secret: Option<&Secret<'_>>,
    ) -> Result<Answer> {
        if !self.net.plain_http() && url.scheme() != "https" && !crate::is_loopback_http(url) {
            return Err(error::plain_http());
        }
        self.http.limiter().take(1, ask.lane).await;
        let mut req = self
            .http
            .request(method, self.net.route(url))
            .headers(headers);
        match secret {
            Some(Secret::Basic(password)) => {
                req = req.basic_auth(&self.credentials.user, Some(password.as_ref()));
            }
            Some(Secret::Bearer(access)) => {
                req = req.bearer_auth(access);
            }
            None => {}
        }
        if let Some((content_type, body)) = body {
            req = req.header(CONTENT_TYPE, content_type).body(body);
        }
        let answer = self
            .http
            .send_limited(req, None, ask.max)
            .await
            .map_err(error::from_transport)?;
        if answer.status == StatusCode::TOO_MANY_REQUESTS {
            self.http.limiter().slow_down().await;
        }
        Ok(answer)
    }

    pub(crate) async fn propfind(
        &self,
        url: &Url,
        depth: Depth,
        props: &str,
        ask: Ask,
    ) -> Result<Answer> {
        let body = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:cs="http://calendarserver.org/ns/" xmlns:a="http://apple.com/ns/ical/"><d:prop>{props}</d:prop></d:propfind>"#
        );
        self.send(method("PROPFIND"), url, Some(depth), Some(body), ask)
            .await
    }
}

/// The URL of a same-origin redirect that only adds a trailing slash.
fn slash_redirect(url: &Url, answer: &Answer) -> Option<Url> {
    if !answer.status.is_redirection() || url.path().ends_with('/') {
        return None;
    }
    let location = answer.headers.get(LOCATION)?.to_str().ok()?;
    let next = url.join(location).ok()?;
    (next.origin() == url.origin() && next.path() == format!("{}/", url.path())).then_some(next)
}

pub(crate) fn method(name: &'static str) -> Method {
    Method::from_bytes(name.as_bytes()).expect("a WebDAV method name is a valid token")
}

/// The multistatus of a successful answer; the error for any other answer.
pub(crate) fn multistatus(answer: &Answer) -> Result<Element> {
    if !answer.is_success() {
        return Err(failure(answer));
    }
    let root = xml::parse(&answer.body)?;
    if !root.is(Ns::Dav, "multistatus") {
        return Err(error::unreadable());
    }
    Ok(root)
}

/// The error for an answer that is not a success. A 3xx that reaches this point was not
/// followed: only discovery follows redirects inside the site, and [`Dav::send`] only the
/// trailing slash of a collection on the same origin.
pub(crate) fn failure(answer: &Answer) -> Error {
    if answer.too_large {
        return error::too_large();
    }
    if answer.status.is_redirection() {
        return error::moved();
    }
    error::from_status(answer.status, answer.busy)
}

/// The responses of a multistatus.
pub(crate) fn responses(multistatus: &Element) -> impl Iterator<Item = &Element> {
    multistatus.children(Ns::Dav, "response")
}

/// The `DAV:href` of a response.
pub(crate) fn href(response: &Element) -> Option<&str> {
    response
        .child(Ns::Dav, "href")
        .map(Element::text)
        .filter(|h| !h.is_empty())
}

/// The code of a `DAV:status` line (`HTTP/1.1 404 Not Found`).
pub(crate) fn status(element: &Element) -> Option<StatusCode> {
    let line = element.child(Ns::Dav, "status")?.text();
    let code = line.split_whitespace().nth(1)?.parse().ok()?;
    StatusCode::from_u16(code).ok()
}

/// A property of a response, from a `propstat` whose status is 2xx.
pub(crate) fn prop<'a>(response: &'a Element, ns: Ns, name: &str) -> Option<&'a Element> {
    response
        .children(Ns::Dav, "propstat")
        .filter(|p| status(p).is_some_and(|s| s.is_success()))
        .filter_map(|p| p.child(Ns::Dav, "prop"))
        .find_map(|p| p.child(ns, name))
}

/// XML text for a request body.
pub(crate) fn escape(text: &str) -> std::borrow::Cow<'_, str> {
    quick_xml::escape::escape(text)
}

/// The `DAV:href` inside a property (`current-user-principal`, `calendar-home-set`).
pub(crate) fn prop_href<'a>(response: &'a Element, ns: Ns, name: &str) -> Option<&'a str> {
    href(prop(response, ns, name)?)
}

/// `href` on `base`, if it stays on `base`'s origin. A server that names another host gets no
/// request with the password.
pub(crate) fn same_origin(base: &Url, href: &str) -> Result<Url> {
    let url = base.join(href).map_err(|_| error::unreadable())?;
    if url.origin() != base.origin() {
        return Err(error::other_host());
    }
    Ok(url)
}
