//! Owns the app's per-profile lease and activates the window on relaunch.

use std::{
    fs::File,
    ptr::null,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        PostMessageW, SetForegroundWindow, ShowWindow, SW_RESTORE, WM_APP,
    },
};

use crate::{
    http::wide,
    model::{data_dir, try_instance_lease},
};

pub(super) const ACTIVATE: u32 = WM_APP + 3;
const CLASS: &str = "MazdaEZ6Installer.Window";

// Let a cold primary register its window or a closing primary release its lease.
const STARTUP_GRACE: Duration = Duration::from_secs(2);
const STARTUP_POLL: Duration = Duration::from_millis(40);

pub(super) fn acquire() -> Result<Option<File>> {
    let Some(lease) = try_instance_lease().context("Acquire the application instance lease")?
    else {
        return acquire_after_contention();
    };
    Ok(Some(lease))
}

fn acquire_after_contention() -> Result<Option<File>> {
    let class = window_class();
    let deadline = Instant::now() + STARTUP_GRACE;
    loop {
        if request_activation(&class) || Instant::now() >= deadline {
            return Ok(None);
        }
        thread::sleep(STARTUP_POLL);
        if let Some(lease) =
            try_instance_lease().context("Acquire the application instance lease")?
        {
            return Ok(Some(lease));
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
