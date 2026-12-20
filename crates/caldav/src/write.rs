//! The write side (docs/adr/0016 D6): one PUT or DELETE of one calendar object resource with
//! an etag precondition, as Evolution's `ecb_caldav_save_component_sync` and Thunderbird's
//! `CalDavCalendar` send them. A write never replaces a change it did not see, and a retry
//! after a lost answer never makes a second event.
//!
//! | Request | The server says | Result |
//! | --- | --- | --- |
//! | create: PUT, `If-None-Match: *` | 2xx | [`Written::Stored`] |
//! | | 412 | [`Written::AlreadyThere`] with the server's copy: a retry after a lost answer, or the same UID from another device |
//! | | 403 or 409 `no-uid-conflict` or `unique-scheduling-object-resource` with an href on the home's host | [`Written::AlreadyThere`] with the object at that href |
//! | replace: PUT, `If-Match` | 2xx | [`Written::Stored`] |
//! | | 412 | [`Written::Conflict`] with the server's copy (a retry after a lost answer too), or [`Written::Removed`] |
//! | delete: DELETE, `If-Match` | 2xx, 404, 410 | [`Deleted::Done`] |
//! | | 412 | [`Deleted::Conflict`] with the server's copy, or [`Deleted::Done`] when it is gone |
//! | any | 403 or 409 with another precondition | `Rejected` with a message for people (`error.rs`) |
//! | any | 507 | `Rejected`: the account is full |
//!
//! Every other answer is its error in the `error.rs` table. After a 2xx PUT the object is
//! always read back, at the `Location` the server names or else at the href that was written:
//! servers change the text they store (RFC 4791 5.3.4), and some still send an `ETag`, so
//! [`Written::Stored`] holds the server's text and etag from one answer. A weak etag (`W/`)
//! never goes in `If-Match`, where it always fails (RFC 7232 2.3.2): a replace or a delete
//! that has only a weak etag writes nothing and gives the server's copy as a conflict.

use hyperbox_core::contract::{Error, Result};
use reqwest::header::{ETAG, LOCATION};
use reqwest::{Method, StatusCode, Url};
use sha2::{Digest, Sha256};

use crate::dav::{self, Ask, Condition};
use crate::href::Href;
use crate::sync::{self, Fetch};
use crate::{CalDav, Calendar, Object, error};

/// A longer object name is replaced by the hash of the UID: a server that keeps objects as
/// files refuses a name over 255 bytes (Radicale).
const MAX_NAME: usize = 200;

/// What a PUT writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Put<'a> {
    /// A new object at an href made from its UID: no object may be there yet. The same UID
    /// always gives the same href, so a retry finds the first write.
    Create { uid: &'a str },
    /// The object at `href` as the caller stored it: its etag must still be `etag`.
    Replace { href: &'a Href, etag: &'a str },
}

/// What a PUT did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Written {
    /// The server stored the object: store this copy, which is the server's text, etag and
    /// href (the server can store a new object at another href).
    Stored(Object),
    /// A create found an object with its UID: a retry of a create whose answer was lost, or
    /// the same UID made on another device. Nothing was written; compare with the server's
    /// copy, whose href can differ from the one the create used.
    AlreadyThere(Object),
    /// The server's copy changed since `etag`, also when this is a retry of a replace whose
    /// answer was lost, or the caller had only a weak etag. Nothing was written.
    Conflict(Object),
    /// A replace found no object: another device deleted it after the caller's copy.
    Removed,
}

/// What a DELETE did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Deleted {
    /// The object is gone (now, or before: a retry of a delete whose answer was lost).
    Done,
    /// The server's copy changed since `etag`, or the caller had only a weak etag. Nothing was
    /// deleted.
    Conflict(Object),
}

