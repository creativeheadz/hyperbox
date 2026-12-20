//! Turns on the CalDAV calendar of an IMAP Account that was added without one (the calendar
//! page's "Connect calendar"), and adds or updates standalone or custom CalDAV calendars (such as
//! Radicale). The mail password from the keyring opens an IMAP account's discovered calendar; when
//! the server refuses that password or uses a custom URL / login, the person supplies them.
use super::{Service, adding, free_tone};
use crate::account_setup::{caldav_discovered, caldav_host, find_home};
use hyperbox_auth::SecretKind;
use hyperbox_caldav::{CalDav, Candidate, Credentials, Found};
use hyperbox_core::contract::{
    Error, Result,
    model::{
        Account, AccountId, CalendarBackend, CredentialRef, MailBackend, MailSemantics, ProfileId,
        ServiceConfig, SubmitBackend,
    },
    store::Store,
};
use hyperbox_sync::DEFAULT_POLL;
use serde_json::{Value, json};

/// Why a custom CalDAV calendar could not be connected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CaldavProblem {
    Keyring,
    Invalid,
    NotCalendar { host: Option<String> },
    Password,
    Offline,
    Duplicate,
    Failed,
}

impl CaldavProblem {
    pub(crate) fn json(&self) -> Value {
        match self {
            Self::Keyring => json!({ "ok": false, "kind": "keyring" }),
            Self::Invalid => json!({ "ok": false, "kind": "invalid" }),
            Self::NotCalendar { host } => {
                json!({ "ok": false, "kind": "not_calendar", "host": host })
            }
            Self::Password => json!({ "ok": false, "kind": "password" }),
            Self::Offline => json!({ "ok": false, "kind": "offline" }),
            Self::Duplicate => json!({ "ok": false, "kind": "duplicate" }),
            Self::Failed => json!({ "ok": false, "kind": "failed" }),
        }
    }
}

/// The CalDAV login name of `account`: `discovered["user"]` when saved, else the IMAP login
/// name, else the account address.
pub(crate) fn caldav_user(account: &Account) -> String {
    if let Some(user) = account
        .calendar
        .as_ref()
        .and_then(|c| c.discovered.get("user"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        return user.to_owned();
    }
    match &account.mail.backend {
        MailBackend::Imap(endpoint) => endpoint.user.clone(),
        _ => account.address.clone(),
    }
}

/// `(home_set, host, user)` when `account` uses a CalDAV calendar.
pub(crate) fn caldav_info(account: &Account) -> Option<(String, String, String)> {
    let calendar = account.calendar.as_ref()?;
    let CalendarBackend::CalDav { home_set } = &calendar.backend else {
        return None;
    };
    let host = url::Url::parse(home_set)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default();
    Some((home_set.clone(), host, caldav_user(account)))
}

/// An IMAP Account with a password and no calendar can turn its CalDAV calendar on: its
/// provider's CalDAV host, or the address's own discovery for a provider Hyperbox does not
/// know. A known provider without CalDAV (Proton) cannot.
pub(crate) fn can_connect(account: &Account) -> bool {
    if account.calendar.is_some()
        || account.mail.credential != CredentialRef::Password
        || !matches!(account.mail.backend, MailBackend::Imap(_))
    {
        return false;
    }
    let profile = hyperbox_providers::of_account(account);
    caldav_host(profile).is_some() || profile.key == hyperbox_providers::GENERIC.key
}

fn synthetic_address(user: &str, host: &str) -> String {
    let user = user.trim();
    if user.contains('@') {
        user.to_owned()
    } else {
        format!("{user}@{host}")
    }
}

fn calendar_summaries(calendars: &[hyperbox_caldav::Calendar]) -> Vec<Value> {
    calendars
        .iter()
        .map(|c| json!({ "name": c.name, "color": c.color }))
        .collect()
}

fn map_error(error: Error, host: Option<String>) -> CaldavProblem {
    match error {
        Error::Auth(_) => CaldavProblem::Password,
        Error::Offline(_) => CaldavProblem::Offline,
        Error::Storage(_) => CaldavProblem::Keyring,
        Error::NotFound(_) | Error::Rejected(_) | Error::Parse(_) | Error::Invalid(_) => {
            CaldavProblem::NotCalendar { host }
        }
        _ => CaldavProblem::Failed,
    }
}

async fn verify_typed_caldav(
    net: std::sync::Arc<dyn hyperbox_caldav::Net>,
    url: &str,
    user: &str,
    password: &str,
) -> std::result::Result<(hyperbox_caldav::Service, Vec<Value>), CaldavProblem> {
    let confirmed = Candidate::typed(url).ok_or(CaldavProblem::Invalid)?;
    let host = url::Url::parse(url.trim())
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned));
    let credentials = || Credentials::new(user, password);
    let discovery = hyperbox_caldav::Discovery::new(net.clone(), credentials())
        .map_err(|_| CaldavProblem::Invalid)?;
    let service = match discovery
        .connect(confirmed)
        .await
        .map_err(|e| map_error(e, host.clone()))?
    {
        Found::Service(service) => service,
        Found::Unverified(candidate) => {
            return Err(CaldavProblem::NotCalendar {
                host: candidate.url().host_str().map(str::to_owned),
            });
        }
    };
    let home_host = service.home.host_str().map(str::to_owned).or(host);
    let calendars = CalDav::new(net, credentials(), service.home.clone(), service.quirks)
        .map_err(|e| map_error(e, home_host.clone()))?
        .calendars()
        .await
        .map_err(|e| map_error(e, home_host.clone()))?;
    if calendars.is_empty() {
        return Err(CaldavProblem::NotCalendar { host: home_host });
    }
    Ok((service, calendar_summaries(&calendars)))
}

