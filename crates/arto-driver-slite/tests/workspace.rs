//! The driver serving a Slite workspace kept in memory, asked through
//! Arto's own client over in-memory pipes.

use arto_driver::{Client, EntryKind};
use arto_driver_slite::{Api, ApiError, SliteDriver};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::sync::{mpsc, Arc, Mutex};

struct PipeReader {
    chunks: mpsc::Receiver<Vec<u8>>,
    buffer: Vec<u8>,
}

impl Read for PipeReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.buffer.is_empty() {
            match self.chunks.recv() {
                Ok(chunk) => self.buffer = chunk,
                Err(_) => return Ok(0),
            }
        }
        let n = out.len().min(self.buffer.len());
        out[..n].copy_from_slice(&self.buffer[..n]);
        self.buffer.drain(..n);
        Ok(n)
    }
}

struct PipeWriter(mpsc::Sender<Vec<u8>>);

impl Write for PipeWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .send(bytes.to_vec())
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn pipe() -> (BufReader<PipeReader>, PipeWriter) {
    let (sender, chunks) = mpsc::channel();
    (
        BufReader::new(PipeReader {
            chunks,
            buffer: Vec::new(),
        }),
        PipeWriter(sender),
    )
}

/// Slite's answers by path; a path with no answer is not found. Every path
/// asked is remembered.
#[derive(Default)]
struct Answers {
    by_path: HashMap<String, Result<Value, ApiError>>,
    asked: Mutex<Vec<String>>,
}

impl Api for Answers {
    fn get(&self, path: &str) -> Result<Value, ApiError> {
        self.asked.lock().unwrap().push(path.to_string());
        self.by_path
            .get(path)
            .cloned()
            .unwrap_or(Err(ApiError::NotFound))
    }
}

fn workspace() -> Answers {
    let mut by_path = HashMap::new();
    let mut answer = |path: &str, value: Value| {
        by_path.insert(path.to_string(), Ok(value));
    };
    answer("/me", json!({"organizationName": "Acme"}));
    answer(
        "/search-notes?query=&hitsPerPage=100&depth=1&page=0",
        json!({
            "hits": [
                {"id": "n1", "title": "Onboarding", "type": "rich_text",
                 "parentNotes": [{"id": "c1", "title": "Engineering"}]},
                {"id": "n2", "title": "Roadmap", "type": "collection",
                 "parentNotes": [{"id": "c1", "title": "Engineering"}]},
                {"id": "n3", "title": "Handbook", "type": "rich_text",
                 "parentNotes": [{"id": "c2", "title": "People"}]},
            ],
            "nbPages": 1,
            "page": 0
        }),
    );
    answer(
        "/notes/n2/children?orderBy=listPosition&orderDirection=desc",
        json!({
            "notes": [{"id": "r1", "title": "Q1", "url": "https://acme.slite.com/app/docs/r1",
                       "columns": ["Status"], "attributes": ["Done"]}],
            "total": 2, "hasNextPage": true, "nextCursor": "next"
        }),
    );
    answer(
        "/notes/n2/children?orderBy=listPosition&orderDirection=desc&cursor=next",
        json!({
            "notes": [{"id": "r2", "title": "Q2"}],
            "total": 2, "hasNextPage": false
        }),
    );
    answer(
        "/notes/n1?format=md",
        json!({
            "id": "n1", "title": "Onboarding", "url": "https://acme.slite.com/app/docs/n1",
            "reviewState": "Verified",
            "content": "Read [the roadmap](https://acme.slite.com/app/docs/n2).\n"
        }),
    );
    answer(
        "/notes/n1/children?orderBy=listPosition&orderDirection=desc",
        json!({"notes":[]}),
    );
    Answers {
        by_path,
        ..Answers::default()
    }
}

fn connect(api: Arc<dyn Api>) -> Client {
    let (driver_input, arto_output) = pipe();
    let (arto_input, driver_output) = pipe();
    std::thread::spawn(move || {
        arto_driver::serve(SliteDriver::with_api(api), driver_input, driver_output)
    });
    Client::connect(arto_input, arto_output, |_| {})
}

fn quiet() -> Value {
    json!({"pollSeconds": 0})
}

