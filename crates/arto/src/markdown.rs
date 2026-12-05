//! Markdown rendering for the desktop app.
//!
//! The rendering pipeline itself lives in the `arto-markdown` crate (shared
//! with `arto-page`). This module re-exports the items the app uses and
//! supplies the user's rendering preferences from the global `CONFIG`, so the
//! app's call sites keep their two-argument signatures.
//!
//! The re-export is an explicit list rather than a glob: the functions below
//! share their names with arto-markdown's originals, which take the options
//! as one more argument, and a glob would import those only to shadow them.

pub use arto_markdown::{
    BlockKind, HeadingInfo, ImageResolution, RawHtml, ReadingBlock, ReadingProfile, RenderOptions,
    SourcePosition, SourceRange,
};

use crate::config::CONFIG;
use anyhow::Result;
use std::path::Path;

/// The user's rendering preferences, copied out so the config lock is not
/// held while rendering.
///
/// The app serves the images a document references rather than carrying them
/// in it: inlining costs the bytes twice over, once in the HTML built here
/// and once in the document the WebView parses, and a page of screenshots
/// pays that on every re-render. `arto page` and Quick Look still inline,
/// having nothing to serve from.
fn render_options() -> RenderOptions {
    RenderOptions {
        images: ImageResolution::Deferred {
            base_url: crate::assets::image_base_url(),
        },
        ..CONFIG.read().markdown.clone()
    }
}

/// A document rendered for the app: the page, its outline and what it asks
/// a reader to read.
pub struct Rendered {
    pub html: String,
    pub headings: Vec<HeadingInfo>,
    pub reading: ReadingProfile,
}

/// Render Markdown to HTML with TOC information, honoring the user's
/// rendering preferences.
pub fn render_to_html_with_toc(
    markdown: impl AsRef<str>,
    base_path: impl AsRef<Path>,
) -> Result<Rendered> {
    let rendered = arto_markdown::render_to_html_with_toc(markdown, base_path, &render_options())?;
    crate::assets::images::register(rendered.images);
    Ok(Rendered {
        html: rendered.html,
        headings: rendered.headings,
        reading: rendered.reading,
    })
}

/// The files a mounted document names: none on this disk. Its images are not
/// drawn, and its links are answered by its driver when followed.
///
/// A link to another Markdown document is taken to be there: only the driver
/// can say whether it is, and only when asked, so drawing every such link as
/// missing would mark the links that work along with the ones that do not.
struct NoFiles;

impl arto_markdown::Files for NoFiles {
    fn stat(&self, path: &Path) -> Option<arto_markdown::FileStat> {
        crate::utils::file::is_markdown_file(path).then(|| arto_markdown::FileStat {
            path: path.to_path_buf(),
            len: 0,
            modified: None,
        })
    }

    fn read(&self, _: &Path, _: u64) -> Option<Vec<u8>> {
        None
    }
}

/// What a mounted document is rendered as being at: a path with no folder,
/// so its links are left as written for its driver to resolve, and with no
/// file behind it.
const MOUNTED_BASE_PATH: &str = "";

/// [`render_to_html_with_toc`] for a document a driver brought, which names
/// no file on this disk.
pub fn render_mounted_with_toc(markdown: impl AsRef<str>) -> Result<Rendered> {
    let rendered = arto_markdown::Renderer::new(&NoFiles).render_to_html_with_toc(
        markdown,
        MOUNTED_BASE_PATH,
        &render_options(),
    )?;
    Ok(Rendered {
        html: rendered.html,
        headings: rendered.headings,
        reading: rendered.reading,
    })
}

/// [`render_detached`] for what was not read from a mounted document — what
/// a lens answered about it.
pub fn render_mounted_detached(markdown: impl AsRef<str>) -> Result<String> {
    let rendered = arto_markdown::Renderer::new(&NoFiles).render_detached(
        markdown,
        MOUNTED_BASE_PATH,
        &detached_options(render_options()),
    )?;
    Ok(rendered.html)
}

/// [`render_preview`] for a document a driver brought.
pub fn render_mounted_preview(
    markdown: impl AsRef<str>,
    options: &RenderOptions,
) -> Result<String> {
    let rendered = arto_markdown::Renderer::new(&NoFiles).render_preview(
        markdown,
        MOUNTED_BASE_PATH,
        options,
    )?;
    Ok(rendered.html)
}