fn caldav_service_config(
    service: &hyperbox_caldav::Service,
    user: &str,
) -> ServiceConfig<CalendarBackend> {
    let mut discovered = caldav_discovered(&service.quirks);
    discovered["user"] = json!(user.trim());
    ServiceConfig {
        backend: CalendarBackend::CalDav {
            home_set: service.home.to_string(),
        },
        credential: CredentialRef::CalendarPassword,
        discovered,
    }
}

impl Service {
    /// Adds a standalone CalDAV calendar account (for example Radicale) with no mail service.
    pub(crate) async fn add_caldav_account(
        &self,
        name: &str,
        url: &str,
        user: &str,
        password: String,
    ) -> std::result::Result<(Account, Vec<Value>), CaldavProblem> {
        let secrets = self.secrets.clone().ok_or(CaldavProblem::Failed)?;
        self.keyring_ready()
            .await
            .map_err(|_| CaldavProblem::Keyring)?;
        let user = user.trim();
        if user.is_empty() {
            return Err(CaldavProblem::Invalid);
        }
        if password.is_empty() {
            return Err(CaldavProblem::Password);
        }
        let (service, calendars) =
            verify_typed_caldav(self.backends.caldav_net(), url, user, &password).await?;
        let home_set = service.home.to_string();
        let host = service.home.host_str().unwrap_or("CalDAV");
        let name = {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                trimmed.to_owned()
            } else if (service.quirks.single_collection || calendars.len() == 1)
                && let Some(cal_name) = calendars
                    .first()
                    .and_then(|c| c.get("name"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                cal_name.to_owned()
            } else {
                host.to_owned()
            }
        };

        let _changing = self.account_changes.lock().await;
        let duplicate = self.accounts_ref().values().any(|a| {
            !a.has_mail()
                && matches!(
                    &a.calendar,
                    Some(ServiceConfig {
                        backend: CalendarBackend::CalDav { home_set: existing },
                        ..
                    }) if existing == &home_set
                )
        });
        if duplicate {
            return Err(CaldavProblem::Duplicate);
        }
        let tones: Vec<u8> = self.accounts_ref().values().map(|a| a.tone).collect();
        let account = Account {
            id: AccountId(0),
            address: synthetic_address(user, host),
            name,
            tone: free_tone(&tones),
            profile: ProfileId::Generic,
            identities: Vec::new(),
            mail: ServiceConfig::new(MailBackend::None, CredentialRef::CalendarPassword),
            submit: ServiceConfig::new(SubmitBackend::None, CredentialRef::CalendarPassword),
            calendar: Some(caldav_service_config(&service, user)),
            semantics: MailSemantics::folders(),
            settings: json!({}),
        };
        let id = self
            .engine
            .add_account(adding::pending(&account))
            .await
            .map_err(|_| CaldavProblem::Failed)?;
        if secrets
            .store(id, SecretKind::CalendarPassword, &password)
            .await
            .is_err()
        {
            if let Err(undo) = self.engine.remove_account(id).await {
                log::warn!("the calendar account without a password stays until restart: {undo}");
            }
            return Err(CaldavProblem::Keyring);
        }
        let account = Account { id, ..account };
        if self.engine.update_account(account.clone()).await.is_err() {
            let _ = secrets.delete(id, SecretKind::CalendarPassword).await;
            let _ = self.engine.remove_account(id).await;
            return Err(CaldavProblem::Failed);
        }
        let session = self
            .backends
            .build(&account)
            .map_err(|_| CaldavProblem::Failed)?;
        if self.engine.start(id, session, DEFAULT_POLL).is_err() {
            return Err(CaldavProblem::Failed);
        }
        self.accounts.send_modify(|map| {
            map.insert(id, account.clone());
        });
        self.engine.sync_calendar(id);
        self.calendar_changed();
        Ok((account, calendars))
    }

