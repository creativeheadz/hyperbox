//! Hyperbox backends: the composition root (docs/adr/0016 D1). [`Backends::build`] reads an
//! Account record (its profile, its mail, submit and calendar services, and their credentials)
//! and makes the [`Session`] the sync engine runs. Each part reads its secret through
//! [`Secrets`] at each sign-in and never keeps it (D7); a missing secret is `Error::Auth`, and
//! no error text holds a secret. A calendar record Hyperbox cannot use builds no calendar part,
//! and mail still syncs (D4). A Microsoft calendar (Graph) reads the Account's one refresh
//! token through the same token source as its mail and sending: one secret, one pause. Every
//! Graph client of an Account (its mail and sending on Graph, its calendar, a week read, the
//! send fallback) shares one [`MailboxLimit`]: Microsoft counts 4 requests in flight per
//! mailbox.
//!
//! The app keeps the UI bridge: sign-in flows, setup and the week refresh. They put new grants
//! in place here ([`Backends::signed_in`], [`GoogleCalendars::lock_readers`]).

mod alias_relay;
mod consent;
mod fallback;
mod fastmail;
mod google;
mod google_calendar;
mod microsoft;
mod pins;
mod window;

use std::cell::OnceCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use hyperbox_auth::{MICROSOFT_GRAPH, MICROSOFT_GRAPH_MAIL, Resource, SecretKind, Secrets, Tokens};
use hyperbox_caldav::{CalDav, Net, Quirks, SystemNet};
use hyperbox_core::contract::calendar::CalendarSource;
use hyperbox_core::contract::model::{
    Account, AccountId, CalendarBackend, CredentialRef, GrantId, Issuer, MailBackend, ProfileId,
    ServiceConfig, SubmitBackend,
};
use hyperbox_core::contract::session::Session;
use hyperbox_core::contract::source::{
    Action, Applied, Changes, DeltaKind, MailCapabilities, MailSource, MailSubmission,
    PasswordSource, PushKind, RemoteFolder, SentCopy, SyncCursor, TokenSource,
};
use hyperbox_core::contract::{BoxFuture, Error, Result};
use hyperbox_gmail::{DEFAULT_BASE_URL, GmailSource, SendAs};
use hyperbox_graph::{ConsentPage, Graph, GraphMail, MailboxLimit};
use hyperbox_imap::setup::gmail_settings;
use hyperbox_imap::{Credentials, ImapSettings, ImapSource, Sasl, SmtpSubmission};
use hyperbox_jmap::Jmap;
use url::Url;

use alias_relay::AliasRelaySubmission;
use consent::{Consent, GraphSubmission};
use fallback::FallbackSubmission;
pub use fastmail::{Fastmail, fastmail_settings};
use google::{AccountTokens, ResourceTokens};
pub use google::{ClientUnavailable, Google, signs_in_with_google};
pub use google_calendar::{GoogleCalendars, ReadSession, Readers, Writers};
use hyperbox_imap::Fingerprint;
pub use microsoft::{
    GRAPH_HOST, Microsoft, microsoft_profile, microsoft_settings, signed_in_profile,
    signs_in_with_microsoft,
};
use pins::AccountPins;
pub use pins::{CERTIFICATE, Pinned, record_certificate};
pub use window::{SYNC_DAYS, SyncWindow};

/// Makes the backends of each Account and keeps what outlives one build: each OAuth
/// Account's token source and the Google Calendar sessions.
pub struct Backends {
    /// The keyring; `None` in the demo, which builds nothing.
    secrets: Option<Arc<dyn Secrets>>,
    /// A fixed Google (fake servers in tests); `None` reads the configuration when needed.
    google: Option<Google>,
    /// A fixed Microsoft (a fake token server in tests); `None` reads the configuration.
    microsoft: Option<Microsoft>,
    /// Fastmail's sign-in (a fake authorization server in tests).
    fastmail: Fastmail,
    /// The token source of each OAuth Account whose loop runs.
    tokens: Mutex<HashMap<AccountId, Arc<AccountTokens>>>,
    /// Each Microsoft Account whose SMTP AUTH is off sends through Graph until the process
    /// ends (`fallback.rs`).
    smtp_off: Mutex<HashMap<AccountId, Arc<AtomicBool>>>,
    /// The pinned certificates of each Account with a server on this computer (`pins.rs`).
    pins: Mutex<HashMap<AccountId, Arc<AccountPins>>>,
    /// Microsoft's limits of each Account's mailbox, shared by every Graph client of it.
    graph_limits: Mutex<HashMap<AccountId, MailboxLimit>>,
    /// Where Graph requests go instead of Graph: a test fake's origin.
    #[cfg(any(test, feature = "fake"))]
    graph_origin: Option<String>,
    calendars: Arc<GoogleCalendars>,
    /// What CalDAV requests go through: the system, or a fake in tests. Made on first use,
    /// because the system resolver reads its configuration from disk.
    caldav_net: OnceLock<Arc<dyn Net>>,
}

