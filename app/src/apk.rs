//! The APK files the operator selected on the PC: what each one is for, and
//! whether the head unit already has that version.

use anyhow::{ensure, Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Seek};
use std::path::PathBuf;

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
    pub metadata: Result<Metadata, String>,
}

pub struct Metadata {
    pub package: String,
    pub version_name: Option<String>,
    pub version_code: Option<u64>,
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
        let size = std::fs::metadata(&path).map_or(0, |file| file.len());
        let metadata = (|| {
            ensure!(
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("apk")),
                "Expected an .apk file"
            );
            read_metadata(File::open(&path).context("Open APK file")?)
        })();
        Self {
            path,
            name,
            size,
            metadata: metadata.map_err(|error| format!("{error:#}")),
        }
    }

    pub fn size_text(&self, language: crate::appearance::Language) -> String {
        crate::model::format_size(self.size, language)
    }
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
        let strings = [
            "manifest",
            "package",
            package,
            "versionName",
            "1.2.3",
            "versionCode",
            "http://schemas.android.com/apk/res/android",
        ];
        let mut offsets = Vec::new();
        let mut data = Vec::new();
        for string in strings {
            offsets.extend((data.len() as u32).to_le_bytes());
            let len = string.len() as u8;
            data.extend([len, len]);
            data.extend(string.as_bytes());
            data.push(0);
        }
        offsets.extend(data);
        let header: Vec<u8> = [7_u32, 0, 0x100, 28 + 7 * 4, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let mut children = chunk(1, &header, &offsets);
        let mut element = Vec::new();
        element.extend(u32::MAX.to_le_bytes());
        element.extend(0_u32.to_le_bytes());
        for value in [20_u16, 20, 3, 0, 0, 0] {
            element.extend(value.to_le_bytes());
        }
        for (namespace, name, value_type, value) in [
            (u32::MAX, 1_u32, 0x03, 2_u32),
            (6, 3, 0x03, 4),
            (6, 5, 0x10, 123),
        ] {
            for field in [namespace, name, u32::MAX] {
                element.extend(field.to_le_bytes());
            }
            element.extend([8, 0, 0, value_type]);
            element.extend(value.to_le_bytes());
        }
        children.extend(chunk(0x0102, &[0; 8], &element));
        chunk(3, &[], &children)
    }

    pub(crate) fn sample_apk() -> Vec<u8> {
        let mut apk = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        apk.start_file("AndroidManifest.xml", options).unwrap();
        apk.write_all(&sample_manifest("com.example.sample"))
            .unwrap();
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
    fn truncated_binary_xml_returns_an_error() {
        let bytes = sample_manifest("com.example.sample");
        for length in 0..bytes.len() {
            assert!(manifest::read(&bytes[..length]).is_err());
        }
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
            metadata: Ok(Metadata {
                package: package.to_owned(),
                version_name: None,
                version_code,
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
