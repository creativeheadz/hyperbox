use std::collections::{HashMap, HashSet};

use hyperbox_core::contract::{Error, Result, model::AccountId, store::Store};
use hyperbox_store::{
    SqliteStore,
    calendar::{CalendarEvent, When},
};
use jiff::{Timestamp, ToSpan, civil::Date, tz::TimeZone};
use serde::Serialize;
use serde_json::{Value, json};

pub(super) fn invalid(e: impl std::fmt::Display) -> Error {
    Error::Storage(format!("invalid calendar range: {e}"))
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Metadata<'a> {
    key: String,
    calendar_key: String,
    account_id: i64,
    editable: bool,
    can_respond: bool,
    can_remove: bool,
    calendar: &'a str,
    account: &'a str,
    tone: u8,
    shade: u8,
    title: &'a str,
    #[serde(flatten)]
    details: &'a hyperbox_store::calendar::Details,
    #[serde(flatten)]
    invitation: super::invitation::Presentation,
    /// An open conflict of the event's object.
    #[serde(skip_serializing_if = "Option::is_none")]
    conflict: Option<super::conflict::View>,
    start_date: String,
    end_date: String,
    start_ms: Option<i64>,
    end_ms: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Week<'a> {
    start_date: &'a str,
    accounts: Vec<Value>,
    /// The bar colors of the hues a person can pick for a calendar, in the menu's order.
    picks: Vec<String>,
    events: Vec<Segment<'a>>,
}

/// Packing reserves at least this share of the day for each timed event, so short events that
/// QML draws at their minimum height still get their own column. A share of the day, not
/// pixels (docs/adr/0012): QML keeps its minimum event height at or below one half-hour row.
const MIN_LENGTH_FRACTION: f64 = 1.0 / 48.0;
const DAY_MINUTES: u16 = 1440;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Segment<'a> {
    day: usize,
    span: usize,
    start_minute: u16,
    end_minute: u16,
    /// Where the event starts and how long it lasts, as shares of the day: QML scales them to
    /// its own hour height, so a resize does no Rust work.
    start_fraction: f64,
    length_fraction: f64,
    column: usize,
    columns: usize,
    lane: usize,
    all_day: bool,
    #[serde(flatten)]
    event: Metadata<'a>,
}

impl<'a> Segment<'a> {
    // Keep the natural end for the schedule and reserve the minimum visual length in packing.
    // Minutes are the day's 1440ths, so this is packing in shares of the day.
    fn occupied_until(&self) -> u16 {
        let least = (MIN_LENGTH_FRACTION * f64::from(DAY_MINUTES)).ceil() as u16;
        self.end_minute.max(self.start_minute + least)
    }

    fn new(event: Metadata<'a>, day: usize, start: u16, end: u16, all_day: bool) -> Self {
        let day_minutes = f64::from(DAY_MINUTES);
        Self {
            event,
            day,
            start_minute: start,
            end_minute: end,
            start_fraction: f64::from(start) / day_minutes,
            length_fraction: f64::from(end.saturating_sub(start)) / day_minutes,
            all_day,
            span: 1,
            column: 0,
            columns: 1,
            lane: 0,
        }
    }
}

#[cfg(test)]
pub(crate) fn read(store: &SqliteStore, start: &str, scope: &str, hidden: &str) -> Result<String> {
    read_days(store, start, scope, hidden, &TimeZone::system(), 7, None)
}

