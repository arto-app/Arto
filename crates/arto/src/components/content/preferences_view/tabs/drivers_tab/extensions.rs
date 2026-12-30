use crate::config::{Config, Mount};
use crate::extensions::{self, reader_message};
use crate::utils::file_operations::open_in_browser;
use arto_extension::{Installed, Kind, Offer};
use dioxus::prelude::*;
use rust_i18n::t;

/// The extensions the reader added, and the way to add another.
#[component]
pub(super) fn Extensions(config: Signal<Config>, installed: Signal<Vec<Installed>>) -> Element {
    rsx! {
        h3 { class: "preference-section-title", {t!("extensions.title").to_string()} }
        p { class: "preference-description", {t!("extensions.lede").to_string()} }
        for extension in installed() {
            ExtensionCard { key: "{extension.manifest.id}", config, installed, extension }
        }
        Finder { config, installed }
    }
}

#[component]
fn ExtensionCard(
    config: Signal<Config>,
    mut installed: Signal<Vec<Installed>>,
    extension: ReadSignal<Installed>,
) -> Element {
    let mut confirming = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut current = use_signal(|| false);
    let mut offer = use_signal(|| None::<Offer>);
    let mut failure = use_signal(|| None::<String>);
    let manifest = extension().manifest;
    let repository = extension().repository;

    let check = move |_| {
        busy.set(true);
        current.set(false);
        failure.set(None);
        spawn(async move {
            match extensions::find_update(extension()).await {
                Ok(None) => current.set(true),
                Ok(update) => offer.set(update),
                Err(error) => failure.set(Some(reader_message(&error))),
            }
            busy.set(false);
        });
    };
    let remove = move |_| {
        busy.set(true);
        failure.set(None);
        spawn(async move {
            let removed = extensions::remove(extension().manifest.id).await;
            busy.set(false);
            match removed {
                // The card goes with the extension, so nothing follows this.
                Ok(()) => installed.set(extensions::store().installed()),
                Err(error) => failure.set(Some(reader_message(&error))),
            }
        });
    };

    rsx! {
        div { class: "lens-card extension-card",
            div { class: "extension-summary",
                span { class: "lens-card-label", "{manifest.name}" }
                span { class: "lens-card-meta",
                    {match manifest.kind {
                        Kind::Driver => t!("extensions.kind.driver"),
                        Kind::Engine => t!("extensions.kind.engine"),
                    }.to_string()}
                    " · {manifest.version} · {repository}"
                }
            }
            if !manifest.description.is_empty() {
                p { class: "lens-field-hint", "{manifest.description}" }
            }
            if offer().is_some() {
                OfferedExtension {
                    config, installed, offer,
                    label: t!("extensions.update", version = offer().map(|offer| offer.manifest.version).unwrap_or_default()).to_string(),
                }
            } else if confirming() {
                p { class: "lens-field-hint", {t!("extensions.remove_hint").to_string()} }
                div { class: "lens-key-line",
                    button { class: "lens-button lens-button-danger", disabled: busy(), onclick: remove,
                        {t!("extensions.remove_confirm").to_string()}
                    }
                    button { class: "lens-button", disabled: busy(), onclick: move |_| confirming.set(false),
                        {t!("extensions.cancel").to_string()}
                    }
                }
            } else {
                div { class: "lens-key-line",
                    button { class: "lens-button", disabled: busy(), onclick: check,
                        if busy() { {t!("extensions.finding").to_string()} }
                        else { {t!("extensions.check").to_string()} }
                    }
                    button { class: "lens-button", disabled: busy(), onclick: move |_| confirming.set(true),
                        {t!("extensions.remove").to_string()}
                    }
                    span { role: "status", class: "lens-field-hint",
                        if current() { {t!("extensions.current").to_string()} }
                    }
                }
            }
            if let Some(failure) = failure() {
                p { role: "alert", class: "lens-field-hint lens-field-error", "{failure}" }
            }
        }
    }
}

/// Finds an extension in a repository the reader names, or in `repository`
/// when it is already known, and offers it.
#[component]
pub(super) fn Finder(
    config: Signal<Config>,
    installed: Signal<Vec<Installed>>,
    repository: Option<String>,
) -> Element {
    let mut typed = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut offer = use_signal(|| None::<Offer>);
    let mut failure = use_signal(|| None::<String>);
    let known = repository.clone();
    let mut find = move || {
        let wanted = known.clone().unwrap_or_else(&*typed);
        busy.set(true);
        failure.set(None);
        spawn(async move {
            match extensions::find(wanted).await {
                Ok(found) => offer.set(Some(found)),
                Err(error) => failure.set(Some(reader_message(&error))),
            }
            busy.set(false);
        });
    };

    rsx! {
        if offer().is_some() {
            div { class: "lens-card extension-card",
                OfferedExtension {
                    config, installed, offer,
                    label: t!("extensions.add").to_string(),
                    onadded: move |_| typed.set(String::new()),
                }
            }
        } else {
            form { class: "lens-key-line extension-finder",
                onsubmit: move |event| {
                    event.prevent_default();
                    find();
                },
                if repository.is_none() {
                    input { class: "lens-input", value: "{typed}", disabled: busy(),
                        "aria-label": t!("extensions.repository").to_string(),
                        placeholder: "owner/repository", spellcheck: false, autocapitalize: "off",
                        oninput: move |event| typed.set(event.value()),
                    }
                }
                button { class: "lens-button", r#type: "submit",
                    disabled: busy() || (repository.is_none() && typed().trim().is_empty()),
                    if busy() { {t!("extensions.finding").to_string()} }
                    else if let Some(repository) = &repository {
                        {t!("extensions.get", repository = repository).to_string()}
                    }
                    else { {t!("extensions.find").to_string()} }
                }
            }
            if let Some(failure) = failure() {
                p { role: "alert", class: "lens-field-hint lens-field-error", "{failure}" }
            }
        }
    }
}

