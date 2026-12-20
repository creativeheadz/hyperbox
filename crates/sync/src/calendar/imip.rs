//! iMIP (RFC 6047). A source whose server stores events only
//! (`Scheduling::Imip`) leaves the invitations and answers to the engine: after the provider
//! took a change, each iTIP message of it (`hyperbox_ical::scope` gives them) goes as one mail
//! through the account's Outbox. A REQUEST or a CANCEL goes from the organizer to the guests,
//! a REPLY from the account to the organizer. The iCalendar text is a `text/calendar` part
//! with its METHOD.
//!
//! The mails of one change enter the Outbox once: in one transaction of the queue file with a
//! mark of the change's request. A replay of the change after a cut (the provider took it,
//! the app stopped before it saved the end) finds the mark and queues nothing again.
use hyperbox_core::contract::Result;
use hyperbox_core::contract::model::{AccountId, Address, Draft, DraftAttachment};
use hyperbox_ical::itip::{Method, Target, message};
use hyperbox_ical::{Event, PartStat};

use crate::account::Worker;
use crate::queue::NewOutbox;
use crate::{Event as EngineEvent, OutboxState};

/// One message as a mail: its recipients, subject and iCalendar text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mail {
    pub method: Method,
    pub to: Vec<Address>,
    pub subject: String,
    pub ics: String,
}

/// The mails of `targets`, sent by `account`. A message without an organizer, or with nobody
/// to send it to, is no mail.
pub(crate) fn mails(targets: &[Target], account: &str, now_ms: i64) -> Vec<Mail> {
    targets
        .iter()
        .filter_map(|target| mail(target, account, now_ms))
        .collect()
}

fn mail(target: &Target, account: &str, now_ms: i64) -> Option<Mail> {
    let events: Vec<&Event> = (target.object.master.iter())
        .chain(&target.object.overrides)
        .collect();
    let organizer = events.iter().find_map(|e| e.organizer.as_ref())?;
    let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
    let mut to: Vec<Address> = Vec::new();
    // An address that a mail header cannot hold (bad server text) is left out: the provider
    // took the change, and the other guests still hear it.
    let mut add = |email: &str, name: &str| {
        let email = email.trim();
        if !hyperbox_mime::is_address(email) {
            log::warn!("An invitation mail leaves out a guest address that cannot be written.");
            return;
        }
        if !same(email, account) && !to.iter().any(|a| same(&a.email, email)) {
            to.push(Address {
                name: Some(name.trim().to_owned()).filter(|n| !n.is_empty() && !same(n, email)),
                email: email.to_owned(),
            });
        }
    };
    match target.method {
        Method::Reply => add(&organizer.email, &organizer.name),
        Method::Request | Method::Cancel => {
            for attendee in events.iter().flat_map(|e| &e.attendees) {
                if !same(&attendee.person.email, &organizer.email) {
                    add(&attendee.person.email, &attendee.person.name);
                }
            }
        }
    }
    if to.is_empty() {
        return None;
    }
    let title = (events.first()).map_or("", |e| e.title.trim());
    let lead = match target.method {
        Method::Request => "Invitation",
        Method::Cancel => "Cancelled",
        Method::Reply => {
            let own = events.iter().flat_map(|e| &e.attendees).next()?;
            match own.status {
                PartStat::Accepted => "Accepted",
                PartStat::Tentative => "Tentative",
                PartStat::Declined => "Declined",
                PartStat::NeedsAction | PartStat::Delegated => return None,
            }
        }
    };
    let subject = match title.is_empty() {
        true => lead.to_owned(),
        false => format!("{lead}: {title}"),
    };
    Some(Mail {
        method: target.method,
        to,
        subject,
        ics: message(target, now_ms)?,
    })
}

fn method_name(method: Method) -> &'static str {
    match method {
        Method::Request => "REQUEST",
        Method::Reply => "REPLY",
        Method::Cancel => "CANCEL",
    }
}

/// Queues the mails of the change `request` in the account's Outbox, once (see the module).
pub(crate) async fn queue(worker: &Worker, request: &str, targets: &[Target]) -> Result<()> {
    let account = worker.account;
    let has_mail = worker
        .db
        .call(move |db| {
            Ok(db
                .store
                .accounts()?
                .into_iter()
                .find(|a| a.id == account)
                .is_some_and(|a| a.has_mail()))
        })
        .await?;
    if !has_mail {
        return Ok(());
    }
    let address = super::address(worker).await?;
    let now = worker.clock.now_ms();
    let news = outbox(account, &address, mails(targets, &address, now), now);
    if news.is_empty() {
        return Ok(());
    }
    let request = request.to_owned();
    let ids = worker
        .db
        .call(move |db| db.queue.add_invitations(account, &request, now, news))
        .await?;
    for id in &ids {
        worker.emit(EngineEvent::Outbox {
            id: *id,
            account,
            state: OutboxState::Queued,
        });
    }
    if !ids.is_empty() {
        worker.signals.kick();
    }
    Ok(())
}

