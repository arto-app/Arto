//! `arto-driver-slite`: started by Arto for a mount, never by hand.

use arto_driver_slite::SliteDriver;
use std::io::BufReader;

fn main() {
    if std::env::args()
        .nth(1)
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        println!(
            "arto-driver-slite: brings a Slite workspace into Arto.\n\n\
             Arto starts it for a mount and talks to it over standard input and output;\n\
             it is not run by hand. Configure a mount in Arto's config.json with\n\
             \"command\": [\"arto-driver-slite\"] and, under \"settings\", an \"apiKeyCommand\"\n\
             that prints a Slite API key (or set SLITE_API_KEY)."
        );
        return;
    }
    // Standard output carries the protocol, so the log goes to standard
    // error, which Arto keeps.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let input = BufReader::new(std::io::stdin());
    if let Err(error) = arto_driver::serve(SliteDriver::new(), input, std::io::stdout()) {
        tracing::error!(%error, "The connection to Arto broke");
        std::process::exit(1);
    }
}
