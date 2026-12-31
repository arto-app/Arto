use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A colour theme: one of GitHub's, or one made for editors and terminals.
///
/// Each has a block of Primer design tokens in the frontend stylesheet keyed
/// by exactly this string, so a variant renamed here renders as no theme at
/// all. GitHub's keep the names GitHub gives them; the others say first
/// whether they are light or dark, because that is read off the name.
///
/// GitHub also ships a high-contrast pairing for the dimmed and colour-vision
/// themes, applied when the operating system asks for increased contrast.
/// Those are not offered as choices, here or on GitHub.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ColorTheme {
    #[default]
    Light,
    LightHighContrast,
    LightColorblind,
    LightTritanopia,
    Dark,
    DarkDimmed,
    DarkHighContrast,
    DarkColorblind,
    DarkTritanopia,
    LightDayfox,
    LightDawnfox,
    LightTokyonightDay,
    LightCatppuccinLatte,
    LightGruvbox,
    LightGruvboxMaterial,
    LightEverforest,
    LightKanagawaLotus,
    LightRosePineDawn,
    LightOneHalf,
    LightMelange,
    LightZenbones,
    DarkNightfox,
    DarkDuskfox,
    DarkNordfox,
    DarkTerafox,
    DarkCarbonfox,
    DarkTokyonight,
    DarkCatppuccinMocha,
    DarkGruvbox,
    DarkGruvboxMaterial,
    DarkDracula,
    DarkNord,
    DarkKanagawaWave,
    DarkRosePine,
}

impl ColorTheme {
    /// Every theme a user can choose: GitHub's in the order GitHub lists them,
    /// then the others with the variants of one theme side by side.
    pub const ALL: [Self; 34] = [
        Self::Light,
        Self::LightHighContrast,
        Self::LightColorblind,
        Self::LightTritanopia,
        Self::Dark,
        Self::DarkDimmed,
        Self::DarkHighContrast,
        Self::DarkColorblind,
        Self::DarkTritanopia,
        Self::LightDayfox,
        Self::LightDawnfox,
        Self::LightTokyonightDay,
        Self::LightCatppuccinLatte,
        Self::LightGruvbox,
        Self::LightGruvboxMaterial,
        Self::LightEverforest,
        Self::LightKanagawaLotus,
        Self::LightRosePineDawn,
        Self::LightOneHalf,
        Self::LightMelange,
        Self::LightZenbones,
        Self::DarkNightfox,
        Self::DarkDuskfox,
        Self::DarkNordfox,
        Self::DarkTerafox,
        Self::DarkCarbonfox,
        Self::DarkTokyonight,
        Self::DarkCatppuccinMocha,
        Self::DarkGruvbox,
        Self::DarkGruvboxMaterial,
        Self::DarkDracula,
        Self::DarkNord,
        Self::DarkKanagawaWave,
        Self::DarkRosePine,
    ];

