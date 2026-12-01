//! GitHub Releases updater, based on the Windows updater in Desktop Radio.
//! A release is only offered when it carries the publisher's signature (see
//! `signature`). The new executable is downloaded, hashed and verified beside
//! the running one, and only a small copy of the running one is left behind
//! to move it into place once the process has exited.

mod signature;

use crate::{http::Response, model::data_dir};
use anyhow::{bail, ensure, Context, Result};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::Command,
    ptr::null,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use url::Url;
use windows_sys::Win32::{
    Foundation::{CloseHandle, WAIT_OBJECT_0},
    Storage::FileSystem::ReplaceFileW,
    System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
};

const REPOSITORY: Option<&str> = option_env!("MAZDA_EZ6_RELEASE_REPOSITORY");
const MAX_EXE: u64 = 100 * 1024 * 1024;

#[derive(Clone)]
pub struct Release {
    pub version: Version,
    repository: &'static str,
    pub(crate) executable: Asset,
    pub(crate) checksum: Asset,
    pub(crate) signature: Asset,
    key: &'static str,
}

#[derive(Deserialize)]
struct ResponseRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Asset {
    id: u64,
    name: String,
    size: u64,
}

pub enum Check {
    Current,
    NoRelease,
    Unconfigured,
    New(Release),
}

pub fn check() -> Result<Check> {
    // Without a key there is nothing to tell the publisher's release from
    // anyone else's, so no release is offered.
    let (Some(repository), Some(key)) = (REPOSITORY, signature::update_key()) else {
        return Ok(Check::Unconfigured);
    };
    let valid_part = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    };
    ensure!(
        repository
            .split_once('/')
            .is_some_and(|(owner, name)| valid_part(owner) && valid_part(name)),
        "Invalid MAZDA_EZ6_RELEASE_REPOSITORY (expected owner/repository)"
    );
    let token = release_token()?;
    let response = github(
        repository,
        "releases/latest",
        "application/vnd.github+json",
        token.as_deref(),
        7_000,
    )?;
    if response.status == 404 {
        let list = github(
            repository,
            "releases?per_page=1",
            "application/vnd.github+json",
            token.as_deref(),
            7_000,
        )?;
        return match list.status {
            200 => Ok(Check::NoRelease),
            404 => bail!(
                "GitHub release repository is unavailable. For a private repository, set MAZDA_EZ6_RELEASE_TOKEN with read access to Contents."
            ),
            status => bail!("GitHub could not list releases (HTTP {status})"),
        };
    }
    ensure!(
        response.status == 200,
        "GitHub could not check for releases (HTTP {})",
        response.status
    );
    let response: ResponseRelease = serde_json::from_slice(&response.collect(1024 * 1024)?)?;
    let version = Version::parse(response.tag_name.trim_start_matches('v'))?;
    if response.draft || response.prerelease || !version.pre.is_empty() {
        return Ok(Check::NoRelease);
    }
    if version <= Version::parse(env!("CARGO_PKG_VERSION"))? {
        return Ok(Check::Current);
    }
    let Some(executable) =
        compatible_executable(&response.assets, &version, std::env::consts::ARCH)
    else {
        return Ok(Check::NoRelease);
    };
    let name = format!("{}.sha256", executable.name);
    let Some(checksum) = response.assets.iter().find(|asset| asset.name == name) else {
        return Ok(Check::NoRelease);
    };
    let name = format!("{}.sig", executable.name);
    let Some(signature) = response.assets.iter().find(|asset| asset.name == name) else {
        bail!(
            "Release {} has no signature ({name}); it was not published by the release workflow",
            response.tag_name
        );
    };
    ensure!(
        executable.id != 0
            && checksum.id != 0
            && signature.id != 0
            && (1..=MAX_EXE).contains(&executable.size)
            && (64..=1024).contains(&checksum.size)
            && (128..=256).contains(&signature.size),
        "Invalid release asset size"
    );
    Ok(Check::New(Release {
        version,
        repository,
        executable: executable.clone(),
        checksum: checksum.clone(),
        signature: signature.clone(),
        key,
    }))
}

fn compatible_executable<'a>(
    assets: &'a [Asset],
    version: &Version,
    arch: &str,
) -> Option<&'a Asset> {
    let suffix = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return None,
    };
    let name = format!("EZ6APKSetup-v{version}-{suffix}.exe");
    assets.iter().find(|asset| asset.name == name).or_else(|| {
        // The workflow builds a single x64 asset when the filename has no suffix.
        if arch == "x86_64" {
            let name = format!("EZ6APKSetup-v{version}.exe");
            assets.iter().find(|asset| asset.name == name)
        } else {
            None
        }
    })
}

