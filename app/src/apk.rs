//! The APK files the operator selected on the PC: what each one is for, and
//! whether the head unit already has that version.

use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

mod manifest;

const MANIFEST_LIMIT: u64 = 4 * 1024 * 1024;

pub(crate) fn valid_package_name(name: &str) -> bool {
    name == "android"
        || (name.len() <= 255
            && name.contains('.')
            && name.split('.').all(|segment| {
                segment.starts_with(|ch: char| ch.is_ascii_alphabetic())
                    && segment
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            }))
}

pub struct Apk {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub digest: Option<[u8; 32]>,
    pub metadata: Result<Metadata, String>,
}

pub struct Metadata {
    pub package: String,
    pub version_name: Option<String>,
    pub version_code: Option<u64>,
    pub min_sdk: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Installed {
    Match,
    Missing,
    /// An older version is installed; this file updates it.
    Different(u64),
    /// A newer version is installed. Android refuses to install an older
    /// version over it, so this file cannot be installed as it is.
    Newer(u64),
    Unknown,
}

pub struct PackageReport {
    versions: BTreeMap<String, u64>,
    pub matched: usize,
    pub missing: usize,
    pub different: usize,
    pub newer: usize,
    pub unknown: usize,
}

impl PackageReport {
    pub fn compare(files: &[Apk], mut versions: BTreeMap<String, u64>) -> Self {
        let selected: BTreeSet<_> = files
            .iter()
            .filter_map(|file| {
                file.metadata
                    .as_ref()
                    .ok()
                    .map(|metadata| metadata.package.as_str())
            })
            .collect();
        versions.retain(|name, _| selected.contains(name.as_str()));
        let mut report = Self {
            versions,
            matched: 0,
            missing: 0,
            different: 0,
            newer: 0,
            unknown: 0,
        };
        for file in files {
            match report.status(file) {
                Installed::Match => report.matched += 1,
                Installed::Missing => report.missing += 1,
                Installed::Different(_) => report.different += 1,
                Installed::Newer(_) => report.newer += 1,
                Installed::Unknown => report.unknown += 1,
            }
        }
        report
    }

    pub fn status(&self, file: &Apk) -> Installed {
        let Ok(metadata) = &file.metadata else {
            return Installed::Unknown;
        };
        match (self.versions.get(&metadata.package), metadata.version_code) {
            (None, _) => Installed::Missing,
            (Some(&installed), Some(expected)) if installed == expected => Installed::Match,
            (Some(&installed), Some(expected)) if installed > expected => {
                Installed::Newer(installed)
            }
            (Some(&installed), Some(_)) => Installed::Different(installed),
            (Some(_), None) => Installed::Unknown,
        }
    }

    pub fn all_match(&self) -> bool {
        self.matched > 0
            && self.missing == 0
            && self.different == 0
            && self.newer == 0
            && self.unknown == 0
    }

    /// The selected files the head unit already has a newer version of, as
    /// `(file name, package, file version, installed version)`.
    pub fn downgrades<'a>(&self, files: &'a [Apk]) -> Vec<(&'a str, &'a str, u64, u64)> {
        files
            .iter()
            .filter_map(|file| {
                let metadata = file.metadata.as_ref().ok()?;
                match (self.status(file), metadata.version_code) {
                    (Installed::Newer(installed), Some(version)) => Some((
                        file.name.as_str(),
                        metadata.package.as_str(),
                        version,
                        installed,
                    )),
                    _ => None,
                }
            })
            .collect()
    }
}

impl Metadata {
    pub fn version(&self) -> Option<String> {
        self.version_name
            .clone()
            .or_else(|| self.version_code.map(|code| code.to_string()))
    }
}

