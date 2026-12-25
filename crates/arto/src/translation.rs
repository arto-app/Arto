//! Markdown preprocessing for the translation preset of Built-in.
pub(crate) mod markdown;

use arto_config::Translation;
use std::time::Duration;

pub(crate) use crate::builtin::Error;

/// The model identity and preprocessing rules are part of every cached answer.
pub(crate) const PIPELINE_ID: &str = "plamo-pfml3-paragraph-spans-v3";

pub(crate) async fn run(
    settings: &Translation,
    model: &str,
    source: &str,
    timeout: Duration,
) -> Result<String, Error> {
    let plan = markdown::Plan::new(source);
    if plan.texts.is_empty() {
        return Ok(source.to_string());
    }
    let texts = crate::builtin::complete(
        model,
        crate::builtin::Task::Translate(settings.direction.clone()),
        plan.texts.clone(),
        timeout,
    )
    .await?;
    plan.restore(&texts)
}
