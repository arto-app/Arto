//! The registry against a driver served on a thread over in-memory pipes.

use super::fake::*;
use super::*;
use crate::config::Mount;
use arto_driver::EntryKind;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::time::Duration;
use tempfile::TempDir;

#[test]
fn changing_credentials_restarts_the_driver_and_forgets_its_answers() {
    let wiki = signed_in_wiki();
    wiki.registry.root("wiki").unwrap();
    wiki.registry.children(&at("")).unwrap();
    assert!(wiki.registry.cached_children(&at("")).is_some());
    wiki.registry.restart("wiki");
    assert_eq!(wiki.registry.status("wiki"), Some(MountStatus::Idle));
    assert!(wiki.registry.cached_children(&at("")).is_none());
    wiki.registry.root("wiki").unwrap();
    assert_eq!(wiki.probe.connects.load(Ordering::SeqCst), 2);
}

#[test]
fn a_driver_is_started_once_on_first_use() {
    let wiki = signed_in_wiki();
    assert_eq!(wiki.registry.status("wiki"), Some(MountStatus::Idle));

    let root = wiki.registry.root("wiki").unwrap();
    wiki.registry.children(&at("")).unwrap();

    assert_eq!(root.title, "Wiki");
    assert_eq!(wiki.probe.connects.load(Ordering::SeqCst), 1);
    assert_eq!(wiki.registry.status("wiki"), Some(MountStatus::Ready(root)));
}

#[test]
fn requests_made_at_once_start_one_driver() {
    let wiki = Arc::new(signed_in_wiki());

    let askers: Vec<_> = (0..4)
        .map(|_| {
            let wiki = wiki.clone();
            std::thread::spawn(move || wiki.registry.root("wiki").map(|root| root.title))
        })
        .collect();

    for asker in askers {
        assert_eq!(asker.join().unwrap(), Ok("Wiki".to_string()));
    }
    assert_eq!(wiki.probe.connects.load(Ordering::SeqCst), 1);
}

#[test]
fn a_driver_s_own_message_is_shown_to_the_reader_as_it_is() {
    for failure in [
        Failure::SignInRequired("run `wiki login` first".into()),
        Failure::NotFound("run `wiki login` first".into()),
        Failure::Refused("run `wiki login` first".into()),
    ] {
        assert_eq!(reader_message(&failure), "run `wiki login` first");
    }
}

#[test]
fn a_listing_is_asked_for_once_and_kept() {
    let wiki = signed_in_wiki();

    let first = wiki.registry.children(&at("")).unwrap();
    let again = wiki.registry.children(&at("")).unwrap();

    assert_eq!(keys(&first), ["guide", "faq"]);
    assert_eq!(first, again);
    assert_eq!(wiki.probe.children_asked.load(Ordering::SeqCst), 1);
}

#[test]
fn a_change_to_a_key_forgets_its_listing_and_is_announced() {
    let wiki = signed_in_wiki();
    let mut changes = wiki.registry.subscribe();
    wiki.registry.children(&at("")).unwrap();
    wiki.registry.children(&at("guide")).unwrap();

    let notifier = wiki.probe.notifier.lock().clone().unwrap();
    notifier.changed(vec!["guide".into()]).unwrap();
    let change = wait_for(&mut changes);

    assert_eq!(
        change,
        SourceChange {
            mount: "wiki".into(),
            keys: vec!["guide".into()]
        }
    );
    assert!(change.touches(&at("guide")));
    assert!(!change.touches(&at("")));
    assert_eq!(wiki.registry.cached_children(&at("guide")), None);
    assert!(wiki.registry.cached_children(&at("")).is_some());
}

#[test]
fn a_change_without_keys_forgets_everything_of_the_mount() {
    let wiki = signed_in_wiki();
    let mut changes = wiki.registry.subscribe();
    wiki.registry.children(&at("")).unwrap();
    wiki.registry.read(&at("faq")).unwrap();

    let notifier = wiki.probe.notifier.lock().clone().unwrap();
    notifier.changed(Vec::new()).unwrap();
    let change = wait_for(&mut changes);

    assert!(change.touches(&at("faq")));
    assert_eq!(wiki.registry.cached_children(&at("")), None);
    wiki.registry.children(&at("")).unwrap();
    assert_eq!(wiki.probe.children_asked.load(Ordering::SeqCst), 2);
}

