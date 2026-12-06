//! The binary `AndroidManifest.xml` inside an APK. Reads the package identity
//! and checks that the file can be considered for standalone installation.

use super::Metadata;
use anyhow::{bail, ensure, Context, Result};

// Binary XML layout: AOSP libs/androidfw/include/androidfw/ResourceTypes.h.
const XML: u16 = 0x0003;
const STRING_POOL: u16 = 0x0001;
const RESOURCE_MAP: u16 = 0x0180;
const START_ELEMENT: u16 = 0x0102;
const END_ELEMENT: u16 = 0x0103;
const NO_STRING: u32 = u32::MAX;
const ANDROID_NS: &str = "http://schemas.android.com/apk/res/android";
const SPLITS_REQUIRED: &str = "This APK declares required splits. Select a complete standalone APK";
const MIN_SDK_RESOURCE_ID: u32 = 0x0101_020c;

// Nonzero IDs come from AOSP core/res/res/values/public-final.xml.
const ROOT_ATTRIBUTES: [(&str, u32); 9] = [
    ("package", 0),
    ("split", 0),
    ("sharedUserId", 0x0101_000b),
    ("versionCode", 0x0101_021b),
    ("versionName", 0x0101_021c),
    ("versionCodeMajor", 0x0101_0576),
    ("isSplitRequired", 0x0101_0591),
    ("requiredSplitTypes", 0x0101_064e),
    ("splitTypes", 0x0101_064f),
];

/// The manifest fields a bundle needs in addition to the package identity.
pub(super) struct ManifestInfo {
    pub metadata: Metadata,
    pub split: Option<String>,
    pub is_split_required: bool,
    pub required_split_types: Option<String>,
    pub required_split_types_unreadable: bool,
    pub split_types: Option<String>,
}

/// The strict reader for a standalone APK: a split file or a base that
/// demands splits is not standalone, and is refused here.
pub(super) fn read(bytes: &[u8]) -> Result<Metadata> {
    let info = parse(bytes)?;
    ensure!(
        info.split.is_none(),
        "This file is a split APK. Select a complete standalone APK"
    );
    ensure!(!info.is_split_required, SPLITS_REQUIRED);
    ensure!(
        !info.required_split_types_unreadable
            && info
                .required_split_types
                .as_deref()
                .is_none_or(str::is_empty),
        SPLITS_REQUIRED
    );
    Ok(info.metadata)
}

/// The bundle reader: base and split files are both valid here, and the
/// split metadata is returned to the bundle assembler.
pub(super) fn read_bundle(bytes: &[u8]) -> Result<ManifestInfo> {
    parse(bytes)
}

fn parse(bytes: &[u8]) -> Result<ManifestInfo> {
    let xml = Chunk::read(bytes)?;
    ensure!(
        xml.kind == XML,
        "AndroidManifest.xml is not Android binary XML"
    );
    let mut chunks = &xml.bytes[xml.header_size..];
    let mut pool = None;
    let mut resource_map = None;
    let mut nodes_started = false;
    while !chunks.is_empty() {
        let chunk = Chunk::read(chunks)?;
        match chunk.kind {
            STRING_POOL => {
                ensure!(
                    pool.is_none() && !nodes_started,
                    "Misplaced or duplicate Android XML string pool"
                );
                pool = Some(StringPool::read(&chunk)?);
            }
            RESOURCE_MAP => {
                ensure!(
                    resource_map.is_none() && !nodes_started,
                    "Misplaced or duplicate Android XML resource map"
                );
                ensure!(
                    chunk.header_size.is_multiple_of(4) && chunk.bytes.len().is_multiple_of(4),
                    "Invalid Android XML resource map size"
                );
                resource_map = Some(&chunk.bytes[chunk.header_size..]);
            }
            START_ELEMENT => {
                let pool = pool.context("Missing Android XML string pool")?;
                let resource_map = resource_map.unwrap_or_default();
                ensure!(
                    resource_map.len() <= pool.offsets.len(),
                    "Android XML resource map exceeds the string pool"
                );
                let mut info =
                    read_manifest(&chunk.bytes[chunk.header_size..], &pool, resource_map)?;
                info.metadata.min_sdk =
                    read_min_sdk(&chunks[chunk.bytes.len()..], &pool, resource_map)?;
                return Ok(info);
            }
            // Android reads its string pool and resource map before the first XML node.
            0x0100..=0x017f => nodes_started = true,
            _ => {}
        }
        chunks = &chunks[chunk.bytes.len()..];
    }
    bail!("Missing Android manifest element")
}

