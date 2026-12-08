//! A note as Arto reads it: its Markdown, with what Slite knows about it in
//! a frontmatter block, and its links to other notes made into links Arto
//! follows inside the source.

use crate::model::Note;

mod children;

/// The note's Markdown, ready for Arto. `workspace` is the host of the
/// workspace the driver serves (`acme.slite.com`); see [`note_id_in_url`].
pub fn document(
    workspace: Option<&str>,
    note: &Note,
    children: &[Note],
    owner_name: Option<&str>,
) -> String {
    let mut body = rewrite_links(workspace, note.content.as_deref().unwrap_or_default());
    let descendants = children::render(children);
    if !descendants.is_empty() {
        if !body.is_empty() {
            body = format!("{}\n\n", body.trim_end_matches('\n'));
        }
        body.push_str(&descendants);
    }
    match frontmatter(note, owner_name) {
        Some(front) => format!("{front}{body}"),
        None => body,
    }
}

/// What Slite knows about a note beyond its text, as a YAML block. A row
/// of a collection carries its columns there too, under their own names.
///
/// Every key and value is written as a JSON string, which YAML reads as a
/// double-quoted string: no title or column can break the block. A name is
/// written once — the first column of that name wins, and a column wins over
/// what Slite knows by the same name — since YAML refuses a mapping that
/// repeats a key.
fn frontmatter(note: &Note, owner_name: Option<&str>) -> Option<String> {
    let columns = note
        .columns
        .as_deref()
        .unwrap_or_default()
        .iter()
        .zip(&note.attributes)
        .filter_map(|(column, value)| Some((column.as_str(), value.as_deref()?)));
    let user_id = note
        .owner
        .as_ref()
        .and_then(|owner| owner.user_id.as_deref());
    let group_id = note
        .owner
        .as_ref()
        .and_then(|owner| owner.group_id.as_deref());
    let known = [
        ("Created", note.created_at.as_deref()),
        ("Review state", note.review_state.as_deref()),
        ("Last edited", note.last_edited_at.as_deref()),
        ("Updated", note.updated_at.as_deref()),
        ("Archived", note.archived_at.as_deref()),
        ("Review owner", user_id.map(|id| owner_name.unwrap_or(id))),
        ("Review owner ID", user_id),
        (
            "Review owner group",
            group_id.map(|id| {
                if user_id.is_none() {
                    owner_name.unwrap_or(id)
                } else {
                    id
                }
            }),
        ),
        ("Review owner group ID", group_id),
        ("Slite", note.url.as_deref()),
    ]
    .into_iter()
    .filter_map(|(name, value)| Some((name, value?)));
    let mut fields: Vec<(&str, &str)> = Vec::new();
    for (name, value) in columns.chain(known) {
        if !fields.iter().any(|(taken, _)| *taken == name) {
            fields.push((name, value));
        }
    }
    if fields.is_empty() {
        return None;
    }
    let mut block = String::from("---\n");
    for (name, value) in fields {
        block.push_str(&format!("{}: {}\n", quoted(name), quoted(value)));
    }
    block.push_str("---\n\n");
    Some(block)
}

fn quoted(text: &str) -> String {
    serde_json::to_string(text).expect("a string always serializes")
}

/// The id of the note a Slite URL names, or `None` for any other URL.
///
/// Slite writes a note's address two ways: `https://<team>.slite.com/app/docs/<id>`
/// and `https://<team>.slite.com/api/s/<id>/<title>`, either with more after
/// the id. Only a note of `workspace` (its host, `acme.slite.com`) is one the
/// driver can read; a note of another workspace is left to the browser, which
/// may be signed in to it. With no workspace known, any Slite host is taken.
pub fn note_id_in_url<'a>(workspace: Option<&str>, url: &'a str) -> Option<&'a str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let (host, path) = rest.split_once('/')?;
    let ours = match workspace {
        Some(workspace) => host.eq_ignore_ascii_case(workspace),
        None => host == "slite.com" || host.ends_with(".slite.com"),
    };
    if !ours {
        return None;
    }
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let id = path
        .strip_prefix("app/docs/")
        .or_else(|| path.strip_prefix("api/s/"))?
        .split('/')
        .next()?;
    is_id(id).then_some(id)
}

