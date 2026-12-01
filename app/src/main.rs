//! EZ-6 APK Setup: a Windows window that installs APKs on a Mazda EZ-6 head
//! unit over ADB, and opens the head unit's own settings for the language and
//! the time zone.
//!
//! The crate is a binary with no console: a failure is reported through the
//! exit code and whatever the window managed to log, so nothing in here is
//! allowed to panic on an answer from the head unit.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adb;
mod apk;
mod app;
mod appearance;
mod canvas;
mod http;
mod maintenance;
mod model;
mod pin;
mod removal;
mod ui;
mod updates;

fn main() -> std::process::ExitCode {
    if let Err(error) = app::run() {
        eprintln!("{error:#}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
