use crate::config::{unused_mount_id, Config, Mount};
use arto_extension::{Installed, Kind, Secret};
use dioxus::prelude::*;
use rust_i18n::t;

pub(crate) mod extensions;

use extensions::{Extensions, Finder};

const CUSTOM: &str = "";

fn new_mount(mounts: &[Mount], extension: Option<&Installed>) -> Mount {
    let (base, label) = match extension {
        Some(extension) => (
            extension.manifest.id.as_str(),
            extension.manifest.name.clone(),
        ),
        None => ("source", t!("preferences.drivers.custom").to_string()),
    };
    Mount {
        id: unused_mount_id(mounts, base),
        label,
        driver: extension.map(|extension| extension.manifest.id.clone()),
        command: Vec::new(),
        settings: serde_json::Value::Null,
    }
}

fn find<'a>(installed: &'a [Installed], id: &str) -> Option<&'a Installed> {
    installed
        .iter()
        .find(|extension| extension.manifest.id == id)
}

fn edit(mut config: Signal<Config>, id: &str, change: impl FnOnce(&mut Mount)) {
    if let Some(mount) = config
        .write()
        .mounts
        .iter_mut()
        .find(|mount| mount.id == id)
    {
        change(mount);
    }
}

#[component]
pub fn DriversTab(config: Signal<Config>) -> Element {
    let installed = use_signal(|| crate::extensions::store().installed());
    rsx! { DriversPane { config, installed } }
}

#[component]
fn DriversPane(mut config: Signal<Config>, installed: Signal<Vec<Installed>>) -> Element {
    let mut chosen = use_signal(|| None::<String>);
    let mut opened = use_signal(|| None::<String>);
    let drivers = use_memo(move || {
        installed
            .read()
            .iter()
            .filter(|extension| extension.manifest.kind == Kind::Driver)
            .cloned()
            .collect::<Vec<_>>()
    });
    // What the reader picked, as long as it is there to pick.
    let selected = use_memo(move || {
        let drivers = drivers.read();
        chosen()
            .filter(|id| id == CUSTOM || find(&drivers, id).is_some())
            .or_else(|| drivers.first().map(|driver| driver.manifest.id.clone()))
            .unwrap_or_else(|| CUSTOM.to_string())
    });
    rsx! {
        div { class: "preferences-pane",
            p { class: "preference-lede", {t!("preferences.drivers.lede").to_string()} }
            h3 { class: "preference-section-title", {t!("preferences.drivers.sources").to_string()} }
            if config.read().mounts.is_empty() {
                p { class: "preference-description lens-empty", {t!("preferences.drivers.empty").to_string()} }
            }
            for mount in config.read().mounts.clone() {
                DriverCard { key: "{mount.id}", config, installed, mount, opened }
            }
            div { class: "lens-add-line",
                select {
                    class: "preference-select",
                    "aria-label": t!("preferences.drivers.kind").to_string(),
                    onchange: move |event| chosen.set(Some(event.value())),
                    for driver in drivers() {
                        option { key: "{driver.manifest.id}",
                            value: "{driver.manifest.id}",
                            selected: selected() == driver.manifest.id,
                            "{driver.manifest.name}"
                        }
                    }
                    option { value: CUSTOM, selected: selected() == CUSTOM,
                        {t!("preferences.drivers.custom").to_string()}
                    }
                }
                button { class: "lens-button",
                    onclick: move |_| {
                        let mount = new_mount(
                            &config.read().mounts,
                            find(&drivers.read(), &selected()),
                        );
                        opened.set(Some(mount.id.clone()));
                        config.write().mounts.push(mount);
                    },
                    {t!("preferences.drivers.add").to_string()}
                }
            }
            if selected() == CUSTOM {
                p { class: "preference-description", {t!("preferences.drivers.custom_intro").to_string()} }
            }
            Extensions { config, installed }
        }
    }
}