#[test]
fn a_document_forgotten_is_read_from_its_driver_again() {
    let wiki = signed_in_wiki();
    wiki.registry.read(&at("faq")).unwrap();
    let reads = wiki.probe.reads.load(Ordering::SeqCst);

    wiki.registry.read(&at("faq")).unwrap();
    assert_eq!(wiki.probe.reads.load(Ordering::SeqCst), reads);

    wiki.registry.forget_document(&at("faq"));
    wiki.registry.read(&at("faq")).unwrap();
    assert_eq!(wiki.probe.reads.load(Ordering::SeqCst), reads + 1);
}

#[test]
fn an_answer_overtaken_by_a_change_is_handed_back_but_not_kept() {
    let wiki = Arc::new(signed_in_wiki());
    wiki.registry.root("wiki").unwrap();
    let (release, gate) = mpsc::channel();
    *wiki.probe.slow.lock() = Some(gate);
    let mut changes = wiki.registry.subscribe();

    let reading = {
        let wiki = wiki.clone();
        std::thread::spawn(move || wiki.registry.read(&at("slow")))
    };
    while wiki.probe.reads.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    let notifier = wiki.probe.notifier.lock().clone().unwrap();
    notifier.changed(vec!["slow".into()]).unwrap();
    wait_for(&mut changes);
    release.send(()).unwrap();

    assert_eq!(reading.join().unwrap().unwrap().text, "# slow\n");
    wiki.registry.read(&at("slow")).unwrap();
    assert_eq!(wiki.probe.reads.load(Ordering::SeqCst), 2);
}

#[test]
fn a_mount_s_listings_forgotten_are_asked_for_again() {
    let wiki = signed_in_wiki();
    wiki.registry.children(&at("")).unwrap();
    wiki.registry.children(&at("guide")).unwrap();

    wiki.registry.forget_listings("wiki");

    assert_eq!(wiki.registry.cached_children(&at("")), None);
    assert_eq!(wiki.registry.cached_children(&at("guide")), None);
    wiki.registry.children(&at("")).unwrap();
    assert_eq!(wiki.probe.children_asked.load(Ordering::SeqCst), 3);
}

#[test]
fn titles_are_learned_from_listings_and_reads() {
    let wiki = signed_in_wiki();

    wiki.registry.children(&at("")).unwrap();
    wiki.registry.read(&at("setup")).unwrap();

    let named = |key| wiki.registry.title(&at(key));
    assert_eq!(named("guide"), Some("Guide".into()));
    assert_eq!(named("setup"), Some("SETUP".into()));
    assert_eq!(named("unseen"), None);
    assert_eq!(wiki.registry.kind(&at("guide")), Some(EntryKind::Both));
}

#[test]
fn a_title_learned_once_is_known_to_the_next_session() {
    let dir = TempDir::new().unwrap();
    let probe = Arc::new(Probe::default());
    probe.signed_in.store(true, Ordering::SeqCst);
    {
        let registry = Registry::new(
            FakeConnector {
                probe: probe.clone(),
            },
            titles_in(&dir),
        );
        registry.configure(&[mount("wiki")]);
        registry.children(&at("")).unwrap();
        registry.stop_all();
    }

    let later = Registry::new(FakeConnector { probe }, titles_in(&dir));

    assert_eq!(later.title(&at("faq")), Some("FAQ".into()));
}
#[test]
fn a_driver_that_needs_signing_in_fails_and_is_tried_again_when_asked_again() {
    let wiki = signed_in_wiki();
    wiki.probe.signed_in.store(false, Ordering::SeqCst);

    let failure = wiki.registry.root("wiki").unwrap_err();

    assert!(failure.is_sign_in_required());
    assert_eq!(failure.to_string(), "run `wiki login` first");
    assert_eq!(
        wiki.registry.status("wiki"),
        Some(MountStatus::Failed(failure))
    );

    wiki.probe.signed_in.store(true, Ordering::SeqCst);
    assert_eq!(wiki.registry.root("wiki").unwrap().title, "Wiki");
    assert_eq!(wiki.probe.connects.load(Ordering::SeqCst), 2);
}

