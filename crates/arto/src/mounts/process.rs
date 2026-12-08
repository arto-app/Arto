use super::registry::{Connection, Connector, OnChanged};
use crate::config::{BuiltinDriver, Mount};
use arto_driver::Client;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

/// Starts a driver as the program its mount names, speaking over the
/// program's standard streams.
pub struct ProcessConnector;

impl Connector for ProcessConnector {
    fn connect(&self, mount: &Mount, on_changed: OnChanged) -> Result<Connection, String> {
        let mut command = driver_command(mount)?;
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
        let mut process = command.spawn().map_err(|error| error.to_string())?;
        let (Some(input), Some(output), Some(errors)) = (
            process.stdin.take(),
            process.stdout.take(),
            process.stderr.take(),
        ) else {
            let _ = process.kill();
            return Err("the driver's standard streams could not be opened".to_string());
        };
        let id = mount.id.clone();
        std::thread::Builder::new()
            .name(format!("arto-mount-{id}-stderr"))
            .spawn(move || {
                for line in BufReader::new(errors).lines().map_while(Result::ok) {
                    tracing::info!(mount = %id, "{line}");
                }
            })
            .map_err(|error| error.to_string())?;
        let client = Client::connect(BufReader::new(output), input, on_changed);
        Ok(Connection {
            client,
            process: Some(Box::new(process)),
        })
    }
}

fn driver_command(mount: &Mount) -> Result<Command, String> {
    if let Some(driver) = mount.driver {
        let mut command = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
        let name = match driver {
            BuiltinDriver::Slite => "slite",
        };
        command.args(["driver", name, "--mount", &mount.id]);
        Ok(command)
    } else {
        let (program, arguments) = mount
            .command
            .split_first()
            .ok_or_else(|| "no command is configured".to_string())?;
        let mut command = Command::new(program);
        command.args(arguments);
        Ok(command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_included_driver_uses_this_application_and_only_a_credential_reference() {
        let mut mount = crate::mounts::fake::mount("work-slite");
        mount.command.clear();
        mount.driver = Some(BuiltinDriver::Slite);
        let command = driver_command(&mount).unwrap();
        assert_eq!(command.get_program(), std::env::current_exe().unwrap());
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["driver", "slite", "--mount", "work-slite"]
        );
    }

    #[test]
    fn an_external_drivers_arguments_are_not_interpreted_as_shell_input() {
        let mut mount = crate::mounts::fake::mount("wiki");
        mount.command = vec![
            "my-driver".into(),
            "two words".into(),
            "$(untrusted)".into(),
        ];
        let command = driver_command(&mount).unwrap();
        assert_eq!(command.get_program(), "my-driver");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["two words", "$(untrusted)"]
        );
    }
}