impl Backends {
    pub fn new(secrets: Option<Arc<dyn Secrets>>, google: Option<Google>) -> Self {
        Self {
            calendars: Arc::new(GoogleCalendars::new(secrets.clone(), google.clone())),
            secrets,
            google,
            microsoft: None,
            fastmail: Fastmail::issuer(),
            tokens: Mutex::default(),
            smtp_off: Mutex::default(),
            pins: Mutex::default(),
            graph_limits: Mutex::default(),
            #[cfg(any(test, feature = "fake"))]
            graph_origin: None,
            caldav_net: OnceLock::new(),
        }
    }

    /// Graph requests go to `origin` (a `FakeGraph`), also over plain HTTP.
    #[cfg(any(test, feature = "fake"))]
    pub fn with_graph_origin(mut self, origin: &str) -> Self {
        self.graph_origin = Some(origin.to_owned());
        self
    }

    /// CalDAV requests go through `net` (the conformance fake).
    pub fn with_caldav_net(self, net: Arc<dyn Net>) -> Self {
        let _ = self.caldav_net.set(net);
        self
    }

    /// Microsoft sign-in and refresh go to `microsoft` (a fake token server).
    pub fn with_microsoft(mut self, microsoft: Microsoft) -> Self {
        self.microsoft = Some(microsoft);
        self
    }

    /// Fastmail refresh goes to `fastmail` (a fake authorization server).
    pub fn with_fastmail(mut self, fastmail: Fastmail) -> Self {
        self.fastmail = fastmail;
        self
    }

    /// The network CalDAV goes through: the system's, or a fake one in tests.
    pub fn caldav_net(&self) -> Arc<dyn Net> {
        Arc::clone(
            self.caldav_net
                .get_or_init(|| Arc::new(SystemNet::new()) as Arc<dyn Net>),
        )
    }

    /// Google, for sign-in: the fixed one, else the client from the configuration.
    pub fn google(&self) -> std::result::Result<Google, ClientUnavailable> {
        Google::resolve(&self.google)
    }

    /// Microsoft, for sign-in: the fixed one, else the client from the configuration.
    pub fn microsoft(&self) -> std::result::Result<Microsoft, ClientUnavailable> {
        Microsoft::resolve(&self.microsoft)
    }

    /// The Google Calendar sessions, for the app's calendar sign-in and week refresh.
    pub fn calendars(&self) -> &GoogleCalendars {
        &self.calendars
    }

