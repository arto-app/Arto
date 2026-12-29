use super::registry::{Connection, Connector, OnChanged};
use super::Failure;
use crate::config::Mount;
use arto_driver::Client;
use arto_extension::Store;
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

/// Starts a driver as the program its mount names — an extension's, or the
/// reader's own command — speaking over the program's standard streams.
pub struct ProcessConnector;

impl Connector for ProcessConnector {
    fn connect(&self, mount: &Mount, on_changed: OnChanged) -> Result<Connection, Failure> {
        launch(mount, crate::extensions::store(), crate::drivers::read_key)?
            .start(&mount.id, on_changed)
    }
}

struct Launch {
    command: Command,
    settings: Value,
}

impl Launch {
    fn start(self, mount: &str, on_changed: OnChanged) -> Result<Connection, Failure> {
        let Self {
            mut command,
            settings,
        } = self;
        let not_started = |error: std::io::Error| Failure::NotStarted(error.to_string());
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // A console program started from a GUI app on Windows gets a console
        // window of its own, which flashes up for every driver started.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut process = command.spawn().map_err(not_started)?;
        let (Some(input), Some(output), Some(errors)) = (
            process.stdin.take(),
            process.stdout.take(),
            process.stderr.take(),
        ) else {
            let _ = process.kill();
            return Err(Failure::NotStarted(
                "the driver's standard streams could not be opened".to_string(),
            ));
        };
        let id = mount.to_string();
        std::thread::Builder::new()
            .name(format!("arto-mount-{id}-stderr"))
            .spawn(move || {
                for line in BufReader::new(errors).lines().map_while(Result::ok) {
                    tracing::info!(mount = %id, "{line}");
                }
            })
            .map_err(not_started)?;
        let client = Client::connect(BufReader::new(output), input, on_changed);
        Ok(Connection {
            client,
            settings,
            process: Some(Box::new(process)),
        })
    }
}

fn launch(
    mount: &Mount,
    extensions: &Store,
    secret_of: impl FnOnce(&str) -> Result<Option<String>, String>,
) -> Result<Launch, Failure> {
    let Some(id) = &mount.driver else {
        let (program, arguments) = mount
            .command
            .split_first()
            .ok_or_else(|| Failure::NotStarted("no command is configured".to_string()))?;
        let mut command = Command::new(program);
        command.args(arguments);
        return Ok(Launch {
            command,
            settings: mount.settings.clone(),
        });
    };
    let extension = extensions
        .get(id)
        .ok_or_else(|| Failure::NotInstalled(id.clone()))?;
    let settings = match extension.manifest.secret {
        Some(secret) => match secret_of(&mount.id).map_err(Failure::NotStarted)? {
            Some(value) => with_secret(&mount.settings, secret.setting, value)?,
            None => mount.settings.clone(),
        },
        None => mount.settings.clone(),
    };
    Ok(Launch {
        command: Command::new(extension.executable),
        settings,
    })
}

