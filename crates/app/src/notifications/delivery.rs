//! One native alert per account for the mail its "Notify me about" choice covers. Keep only
//! the message identities in the current alert, so a sync can withdraw read or archived mail
//! without loading bodies. Calendar reminders: one per event occurrence (`reminders`).
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cxx_qt::CxxQtThread;
use cxx_qt_lib::QString;
use hyperbox_core::contract::model::{AccountId, MessageId, Timestamp};
use hyperbox_core::contract::store::NoticeMessage;
use hyperbox_desktop::notifications::{
    self as desktop, Category, NoticeEvent, NoticeId, Notifier, debug,
};
use hyperbox_sync::{AccountState, CalendarOutcome, Event, OutboxId, OutboxState};
use jiff::tz::TimeZone;
use tokio::sync::{broadcast, mpsc, watch};

use super::calendar_watch::{self as watch_cal, Clock, Kind, Seen};
use super::reminders::{self, Upcoming};
use super::{Preferences, Scope, qobject::DesktopNotifications};
use crate::service::service;

/// Why the account's new mail gets no notification now: its preferences, or the account is out
/// of the unified mailboxes.
fn mail_blocked(prefs: &Preferences, account: AccountId) -> Option<&'static str> {
    prefs.blocked(account).or_else(|| {
        service()
            .account(account)
            .is_some_and(|a| !crate::mailbox::in_unified(&a))
            .then_some("the account is out of the Unified Inbox")
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Mail(AccountId),
    /// "Remind me if no reply" fired for this thread.
    NoReply(AccountId, i64),
    SignIn(AccountId),
    Failed(AccountId, OutboxId),
    Background,
    /// A reminder for one event occurrence (the store's id): C1, C1a, C1b, C2.
    Event(i64),
    /// C2b: 2+ missed reminders at once.
    Missed,
    /// C8: many calendar changes for one account at once.
    Updates(AccountId),
    /// A booking change (booking.md H-6), by a hash of the booking id; 0 is "Booking cannot
    /// reach your calendar".
    Booking(u64),
    /// A new version of Hyperbox: one at a time, updated in place as the update moves on.
    AppUpdate,
}

/// What the app asks the worker for, besides the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Request {
    /// The window closed for the first time and Hyperbox runs on in the background.
    StillRunning,
    /// A new version: its text, and the label of the button that takes the next step.
    AppUpdate {
        title: String,
        body: String,
        button: Option<String>,
    },
}

impl Key {
    fn calendar(self) -> bool {
        matches!(
            self,
            Key::Event(_) | Key::Missed | Key::Updates(_) | Key::Booking(_)
        )
    }
}

fn booking_key(id: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut hasher);
    hasher.finish().max(1)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Notice {
    title: String,
    body: String,
    // New mail opens the thread it names. A catch-up summary opens the account's Inbox.
    thread: Option<i64>,
    event: Option<EventTarget>,
}