struct Chunk<'a> {
    kind: u16,
    header_size: usize,
    bytes: &'a [u8],
}

impl<'a> Chunk<'a> {
    fn read(bytes: &'a [u8]) -> Result<Self> {
        let kind = u16_at(bytes, 0)?;
        let header_size = usize::from(u16_at(bytes, 2)?);
        let size = u32_at(bytes, 4)? as usize;
        ensure!(
            header_size >= 8 && size >= header_size,
            "Invalid Android XML chunk size"
        );
        let bytes = bytes.get(..size).context("Truncated Android XML chunk")?;
        Ok(Self {
            kind,
            header_size,
            bytes,
        })
    }
}

struct StringPool<'a> {
    offsets: &'a [u8],
    data: &'a [u8],
    utf8: bool,
}

impl<'a> StringPool<'a> {
    fn read(chunk: &Chunk<'a>) -> Result<Self> {
        ensure!(chunk.header_size >= 28, "Invalid Android XML string pool");
        let bytes = chunk.bytes;
        let count = u32_at(bytes, 8)? as usize;
        let utf8 = u32_at(bytes, 16)? & 0x100 != 0;
        let start = u32_at(bytes, 20)? as usize;
        let end_offsets = chunk
            .header_size
            .checked_add(count.checked_mul(4).context("String pool is too large")?)
            .context("String pool is too large")?;
        ensure!(end_offsets <= start, "Invalid Android XML string offsets");
        let offsets = bytes
            .get(chunk.header_size..end_offsets)
            .context("Truncated string offsets")?;
        let data = bytes.get(start..).context("Truncated string pool")?;
        Ok(Self {
            offsets,
            data,
            utf8,
        })
    }

    fn string(&self, index: u32) -> Result<String> {
        let index = (index as usize)
            .checked_mul(4)
            .context("String index is too large")?;
        let offset = u32_at(self.offsets, index)? as usize;
        let mut data = self
            .data
            .get(offset..)
            .context("Invalid Android XML string offset")?;
        if self.utf8 {
            read_utf8_len(&mut data)?;
            let len = read_utf8_len(&mut data)?;
            let bytes = data.get(..len).context("Truncated UTF-8 value")?;
            Ok(std::str::from_utf8(bytes)?.to_owned())
        } else {
            let first = usize::from(u16_at(data, 0)?);
            let (len, start) = if first & 0x8000 != 0 {
                (
                    ((first & 0x7fff) << 16) | usize::from(u16_at(data, 2)?),
                    4_usize,
                )
            } else {
                (first, 2_usize)
            };
            let end = start
                .checked_add(len.checked_mul(2).context("String is too large")?)
                .context("String is too large")?;
            let bytes = data.get(start..end).context("Truncated UTF-16 value")?;
            let value: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            Ok(String::from_utf16(&value)?)
        }
    }
}

