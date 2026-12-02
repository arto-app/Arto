//! Paths written the way a reader would say them, and the ways one path is
//! told apart from another.
//!
//! One file can arrive spelled several ways — in another case on macOS,
//! through a symlink, with a `..` in it — and what to do about that depends
//! on what the path is for:
//!
//! - **Shown or kept in a list**: [`true_spelling`]. The path as its own
//!   folders spell it, still the path the reader asked for.
//! - **Compared**: [`canonical_key`]. Every spelling of one directory folds
//!   to one key, which is no longer fit to show.
//! - **Filed under**: [`storage_key`]. The file a document's path leads to,
//!   so a record kept about it is found again however it is reached.

use arto_types::Location;
use std::path::{Path, PathBuf};

/// The folder a document sits in, shortened to its home-relative form.
///
/// A file name on its own does not say which of three `README.md`s it is, and
/// an absolute path says it in a form nobody reads: `~/notes` is a place,
/// `/Users/someone/notes` is a string.
pub fn parent_label(path: &Path) -> String {
    let Some(parent) = path.parent() else {
        return String::new();
    };
    let parent = parent.to_string_lossy().to_string();
    match dirs::home_dir() {
        Some(home) => match parent.strip_prefix(&home.to_string_lossy().to_string()) {
            Some(rest) => format!("~{rest}"),
            None => parent,
        },
        None => parent,
    }
}