impl CalDav {
    /// Creates or replaces one object of `calendar` with the iCalendar text `ics`.
    pub async fn put(&self, calendar: &Calendar, put: Put<'_>, ics: &str) -> Result<Written> {
        let collection = dav::same_origin(&self.home, &calendar.href)?;
        let (url, condition) = match put {
            Put::Create { uid } => {
                let dir = if collection.path().ends_with('/') {
                    collection.clone()
                } else {
                    let mut u = collection.clone();
                    u.set_path(&format!("{}/", collection.path()));
                    u
                };
                (
                    dav::same_origin(&dir, &object_name(uid)?)?,
                    Condition::Absent,
                )
            }
            Put::Replace { href, etag } => {
                let url = dav::same_origin(&collection, href.as_str())?;
                if weak(etag) {
                    return Ok(match self.read_back(&url).await? {
                        Some(object) => Written::Conflict(object),
                        None => Written::Removed,
                    });
                }
                (url, Condition::Matches(etag))
            }
        };
        let answer = self
            .dav
            .write(Method::PUT, &url, condition, Some(ics))
            .await?;
        let create = matches!(put, Put::Create { .. });
        if answer.is_success() {
            // The server stored the event: a refusal from here on is not final, or the caller
            // would drop a change the server has. A retry reads it again.
            return self
                .stored(&collection, &answer, url, create)
                .await
                .map_err(|e| match e {
                    Error::Rejected(message) => Error::Server {
                        message,
                        retry_after: None,
                    },
                    e => e,
                });
        }
        if answer.status == StatusCode::PRECONDITION_FAILED {
            return match self.read_back(&url).await? {
                Some(object) if create => Ok(Written::AlreadyThere(object)),
                Some(object) => Ok(Written::Conflict(object)),
                None if create => Err(changed()),
                None => Ok(Written::Removed),
            };
        }
        // The server names the object that has this UID: the same event, under another href.
        if create
            && matches!(answer.status, StatusCode::FORBIDDEN | StatusCode::CONFLICT)
            && let Some(other) = error::uid_conflict(&answer.body)
            && let Ok(other) = dav::same_origin(&collection, &other)
        {
            return match self.read_back(&other).await? {
                Some(object) => Ok(Written::AlreadyThere(object)),
                None => Err(changed()),
            };
        }
        Err(refused(&answer))
    }

    /// The object a 2xx PUT stored, at the `Location` the server names or else at `url`.
    async fn stored(
        &self,
        collection: &Url,
        answer: &hyperbox_net::Answer,
        url: Url,
        create: bool,
    ) -> Result<Written> {
        let stored = match answer.headers.get(LOCATION) {
            Some(location) => {
                let location = location.to_str().map_err(|_| error::unreadable())?;
                dav::same_origin(collection, location)?
            }
            None => url,
        };
        match self.read_back(&stored).await? {
            Some(object) => Ok(Written::Stored(object)),
            None if create => Err(changed()),
            None => Ok(Written::Removed),
        }
    }

    /// Deletes the object at `href` of `calendar` if its etag is still `etag`.
    pub async fn delete(&self, calendar: &Calendar, href: &Href, etag: &str) -> Result<Deleted> {
        let collection = dav::same_origin(&self.home, &calendar.href)?;
        let url = dav::same_origin(&collection, href.as_str())?;
        if weak(etag) {
            return Ok(match self.read_back(&url).await? {
                Some(object) => Deleted::Conflict(object),
                None => Deleted::Done,
            });
        }
        let answer = self
            .dav
            .write(Method::DELETE, &url, Condition::Matches(etag), None)
            .await?;
        if answer.is_success() {
            return Ok(Deleted::Done);
        }
        match answer.status {
            StatusCode::NOT_FOUND | StatusCode::GONE => Ok(Deleted::Done),
            // RFC 7232: an If-Match on an object that is gone fails too.
            StatusCode::PRECONDITION_FAILED => Ok(match self.read_back(&url).await? {
                Some(object) => Deleted::Conflict(object),
                None => Deleted::Done,
            }),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
                if self.quirks.auth_error_for_missing && self.gone(&url).await? =>
            {
                Ok(Deleted::Done)
            }
            _ => Err(refused(&answer)),
        }
    }