#[test]
fn a_source_without_extra_settings_connects_with_slite_defaults() {
    for settings in [Value::Null, json!({})] {
        let client = connect(Arc::new(workspace()));
        let root = client.initialize(settings).unwrap().root;
        assert_eq!(root.title, "Acme");
        assert_eq!(client.children(&root.key).unwrap().len(), 2);
        client.exit();
    }
}

#[test]
fn malformed_settings_are_not_silently_replaced_with_defaults() {
    for settings in [json!("invalid"), json!({"pollSeconds": "never"})] {
        let client = connect(Arc::new(workspace()));
        assert!(client.initialize(settings).is_err());
        client.exit();
    }
}

#[test]
fn the_workspace_is_its_channels_and_their_notes() {
    let client = connect(Arc::new(workspace()));

    let root = client.initialize(quiet()).unwrap().root;
    assert_eq!(root.title, "Acme");

    let channels = client.children(&root.key).unwrap();
    assert_eq!(
        channels
            .iter()
            .map(|channel| (channel.title.as_str(), channel.kind))
            .collect::<Vec<_>>(),
        [
            ("Engineering", EntryKind::Container),
            ("People", EntryKind::Container)
        ]
    );

    // Slite does not list a channel's notes the way it lists a note's, so
    // they come from the search that found the channel.
    let notes = client.children(&channels[0].key).unwrap();
    assert_eq!(
        notes
            .iter()
            .map(|note| note.key.as_str())
            .collect::<Vec<_>>(),
        ["n1", "n2"]
    );
}

#[test]
fn a_note_s_notes_are_read_page_after_page() {
    let client = connect(Arc::new(workspace()));
    client.initialize(quiet()).unwrap();

    let rows = client.children("n2").unwrap();

    assert_eq!(
        rows.iter()
            .map(|row| row.title.as_str())
            .collect::<Vec<_>>(),
        ["Q1", "Q2"]
    );
    assert_eq!(
        rows[0].url.as_deref(),
        Some("https://acme.slite.com/app/docs/r1")
    );
}

#[test]
fn a_note_is_read_as_markdown_whose_links_stay_inside_the_workspace() {
    let client = connect(Arc::new(workspace()));
    client.initialize(quiet()).unwrap();

    let note = client.read("n1").unwrap();

    assert_eq!(note.title, "Onboarding");
    assert!(note.text.contains("\"Review state\": \"Verified\""));
    assert!(note.text.contains("[the roadmap](n2.md)"));
    assert_eq!(client.resolve("n1", "n2.md").unwrap(), Some("n2".into()));
}

#[test]
fn document_metadata_identifies_the_review_owner_without_claiming_authorship() {
    let mut answers = workspace();
    let note = answers
        .by_path
        .get_mut("/notes/n1?format=md")
        .unwrap()
        .as_mut()
        .unwrap();
    note["createdAt"] = json!("2025-01-01T00:00:00Z");
    note["lastEditedAt"] = json!("2025-02-01T00:00:00Z");
    note["updatedAt"] = json!("2025-02-02T00:00:00Z");
    note["owner"] = json!({"userId":"person"});
    answers.by_path.insert(
        "/users/person".into(),
        Ok(json!({"id":"person", "displayName":"Alice"})),
    );
    let answers = Arc::new(answers);
    let client = connect(answers.clone());
    client.initialize(quiet()).unwrap();
    let text = client.read("n1").unwrap().text;
    assert!(
        text.contains("\"Created\": \"2025-01-01T00:00:00Z\""),
        "{text}"
    );
    assert!(
        text.contains("\"Last edited\": \"2025-02-01T00:00:00Z\""),
        "{text}"
    );
    assert!(
        text.contains("\"Updated\": \"2025-02-02T00:00:00Z\""),
        "{text}"
    );
    assert!(text.contains("\"Review owner\": \"Alice\""), "{text}");
    assert!(text.contains("\"Review owner ID\": \"person\""), "{text}");
    assert!(!text.contains("Created by"));
    assert!(!text.contains("Last edited by"));
    client.read("n1").unwrap();
    assert_eq!(
        answers
            .asked
            .lock()
            .unwrap()
            .iter()
            .filter(|path| path.as_str() == "/users/person")
            .count(),
        1
    );
}

