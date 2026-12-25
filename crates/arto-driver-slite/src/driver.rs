use crate::api::{get, Api, ApiError, HttpApi, DEFAULT_BASE_URL};
use crate::markdown;
use crate::model::{Group, Hit, Me, Note, NotePage, Owner, SearchPage, User};
use arto_driver::{
    Capabilities, Driver, DriverError, Entry, EntryKind, InitializeResult, Notifier, ReadResult,
};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// The source's top: its channels are under it.
const ROOT: &str = "";
/// A channel's key is its id behind this, so it is never taken for a note.
const CHANNEL: &str = "channel:";

/// Pages of search results read at most, a hundred results to a page. A
/// bound only so that a search that never ends cannot keep the driver busy;
/// reaching it is reported rather than taken for the end.
const MAX_SEARCH_PAGES: u32 = 100;
/// Pages of children read under one note at most, fifty to a page.
const MAX_CHILD_PAGES: usize = 200;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Settings {
    /// A command that prints the API key, such as one reading it from the
    /// system's credential store. `SLITE_API_KEY` is read when there is none.
    api_key_command: Vec<String>,
    /// How often to ask Slite what changed; `0` never does.
    poll_seconds: Option<u64>,
    api_url: Option<String>,
}

const DEFAULT_POLL: Duration = Duration::from_secs(60);
/// How far back each round looks past the last: Slite says its search can
/// take up to five minutes to see an edit.
const SEARCH_LAG: chrono::TimeDelta = chrono::TimeDelta::minutes(5);

/// The notes directly under each channel, as search found them, by channel.
type Channels = BTreeMap<String, (String, Vec<Hit>)>;

/// What the driver has learned about the workspace's shape, shared with the
/// thread that asks what changed.
#[derive(Default)]
struct Known {
    owner_names: HashMap<String, String>,
    channels: Option<Channels>,
    /// The list each note was last seen in, by note: when a note moves, the
    /// list it left is out of date too, and Slite only says where it is now.
    parents: HashMap<String, String>,
    /// When each note last changed, as last told to Arto: a note found again
    /// without having changed since is not told again.
    told: HashMap<String, (Option<String>, Option<String>)>,
}

type Shared = Arc<Mutex<Known>>;

fn lock(known: &Shared) -> MutexGuard<'_, Known> {
    known
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub struct SliteDriver {
    key: Option<String>,
    /// What to ask instead of Slite itself, whatever `initialize` is given.
    given: Option<Arc<dyn Api>>,
    /// What is asked, once Slite has accepted it.
    api: Option<Arc<dyn Api>>,
    known: Shared,
    /// The workspace's host, `acme.slite.com`, once Slite has said it.
    workspace: Option<String>,
}

impl SliteDriver {
    /// A driver that signs in with what `initialize` is given.
    pub fn new() -> Self {
        Self {
            key: None,
            given: None,
            api: None,
            known: Shared::default(),
            workspace: None,
        }
    }

    /// A driver that asks `api`, whatever `initialize` is given.
    pub fn with_api(api: Arc<dyn Api>) -> Self {
        Self {
            key: None,
            given: Some(api),
            api: None,
            known: Shared::default(),
            workspace: None,
        }
    }

    /// Use a key supplied by the host's credential store, without putting
    /// it in the settings or the environment.
    pub fn with_api_key(key: String) -> Self {
        Self {
            key: Some(key),
            ..Self::new()
        }
    }

    fn api(&self) -> Result<&dyn Api, DriverError> {
        self.api
            .as_deref()
            .ok_or_else(|| DriverError::failed("the driver is not initialized"))
    }

    fn owner_name(&self, owner: Option<&Owner>) -> Option<String> {
        let owner = owner?;
        let (kind, id) = if let Some(id) = owner.user_id.as_deref() {
            ("users", id)
        } else {
            ("groups", owner.group_id.as_deref()?)
        };
        let key = format!("{kind}/{id}");
        if let Some(name) = lock(&self.known).owner_names.get(&key).cloned() {
            return Some(name);
        }
        let path = format!("/{kind}/{}", encode(id));
        let api = self.api().ok()?;
        // A removed profile or a denied lookup must not hide a readable
        // document. Frontmatter falls back to the owner's stable ID.
        let name = if kind == "users" {
            get::<User>(api, &path).ok()?.display_name
        } else {
            get::<Group>(api, &path).ok()?.name
        };
        if name.trim().is_empty() {
            return None;
        }
        lock(&self.known).owner_names.insert(key, name.clone());
        Some(name)
    }

