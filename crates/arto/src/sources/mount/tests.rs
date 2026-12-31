//! The mount source against a driver served on a thread over in-memory
//! pipes.

use super::*;
use crate::mounts::fake::{entry, mount, signed_in_wiki, Fixture};
use crate::watcher::Changes;
use arto_extension::Store;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tempfile::TempDir;

fn wiki(key: &str) -> Location {
    Location::Remote(RemoteLocation::new("wiki", key))
}

fn source(fixture: &Fixture) -> MountSource {
    MountSource::new(fixture.registry.clone())
}

/// What `listing` says once it has stopped loading, waiting on the
/// announcement it makes.
async fn listed(source: &MountSource, at: &Location) -> Listing {
    let mut changes = announced(at.clone());
    // Announcements are shared by every test running at once, so one may
    // be another's; asked again until this one has answered.
    loop {
        let listing = source.listing(at);
        if listing != Listing::Loading {
            return listing;
        }
        tokio::time::timeout(Duration::from_secs(5), changes.recv())
            .await
            .expect("the listing was announced");
    }
}

fn names(listing: &Listing) -> Vec<(String, ItemKind)> {
    listing
        .items()
        .iter()
        .map(|item| (item.name.clone(), item.kind))
        .collect()
}

#[tokio::test]
async fn the_top_of_a_source_is_loading_until_its_driver_has_listed_it() {
    let wiki_fixture = signed_in_wiki();
    let source = source(&wiki_fixture);

    let listing = listed(&source, &wiki("")).await;

    assert_eq!(
        names(&listing),
        [
            ("Guide".to_string(), ItemKind::Both),
            ("FAQ".to_string(), ItemKind::Document)
        ]
    );
    assert_eq!(listing.items()[0].location, wiki("guide"));
}

#[tokio::test]
async fn a_listing_the_driver_refuses_says_so_in_its_words() {
    let wiki_fixture = signed_in_wiki();
    let source = source(&wiki_fixture);
    wiki_fixture.registry.root("wiki").unwrap();

    let listing = listed(&source, &wiki("gone")).await;

    assert_eq!(listing, Listing::Failed("gone is gone".into()));
}

#[tokio::test]
async fn a_source_that_needs_signing_in_says_how_and_is_tried_again_on_refresh() {
    let wiki_fixture = signed_in_wiki();
    wiki_fixture.probe.signed_in.store(false, Ordering::SeqCst);
    let source = source(&wiki_fixture);

    let listing = listed(&source, &wiki("")).await;
    assert_eq!(listing, Listing::Failed("run `wiki login` first".into()));

    wiki_fixture.probe.signed_in.store(true, Ordering::SeqCst);
    source.refresh(&wiki(""));
    assert_eq!(names(&listed(&source, &wiki("")).await).len(), 2);
}

#[tokio::test]
async fn an_entry_s_parent_is_the_row_it_is_listed_under() {
    let wiki_fixture = signed_in_wiki();
    let source = source(&wiki_fixture);
    listed(&source, &wiki("")).await;
    listed(&source, &wiki("guide")).await;

    assert_eq!(source.parent(&wiki("setup")), Some(wiki("guide")));
    assert_eq!(source.parent(&wiki("guide")), Some(wiki("")));
    assert_eq!(source.parent(&wiki("")), None);
    assert_eq!(source.name(&wiki("setup")), Some("Setup".into()));
    assert_eq!(source.kind(&wiki("guide")), Some(ItemKind::Both));
}

#[tokio::test]
async fn the_trail_to_a_document_goes_through_the_rows_it_is_listed_under() {
    let wiki_fixture = signed_in_wiki();
    let source = source(&wiki_fixture);
    listed(&source, &wiki("")).await;
    listed(&source, &wiki("guide")).await;

    assert_eq!(
        source.trail(&wiki(""), &wiki("setup")),
        Some(vec!["Wiki".to_string(), "Guide".to_string()])
    );
    assert_eq!(
        source.trail(&wiki("guide"), &wiki("setup")),
        Some(vec!["Guide".to_string()])
    );
    assert_eq!(source.trail(&wiki("guide"), &wiki("faq")), None);
}