pub(super) fn read_days(
    store: &SqliteStore,
    start: &str,
    scope: &str,
    hidden: &str,
    tz: &TimeZone,
    days: usize,
    grounds: Option<&super::colors::Theme>,
) -> Result<String> {
    let start_date: Date = start.parse().map_err(invalid)?;
    let mut dates = Vec::with_capacity(days + 1);
    let mut boundaries = Vec::with_capacity(days + 1);
    for d in 0..=days as i64 {
        let date = start_date.checked_add(d.days()).map_err(invalid)?;
        dates.push(date);
        boundaries.push(
            tz.to_timestamp(date.at(0, 0, 0, 0))
                .map_err(invalid)?
                .as_millisecond(),
        );
    }
    let hidden: HashSet<String> = serde_json::from_str(hidden).map_err(invalid)?;
    let first_instant = Timestamp::from_millisecond(boundaries[0]).map_err(invalid)?;
    let folds: Vec<_> = tz
        .following(first_instant)
        .take_while(|t| t.timestamp().as_millisecond() < boundaries[days])
        .filter_map(|t| {
            let after = t.timestamp();
            let previous = Timestamp::from_millisecond(after.as_millisecond() - 1).ok()?;
            let before_offset = tz.to_offset(previous).seconds();
            let after_offset = t.offset().seconds();
            if before_offset <= after_offset {
                return None;
            }
            let previous = tz.to_datetime(previous);
            let before_min = minute(previous) + 1;
            let after_min = minute(tz.to_datetime(after));
            Some((after.as_millisecond(), before_min, after_min))
        })
        .collect();
    let mut accounts = store.accounts()?;
    accounts.sort_by_key(|account| (account.tone, account.id));
    let calendars = store.calendars()?;
    let tones: HashMap<AccountId, u8> = accounts.iter().map(|a| (a.id, a.tone)).collect();
    let colors = super::colors::colors(&calendars, grounds, &tones);
    let mut accounts_json = Vec::with_capacity(accounts.len());
    let mut visible = HashMap::new();
    for account in &accounts {
        let account_key = format!("a:{}", account.id.0);
        let mut list = Vec::new();
        for cal in calendars.iter().filter(|c| c.account == account.id) {
            let key = format!("c:{}", cal.id);
            if scope == key
                || (!hidden.contains(&key) && (scope.is_empty() || scope == account_key))
            {
                visible.insert(cal.id, (cal, account));
            }
            let color = colors.of(cal.id);
            list.push(json!({"key":key,"name":cal.name,"shade":cal.shade,"writable":cal.writable,"primary":cal.primary,
                "colors":color["colors"],"server":color["server"],"pick":color["pick"]}));
        }
        accounts_json.push(
            json!({"key":account_key,"name":account.name,"tone":account.tone,"calendars":list,
                "provider":provider(account),
                "address":account.address,"google":crate::service::calendar::supports_google(account),
                "caldav":crate::service::caldav::can_connect(account),
                "service":hyperbox_providers::of_account(account).name,
                "passwordHelp":hyperbox_providers::of_account(account).help.app_password,
                "connected":crate::service::calendar::connected(account),
                "calendarless":crate::service::calendar::calendarless(account)}),
        );
    }
    let mut rows = store.calendar_events(
        boundaries[0],
        boundaries[days],
        start,
        &dates[days].to_string(),
    )?;
    let (conflicts, keeping) = super::conflict::open(store.calendar_conflicts()?);
    // An event deleted here that the provider changed shows as the provider has it, struck.
    for ((calendar, _), copies) in &conflicts {
        if let (None, Some(theirs)) = (
            &copies.local,
            copies.remote.as_ref().and_then(|r| r.master.as_ref()),
        ) {
            let fresh = rows.iter().map(|(id, _)| *id).min().unwrap_or(0).min(0) - 1;
            rows.push((
                fresh,
                CalendarEvent {
                    calendar: *calendar,
                    uid: theirs.key.uid.clone(),
                    title: theirs.event.title.clone(),
                    when: theirs.event.when.clone(),
                    details: theirs.event.details.clone(),
                },
            ));
        }
    }
    let mut timed = Vec::new();
    let mut all_day = Vec::new();
    for (id, event) in &mut rows {
        let Some(&(cal, account)) = visible.get(&event.calendar) else {
            continue;
        };
        let object = match event.details.series_id.as_str() {
            "" => event.uid.clone(),
            series => series.to_owned(),
        };
        let key = (event.calendar, object);
        if keeping.contains(&key) {
            event.details.pending = true;
        }
        let conflict = conflicts.get(&key).map(|copies| {
            let rid = (event.details.original_start_ms)
                .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
                .map(|t| t.strftime("%Y%m%dT%H%M%SZ").to_string());
            super::conflict::view(key.0, &key.1, copies, provider(account), rid.as_deref(), tz)
        });
        let deleted_here = conflict.as_ref().is_some_and(|c| c.kind == "deletedHere");
        let mut data = Metadata {
            key: format!("e:{id}"),
            account_id: cal.account.0,
            can_remove: cal.writable
                && event.details.own_guest_copy
                && !event.details.cancelled
                && !deleted_here,
            can_respond: cal.writable
                && event.details.own_guest_copy
                && !event.details.cancelled
                && !deleted_here,
            editable: cal.writable
                && event.details.role == hyperbox_core::contract::calendar::Role::Organizer
                && !event.details.cancelled
                && !deleted_here,
            calendar_key: format!("c:{}", cal.id),
            calendar: &cal.name,
            account: &account.name,
            tone: account.tone,
            shade: cal.shade,
            title: &event.title,
            invitation: super::invitation::prepare(&mut event.details),
            conflict,
            details: &event.details,
            start_date: String::new(),
            end_date: String::new(),
            start_ms: None,
            end_ms: None,
        };
        // One damaged row is left out; the rest of the range still shows.
        let skip = |what: &str| log::warn!("skipped a calendar event with {what}");
        match &event.when {
            When::AllDay { start, end } => {
                let (Ok(from), Ok(to)) = (start.parse::<Date>(), end.parse::<Date>()) else {
                    skip("an unreadable date");
                    continue;
                };
                let first = dates[..days].partition_point(|d| *d < from);
                let last = dates[..days].partition_point(|d| *d < to);
                if first >= last {
                    continue;
                }
                data.start_date = start.clone();
                data.end_date = end.clone();
                let mut seg = Segment::new(data, first, 0, DAY_MINUTES, true);
                seg.span = last - first;
                all_day.push(seg);
            }
            When::Timed { start, end, .. } => {
                let (Ok(from), Ok(to)) = (
                    Timestamp::from_millisecond(*start),
                    Timestamp::from_millisecond(*end),
                ) else {
                    skip("an unreadable time");
                    continue;
                };
                let (from, to) = (tz.to_datetime(from), tz.to_datetime(to));
                data.start_date = from.date().to_string();
                data.end_date = to.date().to_string();
                data.start_ms = Some(*start);
                data.end_ms = Some(*end);
                // An event with no length holds its first moment, as in the store's index: one at
                // midnight would else end before its own day.
                let until = (*end).max(*start + 1);
                for (day, bounds) in boundaries.windows(2).enumerate() {
                    if *start >= bounds[1] || until <= bounds[0] {
                        continue;
                    }
                    let mut min = if *start <= bounds[0] { 0 } else { minute(from) };
                    let mut max = if *end >= bounds[1] {
                        1440
                    } else {
                        minute(to) + u16::from(to.second() != 0 || to.subsec_nanosecond() != 0)
                    };
                    // The grid draws a repeated wall-clock hour once. Cover every wall
                    // minute the event occupies on either side of the clock change.
                    for &(change, before, after) in &folds {
                        if *start < change
                            && *end >= change
                            && bounds[0] < change
                            && change <= bounds[1]
                        {
                            max = max.max(before);
                            if *end > change && change < bounds[1] {
                                min = min.min(after);
                            }
                        }
                    }
                    timed.push(Segment::new(
                        data.clone(),
                        day,
                        min,
                        max.max(min + 1),
                        false,
                    ));
                }
            }
        }
    }
    pack(&mut timed);
    all_day.sort_by_key(|e| (e.day, std::cmp::Reverse(e.span)));
    let mut lane_ends = Vec::new();
    for e in &mut all_day {
        e.lane = claim_lane(&mut lane_ends, e.day, e.day + e.span);
    }
    timed.extend(all_day);
    serde_json::to_string(&Week {
        start_date: start,
        accounts: accounts_json,
        picks: colors.picks,
        events: timed,
    })
    .map_err(invalid)
}

