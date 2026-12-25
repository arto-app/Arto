//! Translating paragraphs while retaining the document's syntax.

use super::Error;
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
use std::ops::Range;

pub(crate) struct Plan<'a> {
    source: &'a str,
    units: Vec<Unit>,
    pub texts: Vec<String>,
}

struct Unit {
    range: Range<usize>,
    markup: Vec<Markup>,
}

struct Markup {
    open: String,
    close: Option<String>,
    parent: Option<usize>,
}

struct Frame {
    id: usize,
    range: Range<usize>,
    content: Option<Range<usize>>,
}

#[derive(Default)]
struct Paragraph {
    range: Option<Range<usize>>,
    text: String,
    markup: Vec<Markup>,
    stack: Vec<Frame>,
    prose: bool,
    fragments: Vec<(Range<usize>, String)>,
}

impl Paragraph {
    fn touch(&mut self, range: &Range<usize>) {
        let span = self.range.get_or_insert(range.clone());
        span.end = span.end.max(range.end);
        if let Some(frame) = self.stack.last_mut() {
            let content = frame.content.get_or_insert(range.clone());
            content.end = content.end.max(range.end);
        }
    }

    fn keep(&mut self, source: &str, range: Range<usize>) {
        self.touch(&range);
        let id = self.markup.len();
        self.markup.push(Markup {
            open: source[range].to_string(),
            close: None,
            parent: self.stack.last().map(|frame| frame.id),
        });
        self.text.push_str(&format!("<x{id}/>"));
    }

    fn record(&mut self, source: &str, range: Range<usize>, text: &str) {
        if !text.chars().any(char::is_alphabetic) {
            return;
        }
        let raw = &source[range.clone()];
        if text.chars().count() <= 512 {
            self.fragments.push((range, text.to_string()));
        } else if raw == text {
            let mut cursor = range.start;
            while cursor < range.end {
                let limit = source[cursor..range.end]
                    .char_indices()
                    .nth(512)
                    .map_or(range.end, |(i, _)| cursor + i);
                let end = if limit < range.end {
                    source[cursor..limit]
                        .char_indices()
                        .rev()
                        .find(|(i, c)| *i > (limit - cursor) / 2 && c.is_whitespace())
                        .map_or(limit, |(i, c)| cursor + i + c.len_utf8())
                } else {
                    limit
                };
                let chunk = &source[cursor..end];
                let start = cursor + chunk.len() - chunk.trim_start().len();
                let trimmed_end = end - (chunk.len() - chunk.trim_end().len());
                if start < trimmed_end {
                    self.fragments
                        .push((start..trimmed_end, source[start..trimmed_end].to_string()));
                }
                cursor = end;
            }
        }
    }

    fn flush(&mut self, plan: &mut Plan) {
        let paragraph = std::mem::take(self);
        // The renderer's CJK delimiter rules exceed this parser's. Inspect
        // the assembled prose because the parser may emit each star separately.
        if paragraph.text.contains("**")
            && paragraph.range.as_ref().is_some_and(|range| {
                let raw = &plan.source[range.clone()];
                raw.contains("**") && raw.chars().any(|c| ('\u{3000}'..='\u{9fff}').contains(&c))
            })
        {
            return;
        }
        if paragraph.text.chars().count() > 1024 {
            // Oversized inline trees cannot be split without their syntax.
            // Fall back to bounded text spans for this paragraph only.
            for (range, text) in paragraph.fragments {
                plan.units.push(Unit {
                    range,
                    markup: Vec::new(),
                });
                plan.texts.push(text);
            }
            return;
        }
        if paragraph.prose {
            if let Some(range) = paragraph.range {
                plan.units.push(Unit {
                    range,
                    markup: paragraph.markup,
                });
                plan.texts.push(paragraph.text);
            }
        }
    }
}

