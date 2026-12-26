//! What is left to do to an exported PDF once WebKit has written it.
//!
//! The document is printed on paper as tall as a PDF page may be, which makes
//! it one page however long it is, or a few when it is longer than that.
//! WebKit knows neither where the document ends nor how to paint the margins,
//! so both are done to the file.

use anyhow::Context;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};

/// The tallest a page may be, in points: 200 inches, past which Acrobat and
/// others refuse one.
pub(super) const TALLEST_PAGE_PT: f64 = 14400.0;

/// End the last page of `pdf` `margin` points below the document, and put
/// `ground` behind every page.
///
/// The document ends at the link to `end`, put there by `beginPdf` in
/// `frontend/src/theme-switch.ts`.
pub(super) fn finish(
    pdf: &[u8],
    end: &str,
    ground: [u8; 3],
    margin: f32,
) -> anyhow::Result<Vec<u8>> {
    let mut document = Document::load_mem(pdf)?;
    cut_after_the_document(&mut document, end, margin)?;
    paint(&mut document, ground)?;
    let mut finished = Vec::new();
    document.save_to(&mut finished)?;
    Ok(finished)
}

/// Take the paper left under the document off the last page, and the link that
/// says where that is with it.
fn cut_after_the_document(document: &mut Document, end: &str, margin: f32) -> anyhow::Result<()> {
    let page = document
        .get_pages()
        .into_values()
        .next_back()
        .context("the PDF has no pages")?;
    let mut links = document
        .get_dictionary(page)?
        .get_deref(b"Annots", document)
        .and_then(Object::as_array)
        .cloned()
        .unwrap_or_default();
    let (at, bottom) = links
        .iter()
        .enumerate()
        .find_map(|(at, link)| Some((at, bottom_of_link(document, link, end)?)))
        .context("the PDF does not say where the document ends")?;
    links.remove(at);

    let [left, low, right, top] = media_box(document, page).context("a page has no size")?;
    let low = low.max(bottom - margin);
    let page = document.get_dictionary_mut(page)?;
    page.set("Annots", links);
    page.set(
        "MediaBox",
        [left, low, right, top].map(Object::from).to_vec(),
    );
    Ok(())
}

/// The lower edge of `link` when it points to `target`.
fn bottom_of_link(document: &Document, link: &Object, target: &str) -> Option<f32> {
    let link = document.dereference(link).ok()?.1.as_dict().ok()?;
    let action = link.get_deref(b"A", document).ok()?.as_dict().ok()?;
    if action.get_deref(b"URI", document).ok()?.as_str().ok()? != target.as_bytes() {
        return None;
    }
    let [_, low, _, high] = rectangle(document, link, b"Rect")?;
    Some(low.min(high))
}

/// What a page measures, which may be written on it or on any of its ancestors.
fn media_box(document: &Document, page: ObjectId) -> Option<[f32; 4]> {
    let mut at = document.get_dictionary(page).ok()?;
    loop {
        if let Some(measures) = rectangle(document, at, b"MediaBox") {
            return Some(measures);
        }
        at = at.get_deref(b"Parent", document).ok()?.as_dict().ok()?;
    }
}

fn rectangle(document: &Document, holder: &Dictionary, key: &[u8]) -> Option<[f32; 4]> {
    let sides = holder.get_deref(key, document).ok()?.as_array().ok()?;
    let sides: Option<Vec<f32>> = sides.iter().map(|side| side.as_float().ok()).collect();
    sides?.try_into().ok()
}