#[component]
fn DriverCard(
    mut config: Signal<Config>,
    installed: Signal<Vec<Installed>>,
    mount: ReadSignal<Mount>,
    mut opened: Signal<Option<String>>,
) -> Element {
    let id = use_signal(|| mount.peek().id.clone());
    let mut confirming = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut result = use_signal(|| None::<Result<String, String>>);
    let mut removing_error = use_signal(|| None::<String>);
    let is_open = opened().as_ref() == Some(&id());
    let definition = mount();
    let driver = definition.driver.clone();
    let extension = driver
        .as_ref()
        .and_then(|id| find(&installed.read(), id).cloned());
    let secret = extension
        .as_ref()
        .and_then(|extension| extension.manifest.secret.clone());
    let kind = match (&extension, &driver) {
        (Some(extension), _) => extension.manifest.name.clone(),
        (None, Some(id)) => id.clone(),
        (None, None) => t!("preferences.drivers.custom").to_string(),
    };
    let current = config.read().mounts.clone();
    let (usable, problems) = crate::config::usable_mounts(&current);
    let usable = usable.iter().any(|mount| mount.id == id());
    let missing = driver.filter(|_| usable && extension.is_none());
    let can_check = usable && missing.is_none();
    let problem = (!usable).then(|| {
        problems
            .iter()
            .filter_map(|problem| mount_problem(problem, &id()))
            .collect::<Vec<_>>()
            .join("; ")
    });
    // A verification belongs to the definition it checked, not to the row
    // after a setting has changed.
    use_effect(move || {
        let _ = mount();
        result.set(None);
    });

    rsx! {
        div { class: "lens-card", class: if is_open { "open" },
            div { class: "lens-card-header",
                button { class: "lens-card-summary", "aria-expanded": is_open, disabled: busy(),
                    onclick: move |_| opened.set(if is_open { None } else { Some(id()) }),
                    span { class: "lens-card-label", "{definition.label}" }
                    span { class: "lens-card-meta", "{kind}" }
                }
                div { class: "lens-card-actions",
                    if confirming() {
                        button { class: "lens-button lens-button-danger", disabled: busy(),
                            onclick: move |_| {
                                busy.set(true);
                                spawn(async move {
                                    let removed = if mount().driver.is_some() {
                                        crate::drivers::forget_key(id()).await
                                    } else { Ok(()) };
                                    match removed {
                                        Ok(()) => {
                                            config.write().mounts.retain(|mount| mount.id != id());
                                            opened.set(None);
                                        }
                                        Err(error) => { removing_error.set(Some(error)); busy.set(false); }
                                    }
                                });
                            },
                            {t!("preferences.drivers.remove_confirm").to_string()}
                        }
                        button { class: "lens-button", disabled: busy(),
                            onclick: move |_| confirming.set(false),
                            {t!("preferences.drivers.cancel").to_string()}
                        }
                    } else {
                        button { class: "lens-icon-button", disabled: busy(),
                            title: t!("preferences.drivers.remove").to_string(),
                            onclick: move |_| confirming.set(true),
                            crate::components::icon::Icon { name: crate::components::icon::IconName::Trash, size: 16 }
                        }
                    }
                }
            }
            if let Some(problem) = problem {
                p { class: "lens-card-problem", "{problem}" }
            }
            if let Some(driver) = missing {
                div { class: "extension-missing",
                    p { class: "lens-field-hint lens-field-error",
                        {t!("preferences.drivers.missing", id = driver).to_string()}
                    }
                    if let Some(repository) = crate::extensions::successor(&driver) {
                        Finder { config, installed, repository: repository.to_string() }
                    } else {
                        p { class: "lens-field-hint", {t!("preferences.drivers.missing_hint").to_string()} }
                    }
                }
            }
            if let Some(error) = removing_error() {
                p { class: "lens-card-problem", "{error}" }
            }
            if is_open {
                div { class: "lens-form",
                    label { class: "lens-field",
                        span { class: "lens-field-label", {t!("preferences.drivers.name").to_string()} }
                        input { class: "lens-input", value: "{definition.label}",
                            oninput: move |event| edit(config, &id(), |mount| mount.label = event.value()),
                        }
                    }
                    if let Some(secret) = secret {
                        DriverCredentials {
                            id: id(), secret, disabled: busy(),
                            on_busy: move |value| busy.set(value),
                            on_change: move |_| result.set(None),
                        }
                    }
                    if mount().driver.is_none() {
                        DriverCommand { config, mount }
                    }
                    DriverSettings { config, mount }
                    if mount().driver.is_none() {
                        ProtocolReference {}
                    }
                    div { class: "lens-key-line",
                        button { class: "lens-button", disabled: busy() || !can_check,
                            onclick: move |_| {
                                let definition = mount();
                                busy.set(true);
                                result.set(None);
                                spawn(async move {
                                    let checked = crate::drivers::check(definition.clone()).await;
                                    if mount() == definition { result.set(Some(checked)); }
                                    busy.set(false);
                                });
                            },
                            if busy() { {t!("preferences.drivers.checking").to_string()} }
                            else { {t!("preferences.drivers.check").to_string()} }
                        }
                        span { role: "status", class: "lens-field-hint",
                            if let Some(Ok(title)) = result() {
                                {t!("preferences.drivers.verified", name = title).to_string()}
                            }
                        }
                    }
                    if let Some(Err(error)) = result() {
                        p { role: "alert", class: "lens-field-hint lens-field-error", "{error}" }
                    }
                }
            }
        }
    }
}

