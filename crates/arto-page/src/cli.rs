//! Command-line surface shared by the `arto-page` binary and `arto page`.
//!
//! The arguments are defined once here so both entry points accept exactly
//! the same flags. Errors are reported as [`PageError`]; the binaries decide
//! how to print them.
//!
//! Options are layered: built-in defaults, then the user's `config.json`
//! (the same file the app reads), then the flags. So a page looks like the
//! app would show it unless a flag says otherwise.

use crate::{render_file, Config, PageError, PageOptions, Theme};
use clap::{Args, ValueEnum};
use std::io::Write;
use std::path::PathBuf;

/// The `--theme` values; a clap-side mirror of [`Theme`], shared by
/// `arto-page` and the `arto` command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ThemeArg {
    /// Follow the system appearance
    #[value(alias = "system")]
    Auto,
    /// Always light, whatever the system is set to
    Light,
    /// Always dark, whatever the system is set to
    Dark,
}

impl From<ThemeArg> for Theme {
    fn from(theme: ThemeArg) -> Self {
        match theme {
            ThemeArg::Auto => Theme::Auto,
            ThemeArg::Light => Theme::Light,
            ThemeArg::Dark => Theme::Dark,
        }
    }
}

/// Render a Markdown file into a self-contained HTML page.
#[derive(Debug, Clone, Args)]
pub struct PageArgs {
    /// Markdown file to render
    #[arg(required_unless_present = "theme_licenses")]
    pub input: Option<PathBuf>,
    /// Write the page to this file instead of standard output
    #[arg(short, long, value_name = "FILE")]
    pub output: Option<PathBuf>,
    /// Read settings from this file instead of the app's config.json
    #[arg(long, value_name = "FILE", conflicts_with = "no_config")]
    pub config: Option<PathBuf>,
    /// Ignore config.json and start from the built-in defaults
    #[arg(long)]
    pub no_config: bool,
    /// Colour theme of the page
    #[arg(long, value_enum, value_name = "THEME")]
    pub theme: Option<ThemeArg>,
    /// Omit the Content-Security-Policy that blocks scripts embedded in the
    /// Markdown; only for input you trust
    #[arg(long)]
    pub no_csp: bool,
    /// Leave bare URLs as plain text instead of turning them into links
    #[arg(long)]
    pub no_auto_link_urls: bool,
    /// Print where the editor colour themes come from and their licences,
    /// instead of rendering a file
    #[arg(long, exclusive = true)]
    pub theme_licenses: bool,
}

impl PageArgs {
    /// The rendering options these arguments describe, on top of the user's
    /// configuration unless `--no-config` was given.
    ///
    /// A missing config.json is not an error; an unreadable or malformed one
    /// is, because silently rendering with other settings than the app uses
    /// would be confusing. `--no-config` is the escape hatch.
    pub fn options(&self) -> Result<PageOptions, PageError> {
        let mut options = match (&self.config, self.no_config) {
            (_, true) => PageOptions::default(),
            (Some(path), false) => PageOptions::from_config(&Config::load_preferences_from(path)?),
            (None, false) => PageOptions::from_config(&Config::load_preferences()?),
        };

        if let Some(theme) = self.theme {
            options.theme = Theme::from(theme);
        }
        if self.no_auto_link_urls {
            options.render.auto_link_urls = false;
        }
        if self.no_csp {
            options.content_security_policy = false;
        }
        Ok(options)
    }
}

/// Write what `args` asks for, the page of `args.input` or the themes'
/// licences, to `args.output` or standard output.
pub fn run(args: &PageArgs) -> Result<(), PageError> {
    let text = match &args.input {
        Some(input) => render_file(input, &args.options()?)?,
        None => crate::theme_licenses(),
    };
    match &args.output {
        Some(output) => std::fs::write(output, text).map_err(|source| PageError::Write {
            path: output.clone(),
            source,
        }),
        None => {
            let mut stdout = std::io::stdout().lock();
            stdout
                .write_all(text.as_bytes())
                .and_then(|()| stdout.flush())
                .map_err(PageError::WriteStdout)
        }
    }
}