impl<'a> Plan<'a> {
    pub fn new(source: &'a str) -> Self {
        let mut plan = Self {
            source,
            units: Vec::new(),
            texts: Vec::new(),
        };
        // These renderer extensions have no corresponding syntax in this parser.
        if source.contains("[[")
            || source.contains("<x")
            || source.contains("</x")
            || source
                .lines()
                .any(|line| line.trim_start().starts_with(":::"))
        {
            return plan;
        }
        let mut paragraph = Paragraph::default();
        let mut protected = Vec::new();
        for (event, range) in Parser::new_ext(source, Options::all()).into_offset_iter() {
            if !protected.is_empty() {
                if let Event::End(end) = event {
                    if protected.last() == Some(&end) {
                        protected.pop();
                    }
                }
                continue;
            }
            match event {
                Event::Start(tag @ (Tag::CodeBlock(_) | Tag::MetadataBlock(_))) => {
                    paragraph.flush(&mut plan);
                    protected.push(tag.to_end());
                }
                Event::Start(
                    tag @ (Tag::Image { .. }
                    | Tag::Link {
                        link_type: LinkType::Autolink | LinkType::Email,
                        ..
                    }),
                ) => {
                    paragraph.keep(source, range);
                    protected.push(tag.to_end());
                }
                Event::Start(
                    Tag::Emphasis
                    | Tag::Strong
                    | Tag::Strikethrough
                    | Tag::Subscript
                    | Tag::Superscript
                    | Tag::Link { .. },
                ) => {
                    paragraph.touch(&range);
                    let id = paragraph.markup.len();
                    paragraph.markup.push(Markup {
                        open: String::new(),
                        close: Some(String::new()),
                        parent: paragraph.stack.last().map(|frame| frame.id),
                    });
                    paragraph.text.push_str(&format!("<x{id}>"));
                    paragraph.stack.push(Frame {
                        id,
                        range,
                        content: None,
                    });
                }
                Event::End(
                    TagEnd::Emphasis
                    | TagEnd::Strong
                    | TagEnd::Strikethrough
                    | TagEnd::Subscript
                    | TagEnd::Superscript
                    | TagEnd::Link,
                ) => {
                    if let Some(frame) = paragraph.stack.pop() {
                        let content = frame.content.unwrap_or(frame.range.end..frame.range.end);
                        paragraph.markup[frame.id].open =
                            source[frame.range.start..content.start].to_string();
                        paragraph.markup[frame.id].close =
                            Some(source[content.end..frame.range.end].to_string());
                        paragraph.text.push_str(&format!("</x{}>", frame.id));
                    }
                }
                Event::Text(text) => {
                    // Bare URLs are not classified by every Markdown parser.
                    if contains_link(&text) {
                        if text.as_ref() != &source[range.clone()] {
                            paragraph.keep(source, range);
                        } else {
                            let mut offset = range.start;
                            for token in text.split_inclusive(char::is_whitespace) {
                                let end = offset + token.len();
                                if contains_link(token) {
                                    let length = token.trim_end().len();
                                    paragraph.keep(source, offset..offset + length);
                                    paragraph.text.push_str(&token[length..]);
                                    paragraph.touch(&(offset..end));
                                } else {
                                    paragraph.record(source, offset..end, token);
                                    paragraph.touch(&(offset..end));
                                    paragraph.text.push_str(token);
                                    paragraph.prose |= token.chars().any(char::is_alphabetic);
                                }
                                offset = end;
                            }
                        }
                    } else if paragraph.stack.is_empty() && text.chars().count() > 512 {
                        paragraph.flush(&mut plan);
                        let raw = &source[range.clone()];
                        // Escapes and entities cannot be split by decoded offsets.
                        if raw != text.as_ref() {
                            paragraph.keep(source, range);
                            continue;
                        }
                        let mut cursor = range.start;
                        while cursor < range.end {
                            let limit = source[cursor..range.end]
                                .char_indices()
                                .nth(512)
                                .map_or(range.end, |(i, _)| cursor + i);
                            let end = if limit < range.end {
                                source[cursor..limit]
                                    .char_indices()
                                    .rev()
                                    .find(|(i, c)| *i > (limit - cursor) / 2 && c.is_whitespace())
                                    .map_or(limit, |(i, c)| cursor + i + c.len_utf8())
                            } else {
                                limit
                            };
                            let chunk = &source[cursor..end];
                            let start = cursor + chunk.len() - chunk.trim_start().len();
                            let trimmed_end = end - (chunk.len() - chunk.trim_end().len());
                            if start < trimmed_end {
                                paragraph.touch(&(start..trimmed_end));
                                paragraph.text.push_str(&source[start..trimmed_end]);
                                paragraph.prose = true;
                                paragraph.flush(&mut plan);
                            }
                            cursor = end;
                        }
                    } else {
                        paragraph.record(source, range.clone(), &text);
                        paragraph.touch(&range);
                        paragraph.prose |= text.chars().any(char::is_alphabetic);
                        paragraph.text.push_str(&text);
                    }
                }
                Event::SoftBreak => {
                    paragraph.touch(&range);
                    paragraph.text.push(' ');
                }
                Event::Code(_)
                | Event::InlineMath(_)
                | Event::DisplayMath(_)
                | Event::InlineHtml(_)
                | Event::Html(_)
                | Event::FootnoteReference(_)
                | Event::HardBreak
                | Event::TaskListMarker(_) => paragraph.keep(source, range),
                _ => paragraph.flush(&mut plan),
            }
        }
        paragraph.flush(&mut plan);
        plan
    }