#[component]
fn DriverCredentials(
    id: ReadSignal<String>,
    secret: Secret,
    disabled: bool,
    on_busy: EventHandler<bool>,
    on_change: EventHandler<()>,
) -> Element {
    let mut revision = use_signal(|| 0_u64);
    let stored = use_resource(move || async move {
        let _ = revision();
        crate::drivers::has_key(id()).await
    });
    let mut draft = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut failure = use_signal(|| None::<String>);
    let has_key = matches!(&*stored.read(), Some(Ok(true)));
    let read_error = match &*stored.read() {
        Some(Err(error)) => Some(error.clone()),
        _ => None,
    };
    let mut settle = move |answer: Result<(), String>| {
        busy.set(false);
        on_busy.call(false);
        match answer {
            Ok(()) => {
                draft.set(String::new());
                failure.set(None);
                revision += 1;
                on_change.call(());
            }
            Err(error) => failure.set(Some(error)),
        }
    };
    let locale = rust_i18n::locale();
    let label = secret.label.get(&*locale).to_string();
    let hint = secret.hint.map(|hint| hint.get(&*locale).to_string());
    rsx! {
        div { class: "lens-field",
            label { class: "lens-field",
                span { class: "lens-field-label", "{label}" }
                input { class: "lens-input", r#type: "password", autocomplete: "new-password",
                    value: "{draft}", disabled: disabled || busy(),
                    oninput: move |event| draft.set(event.value()),
                }
            }
            if let Some(hint) = hint {
                span { class: "lens-field-hint", "{hint}" }
            }
            span { class: "lens-field-hint", {t!("preferences.drivers.key_hint").to_string()} }
            if has_key {
                span { class: "lens-key-stored", {t!("preferences.drivers.key_stored").to_string()} }
            }
            div { class: "lens-key-line",
                button { class: "lens-button", disabled: disabled || busy() || draft().trim().is_empty(),
                    onclick: move |_| {
                        let key = draft().trim().to_string();
                        busy.set(true);
                        on_busy.call(true);
                        spawn(async move { settle(crate::drivers::store_key(id(), key).await) });
                    },
                    {t!("preferences.drivers.save_key").to_string()}
                }
                if has_key {
                    button { class: "lens-button lens-button-danger", disabled: disabled || busy(),
                        onclick: move |_| {
                            busy.set(true);
                            on_busy.call(true);
                            spawn(async move { settle(crate::drivers::forget_key(id()).await) });
                        },
                        {t!("preferences.drivers.remove_key").to_string()}
                    }
                }
            }
            if let Some(error) = failure().or(read_error) {
                span { role: "alert", class: "lens-field-hint lens-field-error", "{error}" }
            }
        }
    }
}

