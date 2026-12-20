//! Who a composition is from: an Account's own address and its aliases (identities), the name
//! people see next to each, and each one's signature. The Account keeps them: the aliases with
//! their names in `identities`; the name of its own address (`sender_name`) and the signatures
//! (`signatures`, by lowercase address) in `settings`, because they are preferences.

use hyperbox_core::contract::model::{Account, Address, Identity, MessageMeta};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use hyperbox_signature::{Policy, Signature, sanitize};

use super::rich::Rich;
use super::valid_address;

/// `settings` key: the name shown with the Account's own address.
pub const SENDER_NAME: &str = "sender_name";
/// `settings` key: `{ "<lowercase address>": Signature }`.
pub const SIGNATURES: &str = "signatures";

/// A signature of the first stored form: the composer editor's HTML and its switches. The
/// Gmail import still writes this form (docs/adr/0025: it reads as `Custom` everywhere).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorSignature {
    /// The composer editor's HTML (`RichTextFormatter.html`).
    pub html: String,
    #[serde(default = "yes")]
    pub for_new: bool,
    #[serde(default = "yes")]
    pub for_replies: bool,
    #[serde(default = "yes")]
    pub above_quote: bool,
}

fn yes() -> bool {
    true
}

fn same(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

fn clean_name(name: &str) -> Option<String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    (!name.is_empty()).then_some(name)
}

/// The name shown with the Account's own address, if one is set.
pub fn sender_name(account: &Account) -> Option<String> {
    account
        .settings
        .get(SENDER_NAME)
        .and_then(Value::as_str)
        .and_then(clean_name)
}

/// Sets (or, when empty, removes) the name of the Account's own address.
pub fn set_sender_name(account: &mut Account, name: &str) {
    let settings = settings_object(account);
    match clean_name(name) {
        Some(name) => settings.insert(SENDER_NAME.into(), Value::String(name)),
        None => settings.remove(SENDER_NAME),
    };
}

fn settings_object(account: &mut Account) -> &mut serde_json::Map<String, Value> {
    if !account.settings.is_object() {
        account.settings = Value::Object(Default::default());
    }
    account.settings.as_object_mut().expect("an object")
}

/// Every address the Account sends from, its own first, each with its name.
pub fn addresses(account: &Account) -> Vec<Address> {
    let own = Address {
        name: sender_name(account),
        email: account.address.clone(),
    };
    std::iter::once(own)
        .chain(account.identities.iter().map(|i| Address {
            name: i.address.name.as_deref().and_then(clean_name),
            email: i.address.email.clone(),
        }))
        .collect()
}

/// The Account's from-address `chosen`, with its name; the Account's own address when `chosen`
/// is none or is not one of its addresses.
pub fn from(account: &Account, chosen: Option<&str>) -> Address {
    let all = addresses(account);
    chosen
        .and_then(|c| all.iter().find(|a| same(&a.email, c)))
        .unwrap_or(&all[0])
        .clone()
}

/// The address a reply or a forward of `original` is from: the one of the Account's addresses
/// the original was sent to (To, then Cc, then Bcc), or the one it was sent from (a message of
/// the person's own), else the Account's own address.
pub fn reply_from(account: &Account, original: &MessageMeta) -> String {
    let all = addresses(account);
    let received = original.to.iter().chain(&original.cc).chain(&original.bcc);
    std::iter::once(&original.from)
        .filter(|a| all.iter().any(|own| same(&own.email, &a.email)))
        .chain(received)
        .find_map(|a| all.iter().find(|own| same(&own.email, &a.email)))
        .unwrap_or(&all[0])
        .email
        .clone()
}

/// The person's own addresses: every Account's address and aliases. They are never recipients
/// of a reply.
pub fn own_addresses(accounts: &[Account]) -> Vec<String> {
    accounts
        .iter()
        .flat_map(|a| addresses(a).into_iter().map(|a| a.email))
        .collect()
}

/// The stored signature of the Account's address `email`, as it is kept (either form).
pub fn stored_signature<'a>(account: &'a Account, email: &str) -> Option<&'a Value> {
    account
        .settings
        .get(SIGNATURES)?
        .get(email.trim().to_lowercase())
}

/// The signature of the Account's address `email` as the model reads it (docs/adr/0025): a
/// signature of the first form is `Custom`. None when it has none, or when a newer Hyperbox
/// wrote it.
pub fn signature(account: &Account, email: &str) -> Option<Signature> {
    Signature::from_stored(stored_signature(account, email)?).ok()
}