    /// The server's copy of one object, its etag and text from one answer; `None` when it is
    /// gone. A `calendar-multiget` to the object's collection, or a GET where the server's
    /// multiget cannot be trusted (iCloud).
    pub(crate) async fn read_back(&self, url: &Url) -> Result<Option<Object>> {
        if self.quirks.one_get_at_a_time {
            return self.get(url).await;
        }
        let parent = url.join("./").map_err(|_| error::unreadable())?;
        let batch = [Fetch::one(url.path())];
        let answer = self.report(&parent, sync::multiget_body(&batch)).await?;
        if answer.too_large {
            return Err(error::too_large());
        }
        let (fetched, omitted) = sync::read_multiget(&parent, &dav::multistatus(&answer)?, &batch)?;
        if let Some(object) = fetched.objects.into_iter().next() {
            return revised(object).map(Some);
        }
        // A multiget can leave out an href that is gone (Cyrus): only its PROPFIND says so.
        if !fetched.removed.is_empty() || (!omitted.is_empty() && self.gone(url).await?) {
            return Ok(None);
        }
        Err(Error::Server {
            message: "the CalDAV server did not give the event back".into(),
            retry_after: None,
        })
    }

    /// One object with a GET, which must carry its `ETag`.
    async fn get(&self, url: &Url) -> Result<Option<Object>> {
        let answer = self
            .dav
            .send(Method::GET, url, None, None, Ask::COPY)
            .await?;
        if answer.is_success() {
            return revised(Object {
                href: Href::new(url.path()),
                etag: answer
                    .headers
                    .get(ETAG)
                    .and_then(|e| e.to_str().ok())
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
                ics: String::from_utf8_lossy(&answer.body).into_owned(),
            })
            .map(Some);
        }
        let gone = match answer.status {
            StatusCode::NOT_FOUND | StatusCode::GONE => true,
            // iCloud answers an auth error for an object that is gone.
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
                if self.quirks.auth_error_for_missing =>
            {
                self.gone(url).await?
            }
            _ => false,
        };
        if gone {
            Ok(None)
        } else {
            Err(dav::failure(&answer))
        }
    }
}

/// The file name of a new object: the UID with every byte that is not unreserved in a URL
/// (RFC 3986) percent-encoded, and `.ics`; the hex SHA-256 of the UID when that is longer than
/// [`MAX_NAME`]. Thunderbird and Evolution also name objects by UID.
pub(crate) fn object_name(uid: &str) -> Result<String> {
    if uid.is_empty() {
        return Err(Error::Invalid("an event needs a UID".into()));
    }
    let mut name = String::with_capacity(uid.len() + 4);
    for byte in uid.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            name.push(char::from(byte));
        } else {
            name.push_str(&format!("%{byte:02X}"));
        }
    }
    if name.len() > MAX_NAME {
        name = Sha256::digest(uid.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
    }
    name.push_str(".ics");
    Ok(name)
}

/// A weak etag (RFC 7232 2.3): it says the text may differ, so it cannot guard a write.
fn weak(etag: &str) -> bool {
    etag.trim_start().starts_with("W/")
}

/// An object read back must have an etag: the next write sends it.
fn revised(object: Object) -> Result<Object> {
    if object.etag.is_empty() {
        return Err(Error::Server {
            message: "the CalDAV server did not give the event's revision".into(),
            retry_after: None,
        });
    }
    Ok(object)
}

/// A create that the server took (or found) and then had no object for: another device
/// deleted it meanwhile, or the server's answers disagree. A retry later finds out.
fn changed() -> Error {
    Error::Server {
        message: "the calendar changed while the event was saved".into(),
        retry_after: None,
    }
}

