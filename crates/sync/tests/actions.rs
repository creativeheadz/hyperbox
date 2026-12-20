//! Local-first actions: the store changes at once, the queue sends them in order, offline and
//! after a restart.

use std::time::Duration;

use hyperbox_conformance::engine::*;
use hyperbox_conformance::mail::*;
use hyperbox_conformance::store::*;
use hyperbox_core::contract::Error;
use hyperbox_core::contract::model::{
    Account, ArchiveMode, CredentialRef, FlagChanges, Flags, GrantId, MailBackend, ProfileId,
};
use hyperbox_core::contract::query::Query;
use hyperbox_core::contract::session::Session;
use hyperbox_core::contract::source::{Action, Change};
use hyperbox_sync::{DEFAULT_POLL, DEFAULT_UNDO_WINDOW, Engine, Event};

const OFFLINE: Error = Error::Offline(String::new());

/// Synced with messages 1 and 2 in the Inbox (2 also in Travel), then offline.
async fn synced_then_offline(account: Account) -> Setup {
    let folders = match account.mail.backend {
        MailBackend::GmailRest => gmail_folders(),
        MailBackend::Imap(_)
        | MailBackend::Graph
        | MailBackend::Jmap { .. }
        | MailBackend::None => imap_folders(),
    };
    let travel = folders.last().unwrap().remote_id.clone();
    let fake = Fake::new(folders);
    fake.page(
        vec![
            inbox(1),
            new(2, &["INBOX", &travel], Flags::default(), None),
        ],
        "c1",
        false,
    );
    let t = setup(account, fake.clone()).await;
    t.start();
    run_for(1).await;
    fake.script().down = Some(OFFLINE);
    t
}

fn move_(remote_id: &str, add: &[&str], remove: &[&str]) -> Action {
    Action::Move {
        remote_id: remote_id.into(),
        add: add.iter().map(|s| s.to_string()).collect(),
        remove: remove.iter().map(|s| s.to_string()).collect(),
    }
}

#[tokio::test(start_paused = true)]
async fn gmail_archive_is_local_first_then_removes_the_inbox_label() {
    let t = synced_then_offline(gmail_account()).await;
    let (thread, _) = t.find(2).await;
    t.engine.archive(thread).await.unwrap();

    // At once, before the server knows.
    assert_eq!(t.threads(Query::unified_inbox()).await.len(), 1);
    assert_eq!(
        t.find(2).await.1.folders,
        vec![t.folder_id("Label_1").await]
    );
    run_for(30).await;
    assert!(t.fake.script().applied.is_empty());

    t.fake.script().down = None;
    run_for(300).await;
    assert_eq!(t.fake.script().applied, vec![move_("m2", &[], &["INBOX"])]);
}

#[tokio::test(start_paused = true)]
async fn google_imap_archive_only_removes_inbox_even_with_a_custom_archive_folder() {
    let fake = Fake::new(imap_folders());
    fake.page(vec![inbox(1)], "c1", false);
    let google = google_imap_account();
    let store = hyperbox_store::SqliteStore::in_memory().unwrap();
    let t = setup_on(google, fake, Box::new(store)).await;
    t.start();
    run_for(1).await;
    let (thread, _) = t.find(1).await;
    t.engine.archive(thread).await.unwrap();
    assert!(t.find(1).await.1.folders.is_empty());
    run_for(1).await;
    assert_eq!(t.fake.script().applied, vec![move_("m1", &[], &["INBOX"])]);
}

/// The archive rule follows the Account's semantics, not its sign-in: a Google credential on an
/// Account with folders (`labels: false`, `MoveToArchive`) moves to Archive. A rule read from
/// the credential would only take the message out of the Inbox, into no folder.
#[tokio::test(start_paused = true)]
async fn labels_false_under_google_credential_moves_to_archive() {
    let fake = Fake::new(imap_folders());
    fake.page(vec![inbox(1)], "c1", false);
    let mut google = google_imap_account();
    assert_eq!(
        google.mail.credential,
        CredentialRef::OAuth {
            grant: GrantId::Mail
        }
    );
    assert_eq!(google.profile, ProfileId::Google);
    google.semantics.labels = false;
    google.semantics.archive = ArchiveMode::MoveToArchive;
    let store = hyperbox_store::SqliteStore::in_memory().unwrap();
    let t = setup_on(google, fake, Box::new(store)).await;
    t.start();
    run_for(1).await;
    let (thread, _) = t.find(1).await;
    t.engine.archive(thread).await.unwrap();
    assert_eq!(
        t.find(1).await.1.folders,
        vec![t.folder_id("Archive").await]
    );
    run_for(1).await;
    assert_eq!(
        t.fake.script().applied,
        vec![move_("m1", &["Archive"], &["INBOX"])]
    );
    assert_eq!(t.fake.remote("m1").unwrap().folders, ["Archive"]);
}