    fn channels(&self) -> Result<Channels, DriverError> {
        if let Some(channels) = &lock(&self.known).channels {
            return Ok(channels.clone());
        }
        let channels = find_channels(self.api()?).map_err(refusal)?;
        lock(&self.known).channels = Some(channels.clone());
        Ok(channels)
    }

    fn notes_under(&self, id: &str) -> Result<Vec<Note>, ApiError> {
        let api = self
            .api()
            .map_err(|error| ApiError::Malformed(error.message))?;
        let mut notes = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_CHILD_PAGES {
            let mut path = format!(
                "/notes/{}/children?orderBy=listPosition&orderDirection=desc",
                encode(id)
            );
            if let Some(cursor) = &cursor {
                path.push_str(&format!("&cursor={}", encode(cursor)));
            }
            let page: NotePage = get(api, &path)?;
            notes.extend(page.notes);
            match page.next_cursor {
                Some(next) if page.has_next_page => cursor = Some(next),
                _ => return Ok(notes),
            }
        }
        Err(ApiError::TooMany)
    }

    /// `entries`, remembered as the list `key` holds.
    fn listed(&self, key: &str, entries: Vec<Entry>) -> Vec<Entry> {
        let mut known = lock(&self.known);
        for entry in &entries {
            known.parents.insert(entry.key.clone(), key.to_string());
        }
        entries
    }
}

impl Default for SliteDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl Driver for SliteDriver {
    fn initialize(
        &mut self,
        settings: Value,
        notifier: Notifier,
    ) -> Result<InitializeResult, DriverError> {
        let settings = serde_json::from_value::<Option<Settings>>(settings)
            .map_err(|error| DriverError::failed(format!("the mount's settings: {error}")))?
            .unwrap_or_default();
        // Kept only once Slite accepts it, so an initialize tried again after
        // a refusal reads the key afresh.
        let api: Arc<dyn Api> = match &self.given {
            Some(given) => given.clone(),
            None => {
                let base = settings
                    .api_url
                    .clone()
                    .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
                let key = if settings.api_key_command.is_empty() {
                    match &self.key {
                        Some(key) => key.clone(),
                        None => api_key(&settings)?,
                    }
                } else {
                    api_key(&settings)?
                };
                Arc::new(HttpApi::new(base, key))
            }
        };
        let me: Me = get(api.as_ref(), "/me").map_err(refusal)?;
        self.api = Some(api.clone());
        self.workspace = me
            .organization_domain
            .as_ref()
            .map(|domain| format!("{domain}.slite.com"));
        let poll = match settings.poll_seconds {
            Some(0) => None,
            Some(seconds) => Some(Duration::from_secs(seconds)),
            None => Some(DEFAULT_POLL),
        };
        if let Some(every) = poll {
            watch(api, self.known.clone(), notifier, every);
        }
        Ok(InitializeResult {
            root: Entry {
                key: ROOT.into(),
                title: me.organization_name.unwrap_or_else(|| "Slite".into()),
                kind: EntryKind::Container,
                url: None,
            },
            // Images in a note are addressed by full URLs, which the reader's
            // page loads itself, so there is no file to fetch.
            capabilities: Capabilities {
                search: true,
                fetch: false,
            },
        })
    }

    fn children(&mut self, key: &str) -> Result<Vec<Entry>, DriverError> {
        if key == ROOT {
            let entries = self
                .channels()?
                .iter()
                .map(|(id, (title, _))| Entry {
                    key: format!("{CHANNEL}{id}"),
                    title: title.clone(),
                    kind: EntryKind::Container,
                    url: None,
                })
                .collect();
            return Ok(self.listed(key, entries));
        }
        if let Some(channel) = key.strip_prefix(CHANNEL) {
            // Whether a channel's id is taken where a note's is is not
            // something the API promises, so the notes search found under it
            // stand in when it is not.
            let entries = match self.notes_under(channel) {
                Ok(notes) => notes.iter().map(note_entry).collect(),
                Err(ApiError::NotFound | ApiError::Malformed(_)) => {
                    let channels = self.channels()?;
                    let (_, hits) = channels
                        .get(channel)
                        .ok_or_else(|| DriverError::not_found("Slite has no such channel"))?;
                    hits.iter()
                        .map(|hit| Entry {
                            key: hit.id.clone(),
                            title: hit.title.clone(),
                            kind: EntryKind::Both,
                            url: None,
                        })
                        .collect()
                }
                Err(other) => return Err(refusal(other)),
            };
            return Ok(self.listed(key, entries));
        }
        let notes = self.notes_under(key).map_err(refusal)?;
        Ok(self.listed(key, notes.iter().map(note_entry).collect()))
    }

