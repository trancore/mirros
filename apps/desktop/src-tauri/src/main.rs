#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod cert;
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod jpeg;
#[cfg(windows)]
mod platform;

#[cfg(windows)]
fn main() {
    desktop::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The mirrors desktop app runs on Windows 11.");
}