/// `settings` with the secret the reader saved, which stands over a value of
/// that name in the configuration.
fn with_secret(settings: &Value, name: String, secret: String) -> Result<Value, Failure> {
    let mut settings = match settings {
        Value::Null => serde_json::Map::new(),
        Value::Object(settings) => settings.clone(),
        _ => {
            return Err(Failure::NotStarted(
                "the driver's settings are not a JSON object".to_string(),
            ))
        }
    };
    settings.insert(name, Value::String(secret));
    Ok(Value::Object(settings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::fake;
    use serde_json::json;
    use tempfile::TempDir;

    fn extension_mount(driver: &str, settings: Value) -> Mount {
        Mount {
            driver: Some(driver.to_string()),
            command: Vec::new(),
            settings,
            ..crate::mounts::fake::mount("work")
        }
    }

    fn saved(mount: &str) -> Result<Option<String>, String> {
        assert_eq!(mount, "work");
        Ok(Some("s3cret".to_string()))
    }

    #[test]
    fn an_extension_is_started_without_arguments_and_told_its_secret_in_its_settings() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let installed = fake::install(&store, "wiki", true, b"program");

        for (configured, expected) in [
            (Value::Null, json!({"token": "s3cret"})),
            (
                json!({"space": "docs"}),
                json!({"space": "docs", "token": "s3cret"}),
            ),
            (json!({"token": "old"}), json!({"token": "s3cret"})),
        ] {
            let launch = launch(&extension_mount("wiki", configured), &store, saved).unwrap();
            assert_eq!(launch.command.get_program(), installed.executable);
            assert_eq!(launch.command.get_args().count(), 0);
            assert_eq!(launch.command.get_envs().count(), 0);
            assert_eq!(launch.settings, expected);
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_installed_extension_answers_and_reads_its_secret_from_the_protocol_alone() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        // A driver that writes down what it was given, and answers the
        // first request.
        let driver = indoc::indoc! {r#"
            #!/bin/sh
            printf '%s\n' "$#" > "$0.arguments"
            env > "$0.environment"
            read -r header
            read -r blank
            length=$(printf '%s' "$header" | tr -dc 0-9)
            body=$(dd bs=1 count="$length" 2>/dev/null)
            printf '%s' "$body" > "$0.request"
            id=$(printf '%s' "$body" | tr -d ' ' | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
            answer='{"jsonrpc":"2.0","id":'$id',"result":{"root":{"key":"","title":"Team","kind":"container"},"capabilities":{}}}'
            printf 'Content-Length: %s\r\n\r\n%s' "${#answer}" "$answer"
            cat > /dev/null
        "#};
        let installed = fake::install(&store, "wiki", true, driver.as_bytes());

        let mut connection = launch(&extension_mount("wiki", Value::Null), &store, saved)
            .unwrap()
            .start("work", Box::new(|_| {}))
            .unwrap();
        let answer = connection.client.initialize(connection.settings).unwrap();
        connection.client.exit();
        connection.process.as_mut().unwrap().wait();

        assert_eq!(answer.root.title, "Team");
        let wrote = |what: &str| {
            std::fs::read_to_string(format!("{}.{what}", installed.executable.display())).unwrap()
        };
        assert!(wrote("request").contains(r#""token":"s3cret""#));
        assert_eq!(wrote("arguments"), "0\n");
        assert!(!wrote("environment").contains("s3cret"));
    }

    #[test]
    fn an_extension_without_a_saved_secret_gets_its_settings_as_they_are() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        fake::install(&store, "wiki", true, b"program");
        let mount = extension_mount("wiki", json!({"tokenCommand": ["pass", "wiki"]}));
        let launch = launch(&mount, &store, |_| Ok(None)).unwrap();
        assert_eq!(launch.settings, mount.settings);
    }

    #[test]
    fn an_extension_that_takes_no_secret_is_not_given_one() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        fake::install(&store, "wiki", false, b"program");
        let launch = launch(&extension_mount("wiki", Value::Null), &store, |_| {
            panic!("the credential store was read")
        })
        .unwrap();
        assert_eq!(launch.settings, Value::Null);
    }

    #[test]
    fn a_mount_whose_extension_is_not_installed_says_which_one_it_needs() {
        let dir = TempDir::new().unwrap();
        let failure = launch(
            &extension_mount("slite", Value::Null),
            &Store::new(dir.path()),
            saved,
        )
        .err();
        assert_eq!(failure, Some(Failure::NotInstalled("slite".to_string())));
    }

    #[test]
    fn a_commands_arguments_are_not_interpreted_as_shell_input() {
        let dir = TempDir::new().unwrap();
        let mut mount = crate::mounts::fake::mount("wiki");
        mount.command = vec![
            "my-driver".into(),
            "two words".into(),
            "$(untrusted)".into(),
        ];
        let launch = launch(&mount, &Store::new(dir.path()), |_| {
            panic!("the credential store was read")
        })
        .unwrap();
        assert_eq!(launch.command.get_program(), "my-driver");
        assert_eq!(
            launch.command.get_args().collect::<Vec<_>>(),
            ["two words", "$(untrusted)"]
        );
    }
}