/// The error for a refused write that is not a 412.
fn refused(answer: &hyperbox_net::Answer) -> Error {
    if answer.status == StatusCode::INSUFFICIENT_STORAGE {
        return error::full();
    }
    if matches!(answer.status, StatusCode::FORBIDDEN | StatusCode::CONFLICT)
        && let Some(e) = error::precondition(&answer.body)
    {
        return e;
    }
    dav::failure(answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::tests::broken;

    #[test]
    fn an_object_name_keeps_only_unreserved_bytes() {
        assert_eq!(object_name("e1").unwrap(), "e1.ics");
        assert_eq!(
            object_name("040000008200E00074C5B7101A82E008@example.com").unwrap(),
            "040000008200E00074C5B7101A82E008%40example.com.ics"
        );
        assert_eq!(object_name("../a/b c").unwrap(), "..%2Fa%2Fb%20c.ics");
        assert_eq!(object_name("ü?#").unwrap(), "%C3%BC%3F%23.ics");
        assert!(matches!(object_name(""), Err(Error::Invalid(_))));
    }

    #[test]
    fn a_long_object_name_is_the_hash_of_the_uid() {
        let uid = format!("{}@example.com", "é".repeat(64));
        let name = object_name(&uid).unwrap();
        assert_eq!(name.len(), 64 + 4);
        assert!(
            name.bytes()
                .all(|b| b.is_ascii_hexdigit() || b".ics".contains(&b))
        );
        assert_eq!(object_name(&uid).unwrap(), name);
        assert_ne!(object_name(&format!("{uid}x")).unwrap(), name);
        // 200 bytes encoded stay readable.
        assert_eq!(object_name(&"a".repeat(200)).unwrap().len(), 204);
    }

    #[test]
    fn a_weak_etag_is_never_a_precondition() {
        assert!(weak("W/\"x\""));
        assert!(!weak("\"W/x\""));
    }

    const REFUSED: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:error xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><c:no-uid-conflict><d:href>/dav/secret/e1.ics</d:href></c:no-uid-conflict></d:error>"#;

    #[test]
    fn a_precondition_body_gives_a_message_without_its_href() {
        let Some(Error::Rejected(message)) = error::precondition(REFUSED.as_bytes()) else {
            panic!("a rejection");
        };
        assert_eq!(message, "this calendar already has a copy of this event");
        let quota = r#"<d:error xmlns:d="DAV:"><d:quota-not-exceeded/></d:error>"#;
        assert_eq!(error::precondition(quota.as_bytes()), Some(error::full()));
        assert_eq!(error::precondition(b"<html>Forbidden</html>"), None);
        let other = r#"<d:error xmlns:d="DAV:" xmlns:x="urn:x"><x:no-uid-conflict/></d:error>"#;
        assert_eq!(error::precondition(other.as_bytes()), None);
    }

    #[test]
    fn a_uid_conflict_names_the_object_that_has_the_uid() {
        assert_eq!(
            error::uid_conflict(REFUSED.as_bytes()).as_deref(),
            Some("/dav/secret/e1.ics")
        );
        let scheduling = r#"<d:error xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><c:unique-scheduling-object-resource><d:href>/cal/b.ics</d:href></c:unique-scheduling-object-resource></d:error>"#;
        assert_eq!(
            error::uid_conflict(scheduling.as_bytes()).as_deref(),
            Some("/cal/b.ics")
        );
        let bare = r#"<d:error xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><c:no-uid-conflict/></d:error>"#;
        assert_eq!(error::uid_conflict(bare.as_bytes()), None);
        let data = r#"<d:error xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><c:valid-calendar-data><d:href>/x</d:href></c:valid-calendar-data></d:error>"#;
        assert_eq!(error::uid_conflict(data.as_bytes()), None);
    }

    #[test]
    fn a_broken_precondition_body_never_panics() {
        for body in broken(REFUSED, 20_000) {
            let _ = error::precondition(&body);
            let _ = error::uid_conflict(&body);
        }
    }
}
