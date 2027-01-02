//! `master-mixer-tray`: the icon in the taskbar of the mixer's own computer. It shows how the
//! mixer is, opens its page, and switches it on and off. Its end is not the mixer's.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod windows;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    windows::main()
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("master-mixer-tray runs on Windows only");
    std::process::ExitCode::FAILURE
}