/// Put `rgb` under everything already drawn on every page.
///
/// Drawn into the file rather than by the page: WebKit clips what it prints
/// to the area inside the margins, `@page` ones too, so a page can only ever
/// paint a box in the middle of the paper.
fn paint(document: &mut Document, rgb: [u8; 3]) -> lopdf::Result<()> {
    let [red, green, blue] = rgb.map(|part| f32::from(part) / 255.0);
    // Far larger than any page, and clipped to it.
    let ground = format!("q {red} {green} {blue} rg -20000 -20000 40000 40000 re f Q\n");
    let ground = document.add_object(Stream::new(dictionary! {}, ground.into_bytes()));
    for page in document.get_pages().into_values() {
        let contents = std::iter::once(ground)
            .chain(document.get_page_contents(page))
            .map(Object::from)
            .collect::<Vec<_>>();
        document.get_dictionary_mut(page)?.set("Contents", contents);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const END: &str = "arto-pdf-end:1";

    /// Where the document ends on the last page of every `pdf`.
    const BOTTOM: i64 = 500;

    fn link(document: &mut Document, target: &str, bottom: i64) -> Object {
        let action = document.add_object(dictionary! {
            "S" => "URI",
            "URI" => Object::string_literal(target),
        });
        document
            .add_object(dictionary! {
                "Type" => "Annot",
                "Subtype" => "Link",
                "A" => action,
                "Rect" => vec![36.into(), bottom.into(), 559.into(), (bottom + 1).into()],
            })
            .into()
    }

    /// A document whose pages each hold `contents`, and a link on each. It
    /// ends on the last one.
    fn pdf(pages: &[Vec<&str>]) -> Vec<u8> {
        written(pages, true)
    }

    fn written(pages: &[Vec<&str>], ends: bool) -> Vec<u8> {
        let mut document = Document::with_version("1.5");
        let tree = document.new_object_id();
        let kids: Vec<Object> = pages
            .iter()
            .enumerate()
            .map(|(index, contents)| {
                let contents: Vec<Object> = contents
                    .iter()
                    .map(|content| {
                        let stream = Stream::new(dictionary! {}, content.as_bytes().to_vec());
                        document.add_object(stream).into()
                    })
                    .collect();
                // One stream stands on its own, as macOS writes it.
                let contents = match contents.as_slice() {
                    [only] => only.clone(),
                    _ => contents.into(),
                };
                let mut links = vec![link(&mut document, "https://example.com/", 700)];
                if ends && index + 1 == pages.len() {
                    links.push(link(&mut document, END, BOTTOM));
                }
                // Apart from the page, as macOS writes them.
                let links = document.add_object(links);
                document
                    .add_object(dictionary! {
                        "Type" => "Page",
                        "Parent" => tree,
                        "Contents" => contents,
                        "Annots" => links,
                    })
                    .into()
            })
            .collect();
        let count = kids.len() as i64;
        document.set_object(
            tree,
            dictionary! {
                "Type" => "Pages",
                "Kids" => kids,
                "Count" => count,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            },
        );
        let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
        document.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).unwrap();
        bytes
    }

    /// The operators each page draws with, in order.
    fn operators(pdf: &[u8]) -> Vec<Vec<String>> {
        let document = Document::load_mem(pdf).unwrap();
        document
            .get_pages()
            .into_values()
            .map(|page| {
                let content = document.get_and_decode_page_content(page).unwrap();
                content
                    .operations
                    .into_iter()
                    .map(|operation| operation.operator)
                    .collect()
            })
            .collect()
    }

    #[test]
    fn the_colour_goes_under_what_every_page_already_draws() {
        let painted = finish(
            &pdf(&[vec!["BT ET"], vec!["0 0 m", "S"]]),
            END,
            [255, 0, 51],
            36.0,
        )
        .unwrap();
        assert_eq!(
            operators(&painted),
            [
                vec!["q", "rg", "re", "f", "Q", "BT", "ET"],
                vec!["q", "rg", "re", "f", "Q", "m", "S"],
            ]
        );
    }

    #[test]
    fn the_colour_is_the_one_asked_for() {
        let painted = finish(&pdf(&[vec!["BT ET"]]), END, [255, 0, 51], 36.0).unwrap();
        let document = Document::load_mem(&painted).unwrap();
        let page = document.get_pages()[&1];
        let content = document.get_and_decode_page_content(page).unwrap();
        let rgb: Vec<f32> = content.operations[1]
            .operands
            .iter()
            .map(|operand| operand.as_float().unwrap())
            .collect();
        assert_eq!(rgb, [1.0, 0.0, 0.2]);
    }

    #[test]
    fn only_the_links_the_document_holds_are_kept() {
        let finished = finish(&pdf(&[vec!["BT ET"]]), END, [0, 0, 0], 36.0).unwrap();
        let document = Document::load_mem(&finished).unwrap();
        let page = document.get_pages()[&1];
        let annotations = document.get_page_annotations(page).unwrap();
        assert_eq!(annotations.len(), 1);
        assert_eq!(
            bottom_of_link(&document, &annotations[0].clone().into(), END),
            None
        );
    }

    /// What each page measures, in order.
    fn sizes(pdf: &[u8]) -> Vec<[f32; 4]> {
        let document = Document::load_mem(pdf).unwrap();
        document
            .get_pages()
            .into_values()
            .map(|page| media_box(&document, page).unwrap())
            .collect()
    }

    #[test]
    fn a_page_ends_a_margin_below_the_document() {
        let finished = finish(&pdf(&[vec!["BT ET"]]), END, [0, 0, 0], 36.0).unwrap();
        assert_eq!(sizes(&finished), [[0.0, 464.0, 595.0, 842.0]]);
    }

    #[test]
    fn only_the_last_page_is_cut() {
        let finished = finish(&pdf(&[vec!["BT ET"], vec!["S"]]), END, [0, 0, 0], 36.0).unwrap();
        assert_eq!(
            sizes(&finished),
            [[0.0, 0.0, 595.0, 842.0], [0.0, 464.0, 595.0, 842.0]]
        );
    }

    #[test]
    fn a_page_the_document_fills_is_not_made_longer() {
        let finished = finish(&pdf(&[vec!["BT ET"]]), END, [0, 0, 0], 600.0).unwrap();
        assert_eq!(sizes(&finished), [[0.0, 0.0, 595.0, 842.0]]);
    }

    #[test]
    fn a_pdf_that_does_not_say_where_it_ends_is_an_error() {
        assert!(finish(&written(&[vec!["BT ET"]], false), END, [0, 0, 0], 36.0).is_err());
    }

    #[test]
    fn something_other_than_a_pdf_is_an_error() {
        assert!(finish(b"not a pdf", END, [0, 0, 0], 36.0).is_err());
    }
}