    /// How the Account reads, sends and reads its calendar. An Account whose record Hyperbox
    /// cannot use (no server, a sign-in not built yet) gets `Error::Invalid`: it never connects.
    /// Without a Google or Microsoft client such an Account still builds: its loop reports
    /// sign-in needed.
    pub fn build(&self, account: &Account) -> Result<Session> {
        let plan = Plan::of(account)?;
        let secrets = self
            .secrets
            .clone()
            .ok_or_else(|| Error::Invalid("The demo cannot sign in to accounts.".into()))?;
        let oauth = OnceCell::new();
        let account_tokens = || {
            oauth
                .get_or_init(|| self.account_tokens(account, &secrets))
                .clone()
        };
        let tokens = || account_tokens() as Arc<dyn TokenSource>;
        let (mail, submit): (Arc<dyn MailSource>, Arc<dyn MailSubmission>) = match plan.mail {
            Mail::GmailRest { window } => {
                let api = self.google().map_or(DEFAULT_BASE_URL.to_owned(), |g| g.api);
                let source = GmailSource::new(tokens(), &api)?;
                let source = Arc::new(match window {
                    SyncWindow::Days(days) => source.with_window(days),
                    SyncWindow::All => source,
                });
                (source.clone(), source)
            }
            Mail::ImapSmtp {
                settings,
                sign_in,
                gmail,
                window,
            } => {
                let credentials = match sign_in.sasl() {
                    None => Credentials::Password(Arc::new(KeyringPassword {
                        secrets: Arc::clone(&secrets),
                        account: account.id,
                        kind: SecretKind::Password,
                    })),
                    Some(sasl) => Credentials::OAuth(tokens(), sasl),
                };
                let pins = self.pins(account, &settings);
                let mut smtp = SmtpSubmission::new(&settings, credentials.clone())
                    .with_envelope_sender(&account.address);
                if let Some(pins) = &pins {
                    smtp = smtp.with_pin(Arc::clone(pins.get(Pinned::Submit)));
                }
                let smtp = Arc::new(smtp);
                let submission = match sign_in {
                    SignIn::Microsoft => self.graph_fallback(account, smtp, account_tokens())?,
                    SignIn::Google => {
                        let api = self.google().map_or(DEFAULT_BASE_URL.to_owned(), |g| g.api);
                        let gmail = Arc::new(GmailSource::new(tokens(), &api)?);
                        Arc::new(AliasRelaySubmission::new(smtp, gmail, &account.address))
                    }
                    SignIn::Password | SignIn::Fastmail => smtp,
                };
                let mut source = ImapSource::new(settings, credentials).with_limits(
                    &account.semantics,
                    hyperbox_providers::of_account(account).imap_limits,
                );
                if let Some(pins) = &pins {
                    source = source.with_pin(Arc::clone(pins.get(Pinned::Mail)));
                }
                if gmail {
                    source = source.with_gmail_extensions();
                }
                let source = match window {
                    SyncWindow::Days(days) => source.with_window(days),
                    SyncWindow::All => source,
                };
                (Arc::new(source), submission)
            }
            Mail::Jmap { session, window } => {
                let password = Arc::new(KeyringPassword {
                    secrets: Arc::clone(&secrets),
                    account: account.id,
                    kind: SecretKind::Password,
                });
                let sign_in = hyperbox_jmap::SignIn::Password {
                    user: account.address.clone(),
                    password,
                };
                // No pinned hosts: a password goes only to the session's own site and port.
                let mut jmap = Jmap::new(sign_in, &session, &[])?;
                if let SyncWindow::Days(days) = window {
                    jmap = jmap.with_window(days);
                }
                // A CalDAV calendar on the JMAP server: its push stream says the calendar's
                // changes too, and the calendar needs no timed refresh.
                let session_host = Url::parse(&session).ok();
                let session_host = session_host.as_ref().and_then(Url::host_str);
                if let Some(Calendar::CalDav { home, .. }) = &plan.calendar
                    && home.host_str() == session_host
                {
                    jmap = jmap.with_calendar_push();
                }
                let jmap = Arc::new(jmap);
                (jmap.clone(), jmap)
            }
            Mail::Graph { window } => {
                let mail = self.graph_mail(account, account_tokens())?;
                let consent = self.consent(account, account_tokens());
                let mail = Arc::new(match window {
                    SyncWindow::Days(days) => mail.with_window(days),
                    SyncWindow::All => mail,
                });
                let submission = Arc::new(GraphSubmission {
                    inner: mail.clone(),
                    consent,
                });
                (mail, submission)
            }
            Mail::None => {
                let none = Arc::new(NoMail);
                (none.clone(), none)
            }
        };
        Ok(Session {
            mail,
            submit,
            calendar: plan.calendar.and_then(|calendar| {
                self.calendar_part(calendar, account, || Some(account_tokens()))
            }),
        })
    }

    /// SMTP, then Graph's `sendMail` when the tenant turned SMTP AUTH off. The Graph token
    /// goes only to `graph.microsoft.com` (`Backends::graph`).
    fn graph_fallback(
        &self,
        account: &Account,
        smtp: Arc<dyn MailSubmission>,
        tokens: Arc<AccountTokens>,
    ) -> Result<Arc<dyn MailSubmission>> {
        let graph = self
            .graph(account, Arc::clone(&tokens))
            .map_err(|e| Error::Invalid(format!("Hyperbox cannot send through Microsoft: {e}")))?;
        let smtp_off = lock(&self.smtp_off).entry(account.id).or_default().clone();
        Ok(Arc::new(FallbackSubmission {
            primary: smtp,
            secondary: Arc::new(graph),
            smtp_off,
            consent: self.consent(account, tokens),
        }))
    }

    /// What fixes a Graph call that Microsoft refused for want of consent (`consent.rs`):
    /// `tokens` say whether the account is a personal one.
    fn consent(&self, account: &Account, tokens: Arc<AccountTokens>) -> Consent {
        let admin = self
            .microsoft()
            .ok()
            .and_then(|m| m.oauth.admin_consent_url())
            .map(String::from);
        Consent::of(&account.address, admin, Some(tokens))
    }

    /// The help page of a mail sync or calendar call that Microsoft refused for want of
    /// consent: the admin-consent page for a work or school account, as a send's.
    fn consent_page(&self, account: &Account, tokens: Arc<AccountTokens>) -> ConsentPage {
        let consent = self.consent(account, tokens);
        Arc::new(move || consent.page())
    }