    pub fn restore(&self, texts: &[String]) -> Result<String, Error> {
        if texts.len() != self.units.len() {
            return Err(Error::InvalidOutput);
        }
        let mut result = String::new();
        let mut cursor = 0;
        for (unit, text) in self.units.iter().zip(texts) {
            result.push_str(&self.source[cursor..unit.range.start]);
            result.push_str(&unit.restore(text)?);
            cursor = unit.range.end;
        }
        result.push_str(&self.source[cursor..]);
        Ok(result)
    }
}

impl Unit {
    fn restore(&self, text: &str) -> Result<String, Error> {
        let mut result = String::new();
        let mut seen = vec![false; self.markup.len()];
        let mut stack = Vec::new();
        let mut rest = text;
        let mut prose = false;
        while !rest.is_empty() {
            if rest.starts_with("<x") || rest.starts_with("</x") {
                let end = rest.find('>').ok_or(Error::InvalidOutput)?;
                let tag = &rest[1..end];
                let closing = tag.starts_with('/');
                let leaf = tag.ends_with('/');
                let digits = tag
                    .trim_start_matches('/')
                    .strip_prefix('x')
                    .ok_or(Error::InvalidOutput)?
                    .trim_end_matches('/');
                if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
                    return Err(Error::InvalidOutput);
                }
                let id: usize = digits.parse().map_err(|_| Error::InvalidOutput)?;
                let markup = self.markup.get(id).ok_or(Error::InvalidOutput)?;
                if closing {
                    if leaf || stack.pop() != Some(id) {
                        return Err(Error::InvalidOutput);
                    }
                    result.push_str(markup.close.as_ref().ok_or(Error::InvalidOutput)?);
                } else {
                    if seen[id]
                        || markup.parent != stack.last().copied()
                        || leaf != markup.close.is_none()
                    {
                        return Err(Error::InvalidOutput);
                    }
                    seen[id] = true;
                    result.push_str(&markup.open);
                    if !leaf {
                        stack.push(id);
                    }
                }
                rest = &rest[end + 1..];
            } else {
                let end = rest
                    .char_indices()
                    .skip(1)
                    .find(|(i, _)| rest[*i..].starts_with("<x") || rest[*i..].starts_with("</x"))
                    .map_or(rest.len(), |(i, _)| i);
                let plain = &rest[..end];
                prose |= plain.chars().any(char::is_alphanumeric);
                escape(plain, &mut result);
                rest = &rest[end..];
            }
        }
        if !prose || !stack.is_empty() || seen.contains(&false) {
            return Err(Error::InvalidOutput);
        }
        Ok(result)
    }
}

fn escape(text: &str, result: &mut String) {
    for character in text.chars() {
        match character {
            '&' => result.push_str("&amp;"),
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            '\n' | '\r' => result.push(' '),
            c if c.is_ascii_punctuation() => {
                result.push('\\');
                result.push(c);
            }
            c => result.push(c),
        }
    }
}

