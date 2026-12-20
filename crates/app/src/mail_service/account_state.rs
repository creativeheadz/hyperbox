//! The Accounts and their sync states as the QML reads them: the account list, each Account's
//! state card, the footer status and why a body did not download.

use std::collections::HashMap;

use hyperbox_backends::GRAPH_HOST;
use hyperbox_core::contract::model::{
    Account, AccountId, ArchiveMode, CredentialRef, MailBackend, ProfileId,
};
use hyperbox_core::contract::{Blocked, Error};
use hyperbox_imap::ImapSettings;
use hyperbox_sync::{AccountState, Service as EngineService, SyncPhase};
use serde_json::{Value, json};

use crate::compose::sender;
use crate::service::{Service, SyncWindow};

/// The mail Accounts for the account dots and Settings, as JSON (see `accountsJson`).
pub(super) fn accounts_text(s: &Service) -> String {
    let avatar_dir = s.avatar_dir();
    let list: Vec<_> = s
        .accounts()
        .iter()
        .filter(|a| a.has_mail())
        .map(|a| account_info_in(a, Some(&avatar_dir)))
        .collect();
    serde_json::to_string(&list).unwrap_or_default()
}

/// The standalone CalDAV calendar Accounts (`MailBackend::None`), as JSON.
pub(super) fn calendar_accounts_text(s: &Service) -> String {
    let avatar_dir = s.avatar_dir();
    let list: Vec<_> = s
        .accounts()
        .iter()
        .filter(|a| !a.has_mail())
        .map(|a| account_info_in(a, Some(&avatar_dir)))
        .collect();
    serde_json::to_string(&list).unwrap_or_default()
}

/// `provider`: the profile (`google`, `microsoft`, `fastmail`, `icloud`, `yahoo`, `proton`,
/// `generic`);
/// `providerName` names a Microsoft one ("Outlook" or "Microsoft 365"), else it is empty.
/// `signIn`: the OAuth issuer of the mail grant (`google`, `microsoft`), else `password`; a
/// password Account names its servers in `server`. `mailHost` and `sendHost`: the IMAP and
/// SMTP hosts, Graph's host for an Account on Graph, the session's host twice for an Account on
/// JMAP (empty for the Gmail API), `mailPort` and
/// `sendPort` their ports (0 for none);
/// `calendar`: it has a calendar. `help`: the profile's
/// pages (`settings`, `plans`), each a URL or null. `addresses`: the addresses it sends from,
/// its own first, with their names and signatures (`compose::sender::view`). `archivePicker`:
/// Settings offers the "Archive folder" choice.
#[cfg(test)]
fn account_info(a: &Account) -> Value {
    account_info_in(a, None)
}

fn account_info_in(a: &Account, avatar_dir: Option<&std::path::Path>) -> Value {
    let sign_in = match (&a.mail.credential, a.profile.issuer()) {
        (CredentialRef::OAuth { .. }, Some(issuer)) => json!(issuer),
        _ => json!("password"),
    };
    let servers = ImapSettings::from_account(a).ok();
    // A JMAP session URL names the one host that reads and sends.
    let jmap = match &a.mail.backend {
        MailBackend::Jmap { session } => url::Url::parse(session)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned)),
        _ => None,
    };
    let hosts = match &a.mail.backend {
        MailBackend::Graph => (GRAPH_HOST.to_owned(), GRAPH_HOST.to_owned()),
        MailBackend::Jmap { .. } => {
            let host = jmap.clone().unwrap_or_default();
            (host.clone(), host)
        }
        _ => servers
            .as_ref()
            .map(|s| (s.imap.host.clone(), s.smtp.host.clone()))
            .unwrap_or_default(),
    };
    let ports = servers
        .as_ref()
        .map_or((0, 0), |s| (s.imap.port, s.smtp.port));
    let mail_user = servers
        .as_ref()
        .map(|s| s.user.clone())
        .unwrap_or_else(|| a.address.clone());
    let (caldav_url, caldav_host, caldav_user) =
        crate::service::caldav::caldav_info(a).unwrap_or_default();
    let server = if let Some(host) = &jmap {
        format!("{host} · JMAP")
    } else if sign_in == "password" && !hosts.0.is_empty() {
        format!("{} · {}", hosts.0, hosts.1)
    } else {
        String::new()
    };
    let help = match a.profile {
        ProfileId::Microsoft => hyperbox_backends::microsoft_profile(&a.address).help,
        _ => hyperbox_providers::of_account(a).help,
    };
    let (icon, icon_path, letter) = crate::account_icons::mark(a);
    let (avatar, saved_avatar) = crate::account_avatar::urls(a, avatar_dir);
    json!({
        "id": a.id.0,
        "tone": a.tone,
        "icon": icon,
        "iconPath": icon_path,
        "letter": letter,
        "avatar": avatar,
        "savedAvatar": saved_avatar,
        "name": a.name,
        "address": a.address,
        "provider": a.profile,
        "providerName": match a.profile {
            ProfileId::Microsoft => hyperbox_backends::microsoft_profile(&a.address).name,
            _ => "",
        },
        "signIn": sign_in,
        "server": server,
        "mailHost": hosts.0,
        "sendHost": hosts.1,
        "mailPort": ports.0,
        "sendPort": ports.1,
        "mailUser": mail_user,
        "calendar": a.calendar.is_some(),
        "calendarOnly": !a.has_mail(),
        "caldavUrl": caldav_url,
        "caldavHost": caldav_host,
        "caldavUser": caldav_user,
        "help": { "settings": help.settings, "plans": help.plans },
        "syncWindow": SyncWindow::of(a).text(),
        "unified": crate::mailbox::in_unified(a),
        "archivePicker": archive_picker(a),
        "addresses": sender::view(a),
    })
}