    /// The Account's Graph client: the Graph token goes only to `graph.microsoft.com`, and
    /// the mailbox's limit is the one every other Graph client of the Account takes.
    fn graph(&self, account: &Account, tokens: Arc<AccountTokens>) -> Result<Graph> {
        let page = self.consent_page(account, Arc::clone(&tokens));
        let (tokens, limit) = self.graph_parts(account, tokens);
        #[cfg(any(test, feature = "fake"))]
        if let Some(origin) = &self.graph_origin {
            return Graph::routed_with(tokens, origin, &limit)
                .map(|graph| graph.with_address(&account.address).with_consent_page(page));
        }
        Graph::new(tokens, &limit)
            .map(|graph| graph.with_address(&account.address).with_consent_page(page))
    }

    /// The Account's mail and sending on Graph, on the same token and limit as [`Self::graph`].
    fn graph_mail(&self, account: &Account, tokens: Arc<AccountTokens>) -> Result<GraphMail> {
        let page = self.consent_page(account, Arc::clone(&tokens));
        let (tokens, limit) = self.graph_parts(account, tokens);
        #[cfg(any(test, feature = "fake"))]
        if let Some(origin) = &self.graph_origin {
            return GraphMail::routed(tokens, origin, &limit)
                .map(|mail| mail.with_consent_page(page))
                .map_err(graph_failed);
        }
        GraphMail::new(tokens, &limit)
            .map(|mail| mail.with_consent_page(page))
            .map_err(graph_failed)
    }

    /// The Graph mail client of a Microsoft Account still on IMAP, for its move to Graph
    /// (docs/adr/0016): the token source of its running loop, with the scopes of an
    /// Account on Graph (`graph_resource`), and the mailbox's one limit. `Error::Invalid` for
    /// any other Account. A grant from before the move to Graph has no consent for `Mail.ReadWrite`: its
    /// refresh is refused, and the move waits for a new sign-in; IMAP and SMTP go on.
    pub fn graph_move(&self, account: &Account) -> Result<GraphMail> {
        if !moves_to_graph(account) {
            return Err(Error::Invalid(
                "Only a Microsoft account on IMAP moves to Graph.".into(),
            ));
        }
        let tokens = self
            .running_tokens(account)
            .ok_or_else(|| Error::Invalid("The demo cannot sign in to accounts.".into()))?;
        let on_graph = Account {
            mail: ServiceConfig::new(MailBackend::Graph, account.mail.credential.clone()),
            ..account.clone()
        };
        self.graph_mail(&on_graph, tokens)
    }

    /// The Graph token source and the mailbox's limit of the Account.
    fn graph_parts(
        &self,
        account: &Account,
        tokens: Arc<AccountTokens>,
    ) -> (Arc<ResourceTokens>, MailboxLimit) {
        let tokens = Arc::new(ResourceTokens {
            tokens,
            resource: graph_resource(account),
        });
        let limit = lock(&self.graph_limits)
            .entry(account.id)
            .or_default()
            .clone();
        (tokens, limit)
    }

    /// The Account's calendar: `None` until its calendar is connected, and in the demo. The
    /// engine's source and the app's week read outside the window both come from here. A Graph
    /// or CalDAV calendar is a new source on each call, so a week read never touches the
    /// engine source's memory of series; a Graph one takes the token source of the
    /// Account's running loop and the mailbox's shared limit.
    pub fn calendar(&self, account: &Account) -> Option<Arc<dyn CalendarSource>> {
        Plan::calendar(account).and_then(|calendar| {
            self.calendar_part(calendar, account, || self.running_tokens(account))
        })
    }

    fn calendar_part(
        &self,
        calendar: Calendar,
        account: &Account,
        tokens: impl FnOnce() -> Option<Arc<AccountTokens>>,
    ) -> Option<Arc<dyn CalendarSource>> {
        match calendar {
            Calendar::Google => self.calendars.source(account.id, &account.address),
            Calendar::Graph => match self.graph(account, tokens()?) {
                Ok(source) => Some(Arc::new(source)),
                Err(e) => {
                    log::warn!("account {} cannot read its calendar: {e}", account.id.0);
                    None
                }
            },
            Calendar::CalDav {
                home,
                user,
                secret,
                quirks,
            } => {
                let credentials = match secret {
                    CalDavSecret::Keyring(kind) => {
                        let password = Arc::new(KeyringPassword {
                            secrets: self.secrets.clone()?,
                            account: account.id,
                            kind,
                        });
                        hyperbox_caldav::Credentials::from_source(user, password)
                    }
                    CalDavSecret::MailToken => hyperbox_caldav::Credentials::bearer(
                        user,
                        tokens()? as Arc<dyn TokenSource>,
                    ),
                };
                match CalDav::new(self.caldav_net(), credentials, home, quirks) {
                    Ok(source) => Some(Arc::new(source.with_address(&account.address))),
                    Err(e) => {
                        log::warn!("account {} cannot read its calendar: {e}", account.id.0);
                        None
                    }
                }
            }
        }
    }

