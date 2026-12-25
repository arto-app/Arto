use crate::builtin::models;
use dioxus::prelude::*;
use rust_i18n::t;
use std::time::Duration;

#[component]
pub(super) fn ModelManager() -> Element {
    let mut status = use_signal(models::status);
    let mut installed = use_signal(models::installed);
    let mut deletion_error = use_signal(|| None::<String>);
    use_future(move || async move {
        loop {
            let next = models::status();
            if *status.peek() != next {
                status.set(next);
            }
            let ready = models::installed();
            if *installed.peek() != ready {
                installed.set(ready);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    });
    let snapshot = status.read().clone();
    rsx! {
        h3 { class: "preference-section-title", {t!("builtin.models_title").to_string()} }
        p { class: "preference-description", {t!("builtin.model_description").to_string()} }
        p {
            class: "preference-description",
            if snapshot.downloading {
                {t!("builtin.downloading", downloaded = snapshot.downloaded / 1_000_000, total = models::MODEL_BYTES.div_ceil(1_000_000)).to_string()}
            } else if installed() {
                {t!("builtin.downloaded").to_string()}
            } else {
                {t!("builtin.missing").to_string()}
            }
        }
        div {
            class: "lens-add-line",
            if snapshot.downloading {
                button { class: "lens-button", onclick: move |_| models::cancel(), {t!("builtin.cancel_download").to_string()} }
            } else if installed() {
                button {
                    class: "lens-button",
                    onclick: move |_| deletion_error.set(models::remove().err()),
                    {t!("builtin.remove_model").to_string()}
                }
            } else {
                button { class: "lens-button", onclick: move |_| models::download(), {t!("builtin.download_model").to_string()} }
            }
        }
        if let Some(error) = snapshot.error.or(deletion_error()) {
            p { class: "lens-card-problem", {t!("builtin.failed", reason = error).to_string()} }
        }
        p {
            class: "preference-description",
            a { href: "https://huggingface.co/pfnet/plamo-3-translate-0.8b-GGUF", {t!("builtin.model_license").to_string()} }
        }
    }
}
