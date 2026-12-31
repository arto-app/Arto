use crate::builtin::models;
use dioxus::prelude::*;
use rust_i18n::t;
use std::time::Duration;

const MODEL_URL: &str = "https://huggingface.co/pfnet/plamo-3-translate-0.8b-GGUF";
const REGISTRATION_URL: &str = "https://forms.gle/mTL8tBLrMYXKNZD56";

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
        ModelLicense {}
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
    }
}

#[component]
fn ModelLicense() -> Element {
    rsx! {
        p { class: "preference-description", {t!("builtin.model_attribution").to_string()} }
        p { class: "preference-description", {t!("builtin.model_terms").to_string()} }
        p {
            class: "preference-description",
            a { href: agreement_url(crate::i18n::locale()), {t!("builtin.model_license").to_string()} }
            " · "
            a { href: REGISTRATION_URL, {t!("builtin.model_registration").to_string()} }
            " · "
            a { href: MODEL_URL, {t!("builtin.model_details").to_string()} }
        }
    }
}

/// The agreement as Preferred Networks publishes it now: a revision binds
/// readers from its effective date, so a pinned copy would go stale.
fn agreement_url(locale: &str) -> &'static str {
    match locale {
        "ja" => "https://huggingface.co/pfnet/plamo-3-translate-0.8b-GGUF/blob/main/LICENSE/ja",
        _ => "https://huggingface.co/pfnet/plamo-3-translate-0.8b-GGUF/blob/main/LICENSE/en",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice() -> String {
        fn app() -> Element {
            rsx! { ModelLicense {} }
        }
        let mut dom = VirtualDom::new(app);
        dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    #[test]
    fn the_notice_credits_plamo_and_links_its_agreement() {
        let html = notice();
        assert!(html.contains("Built with PLaMo"), "{html}");
        assert!(html.contains(agreement_url("en")), "{html}");
    }

    #[test]
    fn the_notice_says_what_commercial_use_requires() {
        let html = notice();
        assert!(html.contains("inside an organization"), "{html}");
        assert!(html.contains("1 billion yen"), "{html}");
        assert!(html.contains(REGISTRATION_URL), "{html}");
    }

    #[test]
    fn the_agreement_opens_in_the_language_of_the_interface() {
        assert!(agreement_url("ja").ends_with("/LICENSE/ja"));
        assert!(agreement_url("en").ends_with("/LICENSE/en"));
    }

    #[test]
    fn every_locale_credits_plamo_in_the_words_its_agreement_asks_for() {
        for locale in rust_i18n::available_locales!() {
            assert_eq!(
                t!("builtin.model_attribution", locale = locale),
                "Built with PLaMo",
                "{locale}"
            );
        }
    }
}
