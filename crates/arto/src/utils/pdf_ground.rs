//! The colour behind every page of an exported PDF, margins included.

use lopdf::{dictionary, Document, Object, Stream};

/// Put `rgb` under everything already drawn on every page of `pdf`.
///
/// Drawn into the file rather than by the page: WebKit clips what it prints
/// to the area inside the margins, `@page` ones too, so a page can only ever
/// paint a box in the middle of the paper.
pub(super) fn paint(pdf: &[u8], rgb: [u8; 3]) -> lopdf::Result<Vec<u8>> {
    let mut document = Document::load_mem(pdf)?;
    let [red, green, blue] = rgb.map(|part| f32::from(part) / 255.0);
    // Far larger than any paper, and clipped to it: what a page measures may
    // be written on it or on any of its ancestors.
    let ground = format!("q {red} {green} {blue} rg -20000 -20000 40000 40000 re f Q\n");
    let ground = document.add_object(Stream::new(dictionary! {}, ground.into_bytes()));
    for page in document.get_pages().into_values() {
        let contents = std::iter::once(ground)
            .chain(document.get_page_contents(page))
            .map(Object::from)
            .collect::<Vec<_>>();
        document.get_dictionary_mut(page)?.set("Contents", contents);
    }
    let mut painted = Vec::new();
    document.save_to(&mut painted)?;
    Ok(painted)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A document whose pages each hold `contents`, and a link on each.
    fn pdf(pages: &[Vec<&str>]) -> Vec<u8> {
        let mut document = Document::with_version("1.5");
        let tree = document.new_object_id();
        let kids: Vec<Object> = pages
            .iter()
            .map(|contents| {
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
                let link = document.add_object(dictionary! {
                    "Type" => "Annot",
                    "Subtype" => "Link",
                });
                document
                    .add_object(dictionary! {
                        "Type" => "Page",
                        "Parent" => tree,
                        "Contents" => contents,
                        "Annots" => vec![link.into()],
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
        let painted = paint(&pdf(&[vec!["BT ET"], vec!["0 0 m", "S"]]), [255, 0, 51]).unwrap();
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
        let painted = paint(&pdf(&[vec!["BT ET"]]), [255, 0, 51]).unwrap();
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
    fn the_links_on_a_page_are_kept() {
        let painted = paint(&pdf(&[vec!["BT ET"]]), [0, 0, 0]).unwrap();
        let document = Document::load_mem(&painted).unwrap();
        let page = document.get_pages()[&1];
        let annotations = document.get_page_annotations(page).unwrap();
        assert_eq!(annotations.len(), 1);
    }

    #[test]
    fn something_other_than_a_pdf_is_an_error() {
        assert!(paint(b"not a pdf", [0, 0, 0]).is_err());
    }
}