/// Whether Settings offers the "Archive folder" choice: an Account on IMAP or JMAP whose
/// Archive moves mail to a Folder, where the server may mark none. Gmail's Archive removes a
/// label, and Graph always has its Archive folder.
fn archive_picker(a: &Account) -> bool {
    matches!(
        a.mail.backend,
        MailBackend::Imap(_) | MailBackend::Jmap { .. }
    ) && a.semantics.archive == ArchiveMode::MoveToArchive
        && a.profile != ProfileId::Google
}

/// The engine's state of the Account now, and whether one of its services is blocked.
pub(super) fn engine_now(s: &Service, account: AccountId) -> (Option<AccountState>, bool) {
    (
        s.engine.states().remove(&account),
        !s.engine.blocked(account).is_empty(),
    )
}

/// The footer text for all Accounts: the worst state wins. An Account whose loop has not
/// reported yet (`None`) is about to sync. A server that fails or asks to wait is not
/// "Offline": only a network that is down is (triage.md H8).
fn status_text(states: &[Option<AccountState>]) -> &'static str {
    let any = |f: fn(&AccountState) -> bool| states.iter().flatten().any(f);
    if any(|s| matches!(s, AccountState::SignInNeeded)) {
        "Sign-in needed"
    } else if any(|s| matches!(s, AccountState::Offline(e) if !matches!(e, Error::Server { .. }))) {
        "Offline"
    } else if any(|s| matches!(s, AccountState::Failed(_))) {
        "Sync failed"
    } else if any(|s| matches!(s, AccountState::Offline(_))) {
        "Waiting for the server"
    } else if states.iter().any(Option::is_none) || any(|s| matches!(s, AccountState::Syncing)) {
        "Syncing…"
    } else {
        "Synced just now"
    }
}

/// When each Account's state began (Unix ms), for the next try after a server's
/// `retry_after`. The engine reports a state once, when it changes.
pub(super) type Since = HashMap<AccountId, (AccountState, i64)>;

/// Why a body did not download, as MessageCard's `bodyState`, and for a server that asked to
/// wait, when the next try may start (Unix ms; else 0).
pub(crate) fn body_failure(error: &Error, now: i64) -> (&'static str, f64) {
    match error {
        Error::Offline(_) => ("offline", 0.0),
        Error::NotFound(_) => ("deleted", 0.0),
        Error::Server {
            retry_after: Some(seconds),
            ..
        } => (
            "busy",
            now.saturating_add(
                i64::try_from(*seconds)
                    .unwrap_or(i64::MAX)
                    .saturating_mul(1000),
            ) as f64,
        ),
        _ => ("failed", 0.0),
    }
}

