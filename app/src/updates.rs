// GitHub Releases updater, based on the Windows updater in Desktop Radio.
use crate::{http::Response, model::data_dir};
use anyhow::{bail, ensure, Context, Result};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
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
    let Some(repository) = REPOSITORY else {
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
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    let generic = format!("EZ6APKSetup-v{version}.exe");
    let specific = format!("EZ6APKSetup-v{version}-{arch}.exe");
    let Some(executable) = response
        .assets
        .iter()
        .find(|asset| asset.name == specific)
        .or_else(|| response.assets.iter().find(|asset| asset.name == generic))
    else {
        return Ok(Check::NoRelease);
    };
    let name = format!("{}.sha256", executable.name);
    let Some(checksum) = response.assets.iter().find(|asset| asset.name == name) else {
        return Ok(Check::NoRelease);
    };
    ensure!(
        executable.id != 0
            && checksum.id != 0
            && (1..=MAX_EXE).contains(&executable.size)
            && (64..=1024).contains(&checksum.size),
        "Invalid release asset size"
    );
    Ok(Check::New(Release {
        version,
        repository,
        executable: executable.clone(),
        checksum: checksum.clone(),
    }))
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
        let _ = fs::remove_file(staged);
        let _ = fs::remove_file(helper);
    }
    result
}

fn verify(path: &Path, expected: &str) -> Result<()> {
    let data = fs::read(path)?;
    ensure!(
        (data.len() as u64) <= MAX_EXE && data.starts_with(b"MZ"),
        "Invalid Windows executable"
    );
    ensure!(
        format!("{:x}", Sha256::digest(&data)) == expected,
        "Staged update checksum did not match"
    );
    let offset = u32::from_le_bytes(
        data.get(60..64)
            .context("Incomplete PE header")?
            .try_into()?,
    ) as usize;
    let machine = if cfg!(target_arch = "aarch64") {
        0xaa64u16
    } else {
        0x8664u16
    }
    .to_le_bytes();
    ensure!(
        data.get(offset..offset.saturating_add(6))
            == Some(&[b'P', b'E', 0, 0, machine[0], machine[1]]),
        "Wrong executable architecture"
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
        let _ = fs::remove_file(&backup);
        Ok(())
    })();
    if let Err(error) = result {
        let restore = restore_backup(installed, &backup);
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
    std::thread::spawn(move || {
        for _ in 0..20 {
            if !filename.exists() || fs::remove_file(&filename).is_ok() {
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
    use super::*;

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
