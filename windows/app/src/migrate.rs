// Entry point expected by the portable 0.1.10/0.1.12 ZIP updater and old shortcuts.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod setup;

#[cfg(windows)]
fn migrate() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let hash = option_env!("V2DPI_MSI_SHA256")
        .ok_or_else(|| std::io::Error::other("Не задана контрольная сумма установщика"))?;
    let status = setup::installer(
        &exe.with_file_name(setup::MSI),
        hash,
        option_env!("V2DPI_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")),
    )?
    .env("V2DPI_LEGACY_EXE", &exe)
    .env(
        "V2DPI_BACKGROUND",
        if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--background")) {
            "1"
        } else {
            "0"
        },
    )
    .status()?;
    // The setup script displays installation errors itself.
    std::process::exit(status.code().unwrap_or(1));
}

#[cfg(windows)]
fn main() {
    if let Err(error) = migrate() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR};
        let text: Vec<u16> = error.to_string().encode_utf16().chain(Some(0)).collect();
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                windows_sys::w!("V2DPI"),
                MB_ICONERROR,
            );
        }
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {}
