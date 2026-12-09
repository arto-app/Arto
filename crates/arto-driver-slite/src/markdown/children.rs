use super::is_id;
use crate::model::Note;

/// A collection's rows, or the subdocuments of an ordinary page. Slite
/// includes `columns` on collection records, even when only Title is shown.
pub(super) fn render(notes: &[Note]) -> String {
    if notes.is_empty() {
        String::new()
    } else if notes.iter().any(|note| note.columns.is_some()) {
        table(notes)
    } else {
        capsules(notes)
    }
}

fn table(notes: &[Note]) -> String {
    let mut columns = Vec::new();
    for column in notes
        .iter()
        .filter_map(|note| note.columns.as_ref())
        .flatten()
    {
        if !columns.contains(column) {
            columns.push(column.clone());
        }
    }
    let mut out = String::from("| Document |");
    for column in &columns {
        out.push_str(&format!(" {} |", escaped(column, true)));
    }
    out.push_str(&format!("\n|{}\n", " --- |".repeat(columns.len() + 1)));
    for note in notes {
        let title = escaped(&note.title, true);
        let link = if is_id(&note.id) {
            format!("[{title}]({}.md)", note.id)
        } else {
            title
        };
        out.push_str(&format!("| {link} |"));
        for column in &columns {
            let value = note
                .columns
                .as_ref()
                .and_then(|own| own.iter().position(|name| name == column))
                .and_then(|index| note.attributes.get(index))
                .and_then(Option::as_deref)
                .unwrap_or_default();
            out.push_str(&format!(" {} |", escaped(value, true)));
        }
        out.push('\n');
    }
    out
}

fn capsules(notes: &[Note]) -> String {
    let mut out = String::from("<nav class=\"slite-children\">\n");
    for note in notes {
        let title = escaped(&note.title, false);
        if is_id(&note.id) {
            out.push_str(&format!(
                "<a class=\"slite-child-link\" href=\"{}.md\">{title}</a>\n",
                note.id
            ));
        } else {
            out.push_str(&format!(
                "<span class=\"slite-child-link\">{title}</span>\n"
            ));
        }
    }
    out.push_str("</nav>\n");
    out
}

/// Values are text, never Markdown or HTML supplied by a collection cell.
fn escaped(text: &str, table: bool) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        out.push_str(match ch {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&#39;",
            '\r' => continue,
            '\n' if table => "<br>",
            '\n' => " ",
            '|' if table => "&#124;",
            '[' if table => "&#91;",
            ']' if table => "&#93;",
            '*' if table => "&#42;",
            '_' if table => "&#95;",
            '`' if table => "&#96;",
            '\\' if table => "&#92;",
            '~' if table => "&#126;",
            _ => {
                out.push(ch);
                continue;
            }
        });
    }
    out
}
