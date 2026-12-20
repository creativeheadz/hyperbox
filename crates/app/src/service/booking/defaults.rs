//! The setup's defaults: the host's name and link, the calendars it checks and books into,
//! the first event types, new ids, and the calendar access an account can give.

use hyperbox_auth::SecretKind;
use hyperbox_booking::local;
use hyperbox_booking::model::*;
use hyperbox_core::contract::model::{Account, CalendarBackend, CredentialRef, GrantId};

use super::{Kind, service};

/// An account whose calendars booking can use, for the setup's defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Source {
    pub id: i64,
    pub address: String,
    pub google: bool,
}

/// A calendar of the local store, for the setup's defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Listed {
    pub account: i64,
    pub remote_id: String,
    pub name: String,
    pub primary: bool,
    pub writable: bool,
}

/// The setup's choices when the host makes none (owner, 2026-11-28): every own writable
/// calendar is checked (read-only ones, as birthdays, holidays and shared calendars, are off);
/// bookings go into the main calendar of the first Google account (so meetings get a Meet
/// link), else the first account's; the hours are weekdays 9 to 5 in `zone`. With these, setup
/// is four clicks.
pub(super) fn defaults(
    sources: &[Source],
    calendars: &[Listed],
    name: &str,
    zone: &str,
) -> local::Setup {
    let mut choices: Vec<CalendarChoice> = Vec::new();
    for source in sources {
        let mut own: Vec<&Listed> = calendars
            .iter()
            .filter(|c| c.account == source.id)
            .collect();
        own.sort_by_key(|c| !c.primary);
        choices.extend(own.into_iter().map(|c| CalendarChoice {
            connection_id: source.id.to_string(),
            remote_id: c.remote_id.clone(),
            name: c.name.clone(),
            check_busy: c.writable,
            target: false,
        }));
    }
    let writable = |c: &&CalendarChoice| {
        calendars.iter().any(|l| {
            l.account.to_string() == c.connection_id && l.remote_id == c.remote_id && l.writable
        })
    };
    let primary = |c: &&CalendarChoice| {
        calendars.iter().any(|l| {
            l.account.to_string() == c.connection_id && l.remote_id == c.remote_id && l.primary
        })
    };
    let google: Vec<String> = sources
        .iter()
        .filter(|s| s.google)
        .map(|s| s.id.to_string())
        .collect();
    let target = choices
        .iter()
        .filter(writable)
        .filter(|c| google.contains(&c.connection_id))
        .find(primary)
        .or_else(|| choices.iter().filter(writable).find(primary))
        .or_else(|| choices.iter().find(writable))
        .map(|c| (c.connection_id.clone(), c.remote_id.clone()));
    if let Some((account, remote)) = target {
        for c in &mut choices {
            c.target = c.connection_id == account && c.remote_id == remote;
            c.check_busy |= c.target;
        }
    }
    local::Setup {
        step: 1,
        name: name.into(),
        slug: String::new(),
        email: sources
            .first()
            .map(|s| s.address.clone())
            .unwrap_or_default(),
        calendars: choices,
        schedule: Schedule::working_hours(&new_id("s"), "Working hours", zone),
        event_type_id: new_id("et"),
        done: local::Progress::default(),
    }
}

/// The host's name: the demo's host; else the full name of the computer's user; else the
/// address's name ("sam" from sam@example.com).
pub(super) fn host_name(address: &str) -> String {
    if service().is_demo() {
        return "Sam Rivera".into();
    }
    let user = std::env::var("USER").unwrap_or_default();
    let full = std::fs::read_to_string("/etc/passwd")
        .ok()
        .and_then(|passwd| {
            passwd.lines().find_map(|line| {
                let fields: Vec<&str> = line.split(':').collect();
                (fields.first() == Some(&user.as_str()))
                    .then(|| {
                        fields
                            .get(4)?
                            .split(',')
                            .next()
                            .map(str::trim)
                            .map(String::from)
                    })
                    .flatten()
            })
        })
        .filter(|name| !name.is_empty());
    full.unwrap_or_else(|| {
        let local = address.split('@').next().unwrap_or("");
        let mut chars = local.chars();
        chars
            .next()
            .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
            .unwrap_or_default()
    })
}

/// A link name from text: lowercase letters, digits and single dashes.
pub(super) fn slugify(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if (c.is_whitespace() || c == '-' || c == '.' || c == '_') && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(40).collect()
}

/// The links a name can have, in the order the setup tries them: first name, first-last,
/// first and last together; else the address's name.
pub(super) fn slug_candidates(name: &str, address: &str) -> Vec<String> {
    let words: Vec<String> = name
        .split_whitespace()
        .map(slugify)
        .filter(|w| !w.is_empty())
        .collect();
    let mut out: Vec<String> = Vec::new();
    if let Some(first) = words.first() {
        out.push(first.clone());
        if let Some(last) = words.last().filter(|_| words.len() > 1) {
            out.push(format!("{first}-{last}"));
            out.push(format!("{first}{last}"));
        }
    }
    let local = slugify(address.split('@').next().unwrap_or(""));
    if !local.is_empty() && !out.contains(&local) {
        out.push(local);
    }
    out.retain(|s| s.len() >= 3);
    out
}

/// The event types "Turn on" makes: the ones of the last time booking was on, else "30 min
/// meeting"; all of them with the setup's hours.
pub(super) fn first_event_types(setup: &local::Setup, kept: Vec<EventType>) -> Vec<EventType> {
    if kept.is_empty() {
        return vec![EventType {
            id: setup.event_type_id.clone(),
            slug: "30-min-meeting".into(),
            title: "30 min meeting".into(),
            active: true,
            config: EventTypeConfig {
                schedule_id: setup.schedule.id.clone(),
                ..Default::default()
            },
            ..Default::default()
        }];
    }
    kept.into_iter()
        .map(|mut e| {
            e.config.schedule_id = setup.schedule.id.clone();
            e.url.clear();
            e
        })
        .collect()
}

/// A random id for a new event type, schedule or question.
pub(crate) fn new_id(prefix: &str) -> String {
    format!(
        "{prefix}_{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    )
}

pub(super) fn calendar_kind(account: &Account) -> Option<Kind> {
    let calendar = account.calendar.as_ref()?;
    match &calendar.backend {
        CalendarBackend::GoogleApi => Some(Kind::Google {
            own_read_grant: calendar.credential
                == CredentialRef::OAuth {
                    grant: GrantId::CalendarRead,
                },
        }),
        CalendarBackend::CalDav { home_set } => {
            let secret = match (&calendar.credential, &account.mail.credential) {
                (CredentialRef::CalendarPassword, _) => SecretKind::CalendarPassword,
                (CredentialRef::SameAsMail, CredentialRef::Password) => SecretKind::Password,
                // A Fastmail sign-in token is not a login the service can use.
                _ => return None,
            };
            let user = crate::service::caldav::caldav_user(account);
            Some(Kind::CalDav {
                url: home_set.clone(),
                user,
                secret,
            })
        }
        CalendarBackend::Graph => None,
    }
}
