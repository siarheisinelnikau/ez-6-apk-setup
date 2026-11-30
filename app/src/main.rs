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
