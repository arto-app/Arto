// Windows decides at link time whether a program owns a console, and neither
// answer suits both ways Arto is run — so the binary is built twice and the
// `windows-console` feature is the switch.
//
// Off, the default, is the GUI-subsystem build that `dx bundle` packages. A
// document opened from Explorer, a file association or the Start menu shows
// the window and nothing else; a console-subsystem image would put a command
// prompt behind it for as long as Arto runs.
//
// On is the console-subsystem build behind the single-file download, which is
// what people run from a terminal. Only for such an image does a shell wait
// for the program, and waiting is what `arto page > page.html` finishing
// before the next command reads the file, `--wait-ready` holding a script
// until the window has drawn, and reading the exit code all rest on.
#![cfg_attr(
    all(windows, not(feature = "windows-console")),
    windows_subsystem = "windows"
)]

use arto::cli::{parse_position, parse_size, CliInvocation, CliOpenMode};
use arto_lsp::{WindowExtent, WindowOptions, WindowPoint};
use arto_page::cli::ThemeArg;
use clap::{Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

const VERSION: &str = concat!(
    env!("ARTO_BUILD_VERSION"),
    " (",
    compile_time::datetime_str!(),
    ")",
);

#[derive(Debug, Clone, Copy, ValueEnum)]
enum OpenModeArg {
    /// Reuse a visible window on the cursor's current screen
    Screen,
    /// Always create a new window
    New,
}

/// Arto — the Art of Reading Markdown
#[derive(Parser, Debug)]
#[command(
    version = VERSION,
    about,
    long_about = "Arto — the Art of Reading Markdown\n\n\
        A desktop app for reading Markdown, locally and offline.\n\n\
        Arto runs as a single instance — if already running, paths are sent\n\
        to the existing process instead of launching a new one.\n\n\
        --position, --size and --theme apply to the window --open selects,\n\
        whether that window is reused or created, and whether or not any\n\
        paths were named; --wait-ready then holds the command until that\n\
        window has drawn what it was given.",
    after_long_help = "Examples:\n\
        \x20 arto                     Launch Arto (shows welcome screen)\n\
        \x20 arto README.md           Open a specific file\n\
        \x20 arto --open=screen README.md\n\
        \x20 arto --open=new README.md\n\
        \x20 arto --behind README.md  Open without taking the focus\n\
        \x20 arto --directory=. README.md\n\
        \x20 arto --position=120,120 --size=1400,920 README.md\n\
        \x20 arto --theme=light --wait-ready README.md\n\
        \x20 arto --open=new --position=80,64 --size=1400,920 --theme=dark --wait-ready\n\
        \x20 arto docs/               Open a directory in the file explorer\n\
        \x20 arto file1.md file2.md   Open each file in its own window\n\
        \x20 arto page README.md      Print README.md as a self-contained HTML page\n\
        \x20 arto mcp --allow=.        Let an agent show files under . in Arto (MCP over stdio)",
    // Subcommands and the open-paths form are exclusive, so `arto page` is
    // never mistaken for a request to open a file called `page` (use
    // `arto ./page` for that).
    args_conflicts_with_subcommands = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// Open target selection mode (default: use fileOpen setting from config.json)
    #[arg(long, value_enum)]
    open: Option<OpenModeArg>,
    /// Open without activating Arto, leaving the focus where it is
    #[arg(long)]
    behind: bool,
    /// Root directory for the file explorer sidebar
    #[arg(long)]
    directory: Option<PathBuf>,
    /// Place the window at these screen coordinates, as X,Y
    #[arg(long, value_name = "X,Y", value_parser = parse_position, allow_hyphen_values = true)]
    position: Option<WindowPoint>,
    /// Give the window this size, as WIDTH,HEIGHT
    #[arg(long, value_name = "WIDTH,HEIGHT", value_parser = parse_size)]
    size: Option<WindowExtent>,
    /// Theme for this invocation, overriding the configured one
    #[arg(long, value_enum)]
    theme: Option<ThemeArg>,
    /// Return only once the window has drawn the document.
    ///
    /// Exits non-zero if it does not draw in time, so a script can tell the
    /// difference rather than photographing a blank window.
    ///
    /// Applies when Arto is already running and this invocation hands its
    /// request over. A launch that starts Arto itself becomes the app and
    /// runs until it is quit, with or without this flag.
    #[arg(long)]
    wait_ready: bool,
    /// The process this launch replaces, when Arto restarts itself; the new
    /// instance waits for it to exit before starting.
    #[arg(long = arto::relaunch::AFTER_EXIT_OF, value_name = "PID", hide = true)]
    after_exit_of: Option<u32>,
    /// Files or directories to open
    #[arg()]
    paths: Vec<PathBuf>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run an included document driver over standard input/output
    Driver {
        #[arg(value_enum)]
        name: DriverName,
        /// The configured source whose credential to read
        #[arg(long)]
        mount: String,
    },
    /// Render a Markdown file into a self-contained HTML page
    Page(arto_page::cli::PageArgs),
    /// Serve the Model Context Protocol on standard I/O, so an agent can show
    /// files in Arto and read where the reader is
    Mcp(arto_mcp::cli::McpArgs),
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum DriverName {
    Slite,
}

/// Hide the console window of a launch that came from no terminal.
///
/// The console-subsystem build is the one people download as a single file,
/// and double-clicking it is as ordinary as running it from a terminal.
/// Windows gives such a launch a console of its own, and leaves its window on
/// screen behind the document for as long as Arto runs.
///
/// A console holding no other process is exactly that launch: a terminal's
/// console holds the shell as well, and its window is the terminal the reader
/// is working in. The window is hidden rather than the console freed, so the
/// standard handles stay valid — a diagnostic printed after a `FreeConsole`
/// is a panic rather than a message.
#[cfg(windows)]
fn hide_unshared_console_window() {
    use windows_sys::Win32::System::Console::{GetConsoleProcessList, GetConsoleWindow};
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};

    // The call answers how many processes share the console, whatever the
    // buffer holds, so two slots are enough to tell "only Arto" from "more".
    let mut attached = [0u32; 2];
    if unsafe { GetConsoleProcessList(attached.as_mut_ptr(), attached.len() as u32) } != 1 {
        return;
    }

    let console = unsafe { GetConsoleWindow() };
    if !console.is_null() {
        unsafe { ShowWindow(console, SW_HIDE) };
    }
}