#[test]
fn a_review_group_is_named_as_a_group_in_the_frontmatter() {
    let mut answers = workspace();
    answers
        .by_path
        .get_mut("/notes/n1?format=md")
        .unwrap()
        .as_mut()
        .unwrap()["owner"] = json!({"groupId":"platform"});
    answers.by_path.insert(
        "/groups/platform".into(),
        Ok(json!({"id":"platform", "name":"Platform team"})),
    );
    let client = connect(Arc::new(answers));
    client.initialize(quiet()).unwrap();
    let text = client.read("n1").unwrap().text;
    assert!(
        text.contains("\"Review owner group\": \"Platform team\""),
        "{text}"
    );
    assert!(
        text.contains("\"Review owner group ID\": \"platform\""),
        "{text}"
    );
}

#[test]
fn an_unavailable_owner_profile_does_not_hide_the_document() {
    let mut answers = workspace();
    answers
        .by_path
        .get_mut("/notes/n1?format=md")
        .unwrap()
        .as_mut()
        .unwrap()["owner"] = json!({"userId":"gone"});
    let client = connect(Arc::new(answers));
    client.initialize(quiet()).unwrap();
    let text = client.read("n1").unwrap().text;
    assert!(text.contains("\"Review owner\": \"gone\""), "{text}");
    assert!(text.contains("[the roadmap](n2.md)"));
}

#[test]
fn a_collection_without_markdown_reads_as_a_table_of_its_records() {
    let mut answers = workspace();
    answers.by_path.insert(
        "/notes/n2?format=md".into(),
        Ok(json!({
            "id": "n2", "title": "Roadmap", "content": ""
        })),
    );
    let client = connect(Arc::new(answers));
    client.initialize(quiet()).unwrap();

    let text = client.read("n2").unwrap().text;

    assert!(text.contains("| Document | Status |"), "{text}");
    assert!(text.contains("[Q1](r1.md) | Done"), "{text}");
    assert!(text.contains("[Q2](r2.md)"), "{text}");
    assert_eq!(client.resolve("n2", "r1.md").unwrap(), Some("r1".into()));
}

#[test]
fn a_page_keeps_its_prose_and_exposes_subdocuments_as_compact_links() {
    let mut answers = workspace();
    answers.by_path.insert(
        "/notes/n1/children?orderBy=listPosition&orderDirection=desc".into(),
        Ok(json!({
            "notes": [{"id":"child", "title":"Setup & usage"}], "hasNextPage":false
        })),
    );
    let client = connect(Arc::new(answers));
    client.initialize(quiet()).unwrap();

    let text = client.read("n1").unwrap().text;

    assert!(text.contains("[the roadmap](n2.md)"));
    assert!(text.contains("class=\"slite-child-link\""), "{text}");
    assert!(text.contains("href=\"child.md\""), "{text}");
    assert!(text.contains("Setup &amp; usage"), "{text}");
    assert_eq!(
        client.resolve("n1", "child.md").unwrap(),
        Some("child".into())
    );
}

#[test]
fn a_page_without_body_text_still_shows_its_subdocuments() {
    let mut answers = workspace();
    answers.by_path.insert(
        "/notes/n1?format=md".into(),
        Ok(json!({
            "id":"n1", "title":"Guides", "content":""
        })),
    );
    answers.by_path.insert(
        "/notes/n1/children?orderBy=listPosition&orderDirection=desc".into(),
        Ok(json!({
            "notes":[{"id":"guide", "title":"Getting started"}]
        })),
    );
    let client = connect(Arc::new(answers));
    client.initialize(quiet()).unwrap();
    let text = client.read("n1").unwrap().text;
    assert!(
        text.contains("href=\"guide.md\">Getting started</a>"),
        "{text}"
    );
}

#[test]
fn a_collection_with_only_a_title_column_still_uses_a_table() {
    let mut answers = workspace();
    answers.by_path.insert(
        "/notes/n1/children?orderBy=listPosition&orderDirection=desc".into(),
        Ok(json!({
            "notes": [{"id":"child", "title":"Setup", "columns":[], "attributes":[]}]
        })),
    );
    let client = connect(Arc::new(answers));
    client.initialize(quiet()).unwrap();
    let text = client.read("n1").unwrap().text;
    assert!(
        text.contains("| Document |\n| --- |\n| [Setup](child.md) |"),
        "{text}"
    );
}