/// Extract the Markdown source behind a selection of the rendered text.
///
/// The same preferences the document was rendered with, because the map that
/// answers this is built by parsing the source again: reading it any other
/// way would describe a document the reader is not looking at.
pub fn extract_source_selection(
    source: impl AsRef<str>,
    selected_text: impl AsRef<str>,
) -> Option<String> {
    arto_markdown::extract_source_selection(source, selected_text, &render_options())
}

/// The content of one rendered block, read out of the source it was
/// rendered from, with the same preferences so that the same text counts as
/// syntax.
pub fn block_content(
    source: impl AsRef<str>,
    kind: BlockKind,
    range: &SourceRange,
    until: Option<SourcePosition>,
) -> Option<String> {
    arto_markdown::block_content(source.as_ref(), kind, range, until, &render_options())
}

/// Render Markdown that was not read from the document at `base_path` —
/// what a lens answered — serving its images like the document's own.
///
/// Raw HTML is escaped, whatever the reader allows their documents: an
/// answer is written by a model the document can talk into anything, and
/// the filter a reader trusts their own documents to lets through markup
/// that fetches — a stylesheet, a style's `url()`, an address written in
/// character references — which would carry what the model read to whoever
/// it names. A document's `<kbd>` shows as written in its translation; that
/// is the price of not trusting the model's markup.
pub fn render_detached(markdown: impl AsRef<str>, base_path: impl AsRef<Path>) -> Result<String> {
    let rendered =
        arto_markdown::render_detached(markdown, base_path, &detached_options(render_options()))?;
    crate::assets::images::register(rendered.images);
    Ok(rendered.html)
}

/// `options` with raw HTML escaped.
fn detached_options(options: RenderOptions) -> RenderOptions {
    RenderOptions {
        raw_html: RawHtml::Escape,
        ..options
    }
}

/// The preferences a preview of another document is rendered with: the
/// reader's, so that its heading ids are the ones opening it would give.
/// What a preview may not do whatever they are — fetch, run raw HTML — is
/// `arto_markdown::render_preview`'s to hold back.
pub fn preview_options() -> RenderOptions {
    render_options()
}

/// Render the document at `path` to be shown on another document's page,
/// with `options` from [`preview_options`]: heading ids kept, local images
/// served like the document's own and nothing fetched from elsewhere, and
/// links rebased so that they name what they named in their own document.
pub fn render_preview(
    markdown: impl AsRef<str>,
    path: impl AsRef<Path>,
    options: &RenderOptions,
) -> Result<String> {
    let rendered = arto_markdown::render_preview(markdown, path, options)?;
    crate::assets::images::register(rendered.images);
    Ok(rendered.html)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mounted_document_s_links_are_left_as_written_for_its_driver() {
        let rendered = arto_markdown::Renderer::new(&NoFiles)
            .render_to_html_with_toc(
                "[Setup](guide/setup.md#install)",
                MOUNTED_BASE_PATH,
                &RenderOptions::default(),
            )
            .unwrap();

        assert!(
            rendered
                .html
                .contains(r#"data-md-link="guide/setup.md#install""#),
            "{}",
            rendered.html
        );
    }

    #[test]
    fn a_mounted_document_s_links_are_not_drawn_as_missing() {
        let rendered = arto_markdown::Renderer::new(&NoFiles)
            .render_to_html_with_toc(
                "[Setup](Xk2c9.md) ![chart](chart.png)",
                MOUNTED_BASE_PATH,
                &RenderOptions::default(),
            )
            .unwrap();

        assert!(
            !rendered.html.contains("md-link-missing"),
            "{}",
            rendered.html
        );
        assert!(rendered.images.is_empty());
    }

    #[test]
    fn an_answer_is_rendered_with_its_raw_html_escaped() {
        for reader in [RawHtml::Allow, RawHtml::Filter, RawHtml::Escape] {
            let options = RenderOptions {
                raw_html: reader,
                ..RenderOptions::default()
            };
            assert_eq!(detached_options(options).raw_html, RawHtml::Escape);
        }
    }
}
