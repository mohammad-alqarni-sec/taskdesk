//! TaskDesk: one executable, several roles.
//!
//! * no arguments, `--autostart`: the resident monitor (or, in manual mode, just the UI)
//! * `--role ui|quick-add|monitor`: started by TaskDesk itself
//! * anything else: the command line, including `mcp`

mod assistants;
mod cli;
mod core;
mod monitor;
mod platform;
mod store;
mod ui;

use crate::core::{Error, Result, time};
use platform::shell;
use store::{Store, USER, data_dir, settings::Mode};
use windows::Win32::System::Console::GetConsoleProcessList;
use windows::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONERROR, MB_OK, MB_YESNO};

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let words: Vec<&str> = args.iter().map(|a| a.to_str().unwrap_or("\u{FFFD}")).collect();
    let result = match words.as_slice() {
        [] => window_role(|| start(true)),
        ["--autostart"] => window_role(|| start(false)),
        ["--role", "monitor"] => window_role(|| monitor::run(false)),
        ["--role", "monitor", "--show"] => window_role(|| monitor::run(true)),
        ["--role", "ui"] => window_role(|| ui::run(false)),
        ["--role", "ui", "--show"] => window_role(|| ui::run(true)),
        ["--role", "quick-add"] => window_role(ui::quick_add::run),
        _ => std::process::exit(cli::run(args)),
    };
    if let Err(e) = result {
        shell::message(None, &e.to_string(), MB_OK | MB_ICONERROR);
        std::process::exit(1);
    }
}

/// Window processes have no console, so an internal failure is written to a local file.
fn window_role(f: impl FnOnce() -> Result<()>) -> Result<()> {
    std::panic::set_hook(Box::new(|info| {
        let text = format!("{} TaskDesk {}: {info}\n", time::iso(time::now_ms()), env!("CARGO_PKG_VERSION"));
        let _ = std::fs::write(data_dir().join("last-crash.txt"), text);
    }));
    f()
}

fn start(show: bool) -> Result<()> {
    let mode = check_store()?;
    // From a terminal the resident process must not hold on to it.
    let mut ids = [0u32; 2];
    // SAFETY: the buffer length is passed through the slice.
    let in_console = unsafe { GetConsoleProcessList(&mut ids) } > 0;
    let (role, run): (&str, fn(bool) -> Result<()>) =
        if mode == Mode::Manual { ("ui", ui::run) } else { ("monitor", monitor::run) };
    if !in_console {
        return run(show);
    }
    let args = ["--role", role, "--show"];
    shell::spawn(if show { &args } else { &args[..2] }).map(drop)
}

/// Opens the database before anything is shown, and offers a backup if it is damaged.
fn check_store() -> Result<Mode> {
    let dir = data_dir();
    let open = || Store::open(&dir, USER).and_then(|s| s.settings()).map(|s| s.mode);
    let error = match open() {
        Ok(mode) => return Ok(mode),
        Err(e) => e,
    };
    if shell::is_restricted() {
        return Err(Error::System(format!(
            "Windows started TaskDesk with reduced rights because of the folder it is in, so it cannot save tasks.\n\n\
             Copy TaskDesk.exe to another folder, or run Install-TaskDesk.ps1, and start it from there.\n\nFolder: {}",
            std::env::current_exe().ok().and_then(|p| Some(p.parent()?.display().to_string())).unwrap_or_default()
        )));
    }
    let damaged = matches!(&error, Error::Storage(e) if matches!(
        e.sqlite_error_code(),
        Some(rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt)
    ));
    let backup = store::backup::list(&dir)?.into_iter().next();
    if let (true, Some(b)) = (damaged, backup) {
        let when = time::friendly(b.at, time::now_ms());
        let text = format!(
            "The task database is damaged.\n\nRestore the newest healthy backup ({when})? The damaged file is kept beside it."
        );
        if shell::message(None, &text, MB_YESNO | MB_ICONERROR) == IDYES {
            store::backup::recover(&dir)?;
            return open();
        }
    }
    Err(error)
}