fn is_id(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The text with every Markdown link to another Slite note rewritten as
/// `<id>.md`, a relative link Arto hands back to the driver to resolve. A
/// fragment is kept. Code — fenced blocks and inline spans — is left as
/// written, since what looks like a link there is text to copy.
pub fn rewrite_links(workspace: Option<&str>, text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<&str> = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if let Some(open) = fence {
            if trimmed.starts_with(open) {
                fence = None;
            }
            out.push_str(line);
            continue;
        }
        if let Some(open) = ["```", "~~~"]
            .into_iter()
            .find(|open| trimmed.starts_with(open))
        {
            fence = Some(open);
            out.push_str(line);
            continue;
        }
        let mut rest = line;
        while let Some((prose, code, after)) = next_code_span(rest) {
            out.push_str(&rewrite_prose(workspace, prose));
            out.push_str(code);
            rest = after;
        }
        out.push_str(&rewrite_prose(workspace, rest));
    }
    out
}

/// The prose before the first code span in `line`, the span with its
/// backticks, and what follows. A span closes at the next run of exactly as
/// many backticks as opened it, as CommonMark has it; a run nothing closes
/// is prose.
fn next_code_span(line: &str) -> Option<(&str, &str, &str)> {
    let mut from = 0;
    while let Some(offset) = line[from..].find('`') {
        let start = from + offset;
        let run = line[start..].bytes().take_while(|&b| b == b'`').count();
        let mut search = start + run;
        while let Some(offset) = line[search..].find('`') {
            let close = search + offset;
            let closing = line[close..].bytes().take_while(|&b| b == b'`').count();
            if closing == run {
                let end = close + closing;
                return Some((&line[..start], &line[start..end], &line[end..]));
            }
            search = close + closing;
        }
        from = start + run;
    }
    None
}

