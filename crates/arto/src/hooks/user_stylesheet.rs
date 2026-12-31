//! Keeping a window's copy of the reader's stylesheet current.

use dioxus::prelude::*;
use tokio::sync::broadcast;

use crate::assets::main_script_url;
use crate::config::USER_STYLESHEET_CHANGED_BROADCAST;

/// Have the page ask for the reader's stylesheet again whenever it changes on
/// disk. Every window's root calls this.
pub fn use_user_stylesheet() {
    use_future(|| async {
        let mut changes = USER_STYLESHEET_CHANGED_BROADCAST.subscribe();
        while let Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) = changes.recv().await {
            let _ = document::eval(&reload_script(&main_script_url()));
        }
    });
}

/// The module is imported rather than reached through `window.Arto`, which
/// only a window showing documents sets up.
fn reload_script(main_script: &str) -> String {
    indoc::formatdoc! {r#"
        (async () => {{
            try {{
                const {{ reloadUserStylesheet }} = await import("{main_script}");
                reloadUserStylesheet();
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
    fn the_reload_script_imports_the_function_and_calls_it() {
        let script = reload_script("/main.js");
        assert!(script.contains(r#"const { reloadUserStylesheet } = await import("/main.js");"#));
        assert!(script.contains("reloadUserStylesheet();"));
    }
}
