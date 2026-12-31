//! Keeping a window's copy of the reader's stylesheet current.

use dioxus::prelude::*;
use tokio::sync::broadcast;

use crate::assets::main_script_url;
use crate::config::{user_stylesheet_revision, USER_STYLESHEET_CHANGED_BROADCAST};

/// Have the page ask for the reader's stylesheet again whenever it changes on
/// disk. Every window's root calls this.
pub fn use_user_stylesheet() {
    use_future(|| async {
        let mut changes = USER_STYLESHEET_CHANGED_BROADCAST.subscribe();
        // The head was written before this listened, and a change in between
        // would never be told again: the page compares the revision it has
        // with the current one, and asks only when they differ.
        let _ = document::eval(&reload_script(
            &main_script_url(),
            user_stylesheet_revision(),
        ));
        while let Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) = changes.recv().await {
            let _ = document::eval(&reload_script(
                &main_script_url(),
                user_stylesheet_revision(),
            ));
        }
    });
}

/// The module is imported rather than reached through `window.Arto`, which
/// only a window showing documents sets up.
fn reload_script(main_script: &str, revision: u64) -> String {
    indoc::formatdoc! {r#"
        (async () => {{
            try {{
                const {{ reloadUserStylesheet }} = await import("{main_script}");
                reloadUserStylesheet({revision});
            }} catch (error) {{
                console.error("Failed to reload the custom stylesheet:", error);
            }}
        }})();
    "#}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reload_script_imports_the_function_and_names_the_revision() {
        let script = reload_script("/main.js", 3);
        assert!(script.contains(r#"const { reloadUserStylesheet } = await import("/main.js");"#));
        assert!(script.contains("reloadUserStylesheet(3);"));
    }
}