#[component]
fn DriverCommand(config: Signal<Config>, mount: ReadSignal<Mount>) -> Element {
    let id = use_signal(|| mount.peek().id.clone());
    let mut command = use_signal(|| mount.peek().command.join("\n"));
    let command_value = use_memo(move || mount().command);
    use_effect(move || {
        let current_command = command_value();
        if arguments(&command.peek()) != current_command {
            command.set(current_command.join("\n"));
        }
    });
    rsx! {
        p { class: "preference-description", {t!("preferences.drivers.custom_intro").to_string()} }
        details { class: "lens-message",
            summary { {t!("preferences.drivers.setup").to_string()} }
            p { class: "lens-field-hint", {t!("preferences.drivers.command_example").to_string()} }
            pre { "/absolute/path/to/my-driver\n--profile\nwork" }
            p { class: "lens-field-hint", {t!("preferences.drivers.settings_example").to_string()} }
            pre { "{{\"workspace\": \"example\"}}" }
            p { class: "lens-field-hint", {t!("preferences.drivers.setup_check").to_string()} }
        }
        label { class: "lens-field",
            span { class: "lens-field-label", {t!("preferences.drivers.command").to_string()} }
            textarea { class: "lens-input monospace", rows: "3", value: "{command}", spellcheck: false,
                placeholder: "/absolute/path/to/my-driver\n--profile\nwork",
                oninput: move |event| {
                    let value = event.value();
                    edit(config, &id(), |mount| mount.command = arguments(&value));
                    command.set(value);
                },
            }
            span { class: "lens-field-hint", {t!("preferences.drivers.command_hint").to_string()} }
        }
    }
}

#[component]
fn DriverSettings(config: Signal<Config>, mount: ReadSignal<Mount>) -> Element {
    let id = use_signal(|| mount.peek().id.clone());
    let mut settings =
        use_signal(|| serde_json::to_string_pretty(&mount.peek().settings).unwrap_or_default());
    let mut error = use_signal(|| None::<String>);
    let settings_value = use_memo(move || mount().settings);
    use_effect(move || {
        let current_settings = settings_value();
        if serde_json::from_str::<serde_json::Value>(&settings.peek())
            .ok()
            .as_ref()
            != Some(&current_settings)
        {
            settings.set(serde_json::to_string_pretty(&current_settings).unwrap_or_default());
        }
    });
    rsx! {
        label { class: "lens-field",
            span { class: "lens-field-label", {t!("preferences.drivers.settings").to_string()} }
            textarea { class: "lens-input monospace", rows: "5", value: "{settings}", spellcheck: false,
                oninput: move |event| settings.set(event.value()),
            }
            span { class: "lens-field-hint", {t!("preferences.drivers.settings_hint").to_string()} }
        }
        button { class: "lens-button",
            onclick: move |_| match serde_json::from_str(&settings()) {
                Ok(value) => { edit(config, &id(), |mount| mount.settings = value); error.set(None); }
                Err(reason) => error.set(Some(reason.to_string())),
            },
            {t!("preferences.drivers.apply_settings").to_string()}
        }
        if let Some(error) = error() {
            span { role: "alert", class: "lens-field-hint lens-field-error", "{error}" }
        }
    }
}

/// What a driver has to do, for whoever writes one.
#[component]
fn ProtocolReference() -> Element {
    let reference = use_memo(|| {
        arto_markdown::render_to_html(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../docs/spec/drivers.md"
            )),
            "drivers.md",
            &arto_markdown::RenderOptions::default(),
        )
        .expect("the bundled driver reference renders")
        .html
    });
    rsx! {
        details { class: "lens-message",
            summary { {t!("preferences.drivers.protocol").to_string()} }
            p { class: "lens-field-hint", {t!("preferences.drivers.protocol_hint").to_string()} }
            p { class: "lens-field-hint", {t!("preferences.drivers.protocol_methods").to_string()} }
            details { class: "lens-message",
                summary { {t!("preferences.drivers.reference").to_string()} }
                div { class: "markdown-body", dangerous_inner_html: "{reference}" }
            }
        }
    }
}

