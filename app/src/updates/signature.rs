//! The publisher's signature on an update.
//!
//! The checksum beside a release executable only proves the download arrived
//! intact: whoever can publish a release can publish a matching checksum. The
//! signature is what ties a release to the key its builds were made to trust.
//! `scripts/sign-update.ps1` signs a statement naming the version, the asset
//! and its SHA-256 with ECDSA P-256, and Windows' own CNG checks it here, so
//! the check needs no cryptography of the program's own.

use anyhow::{bail, ensure, Context, Result};
use semver::Version;
use sha2::{Digest, Sha256};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Security::Cryptography::{
    BCryptCloseAlgorithmProvider, BCryptDestroyKey, BCryptImportKeyPair,
    BCryptOpenAlgorithmProvider, BCryptVerifySignature, BCRYPT_ALG_HANDLE, BCRYPT_ECCKEY_BLOB,
    BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALGORITHM, BCRYPT_ECDSA_PUBLIC_P256_MAGIC,
    BCRYPT_KEY_HANDLE,
};

/// The public key releases are checked against: the P-256 point `X || Y` as
/// 128 hexadecimal characters, built in from `MAZDA_EZ6_UPDATE_KEY`. A build
/// without one has nothing to check a release against and offers none.
pub(super) fn update_key() -> Option<&'static str> {
    option_env!("MAZDA_EZ6_UPDATE_KEY").filter(|key| !key.is_empty())
}

/// What the publisher signs: kept byte for byte in step with
/// `scripts/sign-update.ps1`.
pub(super) fn statement(version: &Version, asset: &str, sha256: &str) -> Vec<u8> {
    format!("EZ6APKSetup update\nversion={version}\nasset={asset}\nsha256={sha256}\n").into_bytes()
}

/// Checks a hex signature file's contents against `statement`.
pub(super) fn verify(public_key: &str, statement: &[u8], signature: &str) -> Result<()> {
    let key: [u8; 64] = from_hex(public_key.trim())
        .and_then(|bytes| bytes.try_into().ok())
        .context("Invalid update public key")?;
    let signature: [u8; 64] = from_hex(signature.trim())
        .and_then(|bytes| bytes.try_into().ok())
        .context("Invalid update signature file")?;
    let digest = Sha256::digest(statement);
    ensure!(
        verify_p256(&key, &digest, &signature)?,
        "The update is not signed with this program's key"
    );
    Ok(())
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    // `from_str_radix` alone would also take a sign, so "+1" would read as 1.
    if !text.len().is_multiple_of(2) || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).ok())
        .collect()
}