    /// A sign-in (Google or Microsoft) of the Account ended with these tokens: its running loop
    /// takes them at once. `false` when no loop of the Account runs; a later
    /// [`Backends::build`] starts without them, so call this again after it.
    pub fn signed_in(&self, id: AccountId, tokens: Arc<Tokens>) -> bool {
        let running = lock(&self.tokens).get(&id).cloned();
        running.map(|current| current.replace(tokens)).is_some()
    }

    /// The Account's messages go through Graph's `sendMail`, because its tenant turned SMTP
    /// AUTH off (`fallback.rs`). No event says when this changes: read it again after a send.
    pub fn sends_through_graph(&self, id: AccountId) -> bool {
        lock(&self.smtp_off)
            .get(&id)
            .is_some_and(|off| off.load(Ordering::Relaxed))
    }

    /// The addresses Gmail sends the Google Account's mail from, with their names and
    /// signatures, read with the Account's mail grant. `Invalid` for another Account.
    pub async fn gmail_send_as(&self, account: &Account) -> Result<Vec<SendAs>> {
        if !signs_in_with_google(account) {
            return Err(Error::Invalid("This is not a Google account.".into()));
        }
        let tokens = self
            .running_tokens(account)
            .ok_or_else(|| Error::Invalid("The demo cannot sign in to accounts.".into()))?;
        let api = self.google().map_or(DEFAULT_BASE_URL.to_owned(), |g| g.api);
        GmailSource::new(tokens, &api)?.send_as().await
    }

    /// The Account's pins: the ones a build in this process made, else from its record. A
    /// kept pin can hold a certificate the record does not have yet.
    fn pins(&self, account: &Account, settings: &ImapSettings) -> Option<Arc<AccountPins>> {
        let mut pins = lock(&self.pins);
        if let Some(kept) = pins.get(&account.id) {
            return Some(Arc::clone(kept));
        }
        let made = Arc::new(AccountPins::of(account, settings)?);
        pins.insert(account.id, Arc::clone(&made));
        Some(made)
    }

    /// The certificates the Account's servers showed on their first connect, which its record
    /// does not keep yet: the app saves them with [`record_certificate`], then calls
    /// [`Backends::certificates_saved`].
    pub fn unsaved_certificates(&self, id: AccountId) -> Vec<(Pinned, Fingerprint)> {
        self.account_pins(id)
            .map_or_else(Vec::new, |pins| pins.each(|pin| pin.unsaved()))
    }

    pub fn certificates_saved(&self, id: AccountId, saved: &[(Pinned, Fingerprint)]) {
        if let Some(pins) = self.account_pins(id) {
            for (pinned, fingerprint) in saved {
                pins.get(*pinned).saved(*fingerprint);
            }
        }
    }

    /// The other certificates that refused connects showed (`Blocked::TrustChanged`).
    pub fn changed_certificates(&self, id: AccountId) -> Vec<(Pinned, Fingerprint)> {
        self.account_pins(id)
            .map_or_else(Vec::new, |pins| pins.each(|pin| pin.changed()))
    }

    /// The running loop trusts these certificates from now on. The app saves them in the
    /// record first, so a refused save trusts nothing.
    pub fn trust_certificates(&self, id: AccountId, trusted: &[(Pinned, Fingerprint)]) {
        if let Some(pins) = self.account_pins(id) {
            for (pinned, fingerprint) in trusted {
                pins.get(*pinned).trust(*fingerprint);
            }
        }
    }

    fn account_pins(&self, id: AccountId) -> Option<Arc<AccountPins>> {
        lock(&self.pins).get(&id).cloned()
    }

    /// Ends the Account's current grant before the keyring gets a new refresh token: a refresh
    /// in flight finishes first, and the old grant saves nothing after it (Microsoft rotates the
    /// refresh token on each refresh).
    pub async fn retire(&self, id: AccountId) {
        let running = lock(&self.tokens).get(&id).cloned();
        if let Some(tokens) = running {
            tokens.retire().await;
        }
    }

    /// Drops a removed (or half-added) Account's token source and calendar sessions. Its grant
    /// is retired first, so no refresh in flight saves a refresh token after the caller deletes
    /// the secret.
    pub async fn forget(&self, id: AccountId) {
        self.retire(id).await;
        lock(&self.tokens).remove(&id);
        lock(&self.smtp_off).remove(&id);
        lock(&self.pins).remove(&id);
        lock(&self.graph_limits).remove(&id);
        self.calendars.forget(id).await;
    }

