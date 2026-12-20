//! The mail domain as Hyperbox stores and syncs it. Names follow CONTEXT.md. The UI's row and
//! reader types (`crate::mail`) are made from these by the app bridge.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Local ids: rowids in the local database. Never shown, never sent to a server.
macro_rules! id {
    ($($name:ident),*) => {$(
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub struct $name(pub i64);
    )*};
}
id!(AccountId, FolderId, MessageId, ThreadId);

/// A Unix time in seconds, UTC.
pub type Timestamp = i64;

/// One connection to a mail provider. Credentials are not here: they live in the keyring
/// (`hyperbox-auth`), found by `id` and the [`CredentialRef`] of each service.
///
/// Contract v13 (docs/adr/0016 D2): the typed services say where and how each service
/// connects; `settings` holds only preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: AccountId,
    /// The address mail is sent from.
    pub address: String,
    /// The name people chose for it ("Work"); shown next to the Account dot.
    pub name: String,
    /// The Account mark, 1 … 8: dots in acct-1 … acct-4, then rings in the same colors (contract
    /// v9).
    pub tone: u8,
    pub profile: ProfileId,
    /// From-addresses other than `address` (aliases).
    pub identities: Vec<Identity>,
    pub mail: ServiceConfig<MailBackend>,
    pub submit: ServiceConfig<SubmitBackend>,
    pub calendar: Option<ServiceConfig<CalendarBackend>>,
    pub semantics: MailSemantics,
    /// Preferences as JSON (`sync_days`). Never secrets, never where or how to connect.
    pub settings: serde_json::Value,
}

impl Account {
    /// False for a standalone calendar account (`MailBackend::None`).
    pub fn has_mail(&self) -> bool {
        !matches!(self.mail.backend, MailBackend::None)
    }
}

/// The provider an Account was set up for (docs/adr/0016 D2). It gives the OAuth issuer, and
/// the provider profiles give each one its setup, help pages and semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileId {
    Google,
    Microsoft,
    Fastmail,
    Icloud,
    Yahoo,
    /// Proton Mail through Proton Mail Bridge on this computer (contract v13c note).
    Proton,
    Generic,
}

impl ProfileId {
    /// Who gives the refresh tokens of an `OAuth` credential on this profile.
    pub fn issuer(self) -> Option<Issuer> {
        match self {
            ProfileId::Google => Some(Issuer::Google),
            ProfileId::Microsoft => Some(Issuer::Microsoft),
            // Its native clients register themselves (contract v16e).
            ProfileId::Fastmail => Some(Issuer::Fastmail),
            ProfileId::Icloud | ProfileId::Yahoo | ProfileId::Proton | ProfileId::Generic => None,
        }
    }
}

/// An OAuth issuer. `hyperbox-auth` keeps the data of each one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Issuer {
    Google,
    Microsoft,
    /// Fastmail: each device registers its own public client (RFC 7591), and one access token
    /// opens IMAP, SMTP and CalDAV (contract v16e).
    Fastmail,
}

/// A from-address of an Account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub address: Address,
}

/// One service of an Account (mail, submission, calendar): its backend and the keyring secret
/// that opens it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceConfig<B> {
    pub backend: B,
    pub credential: CredentialRef,
    /// Facts found at setup that only this backend reads: the iCloud partition host, the CalDAV
    /// home set, the Proton Bridge certificate fingerprint. Never policy, never secrets.
    pub discovered: serde_json::Value,
}

impl<B> ServiceConfig<B> {
    /// A service with nothing discovered.
    pub fn new(backend: B, credential: CredentialRef) -> Self {
        Self {
            backend,
            credential,
            discovered: serde_json::Value::Null,
        }
    }
}

impl ServiceConfig<CalendarBackend> {
    /// The Google calendar of an Account that connected it with its own read grant (ADR 0011).
    pub fn google_calendar() -> Self {
        Self::new(
            CalendarBackend::GoogleApi,
            CredentialRef::OAuth {
                grant: GrantId::CalendarRead,
            },
        )
    }
}

/// Where mail is read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailBackend {
    Imap(Endpoint),
    /// The Gmail API; frozen, no new accounts.
    GmailRest,
    /// Microsoft Graph mail (docs/adr/0016, owner decision 2026-11-19): `messages/delta` per
    /// Folder with immutable ids. Its credential is the one Microsoft refresh token
    /// (`OAuth { grant: Mail }`).
    Graph,
    /// JMAP mail (RFC 8621, contract v17). `session`: the HTTPS URL of the JMAP session
    /// resource (Fastmail: `https://api.fastmail.com/jmap/session`). An OAuth bearer goes only
    /// to the hosts that the profile pins, whatever the session names.
    Jmap {
        session: String,
    },
    /// No mail backend: a standalone calendar account (for example Radicale / CalDAV).
    None,
}

