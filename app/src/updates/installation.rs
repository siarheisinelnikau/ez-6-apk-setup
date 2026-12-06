//! Owns the staged files, executable replacement, and startup acknowledgement.

use super::MAX_EXE;
use crate::model::{data_dir, try_file_lease, try_instance_lease};
use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus},
    ptr::null,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0},
    Storage::FileSystem::ReplaceFileW,
    System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
};

// Let Windows release the old executable and give the new workspace time to draw.
const EXIT_TIMEOUT_MS: u32 = 20_000;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const WINDOW_SLOT_TIMEOUT: Duration = Duration::from_secs(2);
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(40);

pub struct StagedUpdate {
    installed: PathBuf,
    session: String,
    checksum: String,
    payload: TemporaryFile,
    helper: TemporaryFile,
}

impl StagedUpdate {
    pub(super) fn prepare(
        checksum: &str,
        write_payload: impl FnOnce(&mut File) -> Result<()>,
    ) -> Result<Self> {
        let installed = std::env::current_exe()?;
        let session = format!(
            "{:x}-{:x}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        );
        let helper = helper_path(&session);
        fs::create_dir_all(helper.parent().context("Invalid update helper path")?)?;
        let (payload, mut output) =
            TemporaryFile::create(sibling(&installed, &session, "pending")?)?;
        write_payload(&mut output)?;
        output.sync_all()?;
        drop(output);
        verify(&payload.path, checksum)?;
        let (helper, mut output) = TemporaryFile::create(helper)?;
        io::copy(&mut File::open(&installed)?, &mut output)?;
        output.sync_all()?;
        drop(output);
        Ok(Self {
            installed,
            session,
            checksum: checksum.to_owned(),
            payload,
            helper,
        })
    }

    pub fn start(mut self) -> Result<()> {
        Command::new(&self.helper.path)
            .arg("--apply-update")
            .arg(&self.installed)
            .arg(&self.session)
            .arg(std::process::id().to_string())
            .arg(&self.checksum)
            .spawn()
            .context("Start the update helper")?;
        self.payload.keep = true;
        self.helper.keep = true;
        Ok(())
    }
}

struct TemporaryFile {
    path: PathBuf,
    keep: bool,
}

impl TemporaryFile {
    fn create(path: PathBuf) -> io::Result<(Self, File)> {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok((Self { path, keep: false }, file))
    }
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub struct Restart {
    session: String,
    ready: PathBuf,
}

impl Restart {
    pub fn new(session: String) -> Result<Self> {
        ensure!(valid_key(&session), "Invalid update session");
        let installed = std::env::current_exe()?;
        ensure!(
            restart_in_progress()? && sibling(&installed, &session, "backup")?.is_file(),
            "No matching update is being applied"
        );
        let ready = sibling(&installed, &session, "ready")?;
        Ok(Self { session, ready })
    }