    /// The token source of the Account's running loop, else a new one that the next loop
    /// replaces. `None` in the demo.
    fn running_tokens(&self, account: &Account) -> Option<Arc<AccountTokens>> {
        if let Some(tokens) = lock(&self.tokens).get(&account.id) {
            return Some(Arc::clone(tokens));
        }
        Some(self.account_tokens(account, self.secrets.as_ref()?))
    }

    /// The Account's token source from its issuer, kept so a new sign-in reaches its loop.
    fn account_tokens(&self, account: &Account, secrets: &Arc<dyn Secrets>) -> Arc<AccountTokens> {
        let (issuer, oauth) = match account.profile.issuer() {
            Some(Issuer::Microsoft) => ("Microsoft", self.microsoft().map(|m| m.oauth)),
            Some(Issuer::Fastmail) => ("Fastmail", self.fastmail.oauth(account)),
            Some(Issuer::Google) | None => ("Google", self.google().map(|g| g.oauth)),
        };
        let oauth = oauth.map_err(|e| {
            log::warn!("account {} cannot sign in: {e}", account.id.0);
            e.to_string()
        });
        let tokens = Arc::new(AccountTokens::new(
            account.id,
            Arc::clone(secrets),
            issuer,
            oauth,
        ));
        lock(&self.tokens).insert(account.id, Arc::clone(&tokens));
        tokens
    }
}

/// Whether the Account is a Microsoft one whose mail is still on IMAP: it moves to Graph once
/// ([`Backends::graph_move`]).
pub fn moves_to_graph(account: &Account) -> bool {
    signs_in_with_microsoft(account) && matches!(account.mail.backend, MailBackend::Imap(_))
}

/// The Graph scopes of the Account's refresh: with `Mail.ReadWrite` only when its mail is on
/// Graph. A grant of an Account on IMAP can be from before that scope, and Microsoft refuses a
/// refresh that asks for a scope the person did not allow.
fn graph_resource(account: &Account) -> &'static Resource {
    match account.mail.backend {
        MailBackend::Graph => &MICROSOFT_GRAPH_MAIL,
        MailBackend::Imap(_)
        | MailBackend::GmailRest
        | MailBackend::Jmap { .. }
        | MailBackend::None => &MICROSOFT_GRAPH,
    }
}

fn graph_failed(error: Error) -> Error {
    Error::Invalid(format!("Hyperbox cannot open Microsoft mail: {error}"))
}

/// What an Account record asks for, before anything is made.
#[derive(Debug, Clone, PartialEq)]
struct Plan {
    mail: Mail,
    calendar: Option<Calendar>,
}