fn arguments(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

fn mount_problem(problem: &crate::config::MountError, id: &str) -> Option<String> {
    use crate::config::MountError;
    Some(match problem {
        MountError::EmptyId if id.is_empty() => t!("preferences.drivers.problems.id").to_string(),
        MountError::InvalidId(at) if at == id => t!("preferences.drivers.problems.id").to_string(),
        MountError::DuplicateId(at) if at == id => {
            t!("preferences.drivers.problems.duplicate").to_string()
        }
        MountError::NoCommand(at) if at == id => {
            t!("preferences.drivers.problems.command").to_string()
        }
        MountError::InvalidDriver(at) if at == id => {
            t!("preferences.drivers.problems.driver").to_string()
        }
        MountError::DriverAndCommand(at) if at == id => {
            t!("preferences.drivers.problems.both").to_string()
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::fake;
    use arto_extension::Store;

    fn wiki() -> Installed {
        let dir = tempfile::tempdir().unwrap();
        fake::install(&Store::new(dir.path()), "wiki", true, b"program")
    }

    fn render(app: fn() -> Element) -> String {
        let mut dom = VirtualDom::new(app);
        dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    fn mounted_on(driver: &str) -> Config {
        let mut config = Config::default();
        config.mounts.push(Mount {
            driver: Some(driver.to_string()),
            command: Vec::new(),
            ..crate::mounts::fake::mount("team")
        });
        config
    }

    #[test]
    fn a_source_of_an_extension_names_it_and_holds_no_command_or_secret() {
        let wiki = wiki();
        let mut config = Config::default();
        config.mounts.push(new_mount(&config.mounts, Some(&wiki)));
        let second = new_mount(&config.mounts, Some(&wiki));
        assert_eq!(second.id, "wiki-2");
        assert_eq!(second.driver.as_deref(), Some("wiki"));
        assert!(second.command.is_empty());
        assert!(second.settings.is_null());
        assert!(crate::config::usable_mounts(&[second]).1.is_empty());
    }

    #[test]
    fn no_service_is_offered_until_its_extension_is_added() {
        let html = render(|| {
            let config = use_signal(Config::default);
            let installed = use_signal(Vec::new);
            rsx! { DriversPane { config, installed } }
        });
        assert!(!html.to_lowercase().contains("slite"), "{html}");
        assert_eq!(html.matches("<option").count(), 1, "{html}");

        let html = render(|| {
            let config = use_signal(Config::default);
            let installed = use_signal(|| vec![wiki()]);
            rsx! { DriversPane { config, installed } }
        });
        assert!(html.contains("value=\"wiki\""), "{html}");
        assert_eq!(html.matches("<option").count(), 2, "{html}");
    }

    #[test]
    fn an_engine_is_not_offered_as_a_source() {
        let html = render(|| {
            let config = use_signal(Config::default);
            let installed = use_signal(|| {
                let dir = tempfile::tempdir().unwrap();
                vec![
                    fake::install_engine(&Store::new(dir.path()), "llama", b"program"),
                    wiki(),
                ]
            });
            rsx! { DriversPane { config, installed } }
        });
        assert!(!html.contains("value=\"llama\""), "{html}");
        assert!(html.contains("value=\"wiki\" selected=true"), "{html}");
    }

    #[test]
    fn a_source_left_from_the_included_slite_driver_is_led_to_its_extension() {
        let html = render(|| {
            let config = use_signal(|| mounted_on("slite"));
            let installed = use_signal(Vec::new);
            rsx! { DriversPane { config, installed } }
        });
        assert!(
            html.contains("Add from arto-app/arto-driver-slite"),
            "{html}"
        );

        let html = render(|| {
            let config = use_signal(|| mounted_on("wiki"));
            let installed = use_signal(Vec::new);
            rsx! { DriversPane { config, installed } }
        });
        assert!(html.contains("is not installed"), "{html}");
        assert!(!html.contains("arto-app/arto-driver-slite"), "{html}");
    }

    #[test]
    fn a_source_whose_extension_is_installed_asks_for_nothing_more() {
        let html = render(|| {
            let config = use_signal(|| mounted_on("wiki"));
            let installed = use_signal(|| vec![wiki()]);
            rsx! { DriversPane { config, installed } }
        });
        assert!(!html.contains("is not installed"), "{html}");
    }

    #[test]
    fn custom_driver_help_explains_setup_and_includes_the_offline_protocol_reference() {
        let html = render(|| {
            let config = use_signal(Config::default);
            let mount = use_signal(|| new_mount(&[], None));
            rsx! {
                DriverCommand { config, mount }
                ProtocolReference {}
            }
        });
        assert!(html.contains("/absolute/path/to/my-driver"), "{html}");
        assert!(html.contains("Content-Length"), "{html}");
        assert!(html.contains("source/resolve"), "{html}");
        assert!(html.contains("protocolVersion"), "{html}");
        assert!(html.contains("workspace"), "{html}");
    }
}