#[test]
fn a_driver_that_cannot_be_started_says_why() {
    let dir = TempDir::new().unwrap();
    let registry = Registry::new(Unstartable, titles_in(&dir));
    registry.configure(&[mount("wiki")]);

    let failure = registry.children(&at("")).unwrap_err();

    assert_eq!(
        failure,
        Failure::NotStarted("wiki-driver: No such file or directory".into())
    );
}

#[test]
fn a_key_that_names_nothing_is_not_found() {
    let wiki = signed_in_wiki();

    let failure = wiki.registry.children(&at("gone")).unwrap_err();

    assert_eq!(failure, Failure::NotFound("gone is gone".into()));
}

#[test]
fn a_mount_that_is_not_configured_is_unknown() {
    let wiki = signed_in_wiki();

    assert_eq!(wiki.registry.root("elsewhere"), Err(Failure::Unknown));
    assert_eq!(wiki.registry.status("elsewhere"), None);
}

#[test]
fn a_resolved_link_is_a_document_of_the_same_mount() {
    let wiki = signed_in_wiki();

    let resolved = wiki.registry.resolve(&at("guide"), "setup.md").unwrap();
    let nowhere = wiki
        .registry
        .resolve(&at("guide"), "https://elsewhere")
        .unwrap();

    assert_eq!(resolved, Some(Location::Remote(at("setup"))));
    assert_eq!(nowhere, None);
}

#[test]
fn an_entry_moved_out_of_a_listing_is_no_longer_held_by_it() {
    let wiki = signed_in_wiki();
    wiki.registry.children(&at("")).unwrap();
    wiki.registry.children(&at("guide")).unwrap();
    wiki.probe.moved.lock().insert("guide".into(), Vec::new());
    wiki.probe.moved.lock().insert(
        "faq".into(),
        vec![entry("setup", "Setup", EntryKind::Document)],
    );

    wiki.registry.forget_listings("wiki");
    wiki.registry.children(&at("guide")).unwrap();
    assert_eq!(wiki.registry.parent(&at("setup")), None);

    wiki.registry.children(&at("faq")).unwrap();
    assert_eq!(wiki.registry.parent(&at("setup")), Some(at("faq")));
}

#[test]
fn an_entry_s_parent_is_the_listing_it_was_seen_in() {
    let wiki = signed_in_wiki();

    wiki.registry.children(&at("")).unwrap();
    wiki.registry.children(&at("guide")).unwrap();

    assert_eq!(wiki.registry.parent(&at("setup")), Some(at("guide")));
    assert_eq!(wiki.registry.parent(&at("guide")), Some(at("")));
    assert_eq!(wiki.registry.parent(&at("")), None);
}

#[test]
fn a_mount_taken_out_of_the_configuration_is_stopped_and_forgotten() {
    let wiki = signed_in_wiki();
    wiki.registry.children(&at("")).unwrap();
    let mut changes = wiki.registry.subscribe();

    wiki.registry.configure(&[]);

    assert_eq!(wiki.registry.status("wiki"), None);
    assert_eq!(wiki.registry.cached_children(&at("")), None);
    assert!(wait_for(&mut changes).touches(&at("")));
}

#[test]
fn a_mount_left_as_it_was_keeps_its_driver() {
    let wiki = signed_in_wiki();
    wiki.registry.children(&at("")).unwrap();

    wiki.registry.configure(&[mount("wiki"), mount("kb")]);
    wiki.registry.children(&at("")).unwrap();

    assert_eq!(wiki.probe.connects.load(Ordering::SeqCst), 1);
    assert_eq!(wiki.registry.status("kb"), Some(MountStatus::Idle));
}

#[test]
fn a_driver_that_exits_when_told_is_left_to_exit() {
    let wiki = signed_in_wiki();
    wiki.probe.exits_when_told.store(true, Ordering::SeqCst);
    wiki.registry.root("wiki").unwrap();

    wiki.registry.configure(&[]);

    assert_eq!(process_log(&wiki.probe), ["exited"]);
}

#[test]
fn a_driver_that_ignores_being_told_to_exit_is_killed_after_a_grace() {
    let wiki = signed_in_wiki();
    wiki.registry.root("wiki").unwrap();

    wiki.registry.stop_all();

    // Stopping every driver — the app quitting — waits for them to be gone.
    assert_eq!(wiki.probe.process_log.lock().clone(), ["kill", "wait"]);
}