fn rewrite_prose(workspace: Option<&str>, text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("](") {
        let (before, after) = rest.split_at(at + 2);
        out.push_str(before);
        let end = after
            .find(|c: char| c == ')' || c.is_whitespace())
            .unwrap_or(after.len());
        let destination = &after[..end];
        match note_id_in_url(workspace, destination) {
            Some(id) => {
                out.push_str(id);
                out.push_str(".md");
                if let Some((_, fragment)) = destination.split_once('#') {
                    out.push('#');
                    out.push_str(fragment);
                }
            }
            None => out.push_str(destination),
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// The note a link written in a document leads to: `<id>.md` as this driver
/// writes it, or a Slite URL left as it was.
pub fn resolve(workspace: Option<&str>, target: &str) -> Option<String> {
    if let Some(id) = note_id_in_url(workspace, target) {
        return Some(id.to_string());
    }
    let target = target.strip_prefix("./").unwrap_or(target);
    let id = target.strip_suffix(".md")?;
    is_id(id).then(|| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use indoc::indoc;

    const ACME: Option<&str> = Some("acme.slite.com");

    #[test]
    fn both_spellings_of_a_note_s_address_name_its_id() {
        assert_eq!(
            note_id_in_url(ACME, "https://acme.slite.com/app/docs/Xk2c9"),
            Some("Xk2c9")
        );
        assert_eq!(
            note_id_in_url(ACME, "https://acme.slite.com/app/docs/Xk2c9/Setup?x=1#top"),
            Some("Xk2c9")
        );
        assert_eq!(
            note_id_in_url(ACME, "https://acme.slite.com/api/s/Ab_3-x/Onboarding"),
            Some("Ab_3-x")
        );
    }

    #[test]
    fn an_address_elsewhere_names_no_note() {
        assert_eq!(
            note_id_in_url(ACME, "https://example.com/app/docs/Xk2c9"),
            None
        );
        assert_eq!(
            note_id_in_url(ACME, "https://evil-slite.com/app/docs/Xk2c9"),
            None
        );
        assert_eq!(
            note_id_in_url(ACME, "https://acme.slite.com/app/channels/c1"),
            None
        );
        assert_eq!(note_id_in_url(ACME, "./Setup.md"), None);
    }

    #[test]
    fn a_note_of_another_workspace_is_left_to_the_browser() {
        assert_eq!(
            note_id_in_url(ACME, "https://partner.slite.com/app/docs/Xk2c9"),
            None
        );
        assert_eq!(
            note_id_in_url(None, "https://partner.slite.com/app/docs/Xk2c9"),
            Some("Xk2c9")
        );
    }

    #[test]
    fn a_column_named_like_what_slite_knows_is_written_once() {
        let note = Note {
            id: "r1".into(),
            last_edited_at: Some("2026-12-01".into()),
            columns: Some(vec!["Last edited".into(), "Status".into(), "Status".into()]),
            attributes: vec![
                Some("yesterday".into()),
                Some("Done".into()),
                Some("Open".into()),
            ],
            ..Note::default()
        };

        assert_eq!(
            document(ACME, &note, &[], None),
            indoc! {r#"
                ---
                "Last edited": "yesterday"
                "Status": "Done"
                ---

            "#}
        );
    }

    #[test]
    fn links_to_notes_become_links_arto_follows_inside_the_source() {
        let text = indoc! {"
            See [Setup](https://acme.slite.com/app/docs/Xk2c9#install) and
            [the site](https://example.com/a) and [Guide](https://acme.slite.com/app/docs/Q1 \"t\").
            A bare https://acme.slite.com/app/docs/Xk2c9 stays.
        "};

        assert_eq!(
            rewrite_links(ACME, text),
            indoc! {"
                See [Setup](Xk2c9.md#install) and
                [the site](https://example.com/a) and [Guide](Q1.md \"t\").
                A bare https://acme.slite.com/app/docs/Xk2c9 stays.
            "}
        );
    }

    #[test]
    fn links_written_as_code_are_left_as_written() {
        let text = indoc! {"
            Inline `[a](https://acme.slite.com/app/docs/X1)` then [b](https://acme.slite.com/app/docs/X2).
            ```md
            [c](https://acme.slite.com/app/docs/X3)
            ```
            [d](https://acme.slite.com/app/docs/X4)
        "};

        assert_eq!(
            rewrite_links(ACME, text),
            indoc! {"
                Inline `[a](https://acme.slite.com/app/docs/X1)` then [b](X2.md).
                ```md
                [c](https://acme.slite.com/app/docs/X3)
                ```
                [d](X4.md)
            "}
        );
    }

    #[test]
    fn a_code_span_closes_only_at_as_many_backticks_as_opened_it() {
        let text = "``[a](https://acme.slite.com/app/docs/X1) `v` `` [b](https://acme.slite.com/app/docs/X2) `unclosed [c](https://acme.slite.com/app/docs/X3)\n";

        assert_eq!(
            rewrite_links(ACME, text),
            "``[a](https://acme.slite.com/app/docs/X1) `v` `` [b](X2.md) `unclosed [c](X3.md)\n"
        );
    }

    #[test]
    fn a_rewritten_link_and_a_slite_address_both_resolve_to_the_note() {
        assert_eq!(resolve(ACME, "Xk2c9.md"), Some("Xk2c9".to_string()));
        assert_eq!(resolve(ACME, "./Xk2c9.md"), Some("Xk2c9".to_string()));
        assert_eq!(
            resolve(ACME, "https://acme.slite.com/app/docs/Xk2c9"),
            Some("Xk2c9".to_string())
        );
        assert_eq!(resolve(ACME, "../notes/other.md"), None);
        assert_eq!(resolve(ACME, "picture.png"), None);
    }

    #[test]
    fn what_slite_knows_about_a_note_heads_it() {
        let note = Note {
            id: "r1".into(),
            title: "Q1 \"release\"".into(),
            url: Some("https://acme.slite.com/app/docs/r1".into()),
            review_state: Some("Verified".into()),
            columns: Some(vec!["Status".into(), "Owner: team".into()]),
            attributes: vec![Some("Done".into()), Some("Platform".into())],
            content: Some("# Q1\n".into()),
            ..Note::default()
        };

        assert_eq!(
            document(ACME, &note, &[], None),
            indoc! {r#"
                ---
                "Status": "Done"
                "Owner: team": "Platform"
                "Review state": "Verified"
                "Slite": "https://acme.slite.com/app/docs/r1"
                ---

                # Q1
            "#}
        );
    }

    #[test]
    fn a_note_slite_says_nothing_more_about_has_no_frontmatter() {
        let note = Note {
            id: "n".into(),
            content: Some("text\n".into()),
            ..Note::default()
        };

        assert_eq!(document(ACME, &note, &[], None), "text\n");
    }
}