    /// The name the frontend knows this theme by, in `data-theme`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::LightHighContrast => "light_high_contrast",
            Self::LightColorblind => "light_colorblind",
            Self::LightTritanopia => "light_tritanopia",
            Self::Dark => "dark",
            Self::DarkDimmed => "dark_dimmed",
            Self::DarkHighContrast => "dark_high_contrast",
            Self::DarkColorblind => "dark_colorblind",
            Self::DarkTritanopia => "dark_tritanopia",
            Self::LightDayfox => "light_dayfox",
            Self::LightDawnfox => "light_dawnfox",
            Self::LightTokyonightDay => "light_tokyonight_day",
            Self::LightCatppuccinLatte => "light_catppuccin_latte",
            Self::LightGruvbox => "light_gruvbox",
            Self::LightGruvboxMaterial => "light_gruvbox_material",
            Self::LightEverforest => "light_everforest",
            Self::LightKanagawaLotus => "light_kanagawa_lotus",
            Self::LightRosePineDawn => "light_rose_pine_dawn",
            Self::LightOneHalf => "light_one_half",
            Self::LightMelange => "light_melange",
            Self::LightZenbones => "light_zenbones",
            Self::DarkNightfox => "dark_nightfox",
            Self::DarkDuskfox => "dark_duskfox",
            Self::DarkNordfox => "dark_nordfox",
            Self::DarkTerafox => "dark_terafox",
            Self::DarkCarbonfox => "dark_carbonfox",
            Self::DarkTokyonight => "dark_tokyonight",
            Self::DarkCatppuccinMocha => "dark_catppuccin_mocha",
            Self::DarkGruvbox => "dark_gruvbox",
            Self::DarkGruvboxMaterial => "dark_gruvbox_material",
            Self::DarkDracula => "dark_dracula",
            Self::DarkNord => "dark_nord",
            Self::DarkKanagawaWave => "dark_kanagawa_wave",
            Self::DarkRosePine => "dark_rose_pine",
        }
    }

    /// How the theme presents itself in the interface: in GitHub's wording, or
    /// by the name its authors gave it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "Light default",
            Self::LightHighContrast => "Light high contrast",
            Self::LightColorblind => "Light Protanopia & Deuteranopia",
            Self::LightTritanopia => "Light Tritanopia",
            Self::Dark => "Dark default",
            Self::DarkDimmed => "Dark dimmed",
            Self::DarkHighContrast => "Dark high contrast",
            Self::DarkColorblind => "Dark Protanopia & Deuteranopia",
            Self::DarkTritanopia => "Dark Tritanopia",
            Self::LightDayfox => "Dayfox",
            Self::LightDawnfox => "Dawnfox",
            Self::LightTokyonightDay => "Tokyo Night Day",
            Self::LightCatppuccinLatte => "Catppuccin Latte",
            Self::LightGruvbox => "Gruvbox Light",
            Self::LightGruvboxMaterial => "Gruvbox Material Light",
            Self::LightEverforest => "Everforest Light",
            Self::LightKanagawaLotus => "Kanagawa Lotus",
            Self::LightRosePineDawn => "Rosé Pine Dawn",
            Self::LightOneHalf => "One Half Light",
            Self::LightMelange => "Melange Light",
            Self::LightZenbones => "Zenbones Light",
            Self::DarkNightfox => "Nightfox",
            Self::DarkDuskfox => "Duskfox",
            Self::DarkNordfox => "Nordfox",
            Self::DarkTerafox => "Terafox",
            Self::DarkCarbonfox => "Carbonfox",
            Self::DarkTokyonight => "Tokyo Night",
            Self::DarkCatppuccinMocha => "Catppuccin Mocha",
            Self::DarkGruvbox => "Gruvbox Dark",
            Self::DarkGruvboxMaterial => "Gruvbox Material Dark",
            Self::DarkDracula => "Dracula",
            Self::DarkNord => "Nord",
            Self::DarkKanagawaWave => "Kanagawa Wave",
            Self::DarkRosePine => "Rosé Pine",
        }
    }

    /// Whether the theme is one of GitHub's own.
    pub fn is_github(self) -> bool {
        matches!(
            self,
            Self::Light
                | Self::LightHighContrast
                | Self::LightColorblind
                | Self::LightTritanopia
                | Self::Dark
                | Self::DarkDimmed
                | Self::DarkHighContrast
                | Self::DarkColorblind
                | Self::DarkTritanopia
        )
    }

    /// Whether the theme paints a dark canvas.
    ///
    /// A light theme is a legitimate choice for dark mode — GitHub offers the
    /// whole list in both slots — so this asks the theme, never the mode it
    /// was chosen for. The stylesheet and the renderer decide the same way, off
    /// the name.
    pub fn is_dark(self) -> bool {
        self.as_str().starts_with("dark")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_as_the_frontend_name() {
        assert_eq!(
            serde_json::to_string(&ColorTheme::DarkDimmed).unwrap(),
            r#""dark_dimmed""#
        );
        assert_eq!(
            serde_json::to_string(&ColorTheme::LightHighContrast).unwrap(),
            r#""light_high_contrast""#
        );
    }

    #[test]
    fn every_theme_is_offered_exactly_once() {
        let mut names: Vec<_> = ColorTheme::ALL.iter().map(|t| t.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ColorTheme::ALL.len());
    }

    #[test]
    fn darkness_follows_the_name() {
        assert!(ColorTheme::DarkTritanopia.is_dark());
        assert!(!ColorTheme::LightHighContrast.is_dark());
        assert!(ColorTheme::DarkNord.is_dark());
        assert!(!ColorTheme::LightDawnfox.is_dark());
    }

    #[test]
    fn every_name_is_the_one_the_configuration_is_written_in() {
        for theme in ColorTheme::ALL {
            assert_eq!(
                serde_json::to_string(&theme).unwrap(),
                format!(r#""{}""#, theme.as_str())
            );
        }
    }

    #[test]
    fn github_s_own_themes_come_first() {
        let github = ColorTheme::ALL
            .iter()
            .take_while(|theme| theme.is_github())
            .count();
        assert_eq!(github, 9);
        assert!(!ColorTheme::ALL[github..].iter().any(|t| t.is_github()));
    }
}