/// What accepting an offer means, and the buttons that accept or leave it.
#[component]
fn OfferedExtension(
    config: Signal<Config>,
    mut installed: Signal<Vec<Installed>>,
    mut offer: Signal<Option<Offer>>,
    label: String,
    onadded: Option<EventHandler<()>>,
) -> Element {
    let mut busy = use_signal(|| false);
    let mut failure = use_signal(|| None::<String>);
    let Some(shown) = offer() else {
        return rsx! {};
    };
    let url = shown.repository.url();
    let receiving = receiving_sources(&config.read().mounts, &shown);
    let accept = {
        let shown = shown.clone();
        move |_| {
            let accepted = shown.clone();
            busy.set(true);
            failure.set(None);
            spawn(async move {
                let added = extensions::install(accepted).await;
                busy.set(false);
                match added {
                    Ok(_) => {
                        if let Some(onadded) = onadded {
                            onadded.call(());
                        }
                        installed.set(extensions::store().installed());
                        offer.set(None);
                    }
                    Err(error) => failure.set(Some(reader_message(&error))),
                }
            });
        }
    };
    rsx! {
        div { class: "extension-offer",
            div { class: "extension-summary",
                span { class: "lens-card-label", "{shown.manifest.name}" }
                span { class: "lens-card-meta", "{shown.manifest.version}" }
            }
            if !shown.manifest.description.is_empty() {
                p { class: "lens-field-hint", "{shown.manifest.description}" }
            }
            p { class: "extension-source", {t!("extensions.source", url = url).to_string()} }
            p { class: "lens-field-hint",
                {t!("extensions.trust", repository = shown.repository).to_string()}
            }
            if !receiving.is_empty() {
                p { class: "lens-field-hint",
                    {t!("extensions.hands_over", sources = receiving.join(", ")).to_string()}
                }
            }
            div { class: "lens-key-line",
                button { class: "lens-button", disabled: busy(), onclick: accept,
                    if busy() { {t!("extensions.adding").to_string()} } else { "{label}" }
                }
                button { class: "lens-button", disabled: busy(), onclick: move |_| offer.set(None),
                    {t!("extensions.cancel").to_string()}
                }
                button { class: "lens-button", onclick: move |_| open_in_browser(&url),
                    {t!("extensions.view").to_string()}
                }
            }
            if let Some(failure) = failure() {
                p { role: "alert", class: "lens-field-hint lens-field-error", "{failure}" }
            }
        }
    }
}

/// The sources already set up for the extension, which it is given the
/// secrets of as soon as it is added.
fn receiving_sources(mounts: &[Mount], offer: &Offer) -> Vec<String> {
    if offer.manifest.secret.is_none() {
        return Vec::new();
    }
    mounts
        .iter()
        .filter(|mount| mount.driver.as_deref() == Some(offer.manifest.id.as_str()))
        .map(|mount| mount.label.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::fake;

    #[test]
    fn an_offer_shows_where_it_comes_from_and_which_sources_hand_it_a_secret() {
        fn app() -> Element {
            let config = use_signal(|| {
                let mut config = Config::default();
                for (id, driver) in [("Team", "wiki"), ("Other", "other")] {
                    let mut mount = crate::mounts::fake::mount(id);
                    mount.label = format!("{id} docs");
                    mount.command.clear();
                    mount.driver = Some(driver.to_string());
                    config.mounts.push(mount);
                }
                config
            });
            let installed = use_signal(Vec::new);
            let offer = use_signal(|| Some(fake::offer("wiki", true, b"program")));
            rsx! { OfferedExtension { config, installed, offer, label: "Add".to_string() } }
        }
        let mut dom = VirtualDom::new(app);
        dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);
        assert!(
            html.contains("https://github.com/acme/arto-driver-wiki"),
            "{html}"
        );
        assert!(html.contains("runs with your permissions"), "{html}");
        assert!(html.contains("Team docs"), "{html}");
        assert!(!html.contains("Other docs"), "{html}");
    }
}
