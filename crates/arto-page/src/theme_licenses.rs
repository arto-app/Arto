//! The sources and licences of the colour themes the embedded stylesheet
//! carries. Their licences ask for the notices to accompany every copy, and a
//! single executable has no folder beside it to put them in.

const SOURCES: &str = include_str!("../../../frontend/themes/SOURCES.md");

macro_rules! licenses {
    ($($name:literal),* $(,)?) => {
        &[$((
            $name,
            include_str!(concat!("../../../frontend/themes/LICENSES/", $name)),
        )),*]
    };
}

const LICENSES: &[(&str, &str)] = licenses![
    "catppuccin-palette",
    "dracula-ghostty",
    "everforest",
    "everforest.iterm2",
    "gruvbox",
    "gruvbox-material",
    "iTerm2-Color-Schemes",
    "kanagawa.nvim",
    "melange-nvim",
    "nightfox.nvim",
    "nord-iterm2",
    "onehalf",
    "rose-pine-build",
    "tokyonight.nvim",
    "zenbones.nvim",
];

/// Where each editor theme came from and the licence texts they are under, as
/// one Markdown document.
pub fn theme_licenses() -> String {
    let mut document = SOURCES.trim_end().to_string();
    for (name, text) in LICENSES {
        document.push_str(&format!("\n\n## {name}\n\n```\n{}\n```", text.trim_end()));
    }
    document.push('\n');
    document
}

#[cfg(test)]
mod tests {
    use super::*;
    use arto_config::ColorTheme;
    use std::collections::BTreeSet;
    use std::path::Path;

    fn licenses_on_disk() -> Vec<(String, String)> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../frontend/themes/LICENSES");
        std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.file_name().into_string().unwrap(),
                    std::fs::read_to_string(entry.path()).unwrap(),
                )
            })
            .collect()
    }

    fn code_spans(cell: &str) -> Vec<&str> {
        cell.split('`').skip(1).step_by(2).collect()
    }

    /// The names of the licence texts the row of `theme` points at.
    fn texts_named_for<'a>(document: &'a str, theme: &str) -> Vec<&'a str> {
        document
            .lines()
            .filter(|line| line.starts_with('|'))
            .map(|line| line.trim_matches('|').split('|').collect::<Vec<_>>())
            .filter(|cells| code_spans(cells[0]).contains(&theme))
            .flat_map(|cells| {
                assert!(!cells[1].trim().is_empty(), "{theme} names no source");
                code_spans(cells[cells.len() - 1])
            })
            .collect()
    }

    #[test]
    fn every_editor_theme_comes_with_its_source_and_its_licence_text() {
        let document = theme_licenses();
        let on_disk = licenses_on_disk();

        for theme in ColorTheme::ALL.iter().filter(|theme| !theme.is_github()) {
            let names = texts_named_for(&document, theme.as_str());
            assert!(!names.is_empty(), "{} has no licence", theme.as_str());
            for name in names {
                let (_, text) = on_disk
                    .iter()
                    .find(|(file, _)| file == name)
                    .unwrap_or_else(|| panic!("{name} is not in LICENSES/"));
                assert!(
                    document.contains(&format!("## {name}\n\n```\n{}\n```", text.trim_end())),
                    "the text of {name} is missing"
                );
            }
        }
    }

    #[test]
    fn every_licence_kept_beside_the_palettes_is_carried_whole() {
        let document = theme_licenses();
        let carried: BTreeSet<_> = document
            .lines()
            .filter_map(|line| line.strip_prefix("## "))
            .map(str::to_string)
            .collect();
        let on_disk = licenses_on_disk();

        for (name, text) in &on_disk {
            assert!(document.contains(text.trim_end()), "{name} is not whole");
        }
        assert_eq!(carried, on_disk.into_iter().map(|(name, _)| name).collect());
    }
}