/// The rule "a message must stay in a folder" follows `semantics.labels`, not the sign-in.
/// A Google credential without labels refuses a move that leaves no folder; a password
/// credential with labels sends it.
#[tokio::test(start_paused = true)]
async fn folder_rule_follows_labels_not_the_credential() {
    for (labels, google) in [(false, true), (true, false)] {
        let fake = Fake::new(imap_folders());
        fake.page(vec![inbox(1)], "c1", false);
        let mut account = if google {
            google_imap_account()
        } else {
            imap_account()
        };
        assert_eq!(account.profile == ProfileId::Google, google);
        account.semantics.labels = labels;
        let store = hyperbox_store::SqliteStore::in_memory().unwrap();
        let t = setup_on(account, fake, Box::new(store)).await;
        t.start();
        run_for(1).await;
        let (thread, _) = t.find(1).await;
        let inbox_id = t.folder_id("INBOX").await;
        let moved = t.engine.move_to(thread, vec![], vec![inbox_id]).await;
        run_for(1).await;
        if labels {
            moved.unwrap();
            assert!(t.find(1).await.1.folders.is_empty());
            assert_eq!(t.fake.script().applied, vec![move_("m1", &[], &["INBOX"])]);
        } else {
            assert!(matches!(moved, Err(Error::Rejected(_))), "{moved:?}");
            assert_eq!(t.find(1).await.1.folders, vec![inbox_id]);
            assert!(t.fake.script().applied.is_empty());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn imap_archive_moves_to_the_archive_folder() {
    let t = synced_then_offline(imap_account()).await;
    t.fake.script().down = None;
    let (thread, _) = t.find(1).await;
    t.engine.archive(thread).await.unwrap();
    assert_eq!(
        t.find(1).await.1.folders,
        vec![t.folder_id("Archive").await]
    );
    run_for(1).await;
    assert_eq!(
        t.fake.script().applied,
        vec![move_("m1", &["Archive"], &["INBOX"])]
    );
}

/// Undo of "Send and archive": the Messages archive took out of the Inbox come back, and the
/// Sent copy stays out of it.
#[tokio::test(start_paused = true)]
async fn gmail_unarchive_gives_the_inbox_back_but_not_to_the_sent_copy() {
    let fake = Fake::new(gmail_folders());
    fake.page(
        vec![
            new(1, &["INBOX"], Flags::default(), Some("t-1")),
            new(2, &["SENT"], Flags::default(), Some("t-1")),
        ],
        "c1",
        false,
    );
    let t = setup(gmail_account(), fake).await;
    t.start();
    run_for(1).await;
    let (thread, _) = t.find(1).await;
    assert_eq!(t.find(2).await.0, thread, "one thread");
    t.engine.archive(thread).await.unwrap();
    assert!(t.threads(Query::unified_inbox()).await.is_empty());
    run_for(1).await;

    t.engine.unarchive(thread).await.unwrap();
    assert_eq!(t.threads(Query::unified_inbox()).await.len(), 1);
    assert_eq!(t.find(1).await.1.folders, vec![t.folder_id("INBOX").await]);
    assert_eq!(t.find(2).await.1.folders, vec![t.folder_id("SENT").await]);
    run_for(1).await;
    assert_eq!(
        t.fake.script().applied,
        vec![move_("m1", &[], &["INBOX"]), move_("m1", &["INBOX"], &[])]
    );
}

#[tokio::test(start_paused = true)]
async fn imap_unarchive_moves_back_from_the_archive_folder() {
    let t = synced_then_offline(imap_account()).await;
    t.fake.script().down = None;
    let (thread, _) = t.find(1).await;
    t.engine.archive(thread).await.unwrap();
    run_for(1).await;
    t.engine.unarchive(thread).await.unwrap();
    assert_eq!(t.find(1).await.1.folders, vec![t.folder_id("INBOX").await]);
    run_for(1).await;
    assert_eq!(
        t.fake.script().applied,
        vec![
            move_("m1", &["Archive"], &["INBOX"]),
            move_("m1", &["INBOX"], &["Archive"])
        ]
    );
    assert_eq!(t.fake.remote("m1").unwrap().folders, ["INBOX"]);
}

/// An undo before the archive reached the server: the two moves cancel, and the server sees
/// neither.
#[tokio::test(start_paused = true)]
async fn an_unarchive_before_the_archive_left_sends_nothing() {
    let t = synced_then_offline(imap_account()).await;
    let (thread, _) = t.find(1).await;
    t.engine.archive(thread).await.unwrap();
    t.engine.unarchive(thread).await.unwrap();
    assert_eq!(t.find(1).await.1.folders, vec![t.folder_id("INBOX").await]);
    t.fake.script().down = None;
    run_for(300).await;
    assert!(t.fake.script().applied.is_empty());
    assert_eq!(t.fake.remote("m1").unwrap().folders, ["INBOX"]);
}

#[tokio::test(start_paused = true)]
async fn imap_archive_finds_a_folder_named_archive() {
    let fake = Fake::new(vec![
        folder(
            "INBOX",
            "Inbox",
            Some(hyperbox_core::contract::model::FolderRole::Inbox),
        ),
        folder("Old/Archive", "Archive", None),
    ]);
    fake.page(vec![inbox(1)], "c1", false);
    let t = setup(imap_account(), fake.clone()).await;
    t.start();
    run_for(1).await;
    let (thread, _) = t.find(1).await;
    t.engine.archive(thread).await.unwrap();
    run_for(1).await;
    assert_eq!(
        fake.script().applied,
        vec![move_("m1", &["Old/Archive"], &["INBOX"])]
    );
}

/// Gmail over IMAP has no Archive folder: Archive moves the Inbox copy to `[Gmail]/All Mail`,
/// also when the Message is in All Mail already (the source does not count a virtual copy).
#[tokio::test(start_paused = true)]
async fn imap_archive_without_an_archive_folder_uses_the_all_folder() {
    use hyperbox_core::contract::model::FolderRole;
    let fake = Fake::new(vec![
        folder("INBOX", "Inbox", Some(FolderRole::Inbox)),
        folder("[Gmail]/All Mail", "All Mail", Some(FolderRole::All)),
        folder("[Gmail]/Sent Mail", "Sent Mail", Some(FolderRole::Sent)),
    ]);
    fake.page(
        vec![
            new(1, &["INBOX", "[Gmail]/All Mail"], Flags::default(), None),
            inbox(2),
        ],
        "c1",
        false,
    );
    let t = setup(imap_account(), fake.clone()).await;
    t.start();
    run_for(1).await;
    let all = t.folder_id("[Gmail]/All Mail").await;
    for n in [1, 2] {
        let (thread, _) = t.find(n).await;
        t.engine.archive(thread).await.unwrap();
        assert_eq!(t.find(n).await.1.folders, vec![all]);
    }
    assert!(t.threads(Query::unified_inbox()).await.is_empty());
    run_for(1).await;
    assert_eq!(
        fake.script().applied,
        vec![
            move_("m1", &["[Gmail]/All Mail"], &["INBOX"]),
            move_("m2", &["[Gmail]/All Mail"], &["INBOX"]),
        ]
    );
}

/// Archive to All Mail, cut off: first offline (the action waits), then the server moves the
/// Message but the answer is lost (the action goes again). Local state stays archived the whole
/// time, the Message is never in no Folder, and no failure reaches the person.
#[tokio::test(start_paused = true)]
async fn imap_archive_to_all_mail_survives_offline_and_a_lost_answer() {
    use hyperbox_core::contract::model::FolderRole;
    let fake = Fake::new(vec![
        folder("INBOX", "Inbox", Some(FolderRole::Inbox)),
        folder("[Gmail]/All Mail", "All Mail", Some(FolderRole::All)),
    ]);
    fake.page(
        vec![new(
            1,
            &["INBOX", "[Gmail]/All Mail"],
            Flags::default(),
            None,
        )],
        "c1",
        false,
    );
    let mut t = setup(imap_account(), fake.clone()).await;
    t.start();
    run_for(1).await;
    let all = t.folder_id("[Gmail]/All Mail").await;
    let (thread, _) = t.find(1).await;

    fake.script().down = Some(OFFLINE);
    t.engine.archive(thread).await.unwrap();
    run_for(60).await;
    assert_eq!(
        t.find(1).await.1.folders,
        vec![all],
        "archived on this computer"
    );
    assert!(
        fake.script().applied.is_empty(),
        "nothing reached the server"
    );

    {
        let mut s = fake.script();
        s.down = None;
        s.lose_next_answer = true;
    }
    run_for(600).await;
    let applied = fake.script().applied.clone();
    let archive = move_("m1", &["[Gmail]/All Mail"], &["INBOX"]);
    assert!(
        applied.len() >= 2,
        "the lost answer made it go again: {applied:?}"
    );
    assert!(
        applied.iter().all(|a| *a == archive),
        "only the archive, got {applied:?}"
    );
    let remote = fake
        .remote("m1")
        .expect("the Message is still on the server");
    assert_eq!(remote.folders, vec!["[Gmail]/All Mail".to_string()]);
    assert_eq!(t.find(1).await.1.folders, vec![all]);
    assert!(t.threads(Query::unified_inbox()).await.is_empty());
    assert!(!action_failed(&t.events()), "no failure for the person");
}

#[tokio::test(start_paused = true)]
async fn imap_archive_without_an_archive_folder_is_rejected_before_any_change() {
    let fake = Fake::new(vec![
        folder(
            "INBOX",
            "Inbox",
            Some(hyperbox_core::contract::model::FolderRole::Inbox),
        ),
        folder("Travel", "Travel", None),
    ]);
    fake.page(vec![inbox(1)], "c1", false);
    let t = setup(imap_account(), fake.clone()).await;
    t.start();
    run_for(1).await;
    let (thread, _) = t.find(1).await;
    assert!(matches!(
        t.engine.archive(thread).await,
        Err(Error::Rejected(_))
    ));
    assert_eq!(t.threads(Query::unified_inbox()).await.len(), 1);
    // An IMAP Message cannot be left in no Folder either.
    let inbox_id = t.folder_id("INBOX").await;
    assert!(matches!(
        t.engine.move_to(thread, vec![], vec![inbox_id]).await,
        Err(Error::Rejected(_))
    ));
    run_for(120).await;
    assert!(fake.script().applied.is_empty());
}

/// The person chose "Travel" as the archive (Settings › Accounts): Archive moves there, not to
/// the marked Archive. Then the server renames Travel: Archive is off with a clear error and
/// moves nothing, offline or not, and never falls back to the marked Archive.
#[tokio::test(start_paused = true)]
async fn imap_archive_uses_the_chosen_folder_and_stops_when_it_is_gone() {
    use hyperbox_core::archive::{Choice, with_choice};
    let fake = Fake::new(imap_folders());
    fake.page(vec![inbox(1), inbox(2)], "c1", false);
    let mut account = imap_account();
    let travel = Choice {
        id: "Travel".into(),
        name: "Travel".into(),
    };
    account.settings = with_choice(&account.settings, Some(&travel));
    let t = setup(account, fake.clone()).await;
    t.start();
    run_for(1).await;
    let (thread, _) = t.find(1).await;
    t.engine.archive(thread).await.unwrap();
    assert_eq!(t.find(1).await.1.folders, vec![t.folder_id("Travel").await]);
    run_for(1).await;
    assert_eq!(
        fake.script().applied,
        vec![move_("m1", &["Travel"], &["INBOX"])]
    );

    // Renamed on the server: the next folder list has "Trips" in its place.
    for f in &mut fake.script().folders {
        if f.remote_id == "Travel" {
            f.remote_id = "Trips".into();
            f.name = "Trips".into();
        }
    }
    fake.page(vec![], "c2", false);
    run_for(DEFAULT_POLL.as_secs() + 1).await;
    let names: Vec<String> = {
        let account = t.account;
        t.engine
            .read(move |s| s.folders(account))
            .await
            .unwrap()
            .into_iter()
            .map(|f| f.remote_id)
            .collect()
    };
    assert!(!names.contains(&"Travel".to_string()), "{names:?}");

    fake.script().down = Some(OFFLINE);
    let (thread, before) = t.find(2).await;
    match t.engine.archive(thread).await {
        Err(Error::Rejected(message)) => {
            assert!(message.contains("you chose"), "{message}")
        }
        other => panic!("archive with the chosen folder gone: {other:?}"),
    }
    assert_eq!(t.find(2).await.1.folders, before.folders, "nothing moved");
    fake.script().down = None;
    run_for(120).await;
    assert_eq!(fake.script().applied.len(), 1, "only the first archive");
}

#[tokio::test(start_paused = true)]
async fn set_flags_changes_only_the_given_flags() {
    let t = synced_then_offline(gmail_account()).await;
    t.fake.script().down = None;
    let at = t.message_id(1).await;
    let star = FlagChanges {
        starred: Some(true),
        ..FlagChanges::default()
    };
    t.engine.set_flags(at, star).await.unwrap();
    let flags = t.find(1).await.1.flags;
    assert!(flags.starred && !flags.seen);
    run_for(1).await;
    assert_eq!(
        t.fake.script().applied,
        vec![Action::SetFlags {
            remote_id: "m1".into(),
            changes: star
        }]
    );
}

#[tokio::test(start_paused = true)]
async fn move_to_and_trash() {
    let t = synced_then_offline(gmail_account()).await;
    t.fake.script().down = None;
    let (one, _) = t.find(1).await;
    let (two, _) = t.find(2).await;
    let travel = t.folder_id("Label_1").await;
    let inbox_id = t.folder_id("INBOX").await;
    t.engine
        .move_to(one, vec![travel], vec![inbox_id])
        .await
        .unwrap();
    t.engine.trash(two).await.unwrap();
    assert_eq!(t.find(1).await.1.folders, vec![travel]);
    assert_eq!(t.find(2).await.1.folders, vec![t.folder_id("TRASH").await]);
    // A Folder of no Account here is refused.
    let bad = hyperbox_core::contract::model::FolderId(9999);
    assert!(matches!(
        t.engine.move_to(one, vec![bad], vec![]).await,
        Err(Error::Invalid(_))
    ));
    run_for(1).await;
    assert_eq!(
        t.fake.script().applied,
        vec![
            move_("m1", &["Label_1"], &["INBOX"]),
            Action::Trash {
                remote_id: "m2".into()
            }
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn queued_actions_survive_a_restart_and_go_first_in_order() {
    let fake = Fake::new(gmail_folders());
    fake.page(vec![inbox(1), inbox(2)], "c1", false);
    let dir = tempfile::tempdir().unwrap();
    let queue = dir.path().join("queue.sqlite3");
    {
        let engine = Engine::open(file_store(&dir), &queue, DEFAULT_UNDO_WINDOW)
            .await
            .unwrap();
        let account = engine.add_account(gmail_account()).await.unwrap();
        engine
            .start(account, Session::single(fake.clone()), DEFAULT_POLL)
            .unwrap();
        run_for(1).await;
        fake.script().down = Some(OFFLINE);
        let rows = engine
            .read(|s| {
                s.threads(
                    &Query::default(),
                    hyperbox_core::contract::store::Page {
                        before: None,
                        limit: 10,
                    },
                )
            })
            .await
            .unwrap();
        let seen = FlagChanges {
            seen: Some(true),
            ..FlagChanges::default()
        };
        for row in &rows {
            let thread = row.id;
            let messages = engine.read(move |s| s.thread(thread)).await.unwrap();
            engine.set_flags(messages[0].0.id, seen).await.unwrap();
        }
        engine.trash(rows[0].id).await.unwrap();
        run_for(10).await;
    }
    // Restart: a new engine on the same files and a source that is online.
    let restarted = Fake::new(gmail_folders());
    restarted.seed(&[inbox(1), inbox(2)]);
    let engine = Engine::open(file_store(&dir), &queue, DEFAULT_UNDO_WINDOW)
        .await
        .unwrap();
    let account = engine.read(|s| s.accounts()).await.unwrap().remove(0).id;
    engine
        .start(account, Session::single(restarted.clone()), DEFAULT_POLL)
        .unwrap();
    run_for(1).await;

    let s = restarted.script();
    let names: Vec<&str> = s.calls.iter().map(|(n, _)| *n).collect();
    assert_eq!(names[..2], ["apply", "apply"], "actions go before the sync");
    // In order: the flag changes, then the trash. (The trash replaces the flag change of its
    // own Message unless that job was being sent when the trash came.)
    let trashed = match s.applied.last() {
        Some(Action::Trash { remote_id }) => remote_id.clone(),
        other => panic!("{other:?} in {:?}", s.applied),
    };
    assert!(
        s.applied
            .iter()
            .any(|a| matches!(a, Action::SetFlags { remote_id, .. } if *remote_id != trashed))
    );
    assert!(s.server[&trashed].folders == ["TRASH"]);
}

#[tokio::test(start_paused = true)]
async fn a_round_stops_at_the_first_error() {
    let t = synced_then_offline(gmail_account()).await;
    for n in [1, 2] {
        let (thread, _) = t.find(n).await;
        t.engine.archive(thread).await.unwrap();
        run_for(1).await;
    }
    run_for(200).await;
    // Each try sends one action, never the second action after a failed one. (A sync try
    // still follows, so new mail is not blocked by the queue.)
    let applies = t.fake.calls("apply");
    assert!((3..=8).contains(&applies.len()), "{applies:?}");
    assert!(applies.windows(2).all(|w| w[1] > w[0]), "{applies:?}");
    t.fake.script().down = None;
    run_for(400).await;
    assert_eq!(
        t.fake.script().applied,
        vec![move_("m1", &[], &["INBOX"]), move_("m2", &[], &["INBOX"])]
    );
}

#[tokio::test(start_paused = true)]
async fn a_rejected_action_is_reported_and_not_retried() {
    let mut t = synced_then_offline(gmail_account()).await;
    {
        let mut s = t.fake.script();
        s.down = None;
        s.apply_delay = Some(Duration::from_secs(5));
        s.sync_delay = Some(Duration::from_secs(60));
        s.apply_answers
            .push_back(Err(Error::Rejected("invalid label".into())));
    }
    let (thread, _) = t.find(1).await;
    t.engine.archive(thread).await.unwrap();
    assert!(
        t.find(1).await.1.folders.is_empty(),
        "archive is visible before its answer"
    );
    t.events();
    // Observe rollback before a sync could emit an unrelated list-change event.
    run_for(6).await;
    assert_eq!(
        t.find(1).await.1.folders,
        [t.folder_id("INBOX").await],
        "rejected archive restores membership"
    );
    let events = t.events();
    assert!(
        events.contains(&Event::ThreadsChanged { account: t.account }),
        "notify readers after restoring local state"
    );
    assert!(events.contains(&Event::ActionFailed {
        account: t.account,
        error: Error::Rejected("invalid label".into())
    }));
    run_for(600).await;
    assert_eq!(t.fake.calls("apply").len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_rejected_flag_change_keeps_newer_clicks_including_the_same_field() {
    let mut t = synced_then_offline(gmail_account()).await;
    {
        let mut source = t.fake.script();
        source.down = None;
        source.apply_delay = Some(Duration::from_secs(5));
        source
            .apply_answers
            .push_back(Err(Error::Rejected("refused".into())));
    }
    let id = t.message_id(1).await;
    t.engine
        .set_flags(
            id,
            FlagChanges {
                seen: Some(true),
                starred: Some(true),
                answered: None,
            },
        )
        .await
        .unwrap();
    run_for(1).await;
    assert_eq!(
        t.fake.calls("apply").len(),
        1,
        "the first action is in flight"
    );
    let later = FlagChanges {
        seen: Some(true),
        starred: None,
        answered: Some(true),
    };
    t.engine.set_flags(id, later).await.unwrap();
    t.events();
    run_for(5).await;
    assert!(action_failed(&t.events()));
    let flags = t.find(1).await.1.flags;
    assert!(
        !flags.starred,
        "restore the field touched only by the rejected action"
    );
    assert!(
        flags.seen && flags.answered,
        "retain both fields of the pending click"
    );
    assert!(
        t.fake.script().applied.is_empty(),
        "the newer click is still waiting for its answer"
    );
    run_for(5).await;
    assert_eq!(t.fake.remote("m1").unwrap().flags, flags);
}

#[tokio::test(start_paused = true)]
async fn a_rejected_trash_restores_membership_from_sync_while_the_job_waited() {
    let mut t = synced_then_offline(gmail_account()).await;
    {
        let mut source = t.fake.script();
        source.down = None;
        source.sync_delay = Some(Duration::from_secs(5));
        source
            .apply_answers
            .push_back(Err(Error::Rejected("refused".into())));
    }
    // Another client removed Inbox and added Travel. The delta is on its way as we click Trash.
    t.fake.page(
        vec![Change::Folders {
            remote_id: "m1".into(),
            folders: vec!["Label_1".into()],
        }],
        "c2",
        false,
    );
    t.engine.wake(t.account);
    run_for(2).await;
    let (thread, _) = t.find(1).await;
    t.engine.trash(thread).await.unwrap();
    assert_eq!(t.find(1).await.1.folders, [t.folder_id("TRASH").await]);
    run_for(8).await;
    assert!(action_failed(&t.events()));
    assert_eq!(
        t.find(1).await.1.folders,
        [t.folder_id("Label_1").await],
        "use the latest server memberships after rejection"
    );
}

#[tokio::test(start_paused = true)]
async fn legacy_rejected_gmail_actions_recheck_both_fields_on_the_exact_message() {
    let t = synced_then_offline(gmail_account()).await;
    let (thread, m) = t.find(1).await;
    let untouched = t.find(2).await.1;
    t.engine
        .set_flags(
            m.id,
            FlagChanges {
                starred: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    t.engine.archive(thread).await.unwrap();
    assert!(t.find(1).await.1.flags.starred);
    assert!(t.find(1).await.1.folders.is_empty());

    // A migrated pending v3 job has no snapshot of the flags or folders from before its click.
    let db = rusqlite::Connection::open(t.dir.path().join("queue.sqlite3")).unwrap();
    assert_eq!(db.execute("UPDATE action_bases SET flags = NULL, folders = NULL WHERE account = ? AND remote_id = 'm1'", [t.account.0]).unwrap(), 1);
    drop(db);
    {
        let mut source = t.fake.script();
        source.down = None;
        source.sync_delay = Some(Duration::from_secs(60));
        source
            .apply_answers
            .extend((0..2).map(|_| Err(Error::Rejected("denied".into()))));
        source.rechecked_changes = vec![
            Change::Flags {
                remote_id: "m1".into(),
                flags: Flags {
                    seen: true,
                    ..Default::default()
                },
            },
            Change::Folders {
                remote_id: "m1".into(),
                folders: vec!["Label_1".into()],
            },
        ];
    }
    t.engine.wake(t.account);
    run_for(10).await;
    let verified = t.find(1).await.1;
    assert!(verified.flags.seen && !verified.flags.starred);
    assert_eq!(verified.folders, [t.folder_id("Label_1").await]);
    assert_eq!(t.find(2).await.1, untouched);
    assert_eq!(t.fake.script().rechecks, [vec![String::from("m1")]]);
}

#[tokio::test(start_paused = true)]
async fn a_sync_does_not_undo_a_queued_action() {
    let t = synced_then_offline(gmail_account()).await;
    {
        let mut s = t.fake.script();
        s.down = None;
        s.sync_delay = Some(Duration::from_secs(5));
    }
    // The server still has message 1 in the Inbox when it answers the sync below.
    t.fake.page(
        vec![Change::Folders {
            remote_id: "m1".into(),
            folders: vec!["INBOX".into()],
        }],
        "c2",
        false,
    );
    t.engine.wake(t.account);
    run_for(2).await;
    let (thread, _) = t.find(1).await;
    t.engine.archive(thread).await.unwrap();
    run_for(4).await;
    assert_eq!(
        t.fake.script().sync_cursors.len(),
        2,
        "the slow sync answered"
    );
    assert!(t.find(1).await.1.folders.is_empty(), "still archived");
    run_for(1).await;
    assert_eq!(t.fake.script().applied, vec![move_("m1", &[], &["INBOX"])]);
}

#[tokio::test(start_paused = true)]
async fn a_failure_in_the_middle_of_a_thread_keeps_the_messages_before_it() {
    let store = FailingStore::new();
    let fail = store.folders_fail_for.clone();
    let fake = Fake::new(gmail_folders());
    let thread = Some("t-1");
    fake.page(
        vec![
            new(1, &["INBOX"], Flags::default(), thread),
            new(2, &["INBOX"], Flags::default(), thread),
            new(3, &["INBOX"], Flags::default(), thread),
        ],
        "c1",
        false,
    );
    let mut t = setup_on(gmail_account(), fake.clone(), Box::new(store)).await;
    t.start();
    run_for(1).await;
    fake.script().down = Some(OFFLINE);
    *fail.lock().unwrap() = Some("m2".into());
    t.events();

    let (id, _) = t.find(1).await;
    assert!(matches!(t.engine.archive(id).await, Err(Error::Storage(_))));
    assert!(
        t.events()
            .contains(&Event::ThreadsChanged { account: t.account }),
        "the lists reload for message 1"
    );
    // Message 1 changed with its job; messages 2 and 3 did not change and have no job.
    assert!(t.find(1).await.1.folders.is_empty());
    assert_eq!(t.find(2).await.1.folders, vec![t.folder_id("INBOX").await]);
    assert_eq!(t.find(3).await.1.folders, vec![t.folder_id("INBOX").await]);
    *fail.lock().unwrap() = None;
    fake.script().down = None;
    run_for(300).await;
    assert_eq!(fake.script().applied, vec![move_("m1", &[], &["INBOX"])]);
}

#[tokio::test(start_paused = true)]
async fn imap_archive_leaves_the_sent_reply_alone() {
    let fake = Fake::new(imap_folders());
    let sent = Change::New(hyperbox_core::contract::source::RemoteMessage {
        remote_id: "s2".into(),
        provider_thread: None,
        folders: vec!["Sent".into()],
        flags: Flags::default(),
        received: None,
        raw: reply_raw(2, 1),
    });
    fake.page(vec![inbox(1), sent], "c1", false);
    let t = setup(imap_account(), fake.clone()).await;
    t.start();
    run_for(1).await;
    let (thread, _) = t.find(1).await;
    assert_eq!(t.find_remote("s2").await.0, thread, "one Thread");
    t.engine.archive(thread).await.unwrap();
    run_for(1).await;
    assert_eq!(
        fake.script().applied,
        vec![move_("m1", &["Archive"], &["INBOX"])]
    );
    assert_eq!(fake.remote("s2").unwrap().folders, ["Sent"]);
    assert_eq!(
        t.find_remote("s2").await.1.folders,
        vec![t.folder_id("Sent").await]
    );
}

#[tokio::test(start_paused = true)]
async fn a_server_change_to_other_flags_and_folders_is_kept_under_a_queued_action() {
    let t = synced_then_offline(gmail_account()).await;
    {
        let mut s = t.fake.script();
        s.down = None;
        s.sync_delay = Some(Duration::from_secs(5));
    }
    // Another client read message 1 and labelled it; the server has no star yet.
    t.fake.page(
        vec![
            Change::Flags {
                remote_id: "m1".into(),
                flags: Flags {
                    seen: true,
                    ..Flags::default()
                },
            },
            Change::Folders {
                remote_id: "m1".into(),
                folders: vec!["INBOX".into(), "Label_1".into()],
            },
        ],
        "c2",
        false,
    );
    t.engine.wake(t.account);
    run_for(2).await;
    let id = t.message_id(1).await;
    let star = FlagChanges {
        starred: Some(true),
        ..FlagChanges::default()
    };
    t.engine.set_flags(id, star).await.unwrap();
    run_for(4).await;
    assert_eq!(
        t.fake.script().sync_cursors.len(),
        2,
        "the slow sync answered"
    );

    let m = t.find(1).await.1;
    assert!(m.flags.seen, "the server's change to another flag");
    assert!(m.flags.starred, "the queued star");
    assert_eq!(
        m.folders,
        vec![t.folder_id("INBOX").await, t.folder_id("Label_1").await]
    );
}

#[tokio::test(start_paused = true)]
async fn recovering_a_temporarily_unwritable_rollback_notifies_the_reader() {
    let store = FailingStore::new();
    let full = store.flags_fail.clone();
    let fake = Fake::new(gmail_folders());
    fake.page(vec![inbox(1)], "c1", false);
    let mut t = setup_on(gmail_account(), fake.clone(), Box::new(store)).await;
    t.start();
    run_for(1).await;
    let id = t.message_id(1).await;
    {
        let mut source = fake.script();
        source.apply_delay = Some(Duration::from_secs(5));
        source.sync_delay = Some(Duration::from_secs(60));
        source
            .apply_answers
            .push_back(Err(Error::Rejected("denied".into())));
    }
    t.engine
        .set_flags(
            id,
            FlagChanges {
                starred: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(t.find(1).await.1.flags.starred);
    t.events();
    *full.lock().unwrap() = true;
    run_for(6).await;
    assert!(action_failed(&t.events()), "server refusal is known");
    *full.lock().unwrap() = false;
    t.engine.wake(t.account);
    run_for(5).await;
    assert!(
        t.events()
            .contains(&Event::ThreadsChanged { account: t.account }),
        "a warm reader must be told to reload once the recovered projection is readable"
    );
    assert!(!t.find(1).await.1.flags.starred);
    assert_eq!(fake.calls("apply").len(), 1, "do not resend a rejected job");
}

/// Run the ordinary action API in a separate process so SQLite sees an actual process death
/// while both databases are open. The subprocess handles only fixture data in our TempDir.
#[tokio::test(start_paused = true)]
async fn a_process_exit_between_queue_and_mail_writes_recovers_offline() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use hyperbox_core::contract::model::MessageMeta;
    use hyperbox_core::contract::store::Page;

    async fn fixture_message(engine: &Engine) -> MessageMeta {
        engine
            .read(|store| {
                let row = store.threads(
                    &Query::default(),
                    Page {
                        before: None,
                        limit: 1,
                    },
                )?[0]
                    .id;
                Ok(store.thread(row)?.remove(0).0)
            })
            .await
            .unwrap()
    }

    const CUT: &str = "HYPERBOX_TEST_ACTION_WRITE_CUT";
    const DIR: &str = "HYPERBOX_TEST_ACTION_WRITE_DIR";
    const EXIT_AT_WRITE: i32 = 73;

    if let Some(dir) = std::env::var_os(DIR) {
        let dir = std::path::PathBuf::from(dir);
        let cut = std::env::var(CUT).unwrap();
        let optimistic = cut.starts_with("optimistic");
        let rename = cut.starts_with("rename");
        let after_write = cut.ends_with("after");
        let armed = Arc::new(AtomicBool::new(false));
        let exit_armed = armed.clone();
        let mut store = FailingStore::on(dir.join("mail.sqlite3"));
        store.flags_write_hook = Some(Box::new(move |flags, after| {
            if !rename
                && exit_armed.load(Ordering::SeqCst)
                && flags.starred == optimistic
                && after == after_write
            {
                std::process::exit(EXIT_AT_WRITE);
            }
        }));
        store.rename_write_hook = Some(Box::new(move |after| {
            if rename && after == after_write {
                std::process::exit(EXIT_AT_WRITE);
            }
        }));
        let engine = Engine::open(
            Box::new(store),
            dir.join("queue.sqlite3"),
            DEFAULT_UNDO_WINDOW,
        )
        .await
        .unwrap();
        let id = engine.add_account(imap_account()).await.unwrap();
        let fake = Fake::new(imap_folders());
        fake.page(vec![inbox(1)], "c1", false);
        engine
            .start(id, Session::single(fake.clone()), DEFAULT_POLL)
            .unwrap();
        run_for(1).await;
        let msg = fixture_message(&engine).await;
        if rename {
            fake.script().ids = Ids::Copyuid;
            fake.script().apply_delay = Some(Duration::from_secs(5));
            let thread = engine
                .read(move |s| Ok(s.message(msg.id)?.0))
                .await
                .unwrap();
            engine.archive(thread).await.unwrap();
            run_for(1).await;
            assert_eq!(
                fake.calls("apply").len(),
                1,
                "move is in flight before the star"
            );
        } else if optimistic {
            fake.script().down = Some(OFFLINE);
        } else {
            fake.script()
                .apply_answers
                .push_back(Err(Error::Rejected("denied".into())));
        }
        armed.store(true, Ordering::SeqCst);
        engine
            .set_flags(
                msg.id,
                FlagChanges {
                    starred: Some(true),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        run_for(10).await;
        panic!("did not reach {cut}");
    }

    for cut in [
        "rename-before",
        "rename-after",
        "optimistic-after",
        "rollback-before",
        "rollback-after",
        "optimistic-before",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "a_process_exit_between_queue_and_mail_writes_recovers_offline",
                "--nocapture",
            ])
            .env(DIR, dir.path())
            .env(CUT, cut)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(EXIT_AT_WRITE),
            "{cut}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let engine = Engine::open(
            file_store(&dir),
            dir.path().join("queue.sqlite3"),
            DEFAULT_UNDO_WINDOW,
        )
        .await
        .unwrap();
        let msg = fixture_message(&engine).await;
        let rename = cut.starts_with("rename");
        let pending_star = rename || cut.starts_with("optimistic");
        let remote = if rename { "u1" } else { "m1" };
        assert_eq!(
            msg.remote_id, remote,
            "{cut}: preserve the move's acknowledged UID"
        );
        assert_eq!(
            msg.flags.starred, pending_star,
            "{cut}: the first offline read must see the recovered state"
        );
        let server = Fake::new(imap_folders());
        server.seed(&[inbox(1)]);
        if rename {
            let mut state = server.script();
            state.ids = Ids::Copyuid;
            state.act(&move_("m1", &["Archive"], &["INBOX"])).unwrap();
        }
        engine
            .start(msg.account, Session::single(server.clone()), DEFAULT_POLL)
            .unwrap();
        run_for(10).await;
        assert_eq!(
            server.calls("apply").len(),
            usize::from(pending_star),
            "{cut}: only pending intent replays"
        );
        assert_eq!(
            server.remote(remote).unwrap().flags.starred,
            pending_star,
            "{cut}"
        );
        engine.shutdown().await;
    }
}

/// Every way the engine can drop a user action sends `ActionFailed`; none is only logged.
#[tokio::test(start_paused = true)]
async fn every_dropped_action_is_reported() {
    let star = FlagChanges {
        starred: Some(true),
        ..FlagChanges::default()
    };
    let gone = Change::Deleted {
        remote_id: "m1".into(),
    };

    // The server refuses the action for good.
    let mut t = synced_then_offline(gmail_account()).await;
    t.fake.script().down = None;
    t.fake
        .script()
        .apply_answers
        .push_back(Err(Error::Rejected("no".into())));
    t.events();
    t.engine
        .set_flags(t.message_id(1).await, star)
        .await
        .unwrap();
    run_for(1).await;
    assert!(action_failed(&t.events()), "refused");

    // The Message is gone on the server: a flag change, and a Gmail move.
    for archive in [false, true] {
        let mut t = synced_then_offline(gmail_account()).await;
        t.fake.script().down = None;
        t.fake.seed(std::slice::from_ref(&gone));
        t.events();
        if archive {
            let (thread, _) = t.find(1).await;
            t.engine.archive(thread).await.unwrap();
        } else {
            t.engine
                .set_flags(t.message_id(1).await, star)
                .await
                .unwrap();
        }
        run_for(1).await;
        assert!(action_failed(&t.events()), "not found (archive: {archive})");
    }

    // An IMAP move without a new id whose Message the next sync does not show.
    let mut t = synced_then_offline(imap_account()).await;
    {
        let mut s = t.fake.script();
        s.down = None;
        s.ids = Ids::Silent;
        s.apply_delay = Some(Duration::from_secs(5));
    }
    let (thread, m) = t.find(1).await;
    t.engine.archive(thread).await.unwrap();
    run_for(1).await;
    t.engine.set_flags(m.id, star).await.unwrap();
    t.events();
    run_for(20).await;
    assert!(action_failed(&t.events()), "held, then not found");
}