fn main() {
    #[cfg(windows)]
    hide_unshared_console_window();

    // Re-exec with the canonical path if launched via a symlink.
    //
    // On macOS, `current_exe()` uses `_NSGetExecutablePath` which may return the
    // symlink path (e.g., /opt/homebrew/bin/arto) instead of the real binary
    // inside the .app bundle. Dioxus's asset resolver (`get_asset_root()`) then
    // computes the wrong Resources directory, causing CSS/JS to fail to load.
    //
    // Linux is unaffected because `current_exe()` reads `/proc/self/exe` which
    // always resolves symlinks.
    //
    // See: https://github.com/arto-app/Arto/issues/121
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::process::CommandExt;
        if let Ok(exe) = std::env::current_exe() {
            if let Ok(canonical) = exe.canonicalize() {
                if exe != canonical {
                    let err = std::process::Command::new(&canonical)
                        .args(std::env::args_os().skip(1))
                        .exec();
                    eprintln!(
                        "Failed to re-exec with canonical path (from {} to {}): {err}",
                        exe.display(),
                        canonical.display(),
                    );
                    std::process::exit(1);
                }
            }
        }
    }

    let cli = Cli::parse();

    // Subcommands run to completion here, before any of the single-instance
    // machinery: rendering a page must not be forwarded to a running Arto.
    match cli.command {
        Some(Command::Driver {
            name: DriverName::Slite,
            mount,
        }) => {
            if let Err(error) = arto::drivers::serve(arto_config::BuiltinDriver::Slite, &mount) {
                eprintln!("arto driver: {error}");
                std::process::exit(1);
            }
            return;
        }
        Some(Command::Page(args)) => {
            if let Err(err) = arto_page::cli::run(&args) {
                eprintln!("arto page: {}", arto_page::cli::cause_chain(&err));
                std::process::exit(1);
            }
            return;
        }
        // A client of the running Arto, never one itself: it talks to
        // whatever instance is up, and starts one only when asked to open.
        Some(Command::Mcp(args)) => {
            let client_info = arto_lsp::PeerInfo {
                name: "arto mcp".to_string(),
                version: Some(env!("ARTO_BUILD_VERSION").to_string()),
            };
            if let Err(err) = arto_mcp::cli::run(&args, client_info) {
                eprintln!("arto mcp: {err}");
                std::process::exit(1);
            }
            return;
        }
        None => {}
    }

    let open_mode = match cli.open {
        Some(OpenModeArg::Screen) => CliOpenMode::CurrentScreen,
        Some(OpenModeArg::New) => CliOpenMode::NewWindow,
        None => CliOpenMode::Config,
    };

    if let Some(pid) = cli.after_exit_of {
        arto::relaunch::wait_for_exit(pid);
    }

    let invocation = CliInvocation {
        paths: cli.paths,
        directory: cli.directory,
        open_mode,
        behind: cli.behind,
        window: WindowOptions {
            position: cli.position,
            size: cli.size,
            theme: cli.theme.map(arto_config::Theme::from),
        },
        wait_ready: cli.wait_ready,
    };

    if let arto::RunResult::HandedOver(status) = arto::run(invocation) {
        std::process::exit(status);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_included_driver_is_dispatched_before_gui_startup() {
        let cli = Cli::try_parse_from(["arto", "driver", "slite", "--mount", "work"]).unwrap();
        assert!(
            matches!(cli.command, Some(Command::Driver { name: DriverName::Slite, mount }) if mount == "work")
        );
        assert!(Cli::try_parse_from(["arto", "driver", "slite"]).is_err());
    }
}