fn contains_link(text: &str) -> bool {
    text.contains("://") || text.contains('@') || text.to_ascii_lowercase().contains("www.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use indoc::indoc;

    #[test]
    fn unclassified_cjk_emphasis_is_retained_as_written() {
        let source = "これは**「重要」**です。";
        let plan = Plan::new(source);
        assert!(plan.texts.is_empty());
        assert_eq!(plan.restore(&[]).unwrap(), source);
    }

    #[test]
    fn oversized_formatted_paragraphs_use_bounded_prose_fallback() {
        let source = format!("**{}**", "word ".repeat(1000).trim_end());
        let plan = Plan::new(&source);
        assert!(plan.texts.iter().all(|text| text.chars().count() <= 512));
        let output = plan
            .restore(&vec!["word".to_string(); plan.texts.len()])
            .unwrap();
        assert!(output.starts_with("**word"));
        assert!(output.ends_with("**"));
        assert!(!output.contains("wordword"));
    }

    #[test]
    fn a_paragraph_keeps_context_and_only_marks_syntax() {
        let source = "Read **the _guide_** and [examples](url \"title\") with `code`.";
        let plan = Plan::new(source);
        assert_eq!(
            plan.texts,
            ["Read <x0>the <x1>guide</x1></x0> and <x2>examples</x2> with <x3/>."]
        );
        assert_eq!(
            plan.restore(&["<x2>例</x2>と<x0><x1>手引き</x1></x0>を<x3/>で読む。".to_string()])
                .unwrap(),
            "[例](url \"title\")と**_手引き_**を`code`で読む。"
        );
    }

    #[test]
    fn a_model_cannot_reparent_nested_syntax_or_duplicate_protected_content() {
        let plan = Plan::new("**Read _this_** with `code`.");
        for output in [
            "<x1>これ</x1><x0>読む</x0><x2/>",
            "<x0><x1>読む</x1></x0><x2/><x2/>",
            "<x0><x1>読む</x0></x1><x2/>",
        ] {
            assert!(plan.restore(&[output.to_string()]).is_err());
        }
    }

    #[test]
    fn missing_or_duplicated_markers_are_refused() {
        let plan = Plan::new("Read **the guide**.");
        for output in ["読む", "<x0>読む</x0><x1>手引き</x1><x1>余分</x1>"] {
            assert!(plan.restore(&[output.to_string()]).is_err());
        }
    }

    #[test]
    fn inline_fragments_share_a_single_inference_per_paragraph() {
        let plan = Plan::new(
            "Read **the guide** and [the examples](https://example.com).\n\nNext paragraph.",
        );
        assert_eq!(plan.texts.len(), 2);
    }

    #[test]
    fn prose_is_translated_without_rewriting_links_code_or_math() {
        let source = indoc! {r#"
            # Hello

            Read [the guide](https://example.com/a "Title") and `cargo test`.

            ```rust
            let message = "Hello";
            ```

            $x + y$
        "#};
        let plan = Plan::new(source);
        let translated = plan
            .restore(&[
                "訳".to_string(),
                "読む <x0>手引き</x0> と <x1/>。".to_string(),
            ])
            .unwrap();
        assert!(translated.starts_with("# 訳"));
        assert!(translated.contains("[手引き](https://example.com/a \"Title\")"));
        assert!(translated.contains("`cargo test`"));
        assert!(translated.contains("let message = \"Hello\";"));
        assert!(translated.contains("$x + y$"));
    }

    #[test]
    fn model_output_cannot_inject_markdown_or_html() {
        let plan = Plan::new("Hello");
        let text = plan
            .restore(&["[x](https://evil.test) <script>".to_string()])
            .unwrap();
        assert!(text.contains("&lt;script&gt;"));
        assert!(!text.contains("[x]("));
    }

    #[test]
    fn incomplete_output_is_not_accepted() {
        assert!(Plan::new("Hello").restore(&[]).is_err());
    }

    #[test]
    fn frontmatter_and_autolink_destinations_are_not_translated() {
        let source = "---\ntitle: Hello\n---\n\nVisit <https://example.com>.";
        let plan = Plan::new(source);
        assert!(plan
            .texts
            .iter()
            .all(|text| !text.contains("title:") && !text.contains("https://")));
    }
    #[test]
    fn long_prose_keeps_the_space_between_translated_chunks() {
        let source = "word ".repeat(400);
        let plan = Plan::new(&source);
        assert!(plan.texts.len() > 1);
        assert!(plan.texts.iter().all(|text| text.chars().count() <= 512));
        let output = plan
            .restore(&vec!["word".to_string(); plan.texts.len()])
            .unwrap();
        assert!(!output.contains("wordword"));
    }

    #[test]
    fn wiki_links_are_retained_when_the_translation_parser_cannot_classify_them() {
        let source = "See [[Internal page|label]] for details.";
        let plan = Plan::new(source);
        assert!(plan.texts.is_empty());
        assert_eq!(plan.restore(&[]).unwrap(), source);
    }
    #[test]
    fn bare_url_fragments_are_kept_clickable_without_rewriting_them() {
        let source = "Visit https://example.com/guide for details.";
        let plan = Plan::new(source);
        assert_eq!(plan.texts, ["Visit <x0/> for details."]);
        assert_eq!(
            plan.restore(&["読む <x0/> 詳細".to_string()]).unwrap(),
            "読む https://example.com/guide 詳細"
        );
    }
}