fn read_manifest(
    element: &[u8],
    pool: &StringPool<'_>,
    resource_map: &[u8],
) -> Result<ManifestInfo> {
    ensure!(
        pool.string(u32_at(element, 4)?)? == "manifest",
        "Missing Android manifest root"
    );
    let mut package = None;
    let mut version_name = None;
    let mut version_code = None;
    let mut version_major = None;
    let mut split = None;
    let mut is_split_required = false;
    let mut required_split_types = None;
    let mut required_split_types_unreadable = false;
    let mut split_types = None;
    let mut seen = [false; ROOT_ATTRIBUTES.len()];

    for attribute in element_attributes(element)? {
        let namespace = u32_at(attribute, 0)?;
        let namespace = (namespace != NO_STRING)
            .then(|| pool.string(namespace))
            .transpose()?;
        let name_index = u32_at(attribute, 4)?;
        let name = pool.string(name_index)?;
        let resource_id = attribute_resource_id(resource_map, name_index)?;
        let tracked = ROOT_ATTRIBUTES.iter().position(|&(attribute_name, id)| {
            name == attribute_name && namespace.as_deref() == (id != 0).then_some(ANDROID_NS)
        });
        let agrees = match tracked {
            Some(index) => resource_id == ROOT_ATTRIBUTES[index].1,
            None => !ROOT_ATTRIBUTES
                .iter()
                .any(|&(_, id)| id != 0 && id == resource_id),
        };
        ensure!(agrees, "Conflicting Android manifest attribute resource ID");
        if let Some(index) = tracked {
            ensure!(!seen[index], "Duplicate Android manifest attribute {name}");
            seen[index] = true;
        }

        if namespace.is_none() {
            match name.as_str() {
                "package" => package = attribute_string(attribute, pool)?,
                "split" => {
                    split = match attribute_string(attribute, pool)? {
                        Some(value) if !value.is_empty() => Some(value),
                        Some(_) => None,
                        // A referenced split name cannot be resolved from the
                        // manifest alone; a strict read refuses it.
                        None => Some("unreadable".to_owned()),
                    };
                }
                _ => {}
            }
            continue;
        }
        if namespace.as_deref() != Some(ANDROID_NS) {
            continue;
        }
        match name.as_str() {
            "versionName" => {
                version_name = attribute_string(attribute, pool)?.filter(|name| !name.is_empty())
            }
            "versionCode" => version_code = Some(integer_attribute(attribute, &name)?),
            "versionCodeMajor" => version_major = Some(integer_attribute(attribute, &name)?),
            "isSplitRequired" => {
                is_split_required = match attribute[15] {
                    0x12 => u32_at(attribute, 16)? != 0,
                    // A referenced or otherwise unresolvable boolean is not
                    // evidence that splits are optional.
                    _ => true,
                };
            }
            "requiredSplitTypes" => match attribute_string(attribute, pool)? {
                Some(value) => required_split_types = Some(value),
                None => required_split_types_unreadable = true,
            },
            "splitTypes" => split_types = attribute_string(attribute, pool)?,
            "sharedUserId" => bail!("APKs declaring a shared Android user ID are unsupported"),
            _ => {}
        }
    }
    let package = package
        .filter(|name| !name.is_empty())
        .context("Missing manifest package name")?;
    ensure!(
        super::valid_package_name(&package),
        "Invalid Android package name"
    );
    let version_code =
        version_code.map(|code| (u64::from(version_major.unwrap_or(0)) << 32) | u64::from(code));
    Ok(ManifestInfo {
        metadata: Metadata {
            package,
            version_name,
            version_code,
            min_sdk: None,
        },
        split,
        is_split_required,
        required_split_types,
        required_split_types_unreadable,
        split_types,
    })
}

fn read_min_sdk(
    mut chunks: &[u8],
    pool: &StringPool<'_>,
    resource_map: &[u8],
) -> Result<Option<u32>> {
    let mut depth = 1;
    let mut seen_uses_sdk = false;
    let mut minimum = None;
    while !chunks.is_empty() {
        let chunk = Chunk::read(chunks)?;
        let element = &chunk.bytes[chunk.header_size..];
        match chunk.kind {
            START_ELEMENT => {
                if depth == 1 && pool.string(u32_at(element, 4)?)? == "uses-sdk" {
                    ensure!(
                        u32_at(element, 0)? == NO_STRING,
                        "Invalid uses-sdk namespace"
                    );
                    ensure!(!seen_uses_sdk, "Duplicate uses-sdk declarations");
                    seen_uses_sdk = true;
                    minimum = min_sdk_attribute(element, pool, resource_map)?;
                }
                depth += 1;
            }
            END_ELEMENT => {
                depth -= 1;
                if depth == 0 {
                    ensure!(
                        pool.string(u32_at(element, 4)?)? == "manifest",
                        "Invalid Android manifest closing element"
                    );
                    return Ok(minimum);
                }
            }
            _ => {}
        }
        chunks = &chunks[chunk.bytes.len()..];
    }
    bail!("Missing Android manifest closing element")
}