    fn read(&mut self, key: &str) -> Result<ReadResult, DriverError> {
        if key == ROOT || key.starts_with(CHANNEL) {
            return Err(DriverError::not_found("a channel is not a note"));
        }
        let note: Note =
            get(self.api()?, &format!("/notes/{}?format=md", encode(key))).map_err(refusal)?;
        let children = self.notes_under(key).map_err(refusal)?;
        self.listed(key, children.iter().map(note_entry).collect());
        let owner_name = self.owner_name(note.owner.as_ref());
        Ok(ReadResult {
            title: note.title.clone(),
            text: markdown::document(
                self.workspace.as_deref(),
                &note,
                &children,
                owner_name.as_deref(),
            ),
            url: note.url.clone(),
        })
    }

    fn resolve(&mut self, _from: &str, target: &str) -> Result<Option<String>, DriverError> {
        Ok(markdown::resolve(self.workspace.as_deref(), target))
    }

    fn search(&mut self, query: &str, limit: u32) -> Result<Vec<Entry>, DriverError> {
        let per_page = limit.clamp(1, 100);
        let found: SearchPage = get(
            self.api()?,
            &format!(
                "/search-notes?query={}&hitsPerPage={per_page}",
                encode(query)
            ),
        )
        .map_err(refusal)?;
        Ok(found
            .hits
            .into_iter()
            .take(limit as usize)
            .map(|hit| Entry {
                key: hit.id,
                title: hit.title,
                kind: EntryKind::Both,
                url: None,
            })
            .collect())
    }
}

fn note_entry(note: &Note) -> Entry {
    Entry {
        key: note.id.clone(),
        title: note.title.clone(),
        // The API does not say whether a note has notes under it, and asking
        // for each one would spend the rate limit on what the reader may
        // never open; every note can be opened, and shows nothing if empty.
        kind: EntryKind::Both,
        url: note.url.clone(),
    }
}

fn encode(text: &str) -> String {
    utf8_percent_encode(text, NON_ALPHANUMERIC).to_string()
}

fn refusal(error: ApiError) -> DriverError {
    match error {
        ApiError::Unauthorized => DriverError::sign_in_required(error.to_string()),
        ApiError::NotFound => DriverError::not_found(error.to_string()),
        other => DriverError::failed(other.to_string()),
    }
}