/// How the Account reads and sends.
#[derive(Debug, Clone, PartialEq)]
enum Mail {
    /// The legacy Gmail REST API, which also sends: existing Accounts keep their ids and
    /// cursors.
    GmailRest { window: SyncWindow },
    /// IMAP reads, SMTP sends, with one sign-in. `settings.sent_copy`: the engine appends the
    /// Sent copy (the SMTP server keeps none). `gmail`: Gmail's IMAP extensions (labels).
    ImapSmtp {
        settings: ImapSettings,
        sign_in: SignIn,
        gmail: bool,
        window: SyncWindow,
    },
    /// Microsoft mail on Graph (docs/adr/0016, owner decision 2026-11-19): one `GraphMail`
    /// reads and sends, and Exchange keeps the Sent copy. Its first sync takes each folder
    /// newest first, inside the window.
    Graph { window: SyncWindow },
    /// JMAP reads and sends with the Account's password, the session at `session`; the
    /// server keeps the Sent copy.
    Jmap { session: String, window: SyncWindow },
    /// Standalone calendar account with no mail or submission service.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SignIn {
    /// The Account's password from the keyring.
    Password,
    /// The Account's Google refresh token from the keyring.
    Google,
    /// The Account's Microsoft refresh token from the keyring; its access token is for
    /// `outlook.office.com` (IMAP and SMTP), and a second one for `graph.microsoft.com` sends
    /// when the tenant turned SMTP AUTH off (`fallback.rs`).
    Microsoft,
    /// The Account's Fastmail refresh token from the keyring; one access token opens IMAP,
    /// SMTP (OAUTHBEARER) and CalDAV.
    Fastmail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Calendar {
    Google,
    /// The primary calendar on Microsoft Graph, with the mail's refresh token.
    Graph,
    /// The CalDAV home, the login name, what it signs in with, and the server's quirks as
    /// discovery saved them.
    CalDav {
        home: Url,
        user: String,
        secret: CalDavSecret,
        quirks: Quirks,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CalDavSecret {
    /// The keyring secret that holds its password.
    Keyring(SecretKind),
    /// The access token of the mail's sign-in (Fastmail).
    MailToken,
}

impl Plan {
    fn of(account: &Account) -> Result<Self> {
        if matches!(
            (&account.mail.backend, &account.submit.backend),
            (MailBackend::None, SubmitBackend::None)
        ) {
            let calendar = Self::calendar(account)
                .ok_or_else(|| Error::Invalid("A calendar account needs a calendar.".into()))?;
            return Ok(Self {
                mail: Mail::None,
                calendar: Some(calendar),
            });
        }
        let sign_in = SignIn::of(account.profile, &account.mail.credential)?;
        if SignIn::of(account.profile, &account.submit.credential)? != sign_in {
            return Err(Error::Invalid(
                "This account reads and sends with two different sign-ins.".into(),
            ));
        }
        let window = SyncWindow::of(account);
        let mail = match (&account.mail.backend, &account.submit.backend) {
            (MailBackend::GmailRest, SubmitBackend::GmailRest) if sign_in == SignIn::Google => {
                Mail::GmailRest { window }
            }
            (MailBackend::Imap(_), SubmitBackend::Smtp(smtp)) => {
                let (settings, gmail) = match sign_in {
                    // A bearer token goes only to its issuer's TLS endpoints: Google's to Google,
                    // Microsoft's to Microsoft, whatever servers the record names.
                    SignIn::Google => {
                        let mut settings = gmail_settings(&account.address);
                        settings.sent_copy = !smtp.saves_sent;
                        (settings, true)
                    }
                    SignIn::Microsoft => {
                        let mut settings = microsoft_settings(&account.address);
                        settings.sent_copy = !smtp.saves_sent;
                        (settings, false)
                    }
                    SignIn::Fastmail => {
                        let mut settings = fastmail_settings(&account.address);
                        settings.sent_copy = !smtp.saves_sent;
                        (settings, false)
                    }
                    SignIn::Password => (ImapSettings::from_account(account)?, false),
                };
                Mail::ImapSmtp {
                    settings,
                    sign_in,
                    gmail,
                    window,
                }
            }
            // A Microsoft token goes only to Microsoft. Mail and sending are both on Graph or
            // neither: a record half on Graph is not one this code makes.
            (MailBackend::Graph, SubmitBackend::Graph) if sign_in == SignIn::Microsoft => {
                Mail::Graph { window }
            }
            // A password goes to a JMAP server Hyperbox found in setup. Mail and sending are both
            // on JMAP: the server sends what it stores (contract v17).
            (MailBackend::Jmap { session }, SubmitBackend::Jmap) if sign_in == SignIn::Password => {
                Mail::Jmap {
                    session: session.clone(),
                    window,
                }
            }
            _ => {
                return Err(Error::Invalid(
                    "This account's mail and sending servers do not fit together.".into(),
                ));
            }
        };
        Ok(Self {
            mail,
            calendar: Self::calendar(account),
        })
    }

    /// A calendar record Hyperbox cannot use builds no calendar part, and mail still syncs
    /// (D4: a calendar fault never stops mail).
    fn calendar(account: &Account) -> Option<Calendar> {
        let calendar = account.calendar.as_ref()?;
        match &calendar.backend {
            CalendarBackend::GoogleApi => Some(Calendar::Google),
            // A Microsoft token goes only to Microsoft: the mail must sign in with Microsoft.
            CalendarBackend::Graph => (calendar.credential == CredentialRef::SameAsMail
                && account.mail.credential
                    == CredentialRef::OAuth {
                        grant: GrantId::Mail,
                    }
                && account.profile.issuer() == Some(Issuer::Microsoft))
            .then_some(Calendar::Graph),
            CalendarBackend::CalDav { home_set } => {
                let home = Url::parse(home_set).ok().filter(|home| {
                    (home.scheme() == "https" && home.host().is_some())
                        || hyperbox_caldav::is_loopback_http(home)
                })?;
                let secret = match (&calendar.credential, &account.mail.credential) {
                    (CredentialRef::CalendarPassword, _) => {
                        CalDavSecret::Keyring(SecretKind::CalendarPassword)
                    }
                    (CredentialRef::SameAsMail, CredentialRef::Password) => {
                        CalDavSecret::Keyring(SecretKind::Password)
                    }
                    // A Fastmail token goes only to Fastmail's CalDAV host.
                    (
                        CredentialRef::SameAsMail,
                        CredentialRef::OAuth {
                            grant: GrantId::Mail,
                        },
                    ) if account.profile.issuer() == Some(Issuer::Fastmail)
                        && home.host_str() == Some(fastmail::CALDAV_HOST)
                        && home.port().is_none() =>
                    {
                        CalDavSecret::MailToken
                    }
                    _ => return None,
                };
                let custom_user = calendar
                    .discovered
                    .get("user")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|u| !u.is_empty())
                    .map(str::to_owned);
                let user = custom_user.unwrap_or_else(|| match &account.mail.backend {
                    MailBackend::Imap(endpoint) => endpoint.user.clone(),
                    MailBackend::GmailRest
                    | MailBackend::Graph
                    | MailBackend::Jmap { .. }
                    | MailBackend::None => account.address.clone(),
                });
                Some(Calendar::CalDav {
                    quirks: Quirks::from_discovered(&calendar.discovered, &home),
                    home,
                    user,
                    secret,
                })
            }
        }
    }
}

impl SignIn {
    /// How a bearer token signs in to IMAP and SMTP; `None` for a password.
    fn sasl(self) -> Option<Sasl> {
        match self {
            Self::Password => None,
            Self::Google | Self::Microsoft => Some(Sasl::XOAuth2),
            // Fastmail's servers name OAUTHBEARER (RFC 7628), the open profile's mechanism.
            Self::Fastmail => Some(Sasl::OAuthBearer),
        }
    }

    /// Another sign-in is not built yet: the Account does not sync.
    fn of(profile: ProfileId, credential: &CredentialRef) -> Result<Self> {
        match credential {
            CredentialRef::Password => Ok(Self::Password),
            CredentialRef::OAuth {
                grant: GrantId::Mail,
            } => match profile.issuer() {
                Some(Issuer::Google) => Ok(Self::Google),
                Some(Issuer::Microsoft) => Ok(Self::Microsoft),
                Some(Issuer::Fastmail) => Ok(Self::Fastmail),
                None => Err(Error::Invalid(
                    "Hyperbox cannot sign in to this account yet.".into(),
                )),
            },
            _ => Err(Error::Invalid(
                "Hyperbox cannot sign in to this account yet.".into(),
            )),
        }
    }
}

/// An Account's password (`Password` or `CalendarPassword`), read from the keyring at each
/// sign-in and never kept.
struct KeyringPassword {
    secrets: Arc<dyn Secrets>,
    account: AccountId,
    kind: SecretKind,
}

impl KeyringPassword {
    async fn load(&self) -> Result<String> {
        self.secrets
            .load(self.account, self.kind)
            .await?
            .ok_or_else(|| {
                Error::Auth(match self.kind {
                    SecretKind::CalendarPassword => {
                        "No calendar password is saved for this account.".into()
                    }
                    _ => "No password is saved for this account.".into(),
                })
            })
    }
}

impl PasswordSource for KeyringPassword {
    fn password(&self) -> BoxFuture<'_, Result<String>> {
        Box::pin(self.load())
    }
}

/// No-op mail backend for standalone calendar accounts (`MailBackend::None`).
struct NoMail;

impl MailSource for NoMail {
    fn connect(&self) -> BoxFuture<'_, Result<MailCapabilities>> {
        Box::pin(async {
            Ok(MailCapabilities {
                moves: false,
                object_ids: false,
                delta: DeltaKind::Modseq,
                push: PushKind::None,
                server_search: false,
                draft_mirror: false,
                body_on_demand: false,
            })
        })
    }