/// Where mail is sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmitBackend {
    Smtp(Smtp),
    GmailRest,
    /// Microsoft Graph `sendMail` (docs/adr/0016, owner decision 2026-11-19). Graph keeps its
    /// own Sent copy.
    Graph,
    /// JMAP `EmailSubmission` on the session of `MailBackend::Jmap` (contract v17). The server
    /// keeps the Sent copy. An Account sends over JMAP only when it reads over JMAP.
    Jmap,
    /// No mail submission backend: a standalone calendar account.
    None,
}

/// An SMTP submission server (contract v14a).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Smtp {
    #[serde(flatten)]
    pub endpoint: Endpoint,
    /// The server saves its own copy of each sent Message in Sent (Gmail, Microsoft 365), so
    /// Hyperbox must not append a second one. It comes from the provider profile at setup; it
    /// replaces the `"sent_copy"` setting (with the opposite meaning).
    pub saves_sent: bool,
}

/// Where the calendar is read and written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalendarBackend {
    GoogleApi,
    /// Microsoft Graph (contract v15c): the primary calendar of the mailbox. Its credential is
    /// `SameAsMail`, the one Microsoft refresh token of the mail.
    Graph,
    /// A CalDAV server (contract v15b). `home_set`: the HTTPS URL of the calendar home that
    /// discovery found (iCloud: on the partition host). Its credential is `CalendarPassword`
    /// or `SameAsMail` (a mail `Password`).
    #[serde(rename = "caldav")]
    CalDav {
        home_set: String,
    },
}

/// A server, and the login name on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub user: String,
}

/// How a connection is encrypted. There is no plain-text option.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// TLS from the first byte (IMAP 993, SMTP 465).
    Tls,
    /// A plain connection upgraded with STARTTLS before the login (SMTP 587).
    StartTls,
}

/// Which keyring secret opens a service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialRef {
    /// The password of the Account (IMAP and SMTP).
    Password,
    /// A password for the calendar only (a Fastmail app password is scoped to one service).
    CalendarPassword,
    #[serde(rename = "oauth")]
    OAuth { grant: GrantId },
    /// The secret of the mail service (Microsoft: one refresh token for mail and calendar).
    SameAsMail,
}

/// One OAuth refresh token of an Account, with its own keyring name (ADR 0011 keeps Google's
/// three grants). `hyperbox-auth` maps it to its `SecretKind`: Mail = RefreshToken,
/// CalendarRead = CalendarRefreshToken, CalendarWrite = CalendarWriteRefreshToken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantId {
    Mail,
    CalendarRead,
    CalendarWrite,
}

/// What the engine must know before the first connect. It comes from the profile, not from
/// the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailSemantics {
    /// A Message can be in several Folders (Gmail).
    pub labels: bool,
    pub archive: ArchiveMode,
    /// The most connections the provider allows at once.
    pub max_connections: u8,
    /// How often to check for new mail when the server cannot push.
    #[serde(with = "seconds")]
    pub poll: Duration,
}

impl MailSemantics {
    /// Gmail with a Google sign-in: a Message can be in several labels, and Archive removes the
    /// Inbox label.
    pub fn gmail() -> Self {
        MailSemantics {
            labels: true,
            archive: ArchiveMode::RemoveInbox,
            ..Self::folders()
        }
    }

    /// Folders: Archive moves to the Archive folder.
    pub fn folders() -> Self {
        MailSemantics {
            labels: false,
            archive: ArchiveMode::MoveToArchive,
            max_connections: 4,
            poll: Duration::from_secs(60),
        }
    }
}

/// What Archive does on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveMode {
    /// Remove the Inbox label (Gmail).
    RemoveInbox,
    /// Move to the Archive folder.
    MoveToArchive,
}

/// A [`Duration`] as whole seconds in JSON.
mod seconds {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &Duration, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u64(value.as_secs())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        u64::deserialize(d).map(Duration::from_secs)
    }
}

/// What a Folder is for, when the server says so (IMAP SPECIAL-USE, Gmail system labels).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FolderRole {
    Inbox,
    Sent,
    Drafts,
    Archive,
    Trash,
    Spam,
    /// Gmail "All Mail", IMAP `\All`.
    All,
    /// Gmail STARRED, IMAP `\Flagged` folder.
    Starred,
    Important,
}

/// A named collection of Messages in one Account. A Gmail label is a Folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub id: FolderId,
    pub account: AccountId,
    /// The server's name for it: the IMAP mailbox path, or the Gmail label id.
    pub remote_id: String,
    /// The name people see ("Travel", "Inbox").
    pub name: String,
    pub role: Option<FolderRole>,
}

/// A mail address with an optional display name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Address {
    pub name: Option<String>,
    pub email: String,
}

