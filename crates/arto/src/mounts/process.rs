use super::registry::{Connection, Connector, OnChanged};
use crate::config::Mount;
use arto_driver::Client;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

/// Starts a driver as the program its mount names, speaking over the
/// program's standard streams.
pub struct ProcessConnector;

impl Connector for ProcessConnector {
    fn connect(&self, mount: &Mount, on_changed: OnChanged) -> Result<Connection, String> {
        let (program, arguments) = mount
            .command
            .split_first()
            .ok_or_else(|| "no command is configured".to_string())?;
        let mut command = Command::new(program);
        command
            .args(arguments)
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
        let mut process = command
            .spawn()
            .map_err(|error| format!("{program}: {error}"))?;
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