    pub fn confirm(self) -> Result<()> {
        // Creating this marker is atomic. An empty marker is sufficient because
        // the name belongs to one replacement and is removed by its helper.
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&self.ready)
            .context("Confirm the updated workspace is ready")?;
        cleanup_after_helper(self.session, None);
        Ok(())
    }
}

fn update_lease() -> io::Result<Option<File>> {
    try_file_lease(&data_dir().join("update.lock"))
}

pub fn restart_in_progress() -> Result<bool> {
    Ok(update_lease()
        .context("Check whether an update is being applied")?
        .is_none())
}

pub fn apply(installed: &Path, key: &str, pid: u32, hash: &str) -> Result<()> {
    ensure!(
        valid_key(key)
            && pid != 0
            && std::env::current_exe()?.canonicalize()? == helper_path(key).canonicalize()?
            && installed.is_absolute()
            && installed
                .extension()
                .is_some_and(|value| value.eq_ignore_ascii_case("exe")),
        "Invalid update session"
    );
    let payload = TemporaryFile {
        path: sibling(installed, key, "pending")?,
        keep: false,
    };
    let backup = sibling(installed, key, "backup")?;
    let ready = TemporaryFile {
        path: sibling(installed, key, "ready")?,
        keep: false,
    };
    let update_lease = update_lease()?.context("Another update is already being applied")?;
    wait_for_previous(pid)?;

    // Exclude a normal launch that won the instance lease before our update
    // lease was acquired. New normal launches observe the update lease and exit.
    let window_slot = claim_window_slot()?;
    let replaced = verify(&payload.path, hash).and_then(|()| {
        replace(installed, &payload.path, Some(&backup)).context("Replace the installed executable")
    });
    drop(window_slot);

    let result = replaced.and_then(|()| start_replacement(installed, key, &ready.path));
    let reason = match result {
        Ok(Startup::Ready) => {
            let _ = fs::remove_file(&backup);
            return Ok(());
        }
        Ok(Startup::Closed) => None,
        Err(error) => Some(format!("{error:#}")),
    };
    let restore = (|| -> Result<()> {
        let _window_slot = claim_window_slot()?;
        restore_backup(installed, &backup)
    })();
    restore.with_context(|| {
        let reason = reason
            .as_deref()
            .unwrap_or("The updated app closed before it was ready");
        format!(
            "The update failed ({reason}). Recover the previous executable at {}",
            backup.display()
        )
    })?;
    drop(update_lease);
    if let Some(reason) = reason {
        Command::new(installed)
            .arg("--update-failed")
            .arg(key)
            .arg(&reason)
            .spawn()
            .with_context(|| format!("The update failed ({reason}). Reopen the application."))?;
    }
    Ok(())
}

fn claim_window_slot() -> Result<File> {
    let deadline = Instant::now() + WINDOW_SLOT_TIMEOUT;
    loop {
        if let Some(slot) = try_instance_lease()? {
            return Ok(slot);
        }
        ensure!(
            Instant::now() < deadline,
            "The application is already running"
        );
        thread::sleep(POLL_INTERVAL);
    }
}

fn wait_for_previous(pid: u32) -> Result<()> {
    // SAFETY: OpenProcess returns a handle owned here. It remains valid for the wait.
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if process.is_null() {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            return Ok(()); // The process has already exited.
        }
        return Err(error).context("Open the previous application process");
    }
    // SAFETY: the handle came from OpenProcess and is closed exactly once below.
    let wait = unsafe {
        let wait = WaitForSingleObject(process, EXIT_TIMEOUT_MS);
        CloseHandle(process);
        wait
    };
    ensure!(
        wait == WAIT_OBJECT_0,
        "The previous application did not exit"
    );
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum Startup {
    Ready,
    Closed,
}

fn start_replacement(installed: &Path, key: &str, ready: &Path) -> Result<Startup> {
    let mut child = Command::new(installed)
        .arg("--finish-update")
        .arg(key)
        .spawn()
        .context("Start the new version")?;
    let result = wait_for_startup(ready, Instant::now() + STARTUP_TIMEOUT, || child.try_wait());
    if let Err(error) = &result {
        stop_replacement(&mut child).with_context(|| format!("{error:#}"))?;
    }
    result
}

fn wait_for_startup(
    ready: &Path,
    deadline: Instant,
    mut child_status: impl FnMut() -> io::Result<Option<ExitStatus>>,
) -> Result<Startup> {
    loop {
        if ready.try_exists()? {
            return Ok(Startup::Ready);
        }
        if let Some(status) = child_status()? {
            // The marker could have appeared between the first check and exit.
            if ready.try_exists()? {
                return Ok(Startup::Ready);
            }
            ensure!(
                status.success(),
                "The new version exited before its workspace was ready ({status})"
            );
            return Ok(Startup::Closed);
        }
        ensure!(
            Instant::now() < deadline,
            "The new version did not open its workspace in time"
        );
        thread::sleep(POLL_INTERVAL);
    }
}

fn stop_replacement(child: &mut Child) -> Result<()> {
    if child.try_wait()?.is_none() {
        if let Err(error) = child.kill() {
            if child.try_wait()?.is_none() {
                return Err(error).context("Stop the unsuccessful update process");
            }
        }
        let deadline = Instant::now() + STOP_TIMEOUT;
        while child.try_wait()?.is_none() {
            ensure!(
                Instant::now() < deadline,
                "The unsuccessful update process did not exit"
            );
            thread::sleep(POLL_INTERVAL);
        }
    }
    Ok(())
}

pub fn cleanup(key: &str) {
    // Called by legacy update helpers, and after the current helper restores
    // the old version. In those cases the backup no longer needs to be kept.
    if valid_key(key) {
        let files = std::env::current_exe()
            .ok()
            .map(|exe| [sibling(&exe, key, "pending"), sibling(&exe, key, "backup")]);
        cleanup_after_helper(key.to_owned(), files);
    }
}

fn cleanup_after_helper(session: String, files: Option<[Result<PathBuf>; 2]>) {
    let helper = helper_path(&session);
    let _ = thread::Builder::new().spawn(move || {
        // The helper's image cannot be deleted while the helper is exiting.
        for _ in 0..20 {
            if fs::remove_file(&helper).is_ok() || !helper.exists() {
                if let Some(files) = files {
                    for path in files.into_iter().flatten() {
                        let _ = fs::remove_file(path);
                    }
                }
                return;
            }
            thread::sleep(Duration::from_millis(250));
        }
    });
}

pub fn clean_inactive_helpers() {
    // A window can close before its helper exits. The next launch can safely
    // reclaim old helper copies. Windows refuses to delete a running image.
    let Ok(files) = fs::read_dir(data_dir().join("Updates")) else {
        return;
    };
    for file in files.flatten() {
        let name = file.file_name();
        if name
            .to_str()
            .and_then(|name| name.strip_suffix(".exe"))
            .is_some_and(valid_key)
            && file.file_type().is_ok_and(|kind| kind.is_file())
        {
            let _ = fs::remove_file(file.path());
        }
    }
}

fn helper_path(key: &str) -> PathBuf {
    data_dir().join("Updates").join(format!("{key}.exe"))
}

pub(super) fn valid_key(key: &str) -> bool {
    key.len() <= 48
        && key.split_once('-').is_some_and(|(a, b)| {
            !a.is_empty()
                && !b.is_empty()
                && a.bytes()
                    .chain(b.bytes())
                    .all(|byte| byte.is_ascii_hexdigit())
        })
}

fn sibling(executable: &Path, key: &str, extension: &str) -> Result<PathBuf> {
    let mut filename = executable
        .file_name()
        .context("Missing executable name")?
        .to_os_string();
    filename.push(format!(".{key}.{extension}"));
    Ok(executable.with_file_name(filename))
}

pub(super) fn verify(path: &Path, expected: &str) -> Result<()> {
    let mut file = fs::File::open(path)?;
    let size = file.metadata()?.len();
    let mut header = [0; 64];
    file.read_exact(&mut header)
        .context("Read the Windows executable header")?;
    ensure!(
        size <= MAX_EXE && header.starts_with(b"MZ"),
        "Invalid Windows executable"
    );
    let offset = u64::from(u32::from_le_bytes(header[60..64].try_into()?));
    ensure!(offset + 6 <= size, "Incomplete PE header");
    file.seek(SeekFrom::Start(offset))?;
    let mut pe = [0; 6];
    file.read_exact(&mut pe).context("Read the PE header")?;
    let machine = if cfg!(target_arch = "aarch64") {
        0xaa64u16
    } else {
        0x8664u16
    }
    .to_le_bytes();
    ensure!(
        pe == [b'P', b'E', 0, 0, machine[0], machine[1]],
        "Wrong executable architecture"
    );
    file.rewind()?;
    let mut digest = Sha256::new();
    let read = io::copy(&mut file.take(MAX_EXE + 1), &mut digest)?;
    ensure!(
        read == size && format!("{:x}", digest.finalize()) == expected,
        "Staged update checksum did not match"
    );
    Ok(())
}

pub(super) fn restore_backup(installed: &Path, backup: &Path) -> Result<()> {
    if backup.try_exists()? {
        if installed.try_exists()? {
            replace(installed, backup, None)?;
        } else {
            fs::rename(backup, installed)?;
        }
    }
    Ok(())
}

fn replace(original: &Path, pending: &Path, backup: Option<&Path>) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let encode = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let original = encode(original);
    let pending = encode(pending);
    let backup = backup.map(encode);
    if unsafe {
        ReplaceFileW(
            original.as_ptr(),
            pending.as_ptr(),
            backup.as_ref().map_or(null(), |file| file.as_ptr()),
            0,
            null(),
            null(),
        )
    } == 0
    {
        bail!(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Write,
        os::windows::process::ExitStatusExt,
        sync::atomic::{AtomicU64, Ordering},
    };

    fn test_path() -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "ez6-update-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn early_exit_before_acknowledgement_is_never_ready() -> Result<()> {
        let ready = test_path();
        let status =
            wait_for_startup(&ready, Instant::now(), || Ok(Some(ExitStatus::from_raw(0))))?;
        assert_eq!(status, Startup::Closed);
        let error = wait_for_startup(&ready, Instant::now(), || Ok(Some(ExitStatus::from_raw(1))));
        assert!(error.is_err_and(|error| error.to_string().contains("exited before")));
        let error = wait_for_startup(&ready, Instant::now(), || Ok(None));
        assert!(error.is_err_and(|error| error.to_string().contains("in time")));
        Ok(())
    }

    #[test]
    fn acknowledgement_allows_retiring_the_backup() -> Result<()> {
        let path = test_path();
        let (_ready, _file) = TemporaryFile::create(path.clone())?;
        let result = wait_for_startup(&path, Instant::now(), || Ok(None))?;
        assert_eq!(result, Startup::Ready);
        Ok(())
    }

    #[test]
    fn dropping_partial_payload_removes_only_the_file_it_created() -> Result<()> {
        let path = test_path();
        let (payload, mut file) = TemporaryFile::create(path.clone())?;
        file.write_all(b"partial download")?;
        assert!(TemporaryFile::create(path.clone()).is_err());
        assert!(path.exists());
        drop(file);
        drop(payload);
        assert!(!path.exists());
        Ok(())
    }
}