/// The key of a designed signature's mail HTML, next to its stored form.
pub const MAIL_HTML: &str = "mail";

/// What a signature puts in a mail: the HTML part's block and the text part's lines (without
/// the "-- " line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sending {
    pub html: String,
    pub text: String,
}

/// What the stored signature `stored` (either form) sends. A signature of the first form sends
/// exactly what it sent before: the editor's HTML as mail HTML and its text. A designed one sends
/// its mail HTML (`mail`, or made again from the model when it has none) through the sanitizer,
/// and the text part from its fields. None when it holds no text.
pub fn sending(stored: &Value) -> Option<Sending> {
    let sending = if stored.get("v").is_none() {
        let first = serde_json::from_value::<EditorSignature>(stored.clone()).ok()?;
        let rich = Rich::parse(&first.html);
        Sending {
            html: rich.mail_html(),
            text: rich.text().trim().to_owned(),
        }
    } else {
        let mail = stored.get(MAIL_HTML).and_then(Value::as_str);
        let (html, text, allow_remote_images) = match Signature::from_stored(stored) {
            Ok(sig) => {
                let html = match mail {
                    Some(mail) => mail.to_owned(),
                    None => crate::signature_editor::mail_html(&sig)?,
                };
                let allow_remote = sig.design == hyperbox_signature::Design::Custom;
                (html, hyperbox_signature::text_part(&sig), allow_remote)
            }
            // A newer Hyperbox wrote it: its mail HTML still goes out as it is.
            Err(_) => {
                let html = mail?.to_owned();
                let text = Rich::parse(&html).text();
                (html, text, false)
            }
        };
        let policy = Policy {
            allow_remote_images,
            ..Policy::default()
        };
        let clean = sanitize(&html, &policy).ok()?.html;
        Sending {
            html: clean,
            text: text.trim().to_owned(),
        }
    };
    Some(sending).filter(|s| !s.text.is_empty())
}

fn signature_list(account: &mut Account) -> &mut serde_json::Map<String, Value> {
    let list = settings_object(account)
        .entry(SIGNATURES)
        .or_insert_with(|| Value::Object(Default::default()));
    if !list.is_object() {
        *list = Value::Object(Default::default());
    }
    list.as_object_mut().expect("an object")
}

fn own_address(account: &Account, email: &str) -> Result<String, String> {
    if !addresses(account).iter().any(|a| same(&a.email, email)) {
        return Err("This address is not in the account.".into());
    }
    Ok(email.trim().to_lowercase())
}

/// Sets the stored signature of `email`, of either form, as it is (the signature window's save,
/// an Undo). `Err` holds a message for people.
pub fn set_stored_signature(
    account: &mut Account,
    email: &str,
    stored: Value,
) -> Result<(), String> {
    let key = own_address(account, email)?;
    if matches!(
        Signature::from_stored(&stored),
        Err(hyperbox_signature::StoredError::Invalid)
    ) {
        return Err("Could not read the signature.".into());
    }
    signature_list(account).insert(key, stored);
    Ok(())
}

/// Sets the designed signature of `email`: its stored form with its mail HTML. `Err` holds a
/// message for people.
pub fn set_designed_signature(
    account: &mut Account,
    email: &str,
    stored: Value,
) -> Result<(), String> {
    if stored.get("v").is_none() {
        return Err("Could not read the signature.".into());
    }
    set_stored_signature(account, email, stored)
}

/// Removes the signature of `email`.
pub fn remove_signature(account: &mut Account, email: &str) -> Result<(), String> {
    let key = own_address(account, email)?;
    signature_list(account).remove(&key);
    Ok(())
}

/// Sets where the signature of `email` goes: in replies and forwards, and above the quote. Both
/// forms keep these switches under the same names, so the rest stays as it is.
pub fn set_signature_switches(
    account: &mut Account,
    email: &str,
    for_replies: bool,
    above_quote: bool,
) -> Result<(), String> {
    let key = own_address(account, email)?;
    let stored = signature_list(account)
        .get_mut(&key)
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "This address has no signature.".to_owned())?;
    stored.insert("forReplies".into(), Value::Bool(for_replies));
    stored.insert("aboveQuote".into(), Value::Bool(above_quote));
    Ok(())
}