    /// Attaches or updates a custom CalDAV calendar on an existing account (standalone CalDAV
    /// accounts or non-Google/Microsoft mail accounts).
    pub(crate) async fn connect_custom_caldav(
        &self,
        id: AccountId,
        url: &str,
        user: &str,
        password: String,
    ) -> std::result::Result<(Account, Vec<Value>), CaldavProblem> {
        let secrets = self.secrets.clone().ok_or(CaldavProblem::Failed)?;
        self.keyring_ready()
            .await
            .map_err(|_| CaldavProblem::Keyring)?;
        let existing = self.account(id).ok_or(CaldavProblem::Failed)?;
        if existing.has_mail()
            && matches!(existing.profile, ProfileId::Google | ProfileId::Microsoft)
        {
            return Err(CaldavProblem::Failed);
        }
        let user = user.trim();
        if user.is_empty() {
            return Err(CaldavProblem::Invalid);
        }
        if password.is_empty() {
            return Err(CaldavProblem::Password);
        }
        let (service, calendars) =
            verify_typed_caldav(self.backends.caldav_net(), url, user, &password).await?;

        let _change = self.account_changes.lock().await;
        let mut account = self.account(id).ok_or(CaldavProblem::Failed)?;
        secrets
            .store(id, SecretKind::CalendarPassword, &password)
            .await
            .map_err(|_| CaldavProblem::Keyring)?;
        if !account.has_mail() {
            let host = service.home.host_str().unwrap_or("CalDAV");
            account.address = synthetic_address(user, host);
        }
        account.calendar = Some(caldav_service_config(&service, user));
        let source = self.backends.calendar(&account);
        self.save_accounts(vec![account.clone()])
            .await
            .map_err(|_| CaldavProblem::Failed)?;
        if let Err(e) = self.engine.set_calendar_source(id, source) {
            log::warn!("the calendar does not sync until the next start: {e}");
        } else {
            self.engine.sync_calendar(id);
        }
        self.calendar_changed();
        Ok((account, calendars))
    }

