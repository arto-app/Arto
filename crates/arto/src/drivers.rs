//! The secrets of mounted sources, kept outside the configuration, and the
//! check that a source can be reached.

const SERVICE: &str = "Arto driver API key";

fn entry(id: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, id).map_err(|error| error.to_string())
}

pub(crate) fn read_key(id: &str) -> Result<Option<String>, String> {
    match entry(id)?.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

pub(crate) async fn has_key(id: String) -> Result<bool, String> {
    blocking(move || read_key(&id).map(|key| key.is_some())).await
}

pub(crate) async fn store_key(id: String, key: String) -> Result<(), String> {
    blocking(move || {
        entry(&id)?
            .set_password(&key)
            .map_err(|error| error.to_string())?;
        crate::mounts::MOUNTS.restart(&id);
        Ok(())
    })
    .await
}

pub(crate) async fn forget_key(id: String) -> Result<(), String> {
    blocking(move || {
        match entry(&id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => {}
            Err(error) => return Err(error.to_string()),
        }
        crate::mounts::MOUNTS.restart(&id);
        Ok(())
    })
    .await
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
}

/// Test a definition without replacing live sources or retaining its process.
pub(crate) async fn check(mount: crate::config::Mount) -> Result<String, String> {
    blocking(move || {
        use crate::mounts::{reader_message, Connector, ProcessConnector};
        let mut connection = ProcessConnector
            .connect(&mount, Box::new(|_| {}))
            .map_err(|failure| reader_message(&failure))?;
        let answer = connection
            .client
            .initialize(connection.settings)
            .map(|answer| answer.root.title)
            .map_err(|error| error.to_string());
        connection.client.exit();
        // The connection check is over; even a driver that ignores exit
        // must not leave a process behind.
        if let Some(process) = &mut connection.process {
            process.kill();
            process.wait();
        }
        answer
    })
    .await
}