fn release_token() -> Result<Option<String>> {
    match std::env::var("MAZDA_EZ6_RELEASE_TOKEN") {
        Ok(token) if token.is_empty() => Ok(None),
        Ok(token)
            if token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') =>
        {
            Ok(Some(token))
        }
        Err(std::env::VarError::NotPresent) => Ok(None),
        _ => bail!("Invalid MAZDA_EZ6_RELEASE_TOKEN"),
    }
}

fn github(
    repository: &str,
    path: &str,
    accept: &str,
    token: Option<&str>,
    timeout_ms: i32,
) -> Result<Response> {
    let url = Url::parse(&format!("https://api.github.com/repos/{repository}/{path}"))?;
    let mut headers = format!("Accept: {accept}\r\n");
    if let Some(token) = token {
        headers.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    let response = Response::open(&url, &headers, timeout_ms)?;
    ensure!(
        response.status != 401,
        "GitHub rejected the update token. Check MAZDA_EZ6_RELEASE_TOKEN."
    );
    Ok(response)
}

fn validate_asset_redirect(url: &Url) -> Result<()> {
    ensure!(
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
            && matches!(
                url.host_str(),
                Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
            ),
        "Release asset redirected outside GitHub's download hosts"
    );
    Ok(())
}

fn open(repository: &str, asset: &Asset, token: Option<&str>) -> Result<Response> {
    let mut response = github(
        repository,
        &format!("releases/assets/{}", asset.id),
        "application/octet-stream",
        token,
        12_000,
    )?;
    for _ in 0..3 {
        if response.status == 200 {
            return Ok(response);
        }
        ensure!(
            matches!(response.status, 301 | 302 | 303 | 307 | 308),
            "GitHub could not download the release asset (HTTP {})",
            response.status
        );
        // The signed CDN URL carries its own authorization.
        let url = Url::parse(&response.redirect_location()?)
            .map_err(|_| anyhow::anyhow!("Invalid release asset redirect"))?;
        validate_asset_redirect(&url)?;
        response = Response::open(&url, "", 12_000)?;
    }
    ensure!(response.status == 200, "Too many release asset redirects");
    Ok(response)
}

pub fn download(release: &Release, progress: impl Fn(u8)) -> Result<()> {
    let executable = std::env::current_exe()?;
    let token = release_token()?;
    let checksum_bytes =
        open(release.repository, &release.checksum, token.as_deref())?.collect(1024)?;
    let checksum = std::str::from_utf8(&checksum_bytes)?
        .split_whitespace()
        .next()
        .context("Missing SHA-256 checksum")?
        .to_ascii_lowercase();
    ensure!(
        checksum.len() == 64 && checksum.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "Invalid SHA-256 checksum"
    );
    // The signature vouches for this checksum, so it is checked before a byte
    // of the executable is fetched; the download is then held to the checksum.
    let signature_bytes =
        open(release.repository, &release.signature, token.as_deref())?.collect(256)?;
    signature::verify(
        release.key,
        &signature::statement(&release.version, &release.executable.name, &checksum),
        std::str::from_utf8(&signature_bytes).context("Invalid update signature file")?,
    )?;
    let key = format!(
        "{:x}-{:x}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    );
    let helper = helper_path(&key);
    let staged = sibling(&executable, &key, "pending")?;
    fs::create_dir_all(helper.parent().context("Invalid update helper path")?)?;
    let result = (|| -> Result<()> {
        let mut input = open(release.repository, &release.executable, token.as_deref())?;
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged)?;
        let mut buffer = [0u8; 64 * 1024];
        let mut algorithm = Sha256::new();
        let mut size = 0_u64;
        let mut last_percent = 0;
        loop {
            let count = input.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            size += count as u64;
            ensure!(
                size <= release.executable.size && size <= MAX_EXE,
                "Unexpected update size"
            );
            output.write_all(&buffer[..count])?;
            algorithm.update(&buffer[..count]);
            let percent = (size * 100 / release.executable.size) as u8;
            if percent != last_percent {
                last_percent = percent;
                progress(percent);
            }
        }
        ensure!(
            size == release.executable.size && format!("{:x}", algorithm.finalize()) == checksum,
            "Update checksum did not match"
        );
        output.sync_all()?;
        drop(output);
        verify(&staged, &checksum)?;
        fs::copy(&executable, &helper)?;
        Command::new(&helper)
            .arg("--apply-update")
            .arg(&executable)
            .arg(&key)
            .arg(std::process::id().to_string())
            .arg(checksum)
            .spawn()?;
        Ok(())
    })();
    if result.is_err() {
        // Cleaning up after a failed verification must not hide that failure.
        let _ = fs::remove_file(staged);
        let _ = fs::remove_file(helper);
    }
    result
}

fn verify(path: &Path, expected: &str) -> Result<()> {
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

pub fn apply(installed: &Path, key: &str, pid: u32, hash: &str) -> Result<()> {
    ensure!(
        valid_key(key)
            && std::env::current_exe()?.canonicalize()? == helper_path(key).canonicalize()?
            && installed.is_absolute()
            && installed
                .extension()
                .is_some_and(|value| value.eq_ignore_ascii_case("exe")),
        "Invalid update session"
    );
    let staged = sibling(installed, key, "pending")?;
    let backup = sibling(installed, key, "backup")?;
    let result = (|| -> Result<()> {
        let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if !process.is_null() {
            let wait = unsafe { WaitForSingleObject(process, 20_000) };
            unsafe {
                CloseHandle(process);
            }
            ensure!(wait == WAIT_OBJECT_0, "Installer did not exit");
        }
        verify(&staged, hash)?;
        replace(installed, &staged, Some(&backup)).context("Replace the installed executable")?;
        Command::new(installed)
            .arg("--cleanup-update")
            .arg(key)
            .spawn()
            .context("Start the new version")?;
        // The new version is running, so the copy of the old one has no
        // further use and no way to complain about being deleted.
        let _ = fs::remove_file(&backup);
        Ok(())
    })();
    if let Err(error) = result {
        let restore = restore_backup(installed, &backup);
        // The staged download is not what the user is being told about now.
        let _ = fs::remove_file(staged);
        restore.with_context(|| {
            format!(
                "The update failed ({error:#}). Recover the previous executable at {}",
                backup.display()
            )
        })?;
        Command::new(installed)
            .arg("--update-failed")
            .arg(key)
            .arg(format!("{error:#}"))
            .spawn()
            .with_context(|| format!("The update failed ({error:#}). Reopen the application."))?;
    }
    Ok(())
}

fn restore_backup(installed: &Path, backup: &Path) -> Result<()> {
    if backup.try_exists()? {
        if installed.try_exists()? {
            replace(installed, backup, None)?;
        } else {
            fs::rename(backup, installed)?;
        }
    }
    Ok(())
}

pub fn cleanup(key: &str) {
    if !valid_key(key) {
        return;
    }
    let filename = helper_path(key);
    let session_files = std::env::current_exe()
        .ok()
        .map(|exe| [sibling(&exe, key, "pending"), sibling(&exe, key, "backup")]);
    std::thread::spawn(move || {
        for _ in 0..20 {
            if !filename.exists() || fs::remove_file(&filename).is_ok() {
                if let Some(files) = session_files {
                    for path in files.into_iter().flatten() {
                        // A detached cleanup thread has nobody to report to.
                        let _ = fs::remove_file(path);
                    }
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    });
}

fn helper_path(key: &str) -> PathBuf {
    data_dir().join("Updates").join(format!("{key}.exe"))
}

fn valid_key(key: &str) -> bool {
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
    let filename = executable
        .file_name()
        .context("Missing executable name")?
        .to_string_lossy();
    Ok(executable.with_file_name(format!("{filename}.{key}.{extension}")))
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
    #![expect(
        clippy::unwrap_used,
        reason = "a test reports a problem by panicking, and unwrap is the shortest way to say which assertion failed"
    )]
    use super::*;

    #[test]
    fn a_single_x64_release_does_not_offer_an_update_to_an_arm64_build() {
        let version = Version::new(1, 0, 0);
        let mut assets = vec![Asset {
            id: 1,
            name: "EZ6APKSetup-v1.0.0.exe".to_owned(),
            size: 1,
        }];
        assert_eq!(
            compatible_executable(&assets, &version, "x86_64")
                .unwrap()
                .id,
            1
        );
        assert!(compatible_executable(&assets, &version, "aarch64").is_none());
        assets.push(Asset {
            id: 2,
            name: "EZ6APKSetup-v1.0.0-arm64.exe".to_owned(),
            size: 1,
        });
        assert_eq!(
            compatible_executable(&assets, &version, "aarch64")
                .unwrap()
                .id,
            2
        );
    }

    #[test]
    fn asset_download_redirects_are_limited_to_https_github_hosts() -> Result<()> {
        for address in [
            "https://release-assets.githubusercontent.com/asset?signature=fixture",
            "https://objects.githubusercontent.com/asset",
        ] {
            validate_asset_redirect(&Url::parse(address)?)?;
        }
        for address in [
            "http://objects.githubusercontent.com/asset",
            "https://objects.githubusercontent.com.example.com/asset",
            "https://objects.githubusercontent.com:8443/asset",
            "https://someone@objects.githubusercontent.com/asset",
            "https://api.github.com/asset",
        ] {
            assert!(validate_asset_redirect(&Url::parse(address)?).is_err());
        }
        Ok(())
    }

    #[test]
    fn verification_hashes_the_entire_executable() -> Result<()> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = std::env::temp_dir().join(format!(
            "ez6-update-verify-{}-{stamp}.exe",
            std::process::id()
        ));
        let mut data = vec![0; 128 * 1024];
        data[..2].copy_from_slice(b"MZ");
        data[60..64].copy_from_slice(&64_u32.to_le_bytes());
        data[64..68].copy_from_slice(b"PE\0\0");
        let machine = if cfg!(target_arch = "aarch64") {
            0xaa64u16
        } else {
            0x8664u16
        };
        data[68..70].copy_from_slice(&machine.to_le_bytes());
        let expected = format!("{:x}", Sha256::digest(&data));
        fs::write(&path, &data)?;
        let result = (|| -> Result<()> {
            verify(&path, &expected)?;
            *data.last_mut().unwrap() = 1;
            fs::write(&path, &data)?;
            let error = verify(&path, &expected).unwrap_err();
            assert!(error.to_string().contains("checksum did not match"));
            Ok(())
        })();
        let cleanup = fs::remove_file(&path);
        result.and(cleanup.map_err(Into::into))
    }

    /// The key becomes part of file names beside the executable and in the
    /// data folder, so nothing but `<hex>-<hex>` may pass.
    #[test]
    fn update_keys_are_two_hex_numbers_and_nothing_else() {
        let key = format!(
            "{:x}-{:x}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        assert!(valid_key(&key));
        assert!(valid_key("1a2b-3c4d"));
        for key in [
            "", "-", "a-", "-a", "g-1", "1-2-3", "../a-1", "a-1\\x", "a-1.exe", "1 -2",
        ] {
            assert!(!valid_key(key), "{key:?}");
        }
        assert!(!valid_key(&format!("1-{}", "a".repeat(47))));
    }

    #[test]
    fn only_a_complete_executable_for_this_machine_passes_verification() -> Result<()> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = std::env::temp_dir().join(format!(
            "ez6-update-header-{}-{stamp}.exe",
            std::process::id()
        ));
        let machine = if cfg!(target_arch = "aarch64") {
            0xaa64u16
        } else {
            0x8664u16
        };
        let image = |mz: &[u8; 2], offset: u32, machine: u16| {
            let mut data = vec![0; 256];
            data[..2].copy_from_slice(mz);
            data[60..64].copy_from_slice(&offset.to_le_bytes());
            data[64..68].copy_from_slice(b"PE\0\0");
            data[68..70].copy_from_slice(&machine.to_le_bytes());
            data
        };
        let result = (|| -> Result<()> {
            for (data, reason) in [
                (vec![b'M', b'Z', 0], "Read the Windows executable header"),
                (image(b"ZM", 64, machine), "Invalid Windows executable"),
                (image(b"MZ", 4_096, machine), "Incomplete PE header"),
                (image(b"MZ", 64, 0x014c), "Wrong executable architecture"),
            ] {
                fs::write(&path, &data)?;
                let expected = format!("{:x}", Sha256::digest(&data));
                let error = verify(&path, &expected).unwrap_err();
                assert!(format!("{error:#}").contains(reason), "{error:#}");
            }
            Ok(())
        })();
        let cleanup = fs::remove_file(&path);
        result.and(cleanup.map_err(Into::into))
    }

    #[test]
    fn rollback_restores_the_original_even_if_windows_moved_it_aside() -> Result<()> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "ez6-update-rollback-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir(&directory)?;
        let installed = directory.join("installed.exe");
        let backup = directory.join("backup.exe");
        let result = (|| -> Result<()> {
            fs::write(&backup, b"previous")?;
            restore_backup(&installed, &backup)?;
            assert_eq!(fs::read(&installed)?, b"previous");
            fs::write(&installed, b"replacement")?;
            fs::write(&backup, b"previous")?;
            restore_backup(&installed, &backup)?;
            assert_eq!(fs::read(&installed)?, b"previous");
            assert!(!backup.exists());
            Ok(())
        })();
        let cleanup = fs::remove_dir_all(&directory);
        result.and(cleanup.map_err(Into::into))
    }
}