#[test]
fn the_trail_through_rows_that_list_each_other_ends() {
    let wiki_fixture = signed_in_wiki();
    let source = source(&wiki_fixture);
    let both = |key: &str, title: &str| entry(key, title, EntryKind::Both);
    wiki_fixture
        .probe
        .moved
        .lock()
        .insert("guide".into(), vec![both("faq", "FAQ")]);
    wiki_fixture
        .probe
        .moved
        .lock()
        .insert("faq".into(), vec![both("guide", "Guide")]);
    wiki_fixture
        .registry
        .children(&RemoteLocation::new("wiki", "guide"))
        .unwrap();
    wiki_fixture
        .registry
        .children(&RemoteLocation::new("wiki", "faq"))
        .unwrap();

    assert_eq!(
        source.trail(&wiki(""), &wiki("faq")),
        Some(vec!["Wiki".to_string()])
    );
}

#[test]
fn the_trail_to_a_document_whose_rows_are_not_listed_yet_is_the_mount_s_row() {
    let wiki_fixture = signed_in_wiki();
    let source = source(&wiki_fixture);

    assert_eq!(
        source.trail(&wiki(""), &wiki("setup")),
        Some(vec!["wiki".to_string()])
    );
    assert_eq!(source.trail(&wiki("guide"), &wiki("setup")), None);
    assert_eq!(
        source.trail(&Location::from(std::path::Path::new("/w")), &wiki("setup")),
        None
    );
}

#[test]
fn the_mount_s_row_and_a_top_with_its_own_key_are_one_document_once_the_key_is_known() {
    let wiki_fixture = signed_in_wiki();
    *wiki_fixture.probe.root.lock() = Some(entry("home", "Home", EntryKind::Both));
    let source = source(&wiki_fixture);
    assert_eq!(source.canonical(&wiki("")), wiki(""));

    wiki_fixture.registry.root("wiki").unwrap();

    assert_eq!(source.canonical(&wiki("")), wiki("home"));
    assert_eq!(source.true_location(&wiki("")), wiki("home"));
    assert_eq!(source.canonical(&wiki("home")), wiki("home"));
    assert_eq!(source.true_location(&wiki("faq")), wiki("faq"));
}

#[tokio::test]
async fn an_entry_links_to_where_its_driver_shows_it_once_listed() {
    let wiki_fixture = signed_in_wiki();
    let source = source(&wiki_fixture);
    assert_eq!(source.url(&wiki("guide")), None);

    listed(&source, &wiki("")).await;
    // A read that names no page of its own leaves the one it was listed with.
    source.read(&wiki("guide")).await.unwrap();

    assert_eq!(source.url(&wiki("")), Some("https://wiki.example/".into()));
    assert_eq!(
        source.url(&wiki("guide")),
        Some("https://wiki.example/guide".into())
    );
}

#[tokio::test]
async fn the_top_follows_the_kind_its_driver_gives_it() {
    let wiki_fixture = signed_in_wiki();
    *wiki_fixture.probe.root.lock() = Some(entry("top", "Home", EntryKind::Both));
    let source = source(&wiki_fixture);

    // A folder until the driver has said, so that opening it starts the
    // driver.
    assert_eq!(source.kind(&wiki("")), Some(ItemKind::Container));
    wiki_fixture.registry.root("wiki").unwrap();

    assert_eq!(source.kind(&wiki("")), Some(ItemKind::Both));
    assert_eq!(source.name(&wiki("")), Some("Home".into()));
    // Read as the page the top is, by its own key.
    let text = source.read(&wiki("")).await.unwrap();
    assert_eq!(text.text, "# top\n");
    // Listed by its own key too, and its entries are under the top's row.
    let listing = listed(&source, &wiki("")).await;
    assert_eq!(names(&listing).len(), 2);
    assert_eq!(source.parent(&wiki("faq")), Some(wiki("")));
}