/// Message flags that sync both ways.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Flags {
    pub seen: bool,
    /// Starred (IMAP `\Flagged`, Gmail STARRED).
    pub starred: bool,
    /// The Gmail API and Graph (v1.0) have no answered state: their sources always report
    /// false, and the store keeps the local value for those Accounts (set when a reply is sent).
    pub answered: bool,
    pub draft: bool,
}

/// A change to some flags; `None` leaves a flag as it is on the server. Actions carry only what
/// the user changed, so an action queued offline never undoes a change made in another client.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FlagChanges {
    pub seen: Option<bool>,
    pub starred: Option<bool>,
    pub answered: Option<bool>,
}

/// A file attached to a Message. The bytes stay on the server until opened or downloaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentInfo {
    pub name: String,
    pub mime_type: String,
    /// Bytes.
    pub size: u64,
    /// The part number, to fetch the bytes later: IMAP body section numbers (RFC 3501 6.4.5),
    /// from 1, dot-separated ("2.1"); a single-part message body is "1". An attached message
    /// (`message/rfc822`) is one attachment with its own number; its inner parts are not listed.
    pub part: String,
    /// Shown inline in the body (`Content-Disposition: inline` with a Content-ID).
    pub inline: bool,
}

/// A Message's headers and summary: everything a list, a search and threading need.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageMeta {
    /// `MessageId(0)` until the store saves it.
    pub id: MessageId,
    pub account: AccountId,
    /// The provider's id, opaque to everyone but its source: the Gmail message id, or for IMAP
    /// `"<mailbox id>/<uidvalidity>:<uid>"` of the copy the source names the Message by (see
    /// docs/adr/0006 for IMAP copies).
    pub remote_id: String,
    /// The `Message-ID` header, without angle brackets. The same Message in several Folders is
    /// one Message (CONTEXT.md).
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    /// The `References` header, oldest first, without angle brackets.
    pub references: Vec<String>,
    /// The provider's thread id when it has one (Gmail).
    pub provider_thread: Option<String>,
    pub subject: String,
    pub from: Address,
    /// Where replies go when it is not `from` (mailing lists, no-reply senders).
    pub reply_to: Vec<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    /// The `Bcc` header. Only the sender's own copy (Sent) has one; elsewhere it is empty.
    pub bcc: Vec<Address>,
    /// 0 when the message has no usable date.
    pub date: Timestamp,
    /// The start of the body text, one line, at most 200 characters.
    pub snippet: String,
    pub flags: Flags,
    pub folders: Vec<FolderId>,
    pub attachments: Vec<AttachmentInfo>,
    /// Sent by a machine: receipts, notifications, mailing lists (CONTEXT.md).
    pub automated: bool,
    /// The list address a reply to a mailing list goes to (contract v18): the first `mailto:`
    /// address of the RFC 2369 `List-Post` header, without its `?` part. `None` when the
    /// header is missing, is `NO` (people cannot post), or names no mail address.
    #[serde(default)]
    pub list_post: Option<String>,
    /// Bytes of the raw message.
    pub size: u64,
}

/// A Message's body, parsed from the raw MIME.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageBody {
    pub text: Option<String>,
    /// The HTML part as sent. Sanitizing and blocking remote content is the reader's job.
    pub html: Option<String>,
    /// The body is not downloaded yet (contract v8: the source sent a `Change::Summary`).
    /// `text` and `html` are `None`, and the Message's attachments are not known yet.
    pub missing: bool,
}

/// A Thread as a mail list shows it: one row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadRow {
    pub id: ThreadId,
    pub account: AccountId,
    /// The oldest Message's subject.
    pub subject: String,
    /// The senders, newest first, without repeats.
    pub senders: Vec<Address>,
    pub snippet: String,
    /// The newest Message's date.
    pub date: Timestamp,
    pub count: u32,
    /// Any Message is unread.
    pub unread: bool,
    /// Any Message is starred.
    pub starred: bool,
    /// Every Message is automated: one reply from a person makes the Thread personal.
    pub automated: bool,
    /// Any Message has an attachment that is not inline.
    pub has_attachments: bool,
}

/// A Message being written (CONTEXT.md). `hyperbox-mime` turns it into RFC 5322 bytes for the
/// Outbox.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// Required to build: the sync engine fills it from the Account.
    pub from: Option<Address>,
    pub reply_to: Vec<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    /// Kept as a header in the built bytes so the sender knows every recipient. Gmail removes it
    /// when it sends; the SMTP source removes it before DATA.
    pub bcc: Vec<Address>,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    /// For a reply: the Message-ID it answers, and that Message's References plus its own id.
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub attachments: Vec<DraftAttachment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftAttachment {
    pub name: String,
    pub mime_type: String,
    pub data: Vec<u8>,
    /// Set for an image the HTML shows inline (`cid:` + this id, without angle brackets).
    pub content_id: Option<String>,
}