/// The path as its own folders spell it.
///
/// macOS matches names without regard to case, so `/users/alisue/arto` opens
/// exactly the directory `/Users/alisue/Arto` does and is not the same string.
/// A path arrives spelled by whoever wrote it — a state file, a shell, a
/// Finder association — and the difference shows twice: the folder's name is
/// drawn as it was spelled rather than as it is called, and the rows below it
/// are read from directory entries that no longer match it.
///
/// Elsewhere the filesystem distinguishes the two, so there is nothing to
/// repair and this is the path itself. A component that cannot be read is
/// left as it came, along with everything after it.
#[cfg(target_os = "macos")]
pub fn true_spelling(path: &Path) -> std::path::PathBuf {
    use std::path::Component;

    let mut out = std::path::PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(name) => {
                let entry = std::fs::read_dir(&out).ok().and_then(|entries| {
                    entries
                        .flatten()
                        .map(|entry| entry.file_name())
                        .find(|entry| {
                            entry != name
                                && entry.to_string_lossy().to_lowercase()
                                    == name.to_string_lossy().to_lowercase()
                        })
                });
                match entry {
                    Some(entry) => out.push(entry),
                    None => out.push(name),
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(not(target_os = "macos"))]
pub fn true_spelling(path: &Path) -> std::path::PathBuf {
    path.to_path_buf()
}

/// The file `location` is, for what only a file has — a place in the
/// Finder, a path to copy, a folder around it. `None` for a document of a
/// mounted source.
pub fn local_path(location: &Location) -> Option<&Path> {
    match location {
        Location::Local(path) => Some(path),
        Location::Remote(_) => None,
    }
}

/// A document's location as its own source spells it: a file's
/// [`true_spelling`].
pub fn true_location(location: &Location) -> Location {
    match location {
        Location::Local(path) => Location::Local(true_spelling(path)),
        Location::Remote(_) => location.clone(),
    }
}

/// One spelling per directory, so containment and equality can be trusted.
///
/// For comparison only — never for storage. The lowercasing below would put
/// `Arto` on screen as `arto`, so a path keeps the spelling it arrived with
/// and this is applied to both sides of a comparison instead.
///
/// Symlinks are resolved and `..` folded away where the path exists; where it
/// does not, the lexical form is the best available. On macOS the default
/// filesystem ignores case, so two spellings of one directory would otherwise
/// compare unequal.
pub fn canonical_key(path: &Path) -> PathBuf {
    let resolved = path
        .canonicalize()
        .unwrap_or_else(|_| lexically_normal(path));

    #[cfg(target_os = "macos")]
    {
        PathBuf::from(resolved.to_string_lossy().to_lowercase())
    }
    #[cfg(not(target_os = "macos"))]
    {
        resolved
    }
}

/// Fold `.` and `..` away without touching the filesystem.
fn lexically_normal(path: &Path) -> PathBuf {
    use std::path::Component;

    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// What a record about a document is filed under: the file its path leads
/// to, spelled as the filesystem spells it, so a document reached through a
/// link or by another spelling has one record.
///
/// Unlike [`canonical_key`] the case is kept, because the key is written into
/// the record and read back as a path.
pub fn storage_key(document: &Location) -> String {
    match document {
        Location::Local(path) => {
            let real = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
            true_spelling(&real).to_string_lossy().into_owned()
        }
        Location::Remote(_) => document.to_string(),
    }
}

/// A document as the lists name it: the folder it sits in, then its own name.
///
/// `samples/README.md`. A bare file name cannot tell three README.md apart and
/// a whole path does not fit a column, so every list that offers documents
/// says exactly this much and keeps the path for the row's title.
pub fn short_name(document: &Location) -> String {
    let (folder, name) = split_name(document);
    format!("{folder}{name}")
}

/// The same name in its two halves: the folder with its slash, and the file.
///
/// The folder is there to tell two documents of one name apart, and that is
/// all it is there for, so a list draws it a step quieter than the name it
/// qualifies. Splitting is this function's job rather than each list's.
pub fn split_name(document: &Location) -> (String, String) {
    split_name_with(document, &crate::mounts::title, &crate::mounts::label)
}

/// [`split_name`], asking `title` for a mounted document's title and
/// `label` for its mount's.
///
/// A mounted document sits in no folder on this disk; what tells two of one
/// title apart is the source each comes from.
fn split_name_with(
    document: &Location,
    title: &dyn Fn(&Location) -> Option<String>,
    label: &dyn Fn(&str) -> String,
) -> (String, String) {
    let name = name_with(document, title);
    match document {
        Location::Local(path) => match folder_name(path) {
            folder if folder.is_empty() => (String::new(), name),
            folder => (format!("{folder}/"), name),
        },
        Location::Remote(remote) => (format!("{}/", label(&remote.mount)), name),
    }
}

/// A document's own name, without where it is kept: a file's name, or the
/// title a mounted document's driver gave it — its key until one has.
pub fn document_name(document: &Location) -> String {
    name_with(document, &crate::mounts::title)
}

fn name_with(document: &Location, title: &dyn Fn(&Location) -> Option<String>) -> String {
    match document {
        Location::Local(path) => path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string()),
        Location::Remote(remote) => title(document).unwrap_or_else(|| remote.key.clone()),
    }
}

/// The name of the folder a document sits in.
///
/// What a narrow column can afford: `daily.md` beside `notes` says which of
/// the three `daily.md`s this is, where the whole path would be the row and
/// leave no room for the name. The path itself is a tooltip away.
fn folder_name(path: &Path) -> String {
    path.parent()
        .and_then(|parent| parent.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[cfg(target_os = "macos")]
    #[test]
    fn true_spelling_answers_with_the_name_the_folder_has() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("Arto/Docs")).unwrap();

        let asked = dir.path().join("arto/docs");
        assert_eq!(true_spelling(&asked), dir.path().join("Arto/Docs"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn true_spelling_leaves_a_path_that_is_not_there() {
        let dir = tempfile::TempDir::new().unwrap();
        let asked = dir.path().join("nowhere/at/all");

        assert_eq!(true_spelling(&asked), asked);
    }

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn canonical_key_folds_parent_components() {
        let key = canonical_key(&p("/w/arto/docs/../crates"));
        assert_eq!(key, canonical_key(&p("/w/arto/crates")));
    }

    // Windows needs a privilege to create a symlink that CI does not grant,
    // so the check runs where symlinks are ordinary.
    #[cfg(unix)]
    #[test]
    fn canonical_key_resolves_a_symlink_to_its_target() {
        let temp = tempfile::TempDir::new().unwrap();
        let real = temp.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = temp.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        assert_eq!(canonical_key(&link), canonical_key(&real));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn canonical_key_ignores_case_on_macos() {
        assert_eq!(canonical_key(&p("/W/Arto")), canonical_key(&p("/w/arto")));
    }

    #[cfg(unix)]
    #[test]
    fn storage_key_is_the_file_a_link_leads_to() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::write(root.join("notes.md"), "").unwrap();
        std::os::unix::fs::symlink(root.join("notes.md"), root.join("link.md")).unwrap();

        assert_eq!(
            storage_key(&Location::from(root.join("link.md"))),
            root.join("notes.md").to_string_lossy()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn storage_key_keeps_the_spelling_the_file_has() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::write(root.join("Notes.md"), "").unwrap();

        assert_eq!(
            storage_key(&Location::from(root.join("notes.md"))),
            root.join("Notes.md").to_string_lossy()
        );
    }

    #[test]
    fn storage_key_of_a_missing_file_is_its_path() {
        assert_eq!(
            storage_key(&Location::from(p("/nowhere/at/all.md"))),
            "/nowhere/at/all.md"
        );
    }

    #[test]
    fn a_path_outside_home_is_left_as_it_is() {
        assert_eq!(
            parent_label(&PathBuf::from("/etc/hosts")),
            "/etc".to_string()
        );
    }

    #[test]
    fn a_path_under_home_is_written_with_a_tilde() {
        let Some(home) = dirs::home_dir() else {
            return;
        };
        let path = home.join("notes").join("daily.md");
        // The separator is the platform's, since the label is a path with its
        // head replaced rather than a string built here.
        let expected = format!("~{}notes", std::path::MAIN_SEPARATOR);
        assert_eq!(parent_label(&path), expected);
    }

    #[test]
    fn a_document_is_named_by_its_folder_and_itself() {
        assert_eq!(
            short_name(&Location::from(p("/a/b/samples/README.md"))),
            "samples/README.md".to_string()
        );
    }

    #[test]
    fn a_document_with_no_folder_is_named_by_itself() {
        assert_eq!(
            short_name(&Location::from(p("/README.md"))),
            "README.md".to_string()
        );
    }

    #[test]
    fn the_two_halves_join_back_into_the_name() {
        let document = Location::from(p("/a/samples/README.md"));
        let (folder, name) = split_name(&document);
        assert_eq!(folder, "samples/".to_string());
        assert_eq!(name, "README.md".to_string());
        assert_eq!(format!("{folder}{name}"), short_name(&document));
    }

    fn mounted(key: &str) -> Location {
        Location::Remote(arto_types::RemoteLocation::new("wiki", key))
    }

    fn wiki_label(mount: &str) -> String {
        format!("{} label", mount)
    }

    #[test]
    fn a_mounted_document_is_named_by_its_source_and_its_title() {
        let titled = |_: &Location| Some("Onboarding".to_string());

        assert_eq!(
            split_name_with(&mounted("Xk2c9"), &titled, &wiki_label),
            ("wiki label/".to_string(), "Onboarding".to_string())
        );
    }

    #[test]
    fn a_mounted_document_with_no_title_yet_is_named_by_its_key() {
        let untitled = |_: &Location| None;

        assert_eq!(
            split_name_with(&mounted("Xk2c9"), &untitled, &wiki_label).1,
            "Xk2c9"
        );
    }

    #[test]
    fn a_mounted_document_is_filed_under_its_location() {
        assert_eq!(storage_key(&mounted("a/b")), "arto-mount://wiki/a%2Fb");
        assert_eq!(true_location(&mounted("a")), mounted("a"));
    }

    #[test]
    fn a_folder_is_named_by_its_last_component() {
        assert_eq!(
            folder_name(&PathBuf::from("/a/b/notes/daily.md")),
            "notes".to_string()
        );
    }

    #[test]
    fn a_document_at_the_root_has_no_folder_name() {
        assert_eq!(folder_name(&PathBuf::from("/daily.md")), String::new());
    }

    #[test]
    fn a_document_with_no_folder_has_no_label() {
        assert_eq!(parent_label(&PathBuf::from("/")), String::new());
    }
}