    fn folders(&self) -> BoxFuture<'_, Result<Vec<RemoteFolder>>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn sync<'a>(
        &'a self,
        _since: Option<&'a SyncCursor>,
        _limit: usize,
    ) -> BoxFuture<'a, Result<Changes>> {
        Box::pin(async {
            Ok(Changes {
                changes: Vec::new(),
                cursor: SyncCursor("none".into()),
                more: false,
            })
        })
    }

    fn apply<'a>(&'a self, _action: &'a Action) -> BoxFuture<'a, Result<Applied>> {
        Box::pin(async {
            Err(Error::Invalid(
                "This calendar account has no mail service.".into(),
            ))
        })
    }

    fn append<'a>(
        &'a self,
        _folder: &'a str,
        _raw: &'a [u8],
        _flags: hyperbox_core::contract::model::Flags,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async {
            Err(Error::Invalid(
                "This calendar account has no mail service.".into(),
            ))
        })
    }

    fn attachment<'a>(
        &'a self,
        _remote_id: &'a str,
        _part: &'a str,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async {
            Err(Error::Invalid(
                "This calendar account has no mail service.".into(),
            ))
        })
    }
}

impl MailSubmission for NoMail {
    fn send<'a>(
        &'a self,
        _raw: &'a [u8],
        _thread: Option<&'a str>,
    ) -> BoxFuture<'a, Result<SentCopy>> {
        Box::pin(async {
            Err(Error::Invalid(
                "This calendar account has no mail service.".into(),
            ))
        })
    }
}

/// No code panics while it holds one of these locks, so a poisoned lock holds a whole value.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