#[tokio::test]
async fn a_document_is_read_as_markdown_and_its_revision_moves_with_a_refresh() {
    let wiki_fixture = signed_in_wiki();
    let source = source(&wiki_fixture);

    assert_eq!(source.revision(&wiki("faq")), None);
    let text = source.read(&wiki("faq")).await.unwrap();
    let before = source.revision(&wiki("faq")).unwrap();

    source.refresh(&wiki("faq"));
    assert_eq!(source.revision(&wiki("faq")), None);
    source.read(&wiki("faq")).await.unwrap();

    assert_eq!(
        text,
        Text {
            text: "# faq\n".into(),
            markdown: true
        }
    );
    assert_eq!(before.len, Some(6));
    assert_ne!(source.revision(&wiki("faq")), Some(before));
    assert_eq!(wiki_fixture.probe.reads.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_document_the_source_cannot_give_says_why() {
    let wiki_fixture = signed_in_wiki();
    wiki_fixture.probe.signed_in.store(false, Ordering::SeqCst);
    let source = source(&wiki_fixture);

    let error = source.read(&wiki("faq")).await.unwrap_err();

    assert_eq!(
        error,
        Unreadable::Source(SourceError {
            message: "run `wiki login` first".into(),
            sign_in_required: true,
        })
    );
}

/// The links a preview of `document`, written as `markdown`, carries.
fn previewed_links(source: &MountSource, document: &Location, markdown: &str) -> Vec<String> {
    let base = source.render_base(document);
    let html = arto_markdown::Renderer::new(base.files)
        .render_preview(markdown, &base.path, &crate::markdown::render_options())
        .unwrap()
        .html;
    html.split("data-md-link=\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .map(str::to_string)
        .collect()
}

#[tokio::test]
async fn a_link_in_a_preview_shown_over_another_document_resolves_as_in_its_own() {
    let wiki_fixture = signed_in_wiki();
    let source = source(&wiki_fixture);
    let links = previewed_links(&source, &wiki("guide"), "[s](sibling.md) [t](#intro)\n");
    let (sibling, top) = (&links[0], links[1].split_once('#').unwrap().0);

    assert_eq!(
        source.resolve(&wiki("faq"), sibling).await,
        Ok(Some(wiki("guide-sibling")))
    );
    assert_eq!(
        source.resolve(&wiki("faq"), top).await,
        Ok(Some(wiki("guide")))
    );
    assert_eq!(
        source.resolve(&wiki("faq"), "sibling.md").await,
        Ok(Some(wiki("faq-sibling")))
    );
}

#[tokio::test]
async fn a_link_is_resolved_by_the_driver_and_its_refusal_reaches_the_reader() {
    let wiki_fixture = signed_in_wiki();
    let source = source(&wiki_fixture);

    assert_eq!(
        source.resolve(&wiki("guide"), "setup.md").await,
        Ok(Some(wiki("setup")))
    );
    assert_eq!(source.resolve(&wiki("guide"), "elsewhere").await, Ok(None));
    assert_eq!(
        source.resolve(&wiki("guide"), "").await,
        Ok(Some(wiki("guide")))
    );
    let refused = source
        .resolve(&wiki("guide"), "locked.md")
        .await
        .unwrap_err();
    assert!(refused.sign_in_required);
    assert_eq!(refused.message, "run `wiki login` first");
}

#[tokio::test]
async fn a_file_a_document_names_is_fetched_only_from_a_driver_that_can() {
    let wiki_fixture = signed_in_wiki();
    let source = source(&wiki_fixture);
    wiki_fixture.registry.root("wiki").unwrap();
    let rendered_at = &render_dir(&wiki("faq"), "").join("images/chart.png");

    assert_eq!(source.fetch(&wiki("faq"), rendered_at, 10).await, None);
    assert_eq!(wiki_fixture.probe.fetches.load(Ordering::SeqCst), 0);

    wiki_fixture.probe.capabilities.lock().fetch = true;
    source.refresh(&wiki(""));
    wiki_fixture.registry.configure(&[]);
    wiki_fixture.registry.configure(&[mount("wiki")]);
    wiki_fixture.registry.root("wiki").unwrap();

    assert_eq!(
        source.fetch(&wiki("faq"), rendered_at, 10).await,
        Some(Fetched {
            media_type: Some("image/png".into()),
            bytes: vec![1, 2, 3],
        })
    );
    assert_eq!(source.fetch(&wiki("faq"), rendered_at, 2).await, None);
}

#[tokio::test]
async fn an_image_a_mounted_document_names_is_deferred_and_fetched_from_its_driver() {
    let wiki_fixture = signed_in_wiki();
    wiki_fixture.probe.capabilities.lock().fetch = true;
    let source = source(&wiki_fixture);
    wiki_fixture.registry.root("wiki").unwrap();
    let base = source.render_base(&wiki("faq"));

    let rendered = arto_markdown::Renderer::new(base.files)
        .render_to_html_with_toc(
            "![chart](images/chart.png)\n",
            &base.path,
            &crate::markdown::render_options(),
        )
        .unwrap();

    assert_eq!(rendered.images.len(), 1);
    let fetched = source
        .fetch(
            &wiki("faq"),
            &rendered.images[0].path,
            arto_markdown::MAX_IMAGE_BYTES,
        )
        .await
        .expect("the driver gave the image");
    assert_eq!(fetched.bytes, [1, 2, 3]);
    assert_eq!(wiki_fixture.probe.fetches.load(Ordering::SeqCst), 1);
}

/// The images a render of `document`, naming `markdown`, defers.
fn deferred(
    source: &MountSource,
    document: &Location,
    markdown: &str,
) -> Vec<arto_markdown::DeferredImage> {
    let base = source.render_base(document);
    arto_markdown::Renderer::new(base.files)
        .render_to_html_with_toc(markdown, &base.path, &crate::markdown::render_options())
        .unwrap()
        .images
}

#[tokio::test]
async fn one_image_name_in_two_documents_is_two_images_each_fetched_from_its_own() {
    let wiki_fixture = signed_in_wiki();
    wiki_fixture.probe.capabilities.lock().fetch = true;
    let source = source(&wiki_fixture);
    wiki_fixture.registry.root("wiki").unwrap();

    let in_faq = deferred(&source, &wiki("faq"), "![chart](images/chart.png)\n");
    let in_setup = deferred(&source, &wiki("setup"), "![chart](images/chart.png)\n");

    assert_ne!(in_faq[0].id, in_setup[0].id);
    let fetch = |document: Location, image: &arto_markdown::DeferredImage| {
        let path = image.path.clone();
        let source = &source;
        async move { source.fetch(&document, &path, 100).await.unwrap().bytes }
    };
    assert_eq!(fetch(wiki("faq"), &in_faq[0]).await, [1, 2, 3]);
    assert_eq!(fetch(wiki("setup"), &in_setup[0]).await, [4, 5, 6]);
}

#[tokio::test]
async fn an_image_is_a_new_one_once_the_document_naming_it_changed() {
    let wiki_fixture = signed_in_wiki();
    let source = source(&wiki_fixture);
    source.read(&wiki("faq")).await.unwrap();
    let before = deferred(&source, &wiki("faq"), "![chart](images/chart.png)\n");

    source.refresh(&wiki("faq"));
    source.read(&wiki("faq")).await.unwrap();
    let after = deferred(&source, &wiki("faq"), "![chart](images/chart.png)\n");

    assert_ne!(before[0].id, after[0].id);
}

#[test]
fn a_render_finds_the_documents_and_images_a_mounted_document_names() {
    let base = source(&signed_in_wiki()).render_base(&wiki("faq"));

    assert!(base.files.stat(Path::new("./Setup.md")).is_some());
    assert!(base.files.stat(Path::new("./images/chart.PNG")).is_some());
    assert!(base.files.stat(Path::new("./notes.txt")).is_none());
    assert_eq!(base.files.read(Path::new("./Setup.md"), 100), None);
}

#[tokio::test]
async fn a_search_is_asked_only_of_a_driver_that_can_and_arrives_later() {
    let wiki_fixture = signed_in_wiki();
    let source = source(&wiki_fixture);
    wiki_fixture.registry.root("wiki").unwrap();

    assert!(source.search(&wiki(""), "set", false, 10).is_empty());
    assert!(!source.capabilities(&wiki("")).search);
    assert_eq!(wiki_fixture.probe.searches.load(Ordering::SeqCst), 0);

    wiki_fixture.probe.capabilities.lock().search = true;
    wiki_fixture.registry.configure(&[]);
    wiki_fixture.registry.configure(&[mount("wiki")]);
    wiki_fixture.registry.root("wiki").unwrap();
    let mut searched = source.search_changes();

    assert!(source.search(&wiki(""), "set", false, 10).is_empty());
    tokio::time::timeout(Duration::from_secs(5), searched.recv())
        .await
        .expect("the search was announced")
        .unwrap();

    assert_eq!(source.search(&wiki(""), "set", false, 10), [wiki("setup")]);
}

/// The search's results for `query`, once they have arrived.
async fn found(source: &MountSource, query: &str) -> Vec<Location> {
    let mut searched = source.search_changes();
    loop {
        let found = source.search(&wiki(""), query, false, 10);
        if !found.is_empty() {
            return found;
        }
        tokio::time::timeout(Duration::from_secs(5), searched.recv())
            .await
            .expect("the search was announced")
            .ok();
    }
}

#[tokio::test]
async fn what_a_search_found_is_asked_again_once_the_source_changes() {
    let wiki_fixture = signed_in_wiki();
    wiki_fixture.probe.capabilities.lock().search = true;
    let source = source(&wiki_fixture);
    source.forward_changes();
    wiki_fixture.registry.root("wiki").unwrap();
    assert_eq!(found(&source, "faq").await, [wiki("faq")]);
    let mut changes = announced(wiki("faq"));

    let notifier = wiki_fixture.probe.notifier.lock().clone().unwrap();
    notifier.changed(vec!["faq".into()]).unwrap();
    tokio::time::timeout(Duration::from_secs(5), changes.recv())
        .await
        .expect("the change was passed on");

    assert!(source.search(&wiki(""), "faq", false, 10).is_empty());
    assert_eq!(found(&source, "faq").await, [wiki("faq")]);
    assert_eq!(wiki_fixture.probe.searches.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn changes_go_on_reaching_the_reader_after_more_than_a_burst_of_them() {
    let wiki_fixture = signed_in_wiki();
    let source = source(&wiki_fixture);
    source.forward_changes();
    wiki_fixture.registry.root("wiki").unwrap();
    let notifier = wiki_fixture.probe.notifier.lock().clone().unwrap();
    for n in 0..200 {
        notifier.changed(vec![format!("page-{n}")]).unwrap();
    }
    let mut changes = announced(wiki("after"));

    notifier.changed(vec!["after".into()]).unwrap();

    tokio::time::timeout(Duration::from_secs(5), changes.recv())
        .await
        .expect("a change after the burst was passed on");
}

#[test]
fn a_mounted_source_keeps_nothing_on_this_disk_and_writes_nothing_back() {
    let source = source(&signed_in_wiki());

    let capabilities = source.capabilities(&wiki("faq"));

    assert!(!capabilities.write_tasks);
    assert!(!capabilities.backlinks);
    assert!(!capabilities.persist_text);
    assert_eq!(source.local_path(&wiki("faq")), None);
}

#[test]
fn every_configured_mount_puts_its_top_in_the_panel() {
    let dir = TempDir::new().unwrap();
    let roots = extra_roots_of(&[mount("wiki"), mount("kb")], &Store::new(dir.path()));

    assert_eq!(
        roots,
        [
            ExtraRoot {
                id: crate::mounts::intern("wiki"),
                label: "WIKI".into(),
                location: wiki(""),
            },
            ExtraRoot {
                id: crate::mounts::intern("kb"),
                label: "KB".into(),
                location: Location::Remote(RemoteLocation::new("kb", "")),
            },
        ]
    );
}

#[test]
fn a_source_whose_extension_is_not_installed_puts_nothing_in_the_panel() {
    let dir = TempDir::new().unwrap();
    let store = Store::new(dir.path());
    crate::extensions::fake::install(&store, "kb", false, b"program");
    let on = |extension: &str| crate::config::Mount {
        driver: Some(extension.into()),
        command: Vec::new(),
        ..mount(extension)
    };

    let roots = extra_roots_of(&[mount("wiki"), on("kb"), on("team")], &store);

    assert_eq!(
        roots.iter().map(|root| root.id).collect::<Vec<_>>(),
        ["wiki", "kb"]
    );
}