    /// Disconnects a CalDAV calendar from a mail account and removes its local calendar data
    /// and keyring password.
    pub(crate) async fn disconnect_caldav_calendar(&self, id: AccountId) -> Result<()> {
        let _change = self.account_changes.lock().await;
        let mut account = self
            .account(id)
            .ok_or_else(|| Error::NotFound("This account was removed.".into()))?;
        if !account.has_mail() {
            return Err(Error::Invalid(
                "Remove a standalone calendar account instead of disconnecting it.".into(),
            ));
        }
        if !matches!(
            account.calendar.as_ref().map(|c| &c.backend),
            Some(CalendarBackend::CalDav { .. })
        ) {
            return Ok(());
        }
        if let Err(e) = self.engine.set_calendar_source(id, None) {
            log::warn!("the calendar loop could not be stopped: {e}");
        }
        self.calendar_write(move |store| store.clear_account_calendars(id))
            .await?;
        account.calendar = None;
        self.save_accounts(vec![account]).await?;
        if let Some(secrets) = &self.secrets
            && let Err(e) = secrets.delete(id, SecretKind::CalendarPassword).await
        {
            log::warn!("a disconnected calendar password stays in the keyring: {e}");
        }
        self.calendar_changed();
        Ok(())
    }
    /// Turns on the Account's CalDAV calendar: finds its home with the mail password, or with
    /// `calendar_password` (kept in the keyring) when the mail password did not open it, saves
    /// it in the Account and starts its sync; mail keeps running. `Error::Auth`: the password
    /// did not open the calendar; `NotFound`: the Account has no calendar Hyperbox can find.
    /// No error text holds a password or an address.
    ///
    /// The calendar is on only once the Account record is saved, the last step: a stop before
    /// it leaves the calendar off, and a calendar password kept before it is replaced by the
    /// next try (and removed with the Account).
    pub(crate) async fn connect_caldav_calendar(
        &self,
        id: AccountId,
        calendar_password: Option<String>,
    ) -> Result<()> {
        let secrets = self
            .secrets
            .clone()
            .ok_or_else(|| Error::Invalid("The demo cannot connect calendars.".into()))?;
        let account = self
            .account(id)
            .ok_or_else(|| Error::NotFound("This account was removed.".into()))?;
        if account.calendar.is_some() {
            return Ok(());
        }
        if !can_connect(&account) {
            return Err(Error::Invalid(
                "This account cannot connect a calendar.".into(),
            ));
        }
        let password = match &calendar_password {
            Some(password) => password.clone(),
            None => secrets
                .load(id, SecretKind::Password)
                .await?
                .ok_or_else(|| Error::Auth("The mail password is not in the keyring.".into()))?,
        };
        let user = match &account.mail.backend {
            MailBackend::Imap(endpoint) => endpoint.user.clone(),
            _ => account.address.clone(),
        };
        let credentials = || Credentials::new(user.as_str(), password.as_str());
        let net = self.backends.caldav_net();
        let discovery = hyperbox_caldav::Discovery::new(net.clone(), credentials())?;
        let service = match find_home(
            &discovery,
            &account.address,
            caldav_host(hyperbox_providers::of_account(&account)),
        )
        .await?
        {
            Found::Service(service) => service,
            // A host off the address's site needs the person's yes, which this page does not ask.
            Found::Unverified(_) => {
                return Err(Error::NotFound("No calendar was found.".into()));
            }
        };
        // The home must list: discovery can pass on a host that still refuses the calendar.
        CalDav::new(net, credentials(), service.home.clone(), service.quirks)?
            .calendars()
            .await?;

        let _change = self.account_changes.lock().await;
        let mut account = self
            .account(id)
            .ok_or_else(|| Error::NotFound("This account was removed.".into()))?;
        if account.calendar.is_some() {
            return Ok(());
        }
        if let Some(password) = &calendar_password {
            secrets
                .store(id, SecretKind::CalendarPassword, password)
                .await?;
        }
        account.calendar = Some(ServiceConfig {
            backend: CalendarBackend::CalDav {
                home_set: service.home.to_string(),
            },
            credential: if calendar_password.is_some() {
                CredentialRef::CalendarPassword
            } else {
                CredentialRef::SameAsMail
            },
            discovered: caldav_discovered(&service.quirks),
        });
        let source = self.backends.calendar(&account);
        self.save_accounts(vec![account]).await?;
        if let Err(e) = self.engine.set_calendar_source(id, source) {
            log::warn!("the calendar does not sync until the next start: {e}");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