/// The footer status and `accountStatesJson` for the Accounts' states now. `since` keeps the
/// time each state began; `now` is the time of this report.
pub(super) fn state_texts(s: &Service, since: &mut Since, now: i64) -> (&'static str, String) {
    let mut engine = s.engine.states();
    let accounts = s.accounts();
    let mut states = Vec::with_capacity(accounts.len());
    let mut list = Vec::with_capacity(accounts.len());
    for account in &accounts {
        let state = engine.remove(&account.id);
        let began = match &state {
            Some(state) => match since.get(&account.id) {
                Some((old, at)) if old == state => *at,
                _ => {
                    since.insert(account.id, (state.clone(), now));
                    now
                }
            },
            None => now,
        };
        let blocked = s.engine.blocked(account.id);
        let mut item = account_state(account, state.as_ref(), &blocked, began);
        item["declined"] = json!(s.certificate_declined(account.id));
        item["graphSend"] = json!(graph_send(account, s.sends_through_graph(account.id)));
        item["phase"] = json!(s.engine.sync_phase(account.id).map(|phase| match phase {
            SyncPhase::Folders => "folders",
            SyncPhase::Headers => "headers",
            SyncPhase::Changes => "changes",
        }));
        list.push(item);
        if account.has_mail() {
            states.push(state);
        }
    }
    (status_text(&states), Value::Array(list).to_string())
}

/// The Sending row says a Microsoft Account sends through Graph since its tenant turned SMTP
/// AUTH off. Other Accounts have no other way: their blocked Outbox shows as blocked.
fn graph_send(account: &Account, switched: bool) -> bool {
    account.profile == ProfileId::Microsoft && switched
}

/// A refused Microsoft sign-in can mean IMAP is off only for an Account whose mail is on IMAP.
pub(super) fn imap_may_be_off(account: &Account) -> bool {
    account.profile == ProfileId::Microsoft && matches!(account.mail.backend, MailBackend::Imap(_))
}