fn api_key(settings: &Settings) -> Result<String, DriverError> {
    let key = if let Some((program, args)) = settings.api_key_command.split_first() {
        let output = std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|error| {
                DriverError::sign_in_required(format!(
                    "could not run apiKeyCommand ({program}): {error}"
                ))
            })?;
        if !output.status.success() {
            return Err(DriverError::sign_in_required(format!(
                "apiKeyCommand ({program}) failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    } else {
        std::env::var("SLITE_API_KEY").unwrap_or_default()
    };
    if key.is_empty() {
        return Err(DriverError::sign_in_required(
            "no Slite API key: make one under Settings > API in Slite, and give this mount \
             settings.apiKeyCommand, a command that prints it, or set SLITE_API_KEY",
        ));
    }
    Ok(key)
}

/// Every hit of the search `query` (the rest of a `/search-notes` query),
/// page after page.
fn search_all(api: &dyn Api, query: &str) -> Result<Vec<Hit>, ApiError> {
    let mut hits = Vec::new();
    for page in 0..MAX_SEARCH_PAGES {
        let found: SearchPage = get(
            api,
            &format!("/search-notes?query=&hitsPerPage=100&{query}&page={page}"),
        )?;
        hits.extend(found.hits);
        if page + 1 >= found.nb_pages {
            return Ok(hits);
        }
    }
    Err(ApiError::TooMany)
}

/// The channels of the workspace, with the notes directly under each.
fn find_channels(api: &dyn Api) -> Result<Channels, ApiError> {
    let mut channels = Channels::new();
    for hit in search_all(api, "depth=1")? {
        let [channel] = hit.parent_notes.as_slice() else {
            continue;
        };
        let channel = channel.clone();
        channels
            .entry(channel.id)
            .or_insert_with(|| (channel.title, Vec::new()))
            .1
            .push(hit);
    }
    Ok(channels)
}

/// Ask Slite every `every` what changed since it last answered, and tell
/// Arto: the notes, and the lists they are in and were in.
fn watch(api: Arc<dyn Api>, known: Shared, notifier: Notifier, every: Duration) {
    std::thread::spawn(move || {
        let mut since = chrono::Utc::now();
        loop {
            std::thread::sleep(every);
            let now = chrono::Utc::now();
            let keys = match changes_since(api.as_ref(), &known, since) {
                Ok(keys) => keys,
                // No keys says that anything may have changed, which covers
                // the changes too many to list.
                Err(ApiError::TooMany) => {
                    lock(&known).channels = None;
                    Some(Vec::new())
                }
                // Asked again from the same time next round, so a change is
                // late rather than lost.
                Err(error) => {
                    tracing::info!(%error, "Could not ask Slite what changed");
                    continue;
                }
            };
            since = now;
            if let Some(keys) = keys {
                if notifier.changed(keys).is_err() {
                    return;
                }
            }
        }
    });
}

/// What changed since `since`, as keys to tell Arto about, or `None` when
/// nothing did. Too many changes to list come back as `TooMany`.
fn changes_since(
    api: &dyn Api,
    known: &Shared,
    since: chrono::DateTime<chrono::Utc>,
) -> Result<Option<Vec<String>>, ApiError> {
    // Slite's search takes a while to see an edit, so each round looks back
    // past the last one; what was already told is told again only when it
    // changed again.
    let from = since - SEARCH_LAG;
    let stamp = encode(&from.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    let mut hits = search_all(
        api,
        &format!("includeArchived=true&lastEditedAfter={stamp}"),
    )?;
    hits.extend(search_all(
        api,
        &format!("includeArchived=true&lastUpdatedAfter={stamp}"),
    )?);
    let mut known = lock(known);
    let mut keys: Vec<String> = Vec::new();
    for hit in &hits {
        let version = (hit.last_edited_at.clone(), hit.updated_at.clone());
        if known.told.get(&hit.id) == Some(&version) {
            continue;
        }
        known.told.insert(hit.id.clone(), version);
        keys.extend(changed_keys(hit, &mut known));
    }
    if keys.is_empty() {
        return Ok(None);
    }
    keys.sort();
    keys.dedup();
    Ok(Some(keys))
}

/// What a change to `hit` makes out of date: the note, the list it is in,
/// the list it was last seen in, and — for a note directly under a channel,
/// which is how channels are found — the list of channels.
fn changed_keys(hit: &Hit, known: &mut Known) -> Vec<String> {
    let parent = match hit.parent_notes.as_slice() {
        [] => ROOT.to_string(),
        [channel] => format!("{CHANNEL}{}", channel.id),
        [.., parent] => parent.id.clone(),
    };
    let mut keys = vec![hit.id.clone(), parent.clone()];
    let before = known.parents.insert(hit.id.clone(), parent);
    let left_a_channel = before
        .as_deref()
        .is_some_and(|before| before.starts_with(CHANNEL));
    keys.extend(before);
    if hit.parent_notes.len() <= 1 || left_a_channel {
        known.channels = None;
        keys.push(ROOT.to_string());
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Parent;

    fn hit(id: &str, parents: &[&str]) -> Hit {
        Hit {
            id: id.into(),
            title: id.to_uppercase(),
            parent_notes: parents
                .iter()
                .map(|id| Parent {
                    id: (*id).into(),
                    title: id.to_uppercase(),
                })
                .collect(),
            ..Hit::default()
        }
    }

    #[test]
    fn a_change_makes_the_note_and_the_list_it_is_in_out_of_date() {
        let mut known = Known::default();

        assert_eq!(changed_keys(&hit("n", &["c", "p"]), &mut known), ["n", "p"]);
    }

    #[test]
    fn a_moved_note_makes_the_list_it_left_out_of_date_too() {
        let mut known = Known::default();
        known.parents.insert("n".into(), "a".into());

        assert_eq!(
            changed_keys(&hit("n", &["c", "b"]), &mut known),
            ["n", "b", "a"]
        );
        assert_eq!(known.parents["n"], "b");
    }

    #[test]
    fn a_note_moved_out_from_under_a_channel_makes_the_channels_out_of_date() {
        let mut known = Known {
            channels: Some(Channels::new()),
            ..Known::default()
        };
        known.parents.insert("n".into(), "channel:c".into());

        assert_eq!(
            changed_keys(&hit("n", &["c", "p"]), &mut known),
            ["n", "p", "channel:c", ""]
        );
        assert!(known.channels.is_none());
    }

    #[test]
    fn a_change_directly_under_a_channel_makes_the_channels_out_of_date() {
        let mut known = Known {
            channels: Some(Channels::new()),
            ..Known::default()
        };

        assert_eq!(
            changed_keys(&hit("n", &["c"]), &mut known),
            ["n", "channel:c", ""]
        );
        assert!(known.channels.is_none());
    }
}
