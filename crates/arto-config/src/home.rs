//! A leading `~` in a path setting stands for the home directory.
//!
//! `config.json` keeps the path as written, so one file shared between
//! machines names the same folder on each of them. The expansion happens
//! where the path is used, never where it is saved.

use std::path::{Component, Path, PathBuf};

/// The path with a leading `~` replaced by the home directory.
///
/// Only `~` itself and `~` followed by a separator are expanded: `~user`
/// and `$HOME` stay as written, as does a `~` further in. Without a home
/// directory the path is returned as written.
pub fn expand_home<P: AsRef<Path>>(path: P) -> PathBuf {
    match dirs::home_dir() {
        Some(home) => expand_home_in(path, &home),
        None => path.as_ref().to_path_buf(),
    }
}

fn expand_home_in<P: AsRef<Path>>(path: P, home: &Path) -> PathBuf {
    let path = path.as_ref();
    let mut components = path.components();
    match components.next() {
        Some(Component::Normal(first)) if first == "~" => {
            let rest = components.as_path();
            if rest.as_os_str().is_empty() {
                home.to_path_buf()
            } else {
                home.join(rest)
            }
        }
        _ => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn home() -> &'static Path {
        Path::new("/home/reader")
    }

    #[test]
    fn a_bare_tilde_is_the_home_directory() {
        assert_eq!(expand_home_in("~", home()), PathBuf::from("/home/reader"));
    }

    #[test]
    fn a_path_under_tilde_is_under_the_home_directory() {
        assert_eq!(
            expand_home_in("~/Documents/Arto", home()),
            PathBuf::from("/home/reader/Documents/Arto")
        );
    }

    #[test]
    fn another_users_tilde_is_left_as_written() {
        assert_eq!(
            expand_home_in("~alice/Documents", home()),
            PathBuf::from("~alice/Documents")
        );
    }

    #[test]
    fn an_environment_variable_is_left_as_written() {
        assert_eq!(
            expand_home_in("$HOME/Documents", home()),
            PathBuf::from("$HOME/Documents")
        );
    }

    #[test]
    fn a_tilde_inside_the_path_is_left_as_written() {
        assert_eq!(
            expand_home_in("/srv/~/Documents", home()),
            PathBuf::from("/srv/~/Documents")
        );
    }

    #[test]
    fn an_absolute_path_is_left_as_written() {
        assert_eq!(
            expand_home_in("/Users/reader/Documents", home()),
            PathBuf::from("/Users/reader/Documents")
        );
    }

    #[test]
    fn a_relative_path_is_left_as_written() {
        assert_eq!(
            expand_home_in("Documents/Arto", home()),
            PathBuf::from("Documents/Arto")
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_backslash_after_the_tilde_is_a_separator_too() {
        assert_eq!(
            expand_home_in(r"~\Documents\Arto", Path::new(r"C:\Users\reader")),
            PathBuf::from(r"C:\Users\reader\Documents\Arto")
        );
    }
}