/// `Ok(false)` is a signature that does not verify; `Err` is CNG refusing the
/// key or the call.
fn verify_p256(key: &[u8; 64], digest: &[u8], signature: &[u8; 64]) -> Result<bool> {
    const STATUS_SUCCESS: i32 = 0;
    const STATUS_INVALID_SIGNATURE: i32 = 0xC000_A000_u32 as i32;

    let header = BCRYPT_ECCKEY_BLOB {
        dwMagic: BCRYPT_ECDSA_PUBLIC_P256_MAGIC,
        cbKey: 32,
    };
    let mut blob = Vec::with_capacity(size_of::<BCRYPT_ECCKEY_BLOB>() + key.len());
    blob.extend_from_slice(&header.dwMagic.to_le_bytes());
    blob.extend_from_slice(&header.cbKey.to_le_bytes());
    blob.extend_from_slice(key);

    let mut algorithm: BCRYPT_ALG_HANDLE = null_mut();
    // SAFETY: the out pointer is a local, and the algorithm name is a static
    // wide string from windows-sys.
    let status = unsafe {
        BCryptOpenAlgorithmProvider(&mut algorithm, BCRYPT_ECDSA_P256_ALGORITHM, null(), 0)
    };
    if status != STATUS_SUCCESS {
        bail!("Windows could not open ECDSA P-256 (NTSTATUS {status:#x})");
    }
    let mut handle: BCRYPT_KEY_HANDLE = null_mut();
    // SAFETY: `blob` outlives the call and its length is passed with it.
    let status = unsafe {
        BCryptImportKeyPair(
            algorithm,
            null_mut(),
            BCRYPT_ECCPUBLIC_BLOB,
            &mut handle,
            blob.as_ptr(),
            blob.len() as u32,
            0,
        )
    };
    let result = if status != STATUS_SUCCESS {
        Err(anyhow::anyhow!(
            "Windows refused the update public key (NTSTATUS {status:#x})"
        ))
    } else {
        // SAFETY: the key handle was just imported, and both buffers outlive
        // the call with their lengths passed alongside.
        let status = unsafe {
            BCryptVerifySignature(
                handle,
                null(),
                digest.as_ptr(),
                digest.len() as u32,
                signature.as_ptr(),
                signature.len() as u32,
                0,
            )
        };
        // SAFETY: the handle is ours and is not used after this.
        unsafe { BCryptDestroyKey(handle) };
        match status {
            STATUS_SUCCESS => Ok(true),
            STATUS_INVALID_SIGNATURE => Ok(false),
            status => Err(anyhow::anyhow!(
                "Windows could not check the update signature (NTSTATUS {status:#x})"
            )),
        }
    };
    // SAFETY: the provider is ours and is not used after this.
    unsafe { BCryptCloseAlgorithmProvider(algorithm, 0) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made by `scripts/new-update-key.ps1` and `scripts/sign-update.ps1` for a
    // file `EZ6APKSetup-v1.2.3.exe` holding the ASCII text "fixture
    // executable". The private half was thrown away; the pair exists only to
    // prove the script and CNG agree on what a signature is.
    const KEY: &str = "c2d0791558f619bb1d64c07efee1fb48146f93f821517c632cbe56aa44d67f317d8f04fa48e76472661a8c439c49a459739f9012f9e4cbc939ed8228ef0c83f3";
    const SIGNATURE: &str = "2597c3e308631bc34d38c8c25d1fdcab1d2b7fd49bf8f127364fd43488353bb6110ce9a2bc57fa78747fd3489728b52e2a9999f6b92446e6ceba48c33abde3ee\n";
    const ASSET: &str = "EZ6APKSetup-v1.2.3.exe";
    const SHA256: &str = "6f1af2dfc4d7f16dacf404b1f6c9fd4a65cfffb8edde6dcf957463a0e41fb1ed";

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|_| Version::new(0, 0, 0))
    }

    #[test]
    fn a_release_signed_by_the_script_verifies() -> Result<()> {
        verify(KEY, &statement(&version("1.2.3"), ASSET, SHA256), SIGNATURE)
    }

    #[test]
    fn a_signature_does_not_carry_over_to_another_version_file_or_build() {
        for statement in [
            statement(&version("1.2.4"), ASSET, SHA256),
            statement(&version("1.2.3"), "EZ6APKSetup-v1.2.3-arm64.exe", SHA256),
            statement(&version("1.2.3"), ASSET, &SHA256.replace('6', "7")),
        ] {
            let error = verify(KEY, &statement, SIGNATURE).err();
            assert!(
                error.is_some_and(|error| error.to_string().contains("not signed")),
                "{}",
                String::from_utf8_lossy(&statement)
            );
        }
    }

    #[test]
    fn a_damaged_signature_or_key_is_refused() {
        let statement = statement(&version("1.2.3"), ASSET, SHA256);
        let flipped = format!("3{}", &SIGNATURE[1..]);
        assert!(verify(KEY, &statement, &flipped).is_err());
        assert!(verify(KEY, &statement, "").is_err());
        assert!(verify(KEY, &statement, &SIGNATURE[..100]).is_err());
        assert!(verify(&KEY[..126], &statement, SIGNATURE).is_err());
        // A point that is not on the curve.
        assert!(verify(&"11".repeat(64), &statement, SIGNATURE).is_err());
    }

    #[test]
    fn hex_is_read_strictly() {
        assert_eq!(from_hex("00ff7A"), Some(vec![0, 255, 122]));
        assert_eq!(from_hex("0"), None);
        assert_eq!(from_hex("zz"), None);
        assert_eq!(from_hex("+1"), None);
        assert_eq!(from_hex("ёё"), None);
    }
}