#[test]
fn collection_cells_keep_empty_values_and_cannot_inject_markdown_or_html() {
    let mut answers = workspace();
    answers.by_path.insert(
        "/notes/n1/children?orderBy=listPosition&orderDirection=desc".into(),
        Ok(json!({
            "notes": [{"id":"child", "title":"A] [B", "columns":["Status", "Description"],
                "attributes":[null, "<script>x</script>|\n[link](evil)"]}]
        })),
    );
    let client = connect(Arc::new(answers));
    client.initialize(quiet()).unwrap();
    let text = client.read("n1").unwrap().text;
    assert!(text.contains("[A&#93; &#91;B](child.md) |  |"), "{text}");
    assert!(
        text.contains("&lt;script&gt;x&lt;/script&gt;&#124;<br>&#91;link&#93;(evil)"),
        "{text}"
    );
}

#[test]
fn a_refused_key_asks_the_reader_to_sign_in() {
    let mut answers = workspace();
    answers
        .by_path
        .insert("/me".into(), Err(ApiError::Unauthorized));
    let client = connect(Arc::new(answers));

    let error = client.initialize(quiet()).unwrap_err();

    assert!(error.is_sign_in_required(), "{error:?}");
}

#[test]
fn a_note_that_is_gone_is_not_found() {
    let client = connect(Arc::new(workspace()));
    client.initialize(quiet()).unwrap();

    assert!(client.read("gone").unwrap_err().is_not_found());
}

#[test]
fn a_channel_is_not_read_as_a_note() {
    let answers = Arc::new(workspace());
    let client = connect(answers.clone());
    client.initialize(quiet()).unwrap();

    assert!(client.read("channel:c1").unwrap_err().is_not_found());
    assert!(!answers
        .asked
        .lock()
        .unwrap()
        .iter()
        .any(|path| path.starts_with("/notes/channel")));
}

#[test]
fn a_list_longer_than_the_driver_reads_is_an_error_not_a_shorter_list() {
    let mut answers = workspace();
    // A cursor that never ends.
    answers.by_path.insert(
        "/notes/loop/children?orderBy=listPosition&orderDirection=desc".into(),
        Ok(json!({"notes": [], "hasNextPage": true, "nextCursor": "again"})),
    );
    answers.by_path.insert(
        "/notes/loop/children?orderBy=listPosition&orderDirection=desc&cursor=again".into(),
        Ok(json!({"notes": [{"id": "x", "title": "X"}], "hasNextPage": true, "nextCursor": "again"})),
    );
    let client = connect(Arc::new(answers));
    client.initialize(quiet()).unwrap();

    assert!(client.children("loop").is_err());
}

#[test]
fn a_channel_asked_for_with_a_refused_key_asks_the_reader_to_sign_in() {
    let mut answers = workspace();
    answers.by_path.insert(
        "/notes/c1/children?orderBy=listPosition&orderDirection=desc".into(),
        Err(ApiError::Unauthorized),
    );
    let client = connect(Arc::new(answers));
    client.initialize(quiet()).unwrap();

    let error = client.children("channel:c1").unwrap_err();

    assert!(error.is_sign_in_required(), "{error:?}");
}

#[test]
fn the_workspace_can_be_searched_and_says_so() {
    let mut answers = workspace();
    answers.by_path.insert(
        "/search-notes?query=road%20map&hitsPerPage=20".into(),
        Ok(json!({"hits": [{"id": "n2", "title": "Roadmap",
                            "parentNotes": [{"id": "c1", "title": "Engineering"}]}],
                  "nbPages": 1, "page": 0})),
    );
    let client = connect(Arc::new(answers));

    let capabilities = client.initialize(quiet()).unwrap().capabilities;
    let found = client.search("road map", 20).unwrap();

    assert!(capabilities.search);
    assert!(!capabilities.fetch);
    assert_eq!(
        found
            .iter()
            .map(|entry| (entry.key.as_str(), entry.title.as_str()))
            .collect::<Vec<_>>(),
        [("n2", "Roadmap")]
    );
}
