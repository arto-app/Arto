//! A release of a real driver, installed over HTTP from a server that lays
//! releases out as GitHub does, and run.
//!
//! It opens a port and needs the files of a release: run it in a throwaway
//! machine with `ARTO_TEST_RELEASE` naming a folder that holds
//! `arto-extension.json` and the programs it names. The driver has to ask the
//! service at its setting `apiUrl` when it starts, as Slite's does.

use arto_driver::Client;
use arto_extension::{current_target, Error, Http, Installed, Manifest, Releases, Store};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

const REPOSITORY: &str = "acme/driver";
const SECRET: &str = "not-a-real-secret";

#[derive(Clone, Default)]
struct Server {
    tag: Arc<Mutex<String>>,
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    /// The headers of what the driver asked its service.
    asked: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start(&self) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        let server = self.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let server = server.clone();
                std::thread::spawn(move || server.answer(stream));
            }
        });
        host
    }

    fn release(&self, tag: &str, manifest: &Value, program: &[u8]) {
        let asset = manifest["executables"][current_target()]["asset"]
            .as_str()
            .unwrap();
        let mut files = self.files.lock().unwrap();
        files.insert(
            format!("/files/{tag}/arto-extension.json"),
            manifest.to_string().into_bytes(),
        );
        files.insert(format!("/files/{tag}/{asset}"), program.to_vec());
        *self.tag.lock().unwrap() = tag.to_string();
    }

    fn answer(&self, mut stream: TcpStream) {
        let mut request = BufReader::new(stream.try_clone().unwrap());
        let mut first = String::new();
        request.read_line(&mut first).unwrap();
        let mut headers = String::new();
        while request.read_line(&mut headers).unwrap_or(0) > 2 {}
        let path = first.split(' ').nth(1).unwrap_or_default().to_string();
        let tag = self.tag.lock().unwrap().clone();
        let releases = format!("/{REPOSITORY}/releases");
        let (head, body) = if path.starts_with("/service/") {
            self.asked.lock().unwrap().push(headers);
            ("401 Unauthorized".to_string(), vec![])
        } else if path == format!("{releases}/latest") {
            (
                format!("302 Found\r\nLocation: {releases}/tag/{tag}"),
                vec![],
            )
        } else if path == format!("{releases}/tag/{tag}") {
            ("200 OK".to_string(), b"<html></html>".to_vec())
        } else if let Some(file) = path.strip_prefix(&format!("{releases}/download/")) {
            (format!("302 Found\r\nLocation: /files/{file}"), vec![])
        } else if let Some(bytes) = self.files.lock().unwrap().get(&path) {
            ("200 OK".to_string(), bytes.clone())
        } else {
            ("404 Not Found".to_string(), vec![])
        };
        let _ = write!(
            stream,
            "HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(&body);
    }
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// What the installed driver answers `initialize` with, or why it refused.
fn initialize(installed: &Installed, settings: Value) -> Result<String, String> {
    let mut process = Command::new(&installed.executable)
        .env_remove("SLITE_API_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let client = Client::connect(
        BufReader::new(process.stdout.take().unwrap()),
        process.stdin.take().unwrap(),
        |_| {},
    );
    let answer = client.initialize(settings);
    client.exit();
    process.wait().unwrap();
    answer
        .map(|answer| answer.root.title)
        .map_err(|error| error.to_string())
}

#[test]
#[ignore = "opens a port, and needs the files of a release in ARTO_TEST_RELEASE"]
fn a_released_driver_is_found_installed_run_updated_and_removed() {
    let release = PathBuf::from(std::env::var_os("ARTO_TEST_RELEASE").unwrap());
    let released = std::fs::read(release.join("arto-extension.json")).unwrap();
    let asset = Manifest::parse(&released)
        .unwrap()
        .executable()
        .unwrap()
        .asset
        .clone();
    let program = std::fs::read(release.join(asset)).unwrap();
    let mut manifest: Value = serde_json::from_slice(&released).unwrap();
    let id = manifest["id"].as_str().unwrap().to_string();
    let secret = manifest["secret"]["setting"].as_str().unwrap().to_string();

    let server = Server::default();
    let host = server.start();
    let releases = Releases::on(&host, Http::insecure());
    let repository = REPOSITORY.parse().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());

    server.release("v1", &manifest, &program);
    let first = store
        .install(&releases.latest(&repository).unwrap(), &releases)
        .unwrap();
    let service = format!("{host}/service");
    let unsigned = initialize(&first, json!({"apiUrl": service})).unwrap_err();
    assert!(server.asked.lock().unwrap().is_empty());
    let refused = initialize(&first, json!({"apiUrl": service, secret: SECRET})).unwrap_err();
    println!("without a secret: {unsigned}\nwith a refused one: {refused}");
    assert!(server.asked.lock().unwrap()[0].contains(SECRET));
    assert!(!refused.contains(SECRET));

    // Bytes after the end of a program do not change how it runs.
    let newer = [program.as_slice(), b"\n"].concat();
    manifest["version"] = json!("99.0.0");
    manifest["executables"][current_target()]["sha256"] = json!(sha256(&newer));
    server.release("v2", &manifest, &newer);
    let offer = releases.latest(&repository).unwrap();
    assert!(first.is_replaced_by(&offer));
    let second = store.install(&offer, &releases).unwrap();
    store.sweep(&id);
    assert!(!first.executable.exists());
    assert_eq!(
        initialize(&second, json!({"apiUrl": service})),
        Err(unsigned)
    );

    manifest["version"] = json!("100.0.0");
    manifest["executables"][current_target()]["sha256"] = json!(sha256(b"what was meant"));
    server.release("v3", &manifest, &newer);
    let broken = releases.latest(&repository).unwrap();
    assert_eq!(store.install(&broken, &releases), Err(Error::Corrupt));
    assert_eq!(store.get(&id), Some(second));

    assert!(Releases::on(&host, Http::secure())
        .latest(&repository)
        .is_err());

    store.remove(&id).unwrap();
    store.sweep(&id);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
