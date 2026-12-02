#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod connection;
#[cfg(windows)]
mod machine;
#[cfg(windows)]
mod model;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
mod setup;
#[cfg(windows)]
mod ui;
#[cfg(windows)]
mod update;

#[cfg(windows)]
fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.as_ref().encode_wide().chain(Some(0)).collect()
}

#[cfg(windows)]
fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args.next();
    if mode.as_deref() == Some("--connect-worker") {
        let code = args
            .next()
            .and_then(|s| s.parse().ok())
            .map(|pid| {
                if connection::worker(pid).is_ok() {
                    0
                } else {
                    1
                }
            })
            .unwrap_or(2);
        std::process::exit(code);
    }
    // Probes and profile checks run binaries next to the installed client. They
    // must use the same unprivileged identity as the GUI, including when a user
    // starts V2DPI from an administrator's shell.
    if !matches!(machine::elevated(), Ok(false)) {
        if !matches!(mode.as_deref(), Some("--probe" | "--find-servers")) {
            ui::show_error(std::ptr::null_mut(), "Откройте V2DPI от обычного пользователя. Права администратора запрашивает сетевой компонент.");
        }
        std::process::exit(1);
    }
    if mode.as_deref() == Some("--find-servers") {
        let run = || -> Option<()> {
            let exe = std::env::current_exe().ok()?;
            let data = settings::directory().ok()?;
            v2dpi_windows_network::finder(exe.parent()?, &data).ok()
        };
        std::process::exit(if run().is_some() { 0 } else { 1 });
    }
    if mode.as_deref() == Some("--probe") {
        std::process::exit(model::probe_worker());
    }
    if let Err(error) = ui::run(mode.as_deref() == Some("--background")) {
        ui::show_error(std::ptr::null_mut(), &error);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The Windows client requires Windows.");
}