/// Where a calendar notification's click and its buttons go.
#[derive(Debug, Clone, PartialEq, Eq)]
struct EventTarget {
    account: AccountId,
    /// The local date that the calendar opens on.
    date: String,
    join: Option<String>,
    kind: Notifies,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Notifies {
    /// C1–C2: closes when the event ends.
    Reminder,
    /// C4: Yes, Maybe, No answer it; closes when it is answered (CR9).
    Invitation { etag: String, series: bool },
    /// C5: opens the event card.
    Change,
    /// C6, C8: the event is gone; the click opens its day.
    Day,
}

const JOIN: &str = "join";
/// The app update's button: "Update now" or "Restart to update".
const UPDATE: &str = "update";
const ANSWERS: [(&str, &str); 3] = [
    ("accepted", "Yes"),
    ("tentative", "Maybe"),
    ("declined", "No"),
];

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn line(value: &str) -> String {
    value
        .chars()
        .take(320)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn text_or(value: &str, fallback: &str) -> String {
    let value = line(value);
    if value.is_empty() {
        fallback.into()
    } else {
        value
    }
}

fn sender(row: &NoticeMessage) -> String {
    text_or(
        row.from.name.as_deref().unwrap_or_default(),
        &line(&row.from.email),
    )
}

type Arrivals = BTreeMap<MessageId, Option<Timestamp>>;

/// `rows` are the ones the account's scope covers; `people` is true for "Mail from people".
fn mail_notice(
    rows: &mut [NoticeMessage],
    arrivals: &Arrivals,
    account: Option<&str>,
    people: bool,
    now: Timestamp,
) -> Option<Notice> {
    let received =
        |row: &NoticeMessage| arrivals.get(&row.id).copied().flatten().unwrap_or(row.date);
    // People first (N2), each part newest first: the first row is the one N1 and N2 name.
    rows.sort_unstable_by_key(|r| (r.automated, std::cmp::Reverse((received(r), r.id))));
    let first = rows.first()?;
    let count = rows.len();
    let overdue = rows.iter().any(|r| received(r) < now.saturating_sub(3600));
    let (mut title, body, thread) = if overdue {
        let title = match (count, people) {
            (1, true) => "1 new message from a person".into(),
            (_, true) => format!("{count} new messages from people"),
            (1, false) => "1 new message".into(),
            (_, false) => format!("{count} new messages"),
        };
        (title, "While you were offline.".into(), None)
    } else {
        // Geary's look (owner, 2026-11-21): the newest names the notification and a click
        // opens it; the others are a count.
        let mut body = text_or(&first.subject, "No subject");
        match count - 1 {
            0 => {}
            1 => body.push_str("\n(1 other new message)"),
            others => body.push_str(&format!("\n({others} other new messages)")),
        }
        (sender(first), body, Some(first.thread.0))
    };
    if let Some(name) = account {
        title.push_str(" · ");
        title.push_str(&line(name));
    }
    Some(Notice {
        title,
        body,
        thread,
        event: None,
    })
}

/// Above the [`Notifier`]: which mail gets a notification, one per account, kept current.
/// The same on every OS; only the notifier is per OS (docs/adr/0010).
struct Delivery<N> {
    desktop: Option<N>,
    shown: HashMap<Key, (NoticeId, Notice)>,
    arrivals: HashMap<AccountId, Arrivals>,
    sign_in: std::collections::HashSet<AccountId>,
    /// Answers sent from a notification, by request: the event, its title and day, for C9.
    answers: HashMap<String, (i64, String, String)>,
    /// A calendar sync came in since the start: changes before it were made while away (CR3).
    synced: bool,
    /// The booking each booking notification opens.
    booking_ids: HashMap<u64, String>,
    /// The label of the app update's button, if it has one.
    update_button: Option<String>,
}

impl<N: Notifier> Delivery<N> {
    fn new(desktop: Option<N>) -> Self {
        Self {
            desktop,
            shown: HashMap::new(),
            arrivals: HashMap::new(),
            sign_in: Default::default(),
            answers: HashMap::new(),
            synced: false,
            booking_ids: HashMap::new(),
            update_button: None,
        }
    }

    /// A booking change: one notification per booking, updated in place. Not while the window
    /// is active (the screens show it) and not when Settings › Booking turned them off.
    async fn booking(&mut self, notice: crate::service::booking::Notice, prefs: &Preferences) {
        if prefs.foreground {
            debug(|| "booking change: not sent: the window is active".into());
            return;
        }
        if !crate::service::booking::bookings()
            .notify
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            debug(|| "booking change: not sent: booking notifications are off".into());
            return;
        }
        let Some((title, body)) =
            super::booking_notice::text(&notice, &TimeZone::system(), prefs.twelve_hour)
        else {
            return;
        };
        let id = notice.booking.map(|b| b.id).unwrap_or_default();
        let key = if id.is_empty() { 0 } else { booking_key(&id) };
        self.booking_ids.insert(key, id);
        self.show(
            Key::Booking(key),
            Notice {
                title,
                body,
                thread: None,
                event: None,
            },
        )
        .await;
    }

    async fn show(&mut self, key: Key, notice: Notice) -> bool {
        let Some(bus) = &mut self.desktop else {
            debug(|| format!("{key:?}: not sent: no notification service"));
            return false;
        };
        let previous = self.shown.get(&key);
        if previous.is_some_and(|(_, n)| *n == notice) {
            debug(|| format!("{key:?}: unchanged"));
            return true;
        }
        let category = match key {
            Key::Mail(_) => Category::MailArrived,
            _ if key.calendar() => Category::Calendar,
            _ => Category::Mail,
        };
        let update_button;
        let buttons: &[(&str, &str)] = match &notice.event {
            Some(EventTarget {
                kind: Notifies::Invitation { .. },
                ..
            }) => &ANSWERS,
            Some(EventTarget { join: Some(_), .. }) => &[(JOIN, "Join")],
            None if key == Key::AppUpdate => match &self.update_button {
                Some(label) => {
                    update_button = [(UPDATE, label.as_str())];
                    &update_button
                }
                None => &[],
            },
            _ => &[],
        };
        let text = desktop::Notice {
            summary: &notice.title,
            body: &notice.body,
            category,
            buttons,
        };
        let replaces = previous.map(|(id, _)| id.clone());
        match bus.show(replaces.as_ref(), &text).await {
            Ok(id) => {
                debug(|| match &replaces {
                    Some(old) if *old == id => format!("{key:?}: updated id {}", id.number()),
                    _ => format!("{key:?}: sent id {} ({})", id.number(), bus.kind()),
                });
                self.shown.insert(key, (id, notice));
                true
            }
            Err(e) => {
                log::warn!("a desktop notification failed: {e}");
                false
            }
        }
    }

    async fn withdraw(&mut self, key: Key) {
        if let Key::Mail(account) = key {
            self.arrivals.remove(&account);
        }
        if let Some((id, _)) = self.shown.remove(&key)
            && let Some(bus) = &mut self.desktop
        {
            debug(|| format!("{key:?}: closed id {}", id.number()));
            if let Err(e) = bus.close(&id).await {
                log::warn!("closing a desktop notification failed: {e}");
            }
        }
    }

    async fn preferences_changed(&mut self, prefs: Preferences) {
        debug(|| {
            format!(
                "notify me about: {:?}, window active: {}, own choices: {:?}",
                prefs.scope, prefs.foreground, prefs.accounts
            )
        });
        let keys = self.shown.keys().copied().collect::<Vec<_>>();
        for key in keys {
            // Reminders show also while the window is active (CR4).
            // The app's own notices stay: the window shows no other sign of them.
            if prefs.foreground
                && !matches!(key, Key::Background | Key::AppUpdate)
                && !key.calendar()
            {
                self.withdraw(key).await;
            } else if let Key::Mail(account) = key {
                // A narrower scope drops the mail it no longer covers; Nothing withdraws.
                self.refresh(account, &prefs).await;
            }
        }
    }

    async fn refresh(&mut self, account: AccountId, prefs: &Preferences) {
        let Some(arrivals) = self.arrivals.get(&account) else {
            return;
        };
        let ids: Vec<_> = arrivals.keys().copied().collect();
        let count = ids.len();
        let mut rows = match service()
            .read(move |s| s.notification_mail(account, &ids))
            .await
        {
            Ok(rows) => rows,
            Err(e) => {
                log::warn!("notification mail could not be read: {e}");
                return;
            }
        };
        let owner = service().account(account);
        let blocked = mail_blocked(prefs, account);
        let people = prefs.scope(account) == Scope::People;
        let unread = !rows.is_empty();
        if people {
            rows.retain(|r| !r.automated);
        }
        if rows.is_empty() || owner.is_none() || blocked.is_some() {
            debug(|| {
                let why = blocked.unwrap_or(if owner.is_none() {
                    "account removed"
                } else if unread {
                    "automated, and Notify me about is Mail from people"
                } else {
                    "read, archived, from you, or not in the Inbox"
                });
                format!(
                    "account {}: none of {count} new messages notifies ({why})",
                    account.0
                )
            });
            self.withdraw(Key::Mail(account)).await;
            return;
        }
        let name = owner
            .as_ref()
            .filter(|_| service().accounts().iter().filter(|a| a.has_mail()).count() > 1)
            .map(|a| a.name.as_str());
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let notice = mail_notice(&mut rows, arrivals, name, people, now).expect("nonempty above");
        let remaining = rows.iter().map(|r| (r.id, arrivals[&r.id])).collect();
        if self.show(Key::Mail(account), notice).await {
            self.arrivals.insert(account, remaining);
        } else {
            self.withdraw(Key::Mail(account)).await;
        }
    }

    async fn engine(&mut self, event: Event, prefs: &watch::Receiver<Preferences>) {
        match event {
            Event::NewMail { account, messages } => {
                let prefs = prefs.borrow().clone();
                let blocked = mail_blocked(&prefs, account);
                debug(|| {
                    format!(
                        "account {}: {} new messages{}",
                        account.0,
                        messages.len(),
                        blocked.map_or(String::new(), |why| format!(", not sent: {why}"))
                    )
                });
                if blocked.is_none() {
                    self.arrivals.entry(account).or_default().extend(messages);
                    self.refresh(account, &prefs).await;
                }
            }
            Event::ThreadsChanged { account } => {
                let prefs = prefs.borrow().clone();
                self.refresh(account, &prefs).await;
            }
            Event::NoReply {
                account,
                thread,
                subject,
            } => {
                if let Some(why) = prefs.borrow().blocked(account) {
                    debug(|| format!("account {}: no reply: not sent: {why}", account.0));
                    return;
                }
                self.show(
                    Key::NoReply(account, thread.0),
                    Notice {
                        title: format!("No reply to “{}”", text_or(&subject, "No subject")),
                        body: "The thread is at the top of the Inbox again.".into(),
                        thread: Some(thread.0),
                        event: None,
                    },
                )
                .await;
            }
            Event::Account {
                account,
                state: AccountState::SignInNeeded,
            } => {
                if !self.sign_in.insert(account) || prefs.borrow().foreground {
                    debug(|| format!("account {}: sign-in needed: not sent", account.0));
                    return;
                }
                let Some(a) = service().account(account) else {
                    return;
                };
                let (title, body) = if crate::service::signs_in_with_google(&a) {
                    (
                        "Gmail asks to sign in again".into(),
                        "Google asks every 7 days while Hyperbox is in testing.",
                    )
                } else {
                    (
                        format!("{} stopped syncing", line(&a.name)),
                        "Sign in again to get new mail.",
                    )
                };
                self.show(
                    Key::SignIn(account),
                    Notice {
                        title,
                        body: body.into(),
                        thread: None,
                        event: None,
                    },
                )
                .await;
            }
            Event::Account {
                account,
                state: AccountState::Idle,
            } if self.sign_in.remove(&account) => {
                self.withdraw(Key::SignIn(account)).await;
            }
            Event::Outbox {
                account,
                id,
                state: OutboxState::Failed(reason),
            } => {
                if prefs.borrow().foreground {
                    return;
                }
                let Ok(items) = service().engine.outbox().await else {
                    return;
                };
                let Some(item) = items
                    .iter()
                    .find(|r| r.id == id && matches!(r.state, OutboxState::Failed(_)))
                else {
                    return;
                };
                if prefs.borrow().foreground {
                    return;
                }
                let subject = text_or(&item.subject, "No subject");
                let title = if reason == hyperbox_core::contract::Error::SendUnconfirmed.to_string()
                {
                    format!("“{subject}” needs attention")
                } else {
                    format!("“{subject}” was not sent")
                };
                self.show(
                    Key::Failed(account, id),
                    Notice {
                        title,
                        body: line(&reason),
                        thread: None,
                        event: None,
                    },
                )
                .await;
            }
            Event::Outbox { account, id, .. } => self.withdraw(Key::Failed(account, id)).await,
            Event::CalendarAction { account, outcome } => match outcome {
                CalendarOutcome::Failed { requests, message }
                | CalendarOutcome::Conflict { requests, message } => {
                    for request in requests {
                        let Some((id, title, date)) = self.answers.remove(&request) else {
                            continue;
                        };
                        // C9: the server would not take the answer; the card shows why.
                        let notice = Notice {
                            title: format!("Your answer to “{title}” was not sent"),
                            body: line(&message),
                            thread: None,
                            event: Some(EventTarget {
                                account,
                                date,
                                join: None,
                                kind: Notifies::Change,
                            }),
                        };
                        self.show(Key::Event(id), notice).await;
                    }
                }
                CalendarOutcome::Sent { request, .. } => {
                    self.answers.remove(&request);
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// Shows the calendar reminders that are due, withdraws the ones of events that ended or
    /// went away, and returns when the next reminder is due.
    async fn remind(&mut self, prefs: &Preferences) -> Option<i64> {
        const DAY: i64 = 86_400_000;
        let now = now_ms();
        let tz = TimeZone::system();
        let read = {
            let tz = tz.clone();
            service()
                .calendar_read(move |store| {
                    let day = |ms: i64| {
                        jiff::Timestamp::from_millisecond(ms)
                            .map(|t| t.to_zoned(tz.clone()).date().to_string())
                            .unwrap_or_default()
                    };
                    let (from, to) = (now - 2 * DAY, now + 2 * DAY);
                    let rows = store.calendar_events(from, to, &day(from), &day(to))?;
                    let events: Vec<_> = rows
                        .iter()
                        .filter_map(|(id, e)| Upcoming::of(*id, e, &tz))
                        .collect();
                    let fired = store.fired_reminders(&reminders::marks(&events, &tz))?;
                    let accounts: HashMap<i64, AccountId> = store
                        .calendars()?
                        .into_iter()
                        .map(|c| (c.id, c.account))
                        .collect();
                    Ok((events, fired, accounts))
                })
                .await
        };
        let (events, fired, accounts) = match read {
            Ok(read) => read,
            Err(e) => {
                log::warn!("calendar reminders could not be read: {e}");
                return None;
            }
        };
        let current: HashSet<i64> = events
            .iter()
            .filter(|e| e.end_ms > now)
            .map(|e| e.id)
            .collect();
        let gone: Vec<Key> = self
            .shown
            .iter()
            .filter(|(k, (_, n))| {
                matches!(k, Key::Event(id) if !current.contains(id))
                    && n.event
                        .as_ref()
                        .is_some_and(|e| e.kind == Notifies::Reminder)
            })
            .map(|(k, _)| *k)
            .collect();
        for key in gone {
            self.withdraw(key).await;
        }
        let (due, next) = reminders::due(&events, &fired, now, &tz);
        let several = service().accounts().len() > 1;
        let mut spent = Vec::new();
        let (missed, on_time): (Vec<_>, Vec<_>) = due
            .into_iter()
            .filter(|d| accounts.contains_key(&d.event.calendar))
            .partition(|d| d.late);
        let (summary, single): (Vec<_>, Vec<_>) = if missed.len() >= 2 {
            (missed, on_time)
        } else {
            (Vec::new(), missed.into_iter().chain(on_time).collect())
        };
        if !summary.is_empty() {
            let (title, body) = reminders::missed_summary(&summary, &tz, prefs.twelve_hour);
            let notice = Notice {
                title,
                body,
                thread: None,
                event: None,
            };
            if self.show(Key::Missed, notice).await {
                spent.extend(summary.iter().flat_map(|d| d.marks.clone()));
            }
        }
        for due in single {
            let event = &due.event;
            let account = accounts[&event.calendar];
            let name = several
                .then(|| service().account(account))
                .flatten()
                .map(|a| line(&a.name));
            let notice = Notice {
                title: line(reminders::title_or(&event.title)),
                body: reminders::words(event, name.as_deref(), now),
                thread: None,
                event: Some(EventTarget {
                    account,
                    date: event.date.clone(),
                    join: event.join.clone(),
                    kind: Notifies::Reminder,
                }),
            };
            if self.show(Key::Event(event.id), notice).await {
                spent.extend(due.marks);
            }
        }
        if !spent.is_empty() {
            debug(|| format!("calendar: {} reminder marks fired", spent.len()));
            if let Err(e) = service()
                .calendar_write(move |store| store.mark_reminders_fired(&spent, now))
                .await
            {
                log::warn!("calendar reminders could not be saved: {e}");
            }
        }
        next
    }

    /// Compares the calendar with the copy the last pass saw and tells about invitations,
    /// changes and cancellations by someone else (C4–C8). `synced`: a calendar sync just came in.
    async fn watch_calendar(&mut self, prefs: &Preferences, synced: bool) {
        const DAY: i64 = 86_400_000;
        let now = now_ms();
        let tz = TimeZone::system();
        let read = {
            let tz = tz.clone();
            service()
                .calendar_read(move |store| {
                    let day = |ms: i64| {
                        jiff::Timestamp::from_millisecond(ms)
                            .map(|t| t.to_zoned(tz.clone()).date().to_string())
                            .unwrap_or_default()
                    };
                    let (from, to) = (now - DAY, now + watch_cal::HORIZON_MS);
                    let rows = store.calendar_events(from, to, &day(from), &day(to))?;
                    let calendars = store.calendars()?;
                    Ok((rows, store.seen_calendar()?, calendars))
                })
                .await
        };
        let (rows, (seen, horizons), calendars) = match read {
            Ok(read) => read,
            Err(e) => {
                log::warn!("calendar changes could not be read: {e}");
                return;
            }
        };
        let before: HashMap<i64, Seen> = seen
            .into_iter()
            .filter_map(|(id, state)| Some((id, serde_json::from_str(&state).ok()?)))
            .collect();
        let horizons: HashMap<i64, i64> = horizons.into_iter().collect();
        let mut current = HashMap::new();
        let mut waiting = HashSet::new();
        for (id, event) in &rows {
            match Seen::of(event, &tz) {
                Some(seen) => {
                    current.insert(*id, seen);
                }
                // A change made here waits to be sent: keep the copy seen before it.
                None => {
                    waiting.insert(*id);
                }
            }
        }
        let own = crate::calendar_week::mutations::own_changes();
        let mut found = watch_cal::compare(&before, &horizons, &current, &own, now);
        found.retain(|f| !waiting.contains(&f.id));
        let accounts: HashMap<i64, AccountId> =
            calendars.iter().map(|c| (c.id, c.account)).collect();
        // CR9: an invitation closes once it is answered or the event went away.
        let answered: Vec<Key> = self
            .shown
            .iter()
            .filter(|(k, (_, n))| {
                let Key::Event(id) = k else { return false };
                matches!(
                    n.event,
                    Some(EventTarget {
                        kind: Notifies::Invitation { .. },
                        ..
                    })
                ) && current
                    .get(id)
                    .is_none_or(|e| e.cancelled || !e.unanswered())
            })
            .map(|(k, _)| *k)
            .collect();
        for key in answered {
            self.withdraw(key).await;
        }
        let quiet = prefs.foreground && prefs.calendar_shown;
        debug(|| {
            format!(
                "calendar: {} changes by someone else{}",
                found.len(),
                if quiet {
                    ", not sent: the calendar is shown"
                } else {
                    ""
                }
            )
        });
        if !quiet {
            self.tell_changes(&found, &current, &accounts, prefs, &tz)
                .await;
        }
        self.synced |= synced;
        // Save what this pass saw: a change waiting to be sent keeps its copy from before.
        let mut saved: Vec<(i64, String)> = current
            .iter()
            .filter_map(|(id, e)| Some((*id, serde_json::to_string(e).ok()?)))
            .collect();
        saved.extend(
            waiting
                .iter()
                .filter_map(|id| Some((*id, serde_json::to_string(before.get(id)?).ok()?))),
        );
        let horizon = now + watch_cal::HORIZON_MS;
        let horizons: Vec<_> = calendars.iter().map(|c| (c.id, horizon)).collect();
        if let Err(e) = service()
            .calendar_write(move |store| store.save_seen_calendar(&saved, &horizons))
            .await
        {
            log::warn!("calendar changes could not be saved: {e}");
        }
    }

    async fn tell_changes(
        &mut self,
        found: &[watch_cal::Found],
        current: &HashMap<i64, Seen>,
        accounts: &HashMap<i64, AccountId>,
        prefs: &Preferences,
        tz: &TimeZone,
    ) {
        let clock = Clock {
            tz: tz.clone(),
            twelve_hour: prefs.twelve_hour,
        };
        let several = service().accounts().len() > 1;
        let name = |account: AccountId| {
            several
                .then(|| service().account(account))
                .flatten()
                .map(|a| line(&a.name))
        };
        let mut by_account: BTreeMap<i64, Vec<&watch_cal::Found>> = BTreeMap::new();
        for f in found {
            if let Some(account) = accounts.get(&f.event.calendar) {
                by_account.entry(account.0).or_default().push(f);
            }
        }
        let away = !self.synced;
        for (account, found) in by_account {
            let account = AccountId(account);
            // CN6 and CR3: many at once, or found after time away, give one summary.
            if found.len() >= 4 || (away && found.len() >= 2) {
                let (mut title, body) = watch_cal::summary(&found, away);
                if let Some(name) = name(account) {
                    title.push_str(&format!(" · {name}"));
                }
                let notice = Notice {
                    title,
                    body,
                    thread: None,
                    event: Some(EventTarget {
                        account,
                        date: found[0].event.date.clone(),
                        join: None,
                        kind: Notifies::Day,
                    }),
                };
                self.show(Key::Updates(account), notice).await;
                continue;
            }
            for f in found {
                let e = &f.event;
                let title = line(watch_cal::title_or(&e.title));
                let soon = e.start_ms - now_ms() <= 10 * 60_000;
                let (title, mut body, kind, join) = match &f.kind {
                    Kind::Invited => {
                        let conflict = watch_cal::conflict(e, f.id, current);
                        let body = watch_cal::invited(e, conflict, &clock);
                        let kind = Notifies::Invitation {
                            etag: e.etag.clone(),
                            series: e.series,
                        };
                        (title, body, kind, None)
                    }
                    Kind::Changed(what) => {
                        let before = f.before.as_ref().expect("a change has a copy before");
                        let link = what.contains(&watch_cal::What::Link);
                        let join = e.join.clone().filter(|_| link || soon);
                        (
                            title,
                            watch_cal::changed(e, before, what, &clock),
                            Notifies::Change,
                            join,
                        )
                    }
                    Kind::Cancelled => {
                        let (title, body) = watch_cal::cancelled(e, &clock);
                        (line(&title), body, Notifies::Day, None)
                    }
                };
                if let Some(name) = name(account) {
                    body.push_str(&format!(" · {name}"));
                }
                let notice = Notice {
                    title,
                    body,
                    thread: None,
                    event: Some(EventTarget {
                        account,
                        date: e.date.clone(),
                        join,
                        kind,
                    }),
                };
                self.show(Key::Event(f.id), notice).await;
            }
        }
    }

    fn signal(&mut self, event: NoticeEvent, qt: &CxxQtThread<DesktopNotifications>) {
        debug(|| match &event {
            NoticeEvent::Activated { id, token, action } => format!(
                "clicked id {}{} ({} activation token)",
                id.number(),
                action
                    .as_ref()
                    .map_or(String::new(), |a| format!(", button {a}")),
                if token.is_some() { "with an" } else { "no" }
            ),
            NoticeEvent::Closed(id) => format!("closed by the desktop: id {}", id.number()),
            NoticeEvent::ServiceLost(_) => "the notification service stopped".into(),
        });
        let (id, activation) = match event {
            NoticeEvent::Closed(id) => (id, None),
            NoticeEvent::Activated { id, token, action } => {
                (id, Some((token.unwrap_or_default(), action)))
            }
            NoticeEvent::ServiceLost(owner) => {
                self.shown.retain(|_, (id, _)| id.service() != owner);
                self.arrivals
                    .retain(|account, _| self.shown.contains_key(&Key::Mail(*account)));
                return;
            }
        };
        let Some(key) = self
            .shown
            .iter()
            .find_map(|(k, (shown, _))| (*shown == id).then_some(*k))
        else {
            debug(|| format!("id {}: no longer shown, ignored", id.number()));
            return;
        };
        let (_, notice) = self.shown.remove(&key).expect("matched above");
        if let Key::Mail(account) = key {
            self.arrivals.remove(&account);
        }
        if let Some((token, action)) = activation {
            // Yes, Maybe, No: the answer goes to the queue like the event card's;
            // the window stays where it is.
            if let (
                Key::Event(id),
                Some(answer),
                Some(EventTarget {
                    kind: Notifies::Invitation { etag, series },
                    date,
                    ..
                }),
            ) = (key, action.as_deref(), &notice.event)
                && ANSWERS.iter().any(|(a, _)| *a == answer)
            {
                let request = format!("notification-{id}-{}", now_ms());
                self.answers
                    .insert(request.clone(), (id, notice.title.clone(), date.clone()));
                let scope = if *series { "all" } else { "this" };
                let (etag, answer) = (etag.clone(), answer.to_owned());
                service().spawn(async move {
                    let key = format!("e:{id}");
                    if let Err(e) = crate::calendar_week::mutations::act(
                        key,
                        etag,
                        answer,
                        scope.into(),
                        request,
                    )
                    .await
                    {
                        log::warn!("the answer could not be saved: {e}");
                    }
                });
                return;
            }
            let event = notice.event.unwrap_or_else(|| EventTarget {
                account: AccountId(-1),
                date: String::new(),
                join: None,
                kind: Notifies::Day,
            });
            let (kind, account, target, detail) = match key {
                Key::Mail(a) => match notice.thread {
                    Some(t) => ("thread", a.0, t, String::new()),
                    None => ("inbox", a.0, -1, String::new()),
                },
                Key::NoReply(a, thread) => ("thread", a.0, thread, String::new()),
                Key::SignIn(a) => ("signin", a.0, -1, String::new()),
                Key::Failed(a, id) => ("outbox", a.0, id.0, String::new()),
                Key::Background => ("open", -1, -1, String::new()),
                Key::Event(id) => match (action.as_deref(), event.join, event.kind) {
                    (Some(JOIN), Some(url), _) => ("join", event.account.0, id, url),
                    (_, _, Notifies::Day) => ("day", event.account.0, -1, event.date),
                    _ => ("event", event.account.0, id, event.date),
                },
                Key::Missed => ("today", -1, -1, String::new()),
                Key::Updates(a) => ("day", a.0, -1, event.date),
                Key::Booking(0) => ("bookingSettings", -1, -1, String::new()),
                Key::Booking(hash) => (
                    "booking",
                    -1,
                    -1,
                    self.booking_ids.remove(&hash).unwrap_or_default(),
                ),
                // The button takes the update's next step; a click on the text opens the window.
                Key::AppUpdate if action.as_deref() == Some(UPDATE) => {
                    ("updateAction", -1, -1, String::new())
                }
                Key::AppUpdate => ("update", -1, -1, String::new()),
            };
            let _ = qt.queue(move |bridge| {
                let token = QString::from(token.as_str());
                // Join opens the browser; Hyperbox stays where it is.
                if kind != "join" {
                    crate::instance::activate_window(&token);
                }
                bridge.activated(
                    QString::from(kind),
                    account as f64,
                    target as f64,
                    QString::from(detail.as_str()),
                    token,
                );
            });
        }
    }
}

pub(super) async fn run<N, F>(
    qt: CxxQtThread<DesktopNotifications>,
    mut prefs: watch::Receiver<Preferences>,
    mut requests: mpsc::Receiver<Request>,
    mut engine: broadcast::Receiver<Event>,
    mut bookings: broadcast::Receiver<crate::service::booking::Notice>,
    mut connect: impl FnMut() -> F + Send,
) where
    N: Notifier,
    F: Future<Output = desktop::Result<N>> + Send,
{
    let mut state = Delivery::<N>::new(None);
    let mut reconnect = tokio::time::interval(Duration::from_secs(30));
    // The next reminder pass: at the next reminder, and at least each minute, so a wake from
    // sleep or a changed clock is seen soon (CR6, CR7).
    let reminder = tokio::time::sleep(Duration::ZERO);
    tokio::pin!(reminder);
    // The next calendar change pass: at the start, and 2 s after a calendar sync (a sync sends
    // one event per account).
    let changes = tokio::time::sleep(Duration::ZERO);
    tokio::pin!(changes);
    let mut compare = Some(false);
    // Report a missing service once, not every 30 s.
    let mut reported = false;
    loop {
        tokio::select! {
            biased;
            changed = prefs.changed() => {
                if changed.is_err() { break }
                let current = prefs.borrow_and_update().clone();
                state.preferences_changed(current).await;
            }
            _ = reconnect.tick(), if state.desktop.is_none() => {
                match connect().await {
                    Ok(mut bus) => {
                        let caps = bus.capabilities().await;
                        debug(|| format!("connected ({}): {caps:?}", bus.kind()));
                        state.desktop = Some(bus);
                        reported = false;
                    }
                    Err(e) => {
                        if !reported {
                            log::warn!("no desktop notification service: {e}");
                            reported = true;
                        }
                    }
                }
            }
            signal = async { state.desktop.as_mut().expect("guarded").next_event().await }, if state.desktop.is_some() => {
                match signal {
                    Some(event) => state.signal(event, &qt),
                    None => {
                        debug(|| "the notification connection ended".into());
                        state.desktop = None; state.shown.clear(); state.arrivals.clear();
                    }
                }
            }
            request = requests.recv() => match request {
                None => break,
                Some(Request::StillRunning) => {
                    state.show(Key::Background, Notice { title: "Hyperbox is still running".into(),
                        body: "It keeps getting mail and sending from the Outbox. Quit from the menu to stop it.".into(), thread: None, event: None }).await;
                }
                Some(Request::AppUpdate { title, body, button }) => {
                    state.update_button = button;
                    state.show(Key::AppUpdate, Notice { title, body, thread: None, event: None }).await;
                }
            },
            _ = &mut reminder, if state.desktop.is_some() => {
                let current = prefs.borrow().clone();
                let next = state.remind(&current).await;
                let wait = next.map_or(60_000, |at| (at - now_ms()).clamp(0, 60_000));
                reminder.as_mut().reset(tokio::time::Instant::now() + Duration::from_millis(wait as u64));
            }
            _ = &mut changes, if state.desktop.is_some() && compare.is_some() => {
                let current = prefs.borrow().clone();
                let synced = compare.take().unwrap_or_default();
                state.watch_calendar(&current, synced).await;
            }
            notice = bookings.recv(), if state.desktop.is_some() => match notice {
                Ok(notice) => {
                    let current = prefs.borrow().clone();
                    state.booking(notice, &current).await;
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            },
            event = engine.recv() => match event {
                Ok(e) => {
                    if matches!(e, Event::CalendarChanged { .. }) {
                        reminder.as_mut().reset(tokio::time::Instant::now());
                        compare = Some(true);
                        changes.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(2));
                    }
                    state.engine(e, &prefs).await
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    // Reconcile visible notifications with SQLite. Historical arrivals are never replayed.
                    let current = prefs.borrow().clone();
                    for account in state.arrivals.keys().copied().collect::<Vec<_>>() {
                        state.refresh(account, &current).await;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    }
    if let Some(bus) = &mut state.desktop {
        bus.close_all().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperbox_core::contract::model::{Address, ThreadId};

    fn example(id: i64) -> NoticeMessage {
        NoticeMessage {
            id: MessageId(id),
            thread: ThreadId(id + 10),
            date: id,
            from: Address {
                name: None,
                email: format!("person{id}@example.com"),
            },
            subject: String::new(),
            automated: false,
        }
    }

    #[test]
    fn single_group_and_catchup_target_the_thread_or_its_account_inbox() {
        let mut rows = vec![example(1)];
        // An old Date header on a just-delivered message is still a fresh arrival.
        let arrivals = (1..=5).map(|id| (MessageId(id), Some(8000 + id))).collect();
        let single = mail_notice(&mut rows, &arrivals, None, true, 8100).unwrap();
        assert_eq!(single.thread, Some(11));
        assert_eq!(single.title, "person1@example.com");
        assert_eq!(single.body, "No subject");
        rows.push(example(2));
        rows[1].subject = "Gate change".into();
        let pair = mail_notice(&mut rows[..2], &arrivals, None, true, 8100).unwrap();
        assert_eq!(pair.body, "Gate change\n(1 other new message)");
        rows.extend((3..=5).map(example));
        let group = mail_notice(&mut rows, &arrivals, Some("Work"), true, 8100).unwrap();
        assert_eq!(group.title, "person5@example.com · Work");
        assert_eq!(group.body, "No subject\n(4 other new messages)");
        assert_eq!(group.thread, Some(15), "a click opens the newest");
        let old = mail_notice(&mut rows, &arrivals, None, true, 14000).unwrap();
        assert_eq!(old.title, "5 new messages from people");
        assert_eq!(old.body, "While you were offline.");
        assert!(mail_notice(&mut [], &arrivals, None, true, 0).is_none());
    }

    #[test]
    fn all_new_mail_names_the_newest_person_and_counts_every_message() {
        let arrivals = (1..=4).map(|id| (MessageId(id), Some(8000 + id))).collect();
        // 4 and 3 are the newest, but they are automated.
        let mut rows: Vec<_> = (1..=4)
            .map(|id| NoticeMessage {
                automated: id > 2,
                ..example(id)
            })
            .collect();
        let group = mail_notice(&mut rows, &arrivals, None, false, 8100).unwrap();
        assert_eq!(group.title, "person2@example.com");
        assert_eq!(group.body, "No subject\n(3 other new messages)");
        assert_eq!(group.thread, Some(12));
        let machines = mail_notice(&mut rows[2..], &arrivals, None, false, 8100).unwrap();
        assert_eq!(machines.title, "person4@example.com");
        let old = mail_notice(&mut rows, &arrivals, None, false, 14000).unwrap();
        assert_eq!(old.title, "4 new messages");
        let one = mail_notice(&mut rows[..1], &arrivals, None, false, 14000).unwrap();
        assert_eq!(one.title, "1 new message");
    }

    fn text(title: &str) -> Notice {
        Notice {
            title: title.into(),
            body: "No subject".into(),
            thread: None,
            event: None,
        }
    }

    #[tokio::test]
    async fn one_notification_per_account_updated_in_place_through_any_notifier() {
        use hyperbox_desktop::notifications::fake;
        let (notifier, driver) = fake::fake();
        let mut delivery = Delivery::new(Some(notifier));
        let work = Key::Mail(AccountId(1));
        let home = Key::Mail(AccountId(2));
        assert!(delivery.show(work, text("person1@example.com")).await);
        assert!(delivery.show(home, text("person2@example.com")).await);
        assert!(delivery.show(work, text("2 new messages")).await);
        // The same text again is not a second call.
        assert!(delivery.show(work, text("2 new messages")).await);
        {
            let log = driver.log();
            let calls: Vec<_> = log
                .shown
                .iter()
                .map(|s| (s.number, s.replaced, s.category))
                .collect();
            assert_eq!(
                calls,
                [
                    (1, None, Category::MailArrived),
                    (2, None, Category::MailArrived),
                    (1, Some(1), Category::MailArrived),
                ]
            );
        }
        delivery.withdraw(work).await;
        assert_eq!(driver.log().closed, [1]);
        assert_eq!(driver.log().open.iter().copied().collect::<Vec<_>>(), [2]);

        // A failed call reports false, so the caller forgets the arrivals.
        driver.log().failing = true;
        assert!(!delivery.show(work, text("person1@example.com")).await);
        assert!(!delivery.shown.contains_key(&work));
        driver.log().failing = false;
        let mut none = Delivery::<fake::Fake>::new(None);
        assert!(
            !none
                .show(Key::Background, text("Hyperbox is still running"))
                .await
        );
    }

    #[tokio::test]
    async fn the_app_update_carries_its_next_step_and_stays_while_the_window_is_active() {
        use hyperbox_desktop::notifications::fake;
        let (notifier, driver) = fake::fake();
        let mut delivery = Delivery::new(Some(notifier));
        let notice = |title: &str| Notice {
            title: title.into(),
            body: String::new(),
            thread: None,
            event: None,
        };
        delivery.update_button = Some("Update now".into());
        assert!(
            delivery
                .show(Key::AppUpdate, notice("Hyperbox 9.9.9 is available"))
                .await
        );
        // A package install has no button: the package manager takes the step.
        delivery.update_button = None;
        assert!(
            delivery
                .show(Key::AppUpdate, notice("Hyperbox 9.9.9 is installed"))
                .await
        );
        {
            let log = driver.log();
            let shown: Vec<_> = log
                .shown
                .iter()
                .map(|s| (s.number, s.replaced, s.buttons.clone()))
                .collect();
            assert_eq!(
                shown,
                [(1, None, vec![UPDATE.to_string()]), (1, Some(1), vec![]),]
            );
        }
        delivery
            .preferences_changed(Preferences {
                scope: Scope::All,
                accounts: BTreeMap::new(),
                foreground: true,
                calendar_shown: false,
                twelve_hour: false,
            })
            .await;
        assert!(driver.log().closed.is_empty());
    }

    #[tokio::test]
    async fn no_reply_notifies_with_the_subject_unless_notifications_are_off() {
        use hyperbox_desktop::notifications::fake;
        let (notifier, driver) = fake::fake();
        let mut delivery = Delivery::new(Some(notifier));
        let prefs = |scope, foreground| Preferences {
            scope,
            accounts: BTreeMap::new(),
            foreground,
            calendar_shown: false,
            twelve_hour: false,
        };
        let event = |thread| Event::NoReply {
            account: AccountId(1),
            thread: ThreadId(thread),
            subject: "Gate".into(),
        };
        let (_off, off) = watch::channel(prefs(Scope::Nothing, false));
        delivery.engine(event(7), &off).await;
        let (_active, active) = watch::channel(prefs(Scope::All, true));
        delivery.engine(event(7), &active).await;
        assert!(driver.log().shown.is_empty());
        let (_on, on) = watch::channel(prefs(Scope::People, false));
        delivery.engine(event(7), &on).await;
        let log = driver.log();
        let shown: Vec<_> = log
            .shown
            .iter()
            .map(|s| (s.summary.as_str(), s.body.as_str()))
            .collect();
        assert_eq!(
            shown,
            [(
                "No reply to “Gate”",
                "The thread is at the top of the Inbox again."
            )]
        );
        assert_eq!(
            delivery.shown[&Key::NoReply(AccountId(1), 7)].1.thread,
            Some(7),
            "a click opens the thread"
        );
    }

    #[test]
    fn an_account_choice_overrides_the_choice_for_all_accounts() {
        let mut prefs = Preferences {
            scope: Scope::Nothing,
            accounts: [(AccountId(2), Scope::All), (AccountId(3), Scope::People)].into(),
            foreground: false,
            calendar_shown: false,
            twelve_hour: false,
        };
        assert_eq!(prefs.scope(AccountId(1)), Scope::Nothing);
        assert_eq!(prefs.scope(AccountId(2)), Scope::All);
        assert_eq!(
            prefs.blocked(AccountId(1)),
            Some("Notify me about is Nothing")
        );
        assert_eq!(prefs.blocked(AccountId(2)), None);
        assert_eq!(prefs.blocked(AccountId(3)), None);
        prefs.foreground = true;
        assert_eq!(prefs.blocked(AccountId(2)), Some("the window is active"));
    }
}