/// Sets a signature of the first form for `email` (the Gmail import); an empty one removes it.
/// `Err` holds a message for people.
pub fn set_signature(
    account: &mut Account,
    email: &str,
    signature: EditorSignature,
) -> Result<(), String> {
    let key = own_address(account, email)?;
    let rich = Rich::parse(&signature.html);
    let list = signature_list(account);
    if rich.text().trim().is_empty() {
        list.remove(&key);
    } else {
        let signature = EditorSignature {
            html: rich.editor_html(),
            ..signature
        };
        list.insert(
            key,
            serde_json::to_value(signature).map_err(|e| e.to_string())?,
        );
    }
    Ok(())
}

/// Adds the alias `email` with `name`, or renames it when the Account has it. `Err` holds a
/// message for people.
pub fn save_identity(account: &mut Account, email: &str, name: &str) -> Result<(), String> {
    let email = email.trim();
    if !valid_address(email) {
        return Err(format!("“{email}” is not a valid address."));
    }
    if same(email, &account.address) {
        return Err("This is the account’s own address.".into());
    }
    let name = clean_name(name);
    match account
        .identities
        .iter_mut()
        .find(|i| same(&i.address.email, email))
    {
        Some(identity) => identity.address.name = name,
        None => account.identities.push(Identity {
            address: Address {
                name,
                email: email.to_owned(),
            },
        }),
    }
    Ok(())
}

/// Removes the alias `email` and its signature.
pub fn remove_identity(account: &mut Account, email: &str) {
    account
        .identities
        .retain(|i| !same(&i.address.email, email));
    if let Some(list) = settings_object(account)
        .get_mut(SIGNATURES)
        .and_then(Value::as_object_mut)
    {
        list.remove(&email.trim().to_lowercase());
    }
}