#[test]
fn a_driver_that_goes_away_is_shut_down_and_marked_failed() {
    let wiki = signed_in_wiki();
    wiki.registry.root("wiki").unwrap();
    // The notifier holds the driver's output open; a crashed driver holds
    // nothing.
    wiki.probe.notifier.lock().take();

    let failure = wiki.registry.read(&at("crash")).unwrap_err();

    assert!(matches!(failure, Failure::Unreachable(_)), "{failure:?}");
    assert_eq!(
        wiki.registry.status("wiki"),
        Some(MountStatus::Failed(failure))
    );
    assert_eq!(process_log(&wiki.probe), ["kill", "wait"]);
}

#[test]
fn a_document_read_before_its_driver_went_away_is_read_again_after_it_restarts() {
    let wiki = signed_in_wiki();
    wiki.registry.read(&at("faq")).unwrap();
    wiki.probe.notifier.lock().take();
    let mut changes = wiki.registry.subscribe();

    wiki.registry.read(&at("crash")).unwrap_err();

    // What changed while it was gone was never said, so all of it may have.
    let change = changes.try_recv().expect("the whole mount was announced");
    assert_eq!((change.mount.as_str(), change.keys.len()), ("wiki", 0));
    wiki.registry.read(&at("faq")).unwrap();
    assert_eq!(wiki.probe.reads.load(Ordering::SeqCst), 2);
}

#[test]
fn a_driver_that_finishes_starting_after_its_mount_was_taken_out_is_stopped() {
    let wiki = Arc::new(signed_in_wiki());
    let (release, gate) = mpsc::channel();
    *wiki.probe.init_gate.lock() = Some(gate);
    let starting = {
        let wiki = wiki.clone();
        std::thread::spawn(move || wiki.registry.root("wiki"))
    };
    while wiki.probe.inits.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(5));
    }

    wiki.registry.configure(&[]);
    release.send(()).unwrap();

    assert_eq!(starting.join().unwrap(), Err(Failure::Unknown));
    assert_eq!(wiki.registry.status("wiki"), None);
    assert_eq!(process_log(&wiki.probe), ["kill", "wait"]);
}

#[test]
fn stopping_every_driver_waits_for_one_still_starting_to_be_gone() {
    let wiki = Arc::new(signed_in_wiki());
    let (release, gate) = mpsc::channel();
    *wiki.probe.init_gate.lock() = Some(gate);
    let starting = {
        let wiki = wiki.clone();
        std::thread::spawn(move || wiki.registry.root("wiki"))
    };
    while wiki.probe.inits.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(5));
    }

    wiki.registry.stop_all();

    assert_eq!(wiki.probe.process_log.lock().clone(), ["kill", "wait"]);
    release.send(()).unwrap();
    assert_eq!(starting.join().unwrap(), Err(Failure::Unknown));
    assert_eq!(wiki.probe.process_log.lock().clone(), ["kill", "wait"]);
}

#[test]
fn a_failure_of_a_session_since_replaced_leaves_the_new_one_alone() {
    let wiki = signed_in_wiki();
    wiki.registry.root("wiki").unwrap();
    let first = wiki.registry.session_id("wiki").unwrap();
    wiki.registry.stop_all();
    let root = wiki.registry.root("wiki").unwrap();

    wiki.registry.fail_session(
        "wiki",
        first,
        Failure::Unreachable("the driver is no longer running".into()),
    );

    assert_eq!(wiki.registry.status("wiki"), Some(MountStatus::Ready(root)));
    assert_eq!(wiki.registry.session_id("wiki"), Some(first + 1));
}

#[test]
fn a_failure_of_a_session_from_before_a_reconfiguration_leaves_the_new_one_alone() {
    let wiki = signed_in_wiki();
    wiki.registry.root("wiki").unwrap();
    let old = wiki.registry.session_id("wiki").unwrap();
    wiki.registry.configure(&[Mount {
        settings: serde_json::json!({"workspace": "other"}),
        ..mount("wiki")
    }]);
    let root = wiki.registry.root("wiki").unwrap();

    wiki.registry.fail_session(
        "wiki",
        old,
        Failure::Unreachable("the driver is no longer running".into()),
    );

    assert_eq!(wiki.registry.status("wiki"), Some(MountStatus::Ready(root)));
}

#[test]
fn a_mount_is_interned_once() {
    assert!(std::ptr::eq(intern("wiki"), intern(&String::from("wiki"))));
}