/// The Outbox entries of `mails`, sent by `address` now. A mail that cannot be written is
/// left out.
pub(crate) fn outbox(
    account: AccountId,
    address: &str,
    mails: Vec<Mail>,
    now: i64,
) -> Vec<NewOutbox> {
    let mut news = Vec::new();
    for mail in mails {
        let draft = Draft {
            from: Some(Address {
                name: None,
                email: address.to_owned(),
            }),
            to: mail.to,
            text: format!("{}\r\n", mail.subject),
            subject: mail.subject,
            attachments: vec![DraftAttachment {
                name: "invite.ics".into(),
                mime_type: format!("text/calendar; method={}", method_name(mail.method)),
                data: mail.ics.into_bytes(),
                content_id: None,
            }],
            ..Draft::default()
        };
        let message_id = crate::new_message_id(address);
        // Built once now, so a mail that cannot be written is left out here, not failed in
        // the Outbox.
        if hyperbox_mime::build(&draft, now / 1000, &message_id).is_err() {
            log::warn!("An invitation mail cannot be written and is not sent.");
            continue;
        }
        news.push(NewOutbox {
            account,
            draft,
            message_id,
            provider_thread: None,
            reply: None,
            send_at: now,
            undo_window: false,
        });
    }
    news
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "lina@example.com";

    fn target(method: Method, events: &str) -> Target {
        let text = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Example//EN\r\n{events}END:VCALENDAR\r\n"
        );
        let mut parsed = hyperbox_ical::parse(text.as_bytes(), "UTC").unwrap();
        Target {
            method,
            object: parsed.objects.remove(0),
        }
    }

    const MEETING: &str = "BEGIN:VEVENT\r\nUID:m\r\nDTSTAMP:20261101T080000Z\r\n\
DTSTART:20261202T090000Z\r\nDTEND:20261202T100000Z\r\nSUMMARY:Review\r\n\
ORGANIZER;CN=Lina:mailto:lina@example.com\r\n\
ATTENDEE;PARTSTAT=ACCEPTED:mailto:lina@example.com\r\n\
ATTENDEE;CN=Dalia;PARTSTAT=NEEDS-ACTION:mailto:dalia@example.com\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:DALIA@example.com\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:omar@example.com\r\nEND:VEVENT\r\n";

    #[test]
    fn a_request_goes_to_each_guest_once_and_not_to_the_organizer() {
        let [mail] =
            <[Mail; 1]>::try_from(mails(&[target(Method::Request, MEETING)], ME, 0)).unwrap();
        let to: Vec<_> = mail.to.iter().map(|a| a.email.as_str()).collect();
        assert_eq!(to, ["dalia@example.com", "omar@example.com"]);
        assert_eq!(mail.to[0].name.as_deref(), Some("Dalia"));
        assert_eq!(mail.subject, "Invitation: Review");
        assert!(mail.ics.contains("METHOD:REQUEST"), "{}", mail.ics);
        let cancel = mails(&[target(Method::Cancel, MEETING)], ME, 0);
        assert_eq!(cancel[0].subject, "Cancelled: Review");
        assert!(cancel[0].ics.contains("STATUS:CANCELLED"));
    }

    #[test]
    fn a_reply_goes_to_the_organizer_with_the_answer() {
        let reply = "BEGIN:VEVENT\r\nUID:m\r\nDTSTAMP:20261101T080000Z\r\n\
DTSTART:20261202T090000Z\r\nDTEND:20261202T100000Z\r\nSUMMARY:Review\r\n\
ORGANIZER;CN=Boss:mailto:boss@example.com\r\n\
ATTENDEE;PARTSTAT=DECLINED:mailto:lina@example.com\r\nEND:VEVENT\r\n";
        let [mail] = <[Mail; 1]>::try_from(mails(&[target(Method::Reply, reply)], ME, 0)).unwrap();
        assert_eq!(mail.to.len(), 1);
        assert_eq!(mail.to[0].email, "boss@example.com");
        assert_eq!(mail.subject, "Declined: Review");
        assert!(mail.ics.contains("METHOD:REPLY"));
    }

    #[test]
    fn a_message_with_nobody_to_tell_is_no_mail() {
        let alone = "BEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261202T090000Z\r\n\
DTEND:20261202T100000Z\r\nSUMMARY:Focus\r\nORGANIZER:mailto:lina@example.com\r\nEND:VEVENT\r\n";
        assert!(mails(&[target(Method::Request, alone)], ME, 0).is_empty());
        let mine = alone.replace("ORGANIZER:mailto:lina@example.com\r\n", "");
        assert!(mails(&[target(Method::Request, &mine)], ME, 0).is_empty());
    }

    /// A guest address from the server that a mail cannot hold is left out: the other guests
    /// still get the mail, and it builds.
    #[test]
    fn a_bad_guest_address_leaves_out_that_guest_only() {
        let mut request = target(Method::Request, MEETING);
        let master = request.object.master.as_mut().unwrap();
        master.attendees[3].person.email = "omar@example.com;PARTSTAT=X>, spy3@evil.example".into();
        let [mail] = <[Mail; 1]>::try_from(mails(&[request], ME, 0)).unwrap();
        let to: Vec<_> = mail.to.iter().map(|a| a.email.as_str()).collect();
        assert_eq!(to, ["dalia@example.com"]);
        let draft = Draft {
            from: Some(Address {
                name: None,
                email: ME.into(),
            }),
            to: mail.to,
            ..Draft::default()
        };
        assert!(hyperbox_mime::build(&draft, 0, "a@example.com").is_ok());
    }
}