fn min_sdk_attribute(
    element: &[u8],
    pool: &StringPool<'_>,
    resource_map: &[u8],
) -> Result<Option<u32>> {
    let mut minimum = None;
    for attribute in element_attributes(element)? {
        let namespace = u32_at(attribute, 0)?;
        let name_index = u32_at(attribute, 4)?;
        let android_name = pool.string(name_index)? == "minSdkVersion"
            && namespace != NO_STRING
            && pool.string(namespace)? == ANDROID_NS;
        let android_id = attribute_resource_id(resource_map, name_index)? == MIN_SDK_RESOURCE_ID;
        ensure!(
            android_name == android_id,
            "Conflicting minSdkVersion resource ID"
        );
        if android_name {
            ensure!(minimum.is_none(), "Duplicate minSdkVersion attributes");
            let value = integer_attribute(attribute, "minSdkVersion")?;
            ensure!(
                value > 0 && i32::try_from(value).is_ok(),
                "Invalid minSdkVersion"
            );
            minimum = Some(value);
        }
    }
    Ok(minimum)
}

fn element_attributes(element: &[u8]) -> Result<std::slice::ChunksExact<'_, u8>> {
    let start = usize::from(u16_at(element, 8)?);
    let size = usize::from(u16_at(element, 10)?);
    let count = usize::from(u16_at(element, 12)?);
    ensure!(start >= 20 && size >= 20, "Invalid manifest attributes");
    let end = start
        .checked_add(
            size.checked_mul(count)
                .context("Too many manifest attributes")?,
        )
        .context("Too many manifest attributes")?;
    let attributes = element
        .get(start..end)
        .context("Truncated manifest attributes")?;
    Ok(attributes.chunks_exact(size))
}

fn attribute_resource_id(resource_map: &[u8], name_index: u32) -> Result<u32> {
    let index = name_index as usize;
    if index >= resource_map.len() / 4 {
        return Ok(0);
    }
    let id = u32_at(resource_map, index * 4)?;
    // Android T's published staged alias for requiredSplitTypes.
    Ok(if id == 0x01df_0001 { 0x0101_064e } else { id })
}

fn attribute_string(attribute: &[u8], pool: &StringPool<'_>) -> Result<Option<String>> {
    let index = match attribute[15] {
        0x03 => u32_at(attribute, 16)?,
        // Referenced values belong to the resources table, not the manifest.
        0x01 | 0x02 => return Ok(None),
        _ => u32_at(attribute, 8)?,
    };
    (index != NO_STRING).then(|| pool.string(index)).transpose()
}

fn integer_attribute(attribute: &[u8], name: &str) -> Result<u32> {
    ensure!(
        matches!(attribute[15], 0x10 | 0x11),
        "{name} must be a compiled Android integer"
    );
    u32_at(attribute, 16)
}

fn read_utf8_len(data: &mut &[u8]) -> Result<usize> {
    let (&first, rest) = data.split_first().context("Missing UTF-8 string length")?;
    *data = rest;
    if first & 0x80 != 0 {
        let (&second, rest) = data
            .split_first()
            .context("Incomplete UTF-8 string length")?;
        *data = rest;
        Ok((usize::from(first & 0x7f) << 8) | usize::from(second))
    } else {
        Ok(usize::from(first))
    }
}

fn u16_at(bytes: &[u8], offset: usize) -> Result<u16> {
    let value = bytes
        .get(offset..)
        .and_then(|tail| tail.first_chunk::<2>())
        .context("Truncated Android XML field")?;
    Ok(u16::from_le_bytes(*value))
}

fn u32_at(bytes: &[u8], offset: usize) -> Result<u32> {
    let value = bytes
        .get(offset..)
        .and_then(|tail| tail.first_chunk::<4>())
        .context("Truncated Android XML field")?;
    Ok(u32::from_le_bytes(*value))
}
