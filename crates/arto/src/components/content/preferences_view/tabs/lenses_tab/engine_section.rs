//! The engine the Built-in lenses run on: which one is added, what it said
//! of this computer, and where it runs its models.

use crate::builtin::engine::{first_engine, Probe};
use crate::components::content::preferences_view::form_controls::{ChoiceItem, ChoiceRow};
use crate::components::content::preferences_view::tabs::drivers_tab::extensions::Finder;
use crate::config::{BuiltinDevice, Config};
use arto_extension::Installed;
use dioxus::prelude::*;
use rust_i18n::t;

#[component]
pub(super) fn EngineSection(
    mut config: Signal<Config>,
    installed: Signal<Vec<Installed>>,
) -> Element {
    let engine = first_engine(&installed.read()).cloned();
    let status = engine.as_ref().map(status);
    let unsupported = engine
        .as_ref()
        .and_then(Probe::of)
        .and_then(|probe| probe.unsupported().map(str::to_string));
    let device = config.read().builtin.device;

    rsx! {
        h3 { class: "preference-section-title", {t!("builtin.engine.title").to_string()} }
        p { class: "preference-description", {t!("builtin.engine.description").to_string()} }
        if let Some(status) = status {
            p { class: "preference-description engine-status", "{status}" }
        } else {
            p { class: "lens-field-hint", {t!("builtin.engine.missing").to_string()} }
            Finder { config, installed, repository: crate::extensions::ENGINE_REPOSITORY.to_string() }
        }
        if let Some(reason) = unsupported {
            p { role: "alert", class: "lens-field-hint lens-field-error",
                {t!("builtin.engine.unsupported", reason = reason).to_string()}
            }
        }
        ChoiceRow {
            name: "builtin-device",
            label: t!("builtin.engine.device.label").to_string(),
            description: t!("builtin.engine.device.description").to_string(),
            options: vec![
                ChoiceItem { value: BuiltinDevice::Auto, label: t!("builtin.engine.device.auto").to_string() },
                ChoiceItem { value: BuiltinDevice::Cpu, label: t!("builtin.engine.device.cpu").to_string() },
            ],
            selected: device,
            on_change: move |device| config.write().builtin.device = device,
            shipped: Some(BuiltinDevice::default()),
        }
    }
}

/// The engine's name and version, and the backend it said it runs on once
/// it has been started.
fn status(engine: &Installed) -> String {
    let manifest = &engine.manifest;
    match Probe::of(engine) {
        Some(Probe::Ready(result)) => t!(
            "builtin.engine.installed",
            name = manifest.name,
            version = manifest.version,
            backend = result.engine.backend
        )
        .into_owned(),
        _ => format!("{} {}", manifest.name, manifest.version),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::fake;
    use arto_engine::{EngineInfo, InitializeResult, CPU_UNSUPPORTED};
    use arto_extension::Store;

    fn render(app: fn() -> Element) -> String {
        let mut dom = VirtualDom::new(app);
        dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    #[test]
    fn without_an_engine_the_section_offers_the_one_arto_knows() {
        let html = render(|| {
            let config = use_signal(Config::default);
            let installed = use_signal(Vec::new);
            rsx! { EngineSection { config, installed } }
        });
        assert!(
            html.contains(crate::extensions::ENGINE_REPOSITORY),
            "{html}"
        );
        assert!(html.contains("builtin-device"), "{html}");
    }

    #[test]
    fn an_engine_that_was_probed_is_named_with_its_backend() {
        let html = render(|| {
            let config = use_signal(Config::default);
            let installed = use_signal(|| {
                let dir = tempfile::tempdir().unwrap();
                let store = Store::new(dir.path());
                let installed = fake::install_engine(&store, "llama", b"program");
                let probe = Probe::Ready(InitializeResult {
                    engine: EngineInfo {
                        name: "llama".to_string(),
                        version: "1.0.0".to_string(),
                        backend: "Metal".to_string(),
                    },
                    capabilities: Default::default(),
                    devices: Vec::new(),
                });
                store
                    .annotate(&installed, serde_json::to_value(&probe).unwrap())
                    .unwrap();
                store.installed()
            });
            rsx! { EngineSection { config, installed } }
        });
        assert!(html.contains("Metal"), "{html}");
        assert!(
            !html.contains(crate::extensions::ENGINE_REPOSITORY),
            "{html}"
        );
    }

    #[test]
    fn an_engine_this_computer_cannot_run_says_why() {
        let html = render(|| {
            let config = use_signal(Config::default);
            let installed = use_signal(|| {
                let dir = tempfile::tempdir().unwrap();
                let store = Store::new(dir.path());
                let installed = fake::install_engine(&store, "llama", b"program");
                let probe = Probe::Refused {
                    code: CPU_UNSUPPORTED,
                    message: "no dotprod".to_string(),
                };
                store
                    .annotate(&installed, serde_json::to_value(&probe).unwrap())
                    .unwrap();
                store.installed()
            });
            rsx! { EngineSection { config, installed } }
        });
        assert!(html.contains("no dotprod"), "{html}");
        assert!(html.contains("role=\"alert\""), "{html}");
    }
}
