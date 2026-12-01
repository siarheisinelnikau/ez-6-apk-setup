//! Owns the app's per-profile lease and activates the window on relaunch.

use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::fs::OpenOptionsExt,
    path::Path,
    ptr::null,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use windows_sys::Win32::{
    Foundation::{ERROR_SHARING_VIOLATION, HWND},
    UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        PostMessageW, SetForegroundWindow, ShowWindow, SW_RESTORE, WM_APP,
    },
};

use crate::{http::wide, model::data_dir};

pub(super) const ACTIVATE: u32 = WM_APP + 3;
const CLASS: &str = "MazdaEZ6Installer.Window";

// Let a cold primary register its window or a closing primary release its lease.
const STARTUP_GRACE: Duration = Duration::from_secs(2);
const STARTUP_POLL: Duration = Duration::from_millis(40);

pub(super) fn acquire() -> Result<Option<File>> {
    let profile = data_dir();
    fs::create_dir_all(&profile).context("Create the application data directory")?;
    let path = profile.join("instance.lock");
    let class = window_class();
    let deadline = Instant::now() + STARTUP_GRACE;
    loop {
        match open_lease(&path) {
            Ok(file) => return Ok(Some(file)),
            Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => {
                if request_activation(&class) || Instant::now() >= deadline {
                    return Ok(None);
                }
                thread::sleep(STARTUP_POLL);
            }
            Err(error) => return Err(error).context("Acquire the application instance lease"),
        }
    }
}

pub(super) fn window_class() -> Vec<u16> {
    // Match activation to the same data profile as the lease, including when
    // a developer has a separate profile open on the same desktop.
    let profile = data_dir();
    let profile = profile.canonicalize().unwrap_or(profile);
    let id = Sha256::digest(profile.as_os_str().as_encoded_bytes());
    wide(&format!("{CLASS}.{id:x}"))
}

fn open_lease(path: &Path) -> io::Result<File> {
    // Windows refuses other opens until this handle closes, even if the primary
    // is terminated. Keeping the empty file never keeps the application locked.
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(path)
}

fn request_activation(class: &[u16]) -> bool {
    // SAFETY: class is NUL-terminated. Window APIs tolerate a window going away
    // between lookup and posting. The asynchronous message carries no pointers.
    unsafe {
        let window = FindWindowW(class.as_ptr(), null());
        if window.is_null() || IsWindowVisible(window) == 0 {
            return false;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(window, &mut pid);
        if pid == 0 {
            return false;
        }
        AllowSetForegroundWindow(pid);
        PostMessageW(window, ACTIVATE, 0, 0) != 0
    }
}

pub(super) fn activate(window: HWND) {
    // SAFETY: called by the window procedure on the thread that owns window.
    unsafe {
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
        SetForegroundWindow(window);
    }
}