/// The addresses as the composer's From and the account page show them: `[{ address, name,
/// own, signature: { stored, design, text, forNew, forReplies, aboveQuote } | null }]`, the
/// Account's own address first. `stored` is the stored form as it is kept (the composer carries
/// it in a draft; `SignatureView` draws it); `design` is `custom` for the first form.
pub fn view(account: &Account) -> Value {
    addresses(account)
        .into_iter()
        .enumerate()
        .map(|(n, a)| {
            let stored = stored_signature(account, &a.email);
            let signature = stored.and_then(|stored| {
                let sends = sending(stored)?;
                let model = Signature::from_stored(stored).ok();
                let flag = |key: &str| stored.get(key).and_then(Value::as_bool).unwrap_or(true);
                Some(serde_json::json!({
                    "stored": stored,
                    "design": model.map(|m| String::from(m.design)).unwrap_or_default(),
                    "text": sends.text,
                    "forNew": flag("forNew"),
                    "forReplies": flag("forReplies"),
                    "aboveQuote": flag("aboveQuote"),
                }))
            });
            serde_json::json!({
                "address": a.email,
                "name": a.name.unwrap_or_default(),
                "own": n == 0,
                "signature": signature,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperbox_core::contract::model::{AccountId, Flags, MessageId};
    use serde_json::json;

    fn account() -> Account {
        let mut account = hyperbox_demo::demo_accounts().remove(0);
        account.address = "me@example.com".into();
        account.settings = json!({ "sync_days": 30 });
        account.identities = vec![Identity {
            address: Address {
                name: Some("Support".into()),
                email: "Help@Example.com".into(),
            },
        }];
        account
    }

    fn to(email: &str) -> Address {
        Address {
            name: None,
            email: email.into(),
        }
    }

    fn meta(from: &str, to_list: &[&str], cc: &[&str]) -> MessageMeta {
        MessageMeta {
            id: MessageId(1),
            account: AccountId(1),
            remote_id: "r".into(),
            message_id: None,
            in_reply_to: None,
            references: vec![],
            provider_thread: None,
            subject: "Plans".into(),
            from: to(from),
            reply_to: vec![],
            to: to_list.iter().map(|e| to(e)).collect(),
            cc: cc.iter().map(|e| to(e)).collect(),
            bcc: vec![],
            date: 0,
            snippet: String::new(),
            flags: Flags::default(),
            folders: vec![],
            attachments: vec![],
            automated: false,
            list_post: None,
            size: 0,
        }
    }

    #[test]
    fn the_name_is_kept_in_the_settings_and_never_the_account_label() {
        let mut a = account();
        a.name = "Work".into();
        assert_eq!(from(&a, None).name, None);
        set_sender_name(&mut a, "  Hossam   Ahmed ");
        assert_eq!(a.settings["sync_days"], 30, "other preferences stay");
        assert_eq!(
            from(&a, None),
            Address {
                name: Some("Hossam Ahmed".into()),
                email: "me@example.com".into()
            }
        );
        set_sender_name(&mut a, "  ");
        assert!(a.settings.get(SENDER_NAME).is_none());
    }

    #[test]
    fn a_chosen_alias_sends_with_its_own_name_and_a_foreign_address_does_not() {
        let mut a = account();
        set_sender_name(&mut a, "Hossam");
        let alias = from(&a, Some("help@EXAMPLE.com"));
        assert_eq!(alias.email, "Help@Example.com");
        assert_eq!(alias.name.as_deref(), Some("Support"));
        assert_eq!(
            from(&a, Some("stranger@example.net")).email,
            "me@example.com"
        );
        assert_eq!(from(&a, Some("")).email, "me@example.com");
    }

    #[test]
    fn a_reply_is_from_the_address_the_original_was_sent_to() {
        let a = account();
        assert_eq!(
            reply_from(&a, &meta("lina@example.org", &["HELP@example.com"], &[])),
            "Help@Example.com"
        );
        assert_eq!(
            reply_from(
                &a,
                &meta(
                    "lina@example.org",
                    &["team@example.org"],
                    &["help@example.com"]
                )
            ),
            "Help@Example.com",
            "Cc counts"
        );
        assert_eq!(
            reply_from(
                &a,
                &meta(
                    "lina@example.org",
                    &["me@example.com", "help@example.com"],
                    &[]
                )
            ),
            "me@example.com",
            "the first match in To wins"
        );
        assert_eq!(
            reply_from(&a, &meta("help@example.com", &["lina@example.org"], &[])),
            "Help@Example.com",
            "a message of the person's own is answered from the same address"
        );
        assert_eq!(
            reply_from(&a, &meta("lina@example.org", &["list@example.org"], &[])),
            "me@example.com",
            "a list post: the account's address"
        );
    }

    #[test]
    fn own_addresses_hold_every_alias() {
        let own = own_addresses(&[account()]);
        assert_eq!(own, ["me@example.com", "Help@Example.com"]);
    }

    fn first_form(html: &str) -> EditorSignature {
        EditorSignature {
            html: html.into(),
            for_new: true,
            for_replies: true,
            above_quote: true,
        }
    }

    fn designed() -> Value {
        json!({
            "v": 2, "design": "plain",
            "fields": { "name": "Lina Haddad", "company": "Acme",
                        "links": [{ "url": "github.com/lina" }] },
            "forReplies": false,
        })
    }

    #[test]
    fn aliases_are_added_renamed_and_removed_with_their_signature() {
        let mut a = account();
        assert!(save_identity(&mut a, "not an address", "x").is_err());
        assert!(save_identity(&mut a, "ME@example.com", "x").is_err());
        save_identity(&mut a, "sales@example.com", " Sales ").unwrap();
        save_identity(&mut a, "HELP@example.com", "").unwrap();
        let names: Vec<_> = addresses(&a)
            .into_iter()
            .map(|a| (a.email, a.name))
            .collect();
        assert_eq!(
            names,
            [
                ("me@example.com".into(), None),
                ("Help@Example.com".into(), None),
                ("sales@example.com".into(), Some("Sales".into())),
            ]
        );
        set_signature(&mut a, "Sales@example.com", first_form("<p>Sales team</p>")).unwrap();
        assert!(signature(&a, "sales@example.com").is_some());
        remove_identity(&mut a, "SALES@example.com");
        assert_eq!(a.identities.len(), 1);
        assert!(signature(&a, "sales@example.com").is_none());
        assert!(a.settings[SIGNATURES].as_object().unwrap().is_empty());
    }

    #[test]
    fn a_first_form_signature_keeps_only_the_editor_formats_and_an_empty_one_is_removed() {
        let mut a = account();
        let html = "<div style=\"color:red\"><b>Hossam</b><script>x()</script></div>";
        set_signature(&mut a, "me@example.com", first_form(html)).unwrap();
        let saved = stored_signature(&a, "ME@example.com").unwrap();
        let saved_html = saved["html"].as_str().unwrap();
        assert!(saved_html.contains("<b>Hossam</b>"), "{saved_html}");
        assert!(!saved_html.contains("script") && !saved_html.contains("color"));
        set_signature(&mut a, "me@example.com", first_form("<p><br></p>")).unwrap();
        assert!(stored_signature(&a, "me@example.com").is_none());
        assert!(set_signature(&mut a, "other@example.org", first_form("<p>x</p>")).is_err());
    }

    #[test]
    fn a_first_form_signature_sends_what_it_sent_before() {
        let html = "<p><b>Hossam Ahmed</b></p><p>Hyperbox</p>";
        let sends = sending(&json!({ "html": html, "forNew": true })).unwrap();
        let rich = Rich::parse(html);
        assert_eq!(sends.html, rich.mail_html());
        assert_eq!(sends.text, rich.text().trim());
        assert!(sending(&json!({ "html": "<p><br></p>" })).is_none());
    }

    #[test]
    fn a_designed_signature_sends_its_mail_html_through_the_sanitizer() {
        let mut stored = designed();
        stored[MAIL_HTML] = json!(
            "<div data-hb=\"name\">Lina Haddad</div><script>alert(1)</script>\
             <img src=\"https://evil.example.com/x.png\"><a href=\"javascript:x()\">x</a>"
        );
        let sends = sending(&stored).unwrap();
        assert!(sends.html.contains("Lina Haddad"));
        for bad in ["script", "evil.example.com", "javascript"] {
            assert!(!sends.html.contains(bad), "{bad}: {}", sends.html);
        }
        assert_eq!(
            sends.text,
            "Lina Haddad\nAcme\nGitHub: https://github.com/lina"
        );
        // With no mail HTML, it is made again from the model, its icons on the image host.
        let sends = sending(&designed()).unwrap();
        assert!(sends.html.contains("Lina Haddad"), "{}", sends.html);
        assert!(sends.html.contains(hyperbox_signature::IMAGE_HOST));
        // A newer form still sends its mail HTML.
        let newer =
            json!({ "v": 9, "design": "hologram", "mail": "<p>Lina</p><script>x</script>" });
        let sends = sending(&newer).unwrap();
        assert_eq!(sends.html, "<p>Lina</p>");
        assert_eq!(sends.text, "Lina");
    }

    #[test]
    fn switches_remove_and_restore_keep_the_form() {
        let mut a = account();
        set_signature(&mut a, "me@example.com", first_form("<p>Hossam</p>")).unwrap();
        set_signature_switches(&mut a, "ME@example.com", false, false).unwrap();
        let first = stored_signature(&a, "me@example.com").unwrap().clone();
        assert!(first.get("v").is_none(), "still the first form");
        assert_eq!(first["html"], "<p>Hossam</p>");
        assert_eq!(
            (first["forReplies"].clone(), first["aboveQuote"].clone()),
            (json!(false), json!(false))
        );
        set_designed_signature(&mut a, "help@example.com", designed()).unwrap();
        set_signature_switches(&mut a, "help@example.com", true, false).unwrap();
        let s = signature(&a, "help@example.com").unwrap();
        assert!(s.for_replies && !s.above_quote);
        assert_eq!(s.fields.name, "Lina Haddad");
        assert!(set_signature_switches(&mut a, "nobody@example.com", true, true).is_err());
        remove_signature(&mut a, "help@example.com").unwrap();
        assert!(stored_signature(&a, "help@example.com").is_none());
        assert!(set_signature_switches(&mut a, "help@example.com", true, true).is_err());
        // Undo puts the stored form back as it was.
        set_stored_signature(&mut a, "me@example.com", first.clone()).unwrap();
        assert_eq!(stored_signature(&a, "me@example.com"), Some(&first));
        assert!(set_stored_signature(&mut a, "me@example.com", json!({ "nope": 1 })).is_err());
        assert!(set_designed_signature(&mut a, "me@example.com", first).is_err());
    }

    #[test]
    fn the_view_lists_the_own_address_first_with_each_signature() {
        let mut a = account();
        set_sender_name(&mut a, "Hossam");
        set_signature(
            &mut a,
            "help@example.com",
            EditorSignature {
                html: "<p>Support team</p>".into(),
                for_new: false,
                for_replies: true,
                above_quote: false,
            },
        )
        .unwrap();
        set_designed_signature(&mut a, "me@example.com", designed()).unwrap();
        let view = view(&a);
        assert_eq!(view[0]["address"], "me@example.com");
        assert_eq!(view[0]["name"], "Hossam");
        assert_eq!(view[0]["own"], true);
        assert_eq!(view[0]["signature"]["design"], "plain");
        assert_eq!(view[0]["signature"]["forReplies"], false);
        assert_eq!(view[0]["signature"]["stored"]["v"], 2);
        assert_eq!(view[1]["signature"]["text"], "Support team");
        assert_eq!(view[1]["signature"]["design"], "custom");
        assert_eq!(view[1]["signature"]["forNew"], false);
        assert_eq!(view[1]["signature"]["aboveQuote"], false);
        assert_eq!(
            view[1]["signature"]["stored"]["html"],
            "<p>Support team</p>"
        );
    }
}