impl Apk {
    pub fn from_path(path: PathBuf) -> Self {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut size = 0;
        let mut digest = None;
        let metadata = (|| {
            ensure!(
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("apk")),
                "Expected an .apk file"
            );
            let mut file = locked_apk(&path)?;
            size = file.metadata()?.len();
            let metadata = read_metadata(&mut file)?;
            let version = metadata
                .version_code
                .context("Missing Android manifest versionCode")?;
            ensure!(
                i64::try_from(version).is_ok(),
                "Android versionCode is out of range"
            );
            file.rewind()?;
            digest = Some(apk_digest(&mut file)?);
            Ok(metadata)
        })();
        Self {
            path,
            name,
            size,
            digest,
            metadata: metadata.map_err(|error: anyhow::Error| format!("{error:#}")),
        }
    }

    pub fn size_text(&self, language: crate::appearance::Language) -> String {
        crate::model::format_size(self.size, language)
    }
}

/// The verified bytes ADB opens by path. The source directory may contain a
/// junction or be writable by another process, so ADB opens our own copy.
pub struct InstallSnapshot {
    folder: PathBuf,
    path: PathBuf,
    locked: Option<File>,
    pub size: u64,
}

impl InstallSnapshot {
    pub fn new(source: &Path, digest: &[u8; 32], cancelled: &AtomicBool) -> Result<Option<Self>> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        if cancelled.load(Ordering::Acquire) {
            return Ok(None);
        }
        let mut source = locked_apk(source)?;
        let folder = std::env::temp_dir().join(format!(
            "ez6-install-{}-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&folder).context("Create a private temporary directory for the APK")?;
        let mut snapshot = Self {
            path: folder.join("selected.apk"),
            folder,
            locked: None,
            size: 0,
        };
        let mut copy = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&snapshot.path)
            .context("Create the local APK snapshot")?;
        let Some(size) = copy_until_cancelled(&mut source, &mut copy, cancelled)
            .context("Copy the selected APK")?
        else {
            return Ok(None);
        };
        snapshot.size = size;
        drop(copy);
        // Verify the exact file protected from writes and replacements while ADB reads it.
        let mut locked = locked_apk(&snapshot.path)?;
        let mut hasher = Sha256::new();
        if copy_until_cancelled(&mut locked, &mut hasher, cancelled)
            .context("Verify the local APK snapshot")?
            .is_none()
        {
            return Ok(None);
        }
        let actual: [u8; 32] = hasher.finalize().into();
        ensure!(
            &actual == digest,
            "The selected APK has changed. Select it again before installing"
        );
        snapshot.locked = Some(locked);
        Ok(Some(snapshot))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for InstallSnapshot {
    fn drop(&mut self) {
        self.locked.take();
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_dir(&self.folder);
    }
}

fn copy_until_cancelled(
    input: &mut impl Read,
    output: &mut impl Write,
    cancelled: &AtomicBool,
) -> std::io::Result<Option<u64>> {
    let mut buffer = [0; 64 * 1024];
    let mut total = 0;
    while !cancelled.load(Ordering::Acquire) {
        let read = match input.read(&mut buffer) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if cancelled.load(Ordering::Acquire) {
            break;
        }
        if read == 0 {
            return Ok(Some(total));
        }
        output.write_all(&buffer[..read])?;
        total += read as u64;
    }
    Ok(None)
}

fn locked_apk(path: &Path) -> Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .with_context(|| format!("Open APK {}", path.display()))
}

fn apk_digest(file: &mut File) -> Result<[u8; 32]> {
    let mut digest = Sha256::new();
    std::io::copy(file, &mut digest).context("Read APK bytes")?;
    Ok(digest.finalize().into())
}

fn read_metadata(file: impl Read + Seek) -> Result<Metadata> {
    let mut archive = zip::ZipArchive::new(file).context("Read APK archive")?;
    let manifest = archive
        .by_name("AndroidManifest.xml")
        .context("Find AndroidManifest.xml")?;
    ensure!(
        manifest.size() <= MANIFEST_LIMIT,
        "AndroidManifest.xml is too large"
    );
    let mut bytes = Vec::with_capacity(manifest.size() as usize);
    manifest
        .take(MANIFEST_LIMIT + 1)
        .read_to_end(&mut bytes)
        .context("Read AndroidManifest.xml")?;
    ensure!(
        bytes.len() as u64 <= MANIFEST_LIMIT,
        "AndroidManifest.xml is too large"
    );
    manifest::read(&bytes)
}

#[cfg(test)]
pub(crate) mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "a test reports a problem by panicking, and unwrap is the shortest way to say which assertion failed"
    )]
    use super::*;
    use std::io::{Cursor, Write};
    use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

    fn chunk(kind: u16, header_fields: &[u8], payload: &[u8]) -> Vec<u8> {
        let header_size = 8 + header_fields.len();
        let mut chunk = Vec::new();
        chunk.extend(kind.to_le_bytes());
        chunk.extend((header_size as u16).to_le_bytes());
        chunk.extend(((header_size + payload.len()) as u32).to_le_bytes());
        chunk.extend(header_fields);
        chunk.extend(payload);
        chunk
    }

    fn sample_manifest(package: &str) -> Vec<u8> {
        sdk_manifest(package, 0x0101_020c, &[])
    }

    pub(crate) fn sample_apk() -> Vec<u8> {
        sample_apk_for("com.example.sample")
    }

    pub(crate) fn sample_apk_for(package: &str) -> Vec<u8> {
        zip_manifest(&sample_manifest(package))
    }

    pub(crate) fn sample_apk_with_min_sdk(package: &str, minimum: u32) -> Vec<u8> {
        zip_manifest(&sdk_manifest(
            package,
            0x0101_020c,
            &[start_element(9, &[(NS, 10, 0x10, minimum)]), end_element(9)],
        ))
    }

    fn zip_manifest(manifest: &[u8]) -> Vec<u8> {
        let mut apk = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        apk.start_file("AndroidManifest.xml", options).unwrap();
        apk.write_all(manifest).unwrap();
        apk.finish().unwrap().into_inner()
    }

    #[test]
    fn reads_package_and_version_from_a_deflated_apk() {
        let metadata = read_metadata(Cursor::new(sample_apk())).unwrap();
        assert_eq!(metadata.package, "com.example.sample");
        assert_eq!(metadata.version().as_deref(), Some("1.2.3"));
        assert_eq!(metadata.version_code, Some(123));
    }

    #[test]
    fn missing_version_code_is_rejected_at_file_selection() -> Result<()> {
        let bytes = zip_manifest(&manifest_with(
            string_pool(&MANIFEST_STRINGS, false),
            &[],
            &[(u32::MAX, 1, 0x03, 2)],
        ));
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path =
            std::env::temp_dir().join(format!("ez6-version-{}-{stamp}.apk", std::process::id()));
        fs::write(&path, bytes)?;
        let inspected = Apk::from_path(path.clone());
        fs::remove_file(path)?;
        assert!(inspected
            .metadata
            .err()
            .is_some_and(|error| error.contains("Missing Android manifest versionCode")));
        assert!(inspected.digest.is_none());
        Ok(())
    }

    #[test]
    fn cancellation_during_a_local_read_discards_the_incomplete_chunk() -> Result<()> {
        struct StopOnRead<'a>(&'a AtomicBool);
        impl Read for StopOnRead<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                buffer[0] = 23;
                self.0.store(true, Ordering::Release);
                Ok(1)
            }
        }

        let cancelled = AtomicBool::new(false);
        let mut output = Vec::new();
        let copied = copy_until_cancelled(&mut StopOnRead(&cancelled), &mut output, &cancelled)?;
        assert_eq!(copied, None);
        assert!(output.is_empty());
        Ok(())
    }

    #[test]
    fn a_verified_snapshot_can_be_read_but_stays_locked_against_writes() -> Result<()> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let source =
            std::env::temp_dir().join(format!("ez6-apk-{}-{stamp}.apk", std::process::id()));
        let bytes = sample_apk();
        fs::write(&source, &bytes)?;
        let digest = Sha256::digest(&bytes).into();
        let running = AtomicBool::new(false);
        let mismatched = InstallSnapshot::new(&source, &[0; 32], &running);
        let verified = InstallSnapshot::new(&source, &digest, &running);
        fs::remove_file(source)?;

        let error = mismatched
            .err()
            .context("Accepted a mismatched APK digest")?;
        assert!(error.to_string().contains("APK has changed"));
        let verified = verified?.context("Snapshot did not complete")?;
        let path = verified.path().to_owned();
        assert_eq!(verified.size, bytes.len() as u64);
        assert_eq!(fs::read(&path)?, bytes);
        assert!(OpenOptions::new().write(true).open(&path).is_err());
        drop(verified);
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn truncated_binary_xml_returns_an_error() {
        let bytes = sample_manifest("com.example.sample");
        for length in 0..bytes.len() {
            assert!(manifest::read(&bytes[..length]).is_err());
        }
    }

    /// A string pool as aapt writes it: UTF-16 by default, UTF-8 when asked,
    /// with each string's length in the short or the long form its size
    /// calls for.
    fn string_pool(strings: &[&str], utf8: bool) -> Vec<u8> {
        let mut offsets = Vec::new();
        let mut data = Vec::new();
        for string in strings {
            offsets.extend((data.len() as u32).to_le_bytes());
            if utf8 {
                for length in [string.chars().count(), string.len()] {
                    if length < 0x80 {
                        data.push(length as u8);
                    } else {
                        data.extend([0x80 | (length >> 8) as u8, length as u8]);
                    }
                }
                data.extend(string.as_bytes());
                data.push(0);
            } else {
                let units: Vec<u16> = string.encode_utf16().collect();
                if units.len() < 0x8000 {
                    data.extend((units.len() as u16).to_le_bytes());
                } else {
                    data.extend((0x8000 | (units.len() >> 16) as u16).to_le_bytes());
                    data.extend((units.len() as u16).to_le_bytes());
                }
                data.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
                data.extend([0, 0]);
            }
        }
        while data.len() % 4 != 0 {
            data.push(0);
        }
        let count = strings.len() as u32;
        let header: Vec<u8> = [count, 0, if utf8 { 0x100 } else { 0 }, 28 + count * 4, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        offsets.extend(data);
        chunk(1, &header, &offsets)
    }

    /// One `<manifest>` element (string 0) with the given attributes, as
    /// `(namespace, name, data type, data)`, after `preamble` chunks.
    fn manifest_with(
        pool: Vec<u8>,
        preamble: &[Vec<u8>],
        attributes: &[(u32, u32, u8, u32)],
    ) -> Vec<u8> {
        manifest_with_children(pool, preamble, attributes, &[])
    }

    fn manifest_with_children(
        pool: Vec<u8>,
        preamble: &[Vec<u8>],
        attributes: &[(u32, u32, u8, u32)],
        children: &[Vec<u8>],
    ) -> Vec<u8> {
        let mut xml = pool;
        for extra in preamble {
            xml.extend(extra);
        }
        xml.extend(start_element(0, attributes));
        for child in children {
            xml.extend(child);
        }
        xml.extend(end_element(0));
        chunk(3, &[], &xml)
    }

    fn start_element(name: u32, attributes: &[(u32, u32, u8, u32)]) -> Vec<u8> {
        let mut element = Vec::new();
        element.extend(u32::MAX.to_le_bytes());
        element.extend(name.to_le_bytes());
        for value in [20_u16, 20, attributes.len() as u16, 0, 0, 0] {
            element.extend(value.to_le_bytes());
        }
        for &(namespace, name, value_type, value) in attributes {
            for field in [namespace, name, u32::MAX] {
                element.extend(field.to_le_bytes());
            }
            element.extend([8, 0, 0, value_type]);
            element.extend(value.to_le_bytes());
        }
        chunk(0x0102, &[0; 8], &element)
    }

    fn end_element(name: u32) -> Vec<u8> {
        let element: Vec<u8> = [u32::MAX, name]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        chunk(0x0103, &[0; 8], &element)
    }

    const MANIFEST_STRINGS: [&str; 9] = [
        "manifest",
        "package",
        "com.example.sample",
        "versionName",
        "2.0",
        "versionCode",
        "http://schemas.android.com/apk/res/android",
        "versionCodeMajor",
        "android",
    ];
    const NS: u32 = 6;

    fn resource_map(ids: &[u32]) -> Vec<u8> {
        let payload: Vec<u8> = ids.iter().copied().flat_map(u32::to_le_bytes).collect();
        chunk(0x0180, &[], &payload)
    }

    fn root_resource_map(additional_ids: &[u32]) -> Vec<u8> {
        // The fixture uses zero entries for unmapped strings before a populated index.
        let mut ids = vec![0, 0, 0, 0x0101_021c, 0, 0x0101_021b, 0, 0x0101_0576, 0];
        ids.extend_from_slice(additional_ids);
        resource_map(&ids)
    }

    fn android_namespace() -> Vec<u8> {
        let namespace: Vec<u8> = [8_u32, NS].into_iter().flat_map(u32::to_le_bytes).collect();
        chunk(0x0100, &[0; 8], &namespace)
    }

    fn sdk_manifest(package: &str, minimum_resource_id: u32, children: &[Vec<u8>]) -> Vec<u8> {
        let mut strings = MANIFEST_STRINGS.to_vec();
        strings[2] = package;
        strings[4] = "1.2.3";
        strings.extend(["uses-sdk", "minSdkVersion", "31", "application"]);
        manifest_with_children(
            string_pool(&strings, true),
            &[
                root_resource_map(&[0, minimum_resource_id]),
                android_namespace(),
            ],
            &[(u32::MAX, 1, 0x03, 2), (NS, 3, 0x03, 4), (NS, 5, 0x10, 123)],
            children,
        )
    }

    #[test]
    fn a_utf16_manifest_as_aapt_writes_it_is_read() {
        let manifest = manifest_with(
            string_pool(&MANIFEST_STRINGS, false),
            &[root_resource_map(&[]), android_namespace()],
            &[
                (u32::MAX, 1, 0x03, 2),
                (NS, 3, 0x03, 4),
                (NS, 5, 0x10, 123),
                (NS, 7, 0x10, 2),
            ],
        );
        let metadata = manifest::read(&manifest).unwrap();
        assert_eq!(metadata.package, "com.example.sample");
        assert_eq!(metadata.version_name.as_deref(), Some("2.0"));
        // versionCodeMajor is the upper half of the long version code.
        assert_eq!(metadata.version_code, Some((2 << 32) | 123));
    }

    #[test]
    fn manifest_namespaces_and_version_resource_ids_must_agree() -> Result<()> {
        let package = (u32::MAX, 1, 0x03, 2);
        let version = (NS, 5, 0x10, 123);
        for (resource_map, version_attribute) in [
            (resource_map(&[]), version),
            (resource_map(&[0, 0, 0, 0, 0, 0x0101_021c]), version),
            (root_resource_map(&[]), (8, 5, 0x10, 123)),
        ] {
            let bytes = manifest_with(
                string_pool(&MANIFEST_STRINGS, true),
                &[resource_map],
                &[package, version_attribute],
            );
            let error = manifest::read(&bytes)
                .err()
                .context("Accepted inconsistent manifest resource metadata")?;
            assert!(
                error.to_string().contains("attribute resource ID"),
                "{error}"
            );
        }

        let no_framework_attributes =
            manifest_with(string_pool(&MANIFEST_STRINGS, true), &[], &[package]);
        assert_eq!(manifest::read(&no_framework_attributes)?.version_code, None);
        Ok(())
    }

    #[test]
    fn manifest_rejects_ambiguous_resource_maps_and_duplicate_root_attributes() -> Result<()> {
        let package = (u32::MAX, 1, 0x03, 2);
        let version = (NS, 5, 0x10, 123);
        for preamble in [
            vec![root_resource_map(&[]), root_resource_map(&[])],
            vec![android_namespace(), root_resource_map(&[])],
            vec![chunk(0x0180, &[], &[0, 0, 0])],
            vec![resource_map(&[0; 10])],
        ] {
            let bytes = manifest_with(
                string_pool(&MANIFEST_STRINGS, true),
                &preamble,
                &[package, version],
            );
            let error = manifest::read(&bytes)
                .err()
                .context("Accepted a malformed XML resource map")?;
            assert!(error.to_string().contains("resource map"), "{error}");
        }

        let bytes = manifest_with(
            string_pool(&MANIFEST_STRINGS, true),
            &[root_resource_map(&[])],
            &[package, version, (NS, 5, 0x10, 124)],
        );
        let error = manifest::read(&bytes)
            .err()
            .context("Accepted two version attributes")?;
        assert!(error
            .to_string()
            .contains("Duplicate Android manifest attribute"));
        Ok(())
    }

    #[test]
    fn long_strings_use_the_long_length_form_in_both_encodings() {
        let name = format!("{}.sample", "a".repeat(200));
        // UTF-8 keeps a length in at most 15 bits; UTF-16 goes up to 31, and
        // its long form starts at 32768 characters.
        for (utf8, length) in [(true, 300), (false, 40_000)] {
            let version = "9".repeat(length);
            let mut strings = MANIFEST_STRINGS.to_vec();
            strings[2] = &name;
            strings[4] = &version;
            let manifest = manifest_with(
                string_pool(&strings, utf8),
                &[root_resource_map(&[])],
                &[(u32::MAX, 1, 0x03, 2), (NS, 3, 0x03, 4), (NS, 5, 0x10, 1)],
            );
            let metadata =
                manifest::read(&manifest).unwrap_or_else(|error| panic!("utf8={utf8}: {error:#}"));
            assert_eq!(metadata.package, name);
            assert_eq!(metadata.version_name.as_deref(), Some(version.as_str()));
        }
    }

    #[test]
    fn version_codes_require_compiled_android_integers() -> Result<()> {
        let mut strings = MANIFEST_STRINGS.to_vec();
        strings[4] = "456";
        for attribute in [
            (NS, 5, 0x03, 4),
            (NS, 5, 0x01, 0x7f0a_0001),
            (NS, 7, 0x03, 4),
        ] {
            let bytes = manifest_with(
                string_pool(&strings, false),
                &[root_resource_map(&[])],
                &[(u32::MAX, 1, 0x03, 2), attribute],
            );
            let error = manifest::read(&bytes)
                .err()
                .context("Accepted a non-integer Android version code")?;
            assert!(
                error.to_string().contains("compiled Android integer"),
                "{error}"
            );
        }
        Ok(())
    }

    #[test]
    fn reads_only_a_minimum_sdk_declared_directly_in_the_manifest() -> Result<()> {
        let package = "com.example.sample";
        let apk = sample_apk_with_min_sdk(package, 31);
        assert_eq!(read_metadata(Cursor::new(apk))?.min_sdk, Some(31));
        assert_eq!(manifest::read(&sample_manifest(package))?.min_sdk, None);

        let nested = sdk_manifest(
            package,
            0x0101_020c,
            &[
                start_element(12, &[]),
                start_element(9, &[(NS, 10, 0x10, 31)]),
                end_element(9),
                end_element(12),
            ],
        );
        assert_eq!(manifest::read(&nested)?.min_sdk, None);
        Ok(())
    }

    #[test]
    fn rejects_ambiguous_or_non_integer_minimum_sdk_declarations() -> Result<()> {
        let valid = (NS, 10, 0x10, 31);
        for attributes in [
            vec![(NS, 10, 0x03, 11)],
            vec![(NS, 10, 0x01, 0x7f0a_0001)],
            vec![(NS, 10, 0x10, 0)],
            vec![(NS, 10, 0x10, u32::MAX)],
            vec![valid, valid],
        ] {
            let bytes = sdk_manifest(
                "com.example.sample",
                0x0101_020c,
                &[start_element(9, &attributes), end_element(9)],
            );
            let error = manifest::read(&bytes)
                .err()
                .context("Accepted ambiguous minimum SDK metadata")?;
            assert!(error.to_string().contains("minSdkVersion"), "{error}");
        }
        let names_only = sdk_manifest(
            "com.example.sample",
            0,
            &[start_element(9, &[valid]), end_element(9)],
        );
        let error = manifest::read(&names_only)
            .err()
            .context("Accepted a minimum SDK without the Android resource ID")?;
        assert!(error.to_string().contains("resource ID"), "{error}");

        let twice = sdk_manifest(
            "com.example.sample",
            0x0101_020c,
            &[
                start_element(9, &[]),
                end_element(9),
                start_element(9, &[valid]),
                end_element(9),
            ],
        );
        let error = manifest::read(&twice)
            .err()
            .context("Accepted duplicate uses-sdk declarations")?;
        assert!(error.to_string().contains("Duplicate uses-sdk"), "{error}");
        Ok(())
    }

    #[test]
    fn declarations_that_require_splits_or_share_a_user_id_block_installation() -> Result<()> {
        let mut strings = MANIFEST_STRINGS.to_vec();
        strings.extend([
            "split",
            "config.arm64_v8a",
            "isSplitRequired",
            "requiredSplitTypes",
            "abi",
            "sharedUserId",
            "com.example.shared",
        ]);
        for (restriction, expected) in [
            ((u32::MAX, 9, 0x03, 10), "split APK"),
            ((NS, 11, 0x12, u32::MAX), "required splits"),
            ((NS, 11, 0x01, 0x7f0a_0001), "required splits"),
            ((NS, 12, 0x03, 13), "required splits"),
            ((NS, 14, 0x03, 15), "shared Android user ID"),
        ] {
            let bytes = manifest_with(
                string_pool(&strings, false),
                &[root_resource_map(&[
                    0,
                    0,
                    0x0101_0591,
                    0x0101_064e,
                    0,
                    0x0101_000b,
                ])],
                &[(u32::MAX, 1, 0x03, 2), (NS, 5, 0x10, 123), restriction],
            );
            let error = manifest::read(&bytes)
                .err()
                .context("Accepted an unsupported APK manifest")?;
            assert!(error.to_string().contains(expected), "{error}");
        }
        Ok(())
    }

    #[test]
    fn optional_split_attributes_preserve_standalone_apks() -> Result<()> {
        let mut strings = MANIFEST_STRINGS.to_vec();
        strings.extend([
            "split",
            "",
            "isSplitRequired",
            "requiredSplitTypes",
            "splitTypes",
            "abi",
        ]);
        for required_split_types in [0x0101_064e, 0x01df_0001] {
            let bytes = manifest_with(
                string_pool(&strings, false),
                &[root_resource_map(&[
                    0,
                    0,
                    0x0101_0591,
                    required_split_types,
                    0x0101_064f,
                ])],
                &[
                    (u32::MAX, 1, 0x03, 2),
                    (NS, 5, 0x10, 123),
                    (u32::MAX, 9, 0x03, 10),
                    (NS, 11, 0x12, 0),
                    (NS, 12, 0x03, 10),
                    (NS, 13, 0x03, 14),
                ],
            );
            assert_eq!(manifest::read(&bytes)?.version_code, Some(123));
        }
        Ok(())
    }

    /// Any byte of the manifest may be damaged; the reader answers with an
    /// error or a value, never with a panic that would take the window down.
    #[test]
    fn a_damaged_manifest_never_panics() {
        let manifest = manifest_with(
            string_pool(&MANIFEST_STRINGS, false),
            &[root_resource_map(&[]), android_namespace()],
            &[(u32::MAX, 1, 0x03, 2), (NS, 3, 0x03, 4), (NS, 5, 0x10, 123)],
        );
        for index in 0..manifest.len() {
            for value in [0x00, 0x7f, 0x80, 0xff] {
                let mut damaged = manifest.clone();
                damaged[index] = value;
                let _ = manifest::read(&damaged);
            }
        }
    }

    #[test]
    fn a_file_that_is_not_an_apk_says_why() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let folder = std::env::temp_dir().join(format!("ez6-apk-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let renamed = folder.join("sample.zip");
        std::fs::write(&renamed, sample_apk()).unwrap();
        let empty = folder.join("empty.apk");
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("classes.dex", SimpleFileOptions::default())
            .unwrap();
        std::fs::write(&empty, zip.finish().unwrap().into_inner()).unwrap();

        let not_apk = Apk::from_path(renamed);
        let no_manifest = Apk::from_path(empty);
        std::fs::remove_dir_all(&folder).unwrap();

        assert!(not_apk.metadata.is_err());
        let error = no_manifest.metadata.as_ref().err().unwrap();
        assert!(error.contains("AndroidManifest.xml"), "{error}");
        let report = PackageReport::compare(std::slice::from_ref(&no_manifest), BTreeMap::new());
        assert_eq!(report.status(&no_manifest), Installed::Unknown);
    }

    #[test]
    fn manifest_requires_a_valid_android_package_name() {
        for package in ["android", "com.Example_2.sample"] {
            let metadata = manifest::read(&sample_manifest(package)).unwrap();
            assert_eq!(metadata.package, package);
        }
        for package in [
            "invalid package",
            "com..sample",
            "com.2sample",
            "com.sample/",
        ] {
            let error = manifest::read(&sample_manifest(package)).err().unwrap();
            assert_eq!(error.to_string(), "Invalid Android package name");
        }
    }

    #[test]
    fn comparison_distinguishes_matching_missing_different_and_unknown_versions() {
        let file = |package: &str, version_code| Apk {
            path: format!("{package}.apk").into(),
            name: package.to_owned(),
            size: 1,
            digest: None,
            metadata: Ok(Metadata {
                package: package.to_owned(),
                version_name: None,
                version_code,
                min_sdk: None,
            }),
        };
        let files = [
            file("com.example.match", Some(9)),
            file("com.example.missing", Some(2)),
            file("com.example.different", Some(33)),
            file("com.example.unknown", None),
            file("com.example.newer", Some(5)),
        ];
        let report = PackageReport::compare(
            &files,
            BTreeMap::from([
                ("com.example.match".to_owned(), 9),
                ("com.example.different".to_owned(), 22),
                ("com.example.unknown".to_owned(), 3),
                ("com.example.newer".to_owned(), 6),
                ("com.example.unrelated".to_owned(), 4),
            ]),
        );
        assert_eq!(report.status(&files[2]), Installed::Different(22));
        assert_eq!(report.status(&files[4]), Installed::Newer(6));
        assert_eq!(
            (
                report.matched,
                report.missing,
                report.different,
                report.newer,
                report.unknown
            ),
            (1, 1, 1, 1, 1)
        );
        assert!(!report.all_match());
        assert!(!report.versions.contains_key("com.example.unrelated"));
        assert_eq!(
            report.downgrades(&files),
            vec![("com.example.newer", "com.example.newer", 5, 6)]
        );
    }
}