/// One Account's sync state, for the list: `{ id, name, tone, state, reason, retryAt,
/// retryEvery, fix, blocked }`.
/// - `state`: `syncing` (also before the loop's first report), `idle`, `offline` (no network),
///   `busy` (the server failed or asked to wait), `signIn`, `blocked` (a service waits for the
///   person, contract v14d) or `failed`.
/// - `reason`: what is wrong, in plain words, for the list's banner; empty when nothing is.
/// - `fix`: the account page's card for it, else empty: `outlookImap` (a refused
///   Microsoft sign-in on IMAP: IMAP may be off; an Account on Graph has no IMAP switch, so it
///   shows the Microsoft Sign-in row), `fastmailPlan` (a refused Fastmail app password: the
///   plan may not allow mail apps), `adminConsent`, `bridgeCert` (Proton Mail Bridge shows a new
///   certificate).
/// - `declined` (added by `state_texts`): the person did not trust Bridge's new certificate.
/// - `graphSend` (added by `state_texts`): a Microsoft Account sends through Graph, because its
///   tenant turned SMTP AUTH off.
/// - `blocked`: each blocked service (`mail`, `submit`, `calendar`) with its `reason` and its
///   `help` page (a URL or null).
/// - `retryAt`: the next try in Unix ms, and `retryEvery` the wait between tries in seconds,
///   when the server said how long to wait (Gmail's quota answer); else 0. The loop tries again
///   every `retryEvery` seconds while the server says the same, without a new report.
fn account_state(
    account: &Account,
    state: Option<&AccountState>,
    blocked: &HashMap<EngineService, (Blocked, Option<String>)>,
    since_ms: i64,
) -> Value {
    let name = &account.name;
    let imap_off = imap_may_be_off(account);
    let consent = blocked
        .values()
        .any(|(reason, _)| *reason == Blocked::AdminConsent);
    let bridge = blocked
        .values()
        .any(|(reason, _)| *reason == Blocked::TrustChanged);
    let (kind, reason, wait) = match state {
        Some(AccountState::Blocked { .. } | AccountState::Idle | AccountState::Syncing)
            if bridge =>
        {
            (
                "blocked",
                format!("{name} stopped syncing: Bridge has a new certificate."),
                None,
            )
        }
        // A blocked Outbox leaves the mail syncing: it shows as the same card.
        Some(AccountState::Blocked { .. } | AccountState::Idle | AccountState::Syncing)
            if consent =>
        {
            (
                "blocked",
                format!("{name} mail is paused. Hyperbox needs your approval or your admin’s."),
                None,
            )
        }
        None | Some(AccountState::Syncing) => ("syncing", String::new(), None),
        Some(AccountState::Idle) => ("idle", String::new(), None),
        Some(AccountState::Offline(Error::Server {
            retry_after: Some(secs),
            ..
        })) => (
            "busy",
            format!("{name} asked Hyperbox to wait."),
            Some(*secs),
        ),
        Some(AccountState::Offline(Error::Server { .. })) => {
            ("busy", format!("{name} is busy."), None)
        }
        Some(AccountState::Offline(_)) => (
            "offline",
            "Offline. Changes will sync when you reconnect.".to_owned(),
            None,
        ),
        Some(AccountState::SignInNeeded) => (
            "signIn",
            match account.profile {
                ProfileId::Microsoft if imap_off => {
                    format!("{name} stopped syncing. IMAP may be off in Outlook settings.")
                }
                ProfileId::Fastmail => {
                    format!("{name} stopped syncing. Your plan may not allow mail apps.")
                }
                _ => format!("Sign in to {name} again."),
            },
            None,
        ),
        Some(AccountState::Failed(_)) => ("failed", format!("{name} could not sync."), None),
        Some(AccountState::Blocked { reason, .. }) => ("blocked", reason.to_string(), None),
    };
    let fix = match (kind, account.profile) {
        ("signIn", ProfileId::Microsoft) if imap_off => "outlookImap",
        ("signIn", ProfileId::Fastmail) if account.mail.credential == CredentialRef::Password => {
            "fastmailPlan"
        }
        ("blocked", _) if consent => "adminConsent",
        ("blocked", _) if bridge => "bridgeCert",
        _ => "",
    };
    let blocked: serde_json::Map<String, Value> = blocked
        .iter()
        .map(|(service, (reason, help))| {
            let service = match service {
                EngineService::Mail => "mail",
                EngineService::Submit => "submit",
                EngineService::Calendar => "calendar",
            };
            let reason = match reason {
                Blocked::AdminConsent => "adminConsent",
                // Microsoft accounts send through Graph instead (`graphSend`).
                Blocked::SmtpAuthOff => "smtpAuthOff",
                Blocked::TrustChanged => "trustChanged",
            };
            (service.into(), json!({ "reason": reason, "help": help }))
        })
        .collect();
    let every = wait.unwrap_or(0);
    let at = wait.map_or(0, |secs| since_ms + secs as i64 * 1000);
    json!({
        "id": account.id.0,
        "name": name,
        "tone": account.tone,
        "state": kind,
        "reason": reason,
        "retryAt": at,
        "retryEvery": every,
        "fix": fix,
        "blocked": blocked,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperbox_core::contract::model::{MailBackend, ProfileId};

    #[test]
    fn a_body_failure_says_what_the_card_shows() {
        let server = |retry_after| Error::Server {
            message: "x".into(),
            retry_after,
        };
        assert_eq!(
            body_failure(&Error::Offline("x".into()), 5),
            ("offline", 0.0)
        );
        assert_eq!(
            body_failure(&Error::NotFound("x".into()), 5),
            ("deleted", 0.0)
        );
        assert_eq!(body_failure(&server(Some(60)), 1_000), ("busy", 61_000.0));
        assert_eq!(body_failure(&server(None), 5), ("failed", 0.0));
        assert_eq!(body_failure(&Error::Auth("x".into()), 5), ("failed", 0.0));
    }

    fn gmail() -> Account {
        Account {
            id: AccountId(7),
            ..crate::service::gmail_api_account("someone@example.com", "Gmail", 1)
        }
    }

    /// Settings names each profile, and offers the sign-in each Account uses.
    #[test]
    fn account_info_names_the_profile_and_the_sign_in() {
        let info = account_info(&gmail());
        assert_eq!(
            (&info["provider"], &info["signIn"], &info["server"]),
            (&json!("google"), &json!("google"), &json!(""))
        );
        let google_imap =
            crate::service::google_account("someone@example.com".into(), "Work".into(), 2);
        let info = account_info(&google_imap);
        assert_eq!(
            (&info["provider"], &info["signIn"], &info["server"]),
            (&json!("google"), &json!("google"), &json!(""))
        );

        let mut password = google_imap.clone();
        password.mail.credential = CredentialRef::Password;
        let info = account_info(&password);
        assert_eq!(
            (&info["provider"], &info["signIn"]),
            (&json!("google"), &json!("password"))
        );
        assert_eq!(info["server"], "imap.gmail.com · smtp.gmail.com");
        for (profile, name) in [
            (ProfileId::Google, "google"),
            (ProfileId::Microsoft, "microsoft"),
            (ProfileId::Fastmail, "fastmail"),
            (ProfileId::Icloud, "icloud"),
            (ProfileId::Yahoo, "yahoo"),
            (ProfileId::Proton, "proton"),
            (ProfileId::Generic, "generic"),
        ] {
            let info = account_info(&Account {
                profile,
                ..password.clone()
            });
            assert_eq!(
                (&info["provider"], &info["signIn"]),
                (&json!(name), &json!("password"))
            );
        }
        let microsoft = Account {
            profile: ProfileId::Microsoft,
            ..google_imap
        };
        assert_eq!(account_info(&microsoft)["signIn"], "microsoft");
        // An Account saved without servers names none.
        let mut empty = password;
        if let MailBackend::Imap(imap) = &mut empty.mail.backend {
            imap.port = 0;
        }
        assert_eq!(account_info(&empty)["server"], "");
    }

    /// The "Archive folder" choice shows where the server may mark no archive: an IMAP or JMAP
    /// Account that moves to a Folder. Not Gmail (labels, or All Mail over IMAP) nor Graph.
    #[test]
    fn the_archive_choice_shows_for_folder_accounts_only() {
        let google_imap =
            crate::service::google_account("someone@example.com".into(), "Work".into(), 2);
        assert_eq!(account_info(&gmail())["archivePicker"], false);
        assert_eq!(account_info(&google_imap)["archivePicker"], false);
        let mut generic = google_imap.clone();
        generic.profile = ProfileId::Generic;
        generic.semantics.archive = ArchiveMode::MoveToArchive;
        assert_eq!(account_info(&generic)["archivePicker"], true);
        let jmap = Account {
            mail: hyperbox_core::contract::model::ServiceConfig::new(
                MailBackend::Jmap {
                    session: "https://jmap.example.com/session".into(),
                },
                CredentialRef::Password,
            ),
            ..generic.clone()
        };
        assert_eq!(account_info(&jmap)["archivePicker"], true);
        let graph = Account {
            mail: hyperbox_core::contract::model::ServiceConfig::new(
                MailBackend::Graph,
                CredentialRef::Password,
            ),
            ..generic
        };
        assert_eq!(account_info(&graph)["archivePicker"], false);
    }

    #[test]
    fn a_quota_wait_says_when_the_next_try_is() {
        let quota = AccountState::Offline(Error::Server {
            message: "Gmail answered 429".into(),
            retry_after: Some(60),
        });
        let entry = account_state(&gmail(), Some(&quota), &HashMap::new(), 1_000);
        assert_eq!(entry["state"], "busy");
        assert_eq!(entry["reason"], "Gmail asked Hyperbox to wait.");
        assert_eq!(entry["retryAt"], 61_000);
        assert_eq!(entry["retryEvery"], 60);
        // The server's own words (with its status line) never reach the banner.
        assert!(!entry.to_string().contains("429"));
    }

    #[test]
    fn each_state_has_its_words() {
        let a = gmail();
        let state = |s: Option<AccountState>| account_state(&a, s.as_ref(), &HashMap::new(), 0);
        let no_network = state(Some(AccountState::Offline(Error::Offline("x".into()))));
        assert_eq!(
            no_network["reason"],
            "Offline. Changes will sync when you reconnect."
        );
        assert_eq!(no_network["retryAt"], 0);
        let busy = state(Some(AccountState::Offline(Error::Server {
            message: "x".into(),
            retry_after: None,
        })));
        assert_eq!(busy["state"], "busy");
        assert_eq!(busy["reason"], "Gmail is busy.");
        assert_eq!(no_network["state"], "offline");
        assert_eq!(state(None)["state"], "syncing");
        assert_eq!(state(Some(AccountState::Idle))["reason"], "");
        assert_eq!(state(Some(AccountState::SignInNeeded))["state"], "signIn");
        let failed = state(Some(AccountState::Failed(Error::Storage("x".into()))));
        assert_eq!(failed["state"], "failed");
        assert_eq!(failed["reason"], "Gmail could not sync.");
        assert_eq!(failed["fix"], "");
    }

    /// An Outlook.com Account as a sign-in before the move to Graph saved it: mail and sending on IMAP
    /// and SMTP.
    fn outlook_on_imap() -> Account {
        let address = "you@outlook.com";
        let (mail, submit) =
            hyperbox_backends::microsoft_settings(address).services(CredentialRef::OAuth {
                grant: hyperbox_core::contract::model::GrantId::Mail,
            });
        Account {
            id: AccountId(3),
            mail,
            submit,
            ..crate::service::microsoft_account(address.into(), "Outlook".into(), 3)
        }
    }

    /// The account cards: a refused Outlook or Fastmail sign-in names its likely cause, and
    /// an approval that is missing pauses the mail with neutral words, whichever service the
    /// engine blocked. Other refusals keep the general words and no card.
    #[test]
    fn each_card_has_its_state() {
        let outlook = outlook_on_imap();
        let signed_out = account_state(
            &outlook,
            Some(&AccountState::SignInNeeded),
            &HashMap::new(),
            0,
        );
        assert_eq!(
            (&signed_out["state"], &signed_out["fix"]),
            (&json!("signIn"), &json!("outlookImap"))
        );
        assert_eq!(
            signed_out["reason"],
            "Outlook stopped syncing. IMAP may be off in Outlook settings."
        );
        // An Account on Graph has no IMAP switch: no "turn on IMAP" card, and the
        // account page's Microsoft Sign-in row asks for a new sign-in.
        let on_graph = Account {
            id: AccountId(3),
            ..crate::service::microsoft_account("you@outlook.com".into(), "Outlook".into(), 3)
        };
        let signed_out = account_state(
            &on_graph,
            Some(&AccountState::SignInNeeded),
            &HashMap::new(),
            0,
        );
        assert_eq!(
            (&signed_out["state"], &signed_out["fix"]),
            (&json!("signIn"), &json!(""))
        );
        assert_eq!(signed_out["reason"], "Sign in to Outlook again.");

        let mut fastmail = gmail();
        fastmail.name = "Fastmail".into();
        fastmail.profile = ProfileId::Fastmail;
        fastmail.mail.credential = CredentialRef::Password;
        let refused = account_state(
            &fastmail,
            Some(&AccountState::SignInNeeded),
            &HashMap::new(),
            0,
        );
        assert_eq!(refused["fix"], "fastmailPlan");
        assert_eq!(
            refused["reason"],
            "Fastmail stopped syncing. Your plan may not allow mail apps."
        );
        let gmail_refused = account_state(
            &gmail(),
            Some(&AccountState::SignInNeeded),
            &HashMap::new(),
            0,
        );
        assert_eq!(
            (&gmail_refused["reason"], &gmail_refused["fix"]),
            (&json!("Sign in to Gmail again."), &json!(""))
        );

        // Bridge's new certificate blocks mail, or only the Outbox (mail still syncs).
        let proton = Account {
            name: "Proton".into(),
            profile: ProfileId::Proton,
            ..fastmail.clone()
        };
        let trust = (Blocked::TrustChanged, None);
        let changed = AccountState::Blocked {
            reason: Blocked::TrustChanged,
            help: None,
        };
        for (state, service) in [
            (&changed, EngineService::Mail),
            (&AccountState::Idle, EngineService::Submit),
        ] {
            let blocked = HashMap::from([(service, trust.clone())]);
            let entry = account_state(&proton, Some(state), &blocked, 0);
            assert_eq!(
                (&entry["state"], &entry["fix"]),
                (&json!("blocked"), &json!("bridgeCert"))
            );
            assert_eq!(
                entry["reason"],
                "Proton stopped syncing: Bridge has a new certificate."
            );
        }

        let page = "https://login.microsoftonline.com/organizations/adminconsent?client_id=x";
        let consent = (Blocked::AdminConsent, Some(page.to_owned()));
        let mail = HashMap::from([(EngineService::Mail, consent.clone())]);
        let blocked = AccountState::Blocked {
            reason: Blocked::AdminConsent,
            help: Some(page.into()),
        };
        let work = Account {
            name: "Work".into(),
            ..outlook
        };
        let entry = account_state(&work, Some(&blocked), &mail, 0);
        assert_eq!(
            (&entry["state"], &entry["fix"]),
            (&json!("blocked"), &json!("adminConsent"))
        );
        assert_eq!(
            entry["reason"],
            "Work mail is paused. Hyperbox needs your approval or your admin’s."
        );
        assert_eq!(
            entry["blocked"],
            json!({ "mail": { "reason": "adminConsent", "help": page } })
        );
        // Only the Outbox is blocked: the mail syncs, the card shows.
        let submit = HashMap::from([(EngineService::Submit, consent)]);
        let entry = account_state(&work, Some(&AccountState::Idle), &submit, 0);
        assert_eq!(
            (&entry["state"], &entry["fix"]),
            (&json!("blocked"), &json!("adminConsent"))
        );
        assert_eq!(entry["blocked"]["submit"]["help"], page);
        assert_eq!(entry["blocked"].as_object().map(|b| b.len()), Some(1));
    }

    /// Only a Microsoft Account sends through Graph after SMTP AUTH went off; another
    /// Account's switch never says so (its blocked Outbox shows as blocked).
    #[test]
    fn only_microsoft_says_it_sends_through_graph() {
        assert!(graph_send(&outlook_on_imap(), true));
        assert!(!graph_send(&outlook_on_imap(), false));
        assert!(!graph_send(&gmail(), true));
    }

    /// The account page's Services row and help card read the hosts and the profile's pages.
    #[test]
    fn account_info_has_the_hosts_and_the_help_pages() {
        let info = account_info(&outlook_on_imap());
        assert_eq!(info["mailHost"], "outlook.office365.com");
        let outlook =
            crate::service::microsoft_account("you@outlook.com".into(), "Outlook".into(), 3);
        let info = account_info(&outlook);
        assert_eq!(
            (&info["mailHost"], &info["sendHost"]),
            (&json!("graph.microsoft.com"), &json!("graph.microsoft.com"))
        );
        // A Microsoft sign-in saves the Graph calendar.
        assert_eq!(info["calendar"], true);
        assert!(
            info["help"]["settings"]
                .as_str()
                .is_some_and(|u| u.starts_with("https://"))
        );
        let mut fastmail = gmail();
        fastmail.profile = ProfileId::Fastmail;
        assert_eq!(
            info_plans(&fastmail),
            json!("https://www.fastmail.com/pricing/")
        );
        assert_eq!(info_plans(&gmail()), Value::Null);
    }

    /// Several providers share `ProfileId::Generic`: an account on its own domain gets no
    /// provider's help pages (it got AOL's, the first of them), and an AOL account on AOL's
    /// server gets AOL's.
    #[test]
    fn a_generic_account_gets_its_own_providers_help() {
        let imap = |address: &str, host: &str| {
            let mut account = gmail();
            account.address = address.into();
            account.profile = ProfileId::Generic;
            account.mail.backend = MailBackend::Imap(hyperbox_core::contract::model::Endpoint {
                host: host.into(),
                port: 993,
                security: hyperbox_core::contract::model::Security::Tls,
                user: address.into(),
            });
            account_info(&account)["help"].clone()
        };
        assert_eq!(
            imap("lina@north.example", "mail.north.example"),
            json!({ "settings": null, "plans": null })
        );
        assert_eq!(
            imap("lina@aol.com", "imap.aol.com")["settings"],
            json!(hyperbox_providers::AOL.help.settings)
        );
    }

    fn info_plans(account: &Account) -> Value {
        account_info(account)["help"]["plans"].clone()
    }

    #[test]
    fn the_footer_shows_the_worst_state() {
        let offline = AccountState::Offline(Error::Offline("x".into()));
        let failed = AccountState::Failed(Error::Storage("x".into()));
        assert_eq!(status_text(&[]), "Synced just now");
        assert_eq!(status_text(&[None, Some(AccountState::Idle)]), "Syncing…");
        assert_eq!(status_text(&[Some(failed.clone()), None]), "Sync failed");
        assert_eq!(
            status_text(&[Some(failed.clone()), Some(offline.clone())]),
            "Offline"
        );
        let busy = AccountState::Offline(Error::Server {
            message: "x".into(),
            retry_after: Some(60),
        });
        assert_eq!(
            status_text(&[Some(busy.clone()), Some(AccountState::Idle)]),
            "Waiting for the server"
        );
        assert_eq!(
            status_text(&[Some(busy.clone()), Some(failed)]),
            "Sync failed"
        );
        assert_eq!(status_text(&[Some(busy), Some(offline)]), "Offline");
        assert_eq!(
            status_text(&[Some(AccountState::SignInNeeded), Some(AccountState::Idle)]),
            "Sign-in needed"
        );
    }
}