/// The name in the color menu's "<provider>’s color" and the conflict card's "Use
/// <provider>’s", and the calendar page's line about a provider with no calendar ("Proton");
/// empty when the app does not know it. Microsoft covers Outlook.com and Microsoft 365.
fn provider(account: &hyperbox_core::contract::model::Account) -> &'static str {
    use hyperbox_core::contract::model::ProfileId;
    if !account.has_mail() {
        return "CalDAV";
    }
    match account.profile {
        ProfileId::Google => "Google",
        ProfileId::Microsoft => "Microsoft",
        ProfileId::Fastmail => "Fastmail",
        ProfileId::Icloud => "iCloud",
        ProfileId::Yahoo => "Yahoo",
        ProfileId::Proton => "Proton",
        ProfileId::Generic => "",
    }
}

fn minute(time: jiff::civil::DateTime) -> u16 {
    (time.hour() as u16) * 60 + (time.minute() as u16)
}

fn claim_lane<T: Copy + Ord>(ends: &mut Vec<T>, start: T, end: T) -> usize {
    let slot = ends.iter().position(|&v| v <= start).unwrap_or(ends.len());
    if slot == ends.len() {
        ends.push(end);
    } else {
        ends[slot] = end;
    }
    slot
}

fn pack(events: &mut [Segment]) {
    events.sort_by_key(|e| (e.day, e.start_minute, std::cmp::Reverse(e.end_minute)));
    let mut start = 0;
    while start < events.len() {
        let mut end = start + 1;
        let mut until = events[start].occupied_until();
        while end < events.len()
            && events[end].day == events[start].day
            && events[end].start_minute < until
        {
            until = until.max(events[end].occupied_until());
            end += 1;
        }
        let cluster = &mut events[start..end];
        let mut columns = Vec::new();
        for event in &mut *cluster {
            event.column = claim_lane(&mut columns, event.start_minute, event.occupied_until());
        }
        for event in cluster {
            event.columns = columns.len();
        }
        start = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperbox_store::calendar::CalendarEvent;
    use std::time::Instant;

    /// Outlook.com and Microsoft 365 share one name: the conflict card says "Use Microsoft’s".
    #[test]
    fn a_microsoft_account_is_named_microsoft() {
        let account =
            crate::service::microsoft_account("you@outlook.com".into(), "Outlook".into(), 1);
        assert_eq!(provider(&account), "Microsoft");
    }

    /// The calendar page names only providers that do not share a calendar (Proton). A
    /// Microsoft account gets its calendar with the Microsoft sign-in: with it, it is connected;
    /// without it (an account from before Graph), it is still never named.
    #[test]
    fn only_an_account_with_no_calendar_service_is_calendarless() {
        use crate::service::calendar::{calendarless, connected};
        let microsoft =
            crate::service::microsoft_account("you@outlook.com".into(), "Outlook".into(), 1);
        assert!(connected(&microsoft));
        assert!(!calendarless(&microsoft));
        let older = hyperbox_core::contract::model::Account {
            calendar: None,
            ..microsoft
        };
        assert!(!connected(&older));
        assert!(!calendarless(&older));

        let mut proton = hyperbox_conformance::engine::imap_account();
        proton.address = "me@proton.example".into();
        proton.profile = hyperbox_core::contract::model::ProfileId::Proton;
        assert!(calendarless(&proton));
        assert_eq!(provider(&proton), "Proton");
        let mut fastmail = proton.clone();
        fastmail.profile = hyperbox_core::contract::model::ProfileId::Fastmail;
        assert!(!calendarless(&fastmail));
    }

    fn timed(cal: i64, uid: &str, start: i64, end: i64) -> CalendarEvent {
        CalendarEvent {
            calendar: cal,
            uid: uid.into(),
            title: "Weekly meeting".into(),
            when: When::Timed {
                start,
                end,
                timezone: "America/New_York".into(),
            },
            details: Default::default(),
        }
    }
    fn utc(s: &str) -> i64 {
        s.parse::<Timestamp>().unwrap().as_millisecond()
    }
    fn calendar(store: &mut SqliteStore, name: &str, tone: u8) -> i64 {
        let account = store
            .add_account(&crate::service::gmail_api_account(
                &format!("{name}@example.com"),
                name,
                tone,
            ))
            .unwrap();
        let info = hyperbox_core::contract::calendar::CalendarInfo {
            remote_id: "default".into(),
            name: "Team".into(),
            primary: true,
            writable: true,
            ..Default::default()
        };
        store.save_calendar(account, &info, 1).unwrap()
    }

    #[test]
    fn each_calendar_carries_its_colors_for_the_theme() {
        let mut store = SqliteStore::in_memory().unwrap();
        let account = store
            .add_account(&crate::service::gmail_api_account(
                "me@example.com",
                "Gmail",
                1,
            ))
            .unwrap();
        for (name, color) in [("Personal", Some("#4986e7")), ("Holidays", None)] {
            let info = hyperbox_core::contract::calendar::CalendarInfo {
                remote_id: name.into(),
                name: name.into(),
                color: color.map(Into::into),
                ..Default::default()
            };
            store.save_calendar(account, &info, 1).unwrap();
        }
        let dark = super::super::colors::grounds("#0b0b0e #141417 #1c1c20 #101013");
        let week = |grounds| -> Value {
            let json = read_days(&store, "2026-11-09", "", "[]", &TimeZone::UTC, 7, grounds);
            serde_json::from_str(&json.unwrap()).unwrap()
        };
        let themed = week(dark.as_ref());
        let account = &themed["accounts"][0];
        assert_eq!(account["provider"], "Google");
        let [personal, holidays] = [&account["calendars"][0], &account["calendars"][1]];
        assert!(
            personal["colors"]["bar"]
                .as_str()
                .is_some_and(|c| c.starts_with('#'))
        );
        assert!(personal["server"].is_string() && personal["pick"].is_null());
        assert!(holidays["colors"].is_null() && holidays["server"].is_null());
        assert_eq!(themed["picks"].as_array().map(Vec::len), Some(12));
        // Before QML gives the theme, every calendar keeps its account shade.
        let plain = week(None);
        assert!(plain["accounts"][0]["calendars"][0]["colors"].is_null());
        assert_eq!(plain["picks"], json!([]));
    }

    #[test]
    fn cached_meeting_url_opens_without_provider_sync() {
        let mut store = SqliteStore::in_memory().unwrap();
        let cal = calendar(&mut store, "work", 2);
        let start = utc("2026-11-09T09:00:00Z");
        let mut event = timed(cal, "zoom", start, start + 600_000);
        event.details.notes =
            "Review agenda.\nJoin Zoom Meeting\nhttps://work.zoom.us/j/123\nPasscode: 432".into();
        store.save_calendar_events(&[event]).unwrap();
        let json = read_days(&store, "2026-11-09", "", "[]", &TimeZone::UTC, 7, None).unwrap();
        let week: Value = serde_json::from_str(&json).unwrap();
        let cached = &week["events"][0];
        assert_eq!(cached["joinUrl"], "https://work.zoom.us/j/123");
        assert_eq!(cached["meetingProvider"], "Zoom");
        assert_eq!(cached["notes"], "Review agenda.");
        assert!(
            cached["invitationDetails"]
                .as_str()
                .unwrap()
                .contains("Passcode: 432")
        );
    }

    #[test]
    fn short_meetings_leave_room_for_both_targets() {
        let mut store = SqliteStore::in_memory().unwrap();
        let cal = calendar(&mut store, "work", 2);
        let start = utc("2026-11-09T09:00:00Z");
        let events = [
            timed(cal, "early", start, start + 600_000),
            timed(cal, "later", start + 900_000, start + 1_800_000),
            timed(cal, "later still", start + 3_600_000, start + 4_200_000),
        ];
        store.save_calendar_events(&events).unwrap();
        let out = read_days(&store, "2026-11-09", "", "[]", &TimeZone::UTC, 7, None).unwrap();
        let data: Value = serde_json::from_str(&out).unwrap();
        let rows = data["events"].as_array().unwrap();
        assert_eq!(rows[0]["endMinute"], 550);
        assert_eq!(rows[0]["columns"], 2);
        assert_eq!(rows[1]["column"], 1);
        assert_eq!(rows[2]["columns"], 1);
    }

    #[test]
    fn one_bad_stored_row_does_not_blank_the_week() {
        let mut store = SqliteStore::in_memory().unwrap();
        let cal = calendar(&mut store, "work", 2);
        let start = utc("2026-11-09T09:00:00Z");
        let mut bad_date = timed(cal, "bad-date", 0, 0);
        bad_date.when = When::AllDay {
            start: "2026-11-10x".into(),
            end: "2026-11-11".into(),
        };
        let events = [
            timed(cal, "good", start, start + 600_000),
            // Before the first representable instant.
            timed(cal, "out-of-range", -9_000_000_000_000_000, start + 60_000),
            bad_date,
        ];
        store.save_calendar_events(&events).unwrap();
        let out = read_days(&store, "2026-11-09", "", "[]", &TimeZone::UTC, 7, None).unwrap();
        let data: Value = serde_json::from_str(&out).unwrap();
        let rows = data["events"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["startMs"], start);
    }

    /// An event with no length shows once, on the day it starts, also at that day's first moment.
    #[test]
    fn an_event_with_no_length_shows_on_its_day() {
        let tz = TimeZone::get("Europe/Berlin").unwrap();
        // The first moment of the range, a midnight inside it, a time of day, and the midnight
        // after the range, which is not in it.
        for (at, shown) in [
            ("2026-11-09T00:00", Some((0, 0))),
            ("2026-11-11T00:00", Some((2, 0))),
            ("2026-11-11T09:00", Some((2, 540))),
            ("2026-11-16T00:00", None),
        ] {
            let mut store = SqliteStore::in_memory().unwrap();
            let cal = calendar(&mut store, "work", 2);
            let local: jiff::civil::DateTime = at.parse().unwrap();
            let ms = tz.to_timestamp(local).unwrap().as_millisecond();
            store
                .save_calendar_events(&[timed(cal, "moment", ms, ms)])
                .unwrap();
            let out = read_days(&store, "2026-11-09", "", "[]", &tz, 7, None).unwrap();
            let data: Value = serde_json::from_str(&out).unwrap();
            let rows: Vec<_> = (data["events"].as_array().unwrap().iter())
                .map(|e| {
                    let number = |key: &str| e[key].as_u64().unwrap();
                    (number("day"), number("startMinute"))
                })
                .collect();
            assert_eq!(rows, Vec::from_iter(shown), "{at}");
        }
    }

    #[test]
    fn layout_is_in_shares_of_the_day() {
        let mut store = SqliteStore::in_memory().unwrap();
        let cal = calendar(&mut store, "work", 2);
        let nine = utc("2026-11-09T09:00:00Z");
        // 09:00-09:10 and 09:25-09:35: the first keeps half an hour, so they share the slot.
        let events = [
            timed(cal, "first", nine, nine + 600_000),
            timed(cal, "second", nine + 1_500_000, nine + 2_100_000),
        ];
        store.save_calendar_events(&events).unwrap();
        let out = read_days(&store, "2026-11-09", "", "[]", &TimeZone::UTC, 7, None).unwrap();
        let data: Value = serde_json::from_str(&out).unwrap();
        let rows = data["events"].as_array().unwrap();
        assert_eq!(rows[0]["startMinute"], 540);
        assert_eq!(rows[0]["startFraction"], 540.0 / 1440.0);
        assert_eq!(rows[0]["lengthFraction"], 10.0 / 1440.0);
        assert_eq!(rows[0]["columns"], 2);
        assert_eq!(rows[1]["column"], 1);
    }

    #[test]
    fn busy_week_range_and_fold() {
        let mut store = SqliteStore::in_memory().unwrap();
        let cal = calendar(&mut store, "work", 2);
        let other = calendar(&mut store, "personal", 1);
        let tz = TimeZone::get("America/New_York").unwrap();
        let base = utc("2026-10-26T13:00:00Z");
        let mut rows = Vec::new();
        for i in 0..298 {
            let start = base + (i % 5) * 86_400_000 + (i % 11) * 900_000;
            rows.push(timed(cal, &i.to_string(), start, start + 3_600_000));
        }
        rows.push(timed(
            other,
            "0",
            utc("2026-11-01T05:50:00Z"),
            utc("2026-11-01T06:10:00Z"),
        ));
        rows.push(timed(
            cal,
            "overnight",
            utc("2026-10-30T03:30:00Z"),
            utc("2026-10-30T04:30:00Z"),
        ));
        store.save_calendar_events(&rows).unwrap();
        let mut timings = Vec::new();
        let mut out = String::new();
        for _ in 0..21 {
            let start = Instant::now();
            out = read_days(&store, "2026-10-26", "", "[]", &tz, 7, None).unwrap();
            timings.push(start.elapsed());
        }
        timings.sort();
        eprintln!(
            "300-event SQLite query, layout and JSON: median {:?}, p95 {:?} (n=21, in-memory)",
            timings[10], timings[19]
        );
        let parsed: Value = serde_json::from_str(&out).unwrap();
        let events = parsed["events"].as_array().unwrap();
        assert_eq!(events.len(), 301);
        assert!(events.iter().any(|e| e["columns"].as_u64().unwrap() > 10));
        let overnight: Vec<_> = events
            .iter()
            .filter(|e| e["startMs"] == utc("2026-10-30T03:30:00Z"))
            .collect();
        assert_eq!(overnight.len(), 2);
        assert_eq!(overnight[0]["key"], overnight[1]["key"]);
        assert_eq!(overnight[0]["endMinute"], 1440);
        assert_eq!(overnight[1]["endMinute"], 30);
        // Two occurrences with the same external UID, on different accounts, both survived.
        let hidden = format!(r#"["c:{other}"]"#);
        let week = |scope: &str| -> Value {
            serde_json::from_str(
                &read_days(&store, "2026-10-26", scope, &hidden, &tz, 7, None).unwrap(),
            )
            .unwrap()
        };
        assert_eq!(week("")["events"].as_array().unwrap().len(), 300);
        let selected = week(&format!("c:{other}"));
        let visible = selected["events"].as_array().unwrap();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0]["day"], 6);
        assert_eq!(visible[0]["startMinute"], 60);
        assert_eq!(visible[0]["endMinute"], 120);
    }
}