/// The error and every cause under it on one line, which is how both
/// binaries report a [`PageError`].
///
/// A cause the line already ends with is left out. Most errors here put
/// their cause into their own message as well as behind `source()`, and a
/// plain walk of the chain (anyhow's `{:#}`) would print it once per level.
pub fn cause_chain(err: &dyn std::error::Error) -> String {
    let mut line = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        let text = cause.to_string();
        if !line.ends_with(&text) {
            line.push_str(": ");
            line.push_str(&text);
        }
        source = cause.source();
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_cause_follows_the_error_on_one_line() {
        let parse = std::io::Error::other("nesting too deep");
        let err = PageError::Render(arto_markdown::RenderError::Parse(Box::new(parse)));

        assert_eq!(
            cause_chain(&err),
            "failed to render Markdown: failed to parse Markdown: nesting too deep"
        );
    }

    #[test]
    fn a_cause_the_message_already_ends_with_is_not_repeated() {
        let missing = std::io::Error::other("No such file or directory");
        let err = PageError::Read {
            path: PathBuf::from("/nonexistent.md"),
            source: missing,
        };

        assert_eq!(
            cause_chain(&err),
            "cannot read /nonexistent.md: No such file or directory"
        );
    }

    #[test]
    fn a_broken_configuration_is_explained_once() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.json");
        std::fs::write(&config, "{").unwrap();
        let err = run(&PageArgs {
            config: Some(config.clone()),
            no_config: false,
            ..args("/nonexistent.md")
        })
        .unwrap_err();

        let line = cause_chain(&err);
        assert_eq!(line.matches("EOF while parsing").count(), 1, "{line}");
        assert_eq!(line.matches("cannot parse").count(), 1, "{line}");
    }

    fn args(input: &str) -> PageArgs {
        PageArgs {
            input: Some(PathBuf::from(input)),
            output: None,
            config: None,
            no_config: true,
            theme: None,
            no_csp: false,
            no_auto_link_urls: false,
            theme_licenses: false,
        }
    }

    #[test]
    fn no_config_uses_the_built_in_defaults() {
        let options = args("doc.md").options().unwrap();
        assert!(options.render.auto_link_urls);
        assert_eq!(options.theme, Theme::Auto);
        assert!(options.content_security_policy);
    }

    #[test]
    fn flags_override_the_configuration_file() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        std::fs::write(
            &config_path,
            r#"{"theme":{"defaultTheme":"dark","onStartup":"default","onNewWindow":"default"},"markdown":{"autoLinkUrls":true}}"#,
        )
        .unwrap();

        let from_config = PageArgs {
            config: Some(config_path.clone()),
            no_config: false,
            ..args("doc.md")
        };
        let options = from_config.options().unwrap();
        assert_eq!(options.theme, Theme::Dark);
        assert!(options.render.auto_link_urls);

        let overridden = PageArgs {
            theme: Some(ThemeArg::Light),
            no_auto_link_urls: true,
            no_csp: true,
            ..from_config
        };
        let options = overridden.options().unwrap();
        assert_eq!(options.theme, Theme::Light);
        assert!(!options.render.auto_link_urls);
        assert!(!options.content_security_policy);
    }

    #[test]
    fn the_theme_flag_takes_the_names_of_both_command_lines() {
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            page: PageArgs,
        }
        let theme = |value: &str| {
            <Cli as clap::Parser>::try_parse_from(["arto-page", "--theme", value, "doc.md"])
                .map(|cli| cli.page.theme)
        };

        assert_eq!(theme("auto").unwrap(), Some(ThemeArg::Auto));
        // `arto --theme` spelled following the system `system` before both
        // command lines shared this argument.
        assert_eq!(theme("system").unwrap(), Some(ThemeArg::Auto));
        assert_eq!(theme("light").unwrap(), Some(ThemeArg::Light));
        assert_eq!(theme("dark").unwrap(), Some(ThemeArg::Dark));
        assert!(theme("dim").is_err());
    }

    #[test]
    fn a_malformed_configuration_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        std::fs::write(&config_path, "{ not json").unwrap();

        let err = PageArgs {
            config: Some(config_path),
            no_config: false,
            ..args("doc.md")
        }
        .options()
        .unwrap_err();
        assert!(matches!(err, PageError::Config(_)));
    }
}
