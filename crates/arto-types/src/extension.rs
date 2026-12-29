/// The longest id an extension may have.
const MAX_ID_LEN: usize = 64;

/// Names Windows keeps for devices, which no folder can have.
const RESERVED: [&str; 4] = ["con", "prn", "aux", "nul"];

/// Whether `id` can name an extension: lowercase letters, digits and `-`,
/// starting with a letter or a digit.
///
/// A configuration names an extension by its id and the extension's folder is
/// named after it, so an id is also safe as the name of a folder on every
/// platform, and no two ids name one folder where case is ignored.
pub fn is_extension_id(id: impl AsRef<str>) -> bool {
    let id = id.as_ref();
    let port = |prefix| {
        id.strip_prefix(prefix)
            .is_some_and(|rest| rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit())
    };
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !RESERVED.contains(&id)
        && !port("com")
        && !port("lpt")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_made_of_lowercase_letters_digits_and_hyphens() {
        for id in ["slite", "a", "my-wiki-2", "3d", "console", "com10"] {
            assert!(is_extension_id(id), "{id}");
        }
        for id in ["", "-slite", "Slite", "a_b", "a b", "a.b", "スライト"] {
            assert!(!is_extension_id(id), "{id}");
        }
        assert!(is_extension_id("a".repeat(64)));
        assert!(!is_extension_id("a".repeat(65)));
    }

    #[test]
    fn an_id_never_leads_out_of_its_folder_or_names_a_device() {
        for id in [
            "..", ".", "../slite", "a/b", "a\\b", "c:", "con", "nul", "com1", "lpt9",
        ] {
            assert!(!is_extension_id(id), "{id}");
        }
    }
}
