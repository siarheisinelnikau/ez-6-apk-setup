#![expect(
    clippy::expect_used,
    reason = "a build script has no caller to hand a missing asset to"
)]
const APP_ICON: &str = "Assets/MazdaEZ6Installer-NightProfile.ico";
/// The preparation script is `include_str!`-ed into the program; declaring it
/// here as well keeps the rebuild obvious in the build log.
const PREPARE_SCRIPT: &str = "Assets/ez6-prepare.sh";

fn main() {
    println!("cargo:rerun-if-changed=Assets/MazdaEZ6Installer.manifest");
    println!("cargo:rerun-if-changed={APP_ICON}");
    println!("cargo:rerun-if-changed={PREPARE_SCRIPT}");
    assert!(
        std::path::Path::new(PREPARE_SCRIPT).is_file(),
        "Missing {PREPARE_SCRIPT}: the preparation script is shipped as a file."
    );
    let adb_assets = std::path::Path::new("Assets/adb");
    for name in [
        "adb.exe",
        "AdbWinApi.dll",
        "AdbWinUsbApi.dll",
        "NOTICE.txt",
        "source.properties",
    ] {
        let path = adb_assets.join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        assert!(
            path.is_file(),
            "Missing {}. Run scripts/prepare-adb.ps1 before building.",
            path.display()
        );
    }
    let properties = std::fs::read_to_string(adb_assets.join("source.properties"))
        .expect("read ADB package metadata");
    let version = properties
        .lines()
        .filter_map(|line| line.split_once('='))
        .find_map(|(key, value)| (key.trim() == "Pkg.Revision").then(|| value.trim()))
        .filter(|value| {
            !value.is_empty()
                && value
                    .split('.')
                    .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        })
        .expect("read ADB package version");
    println!("cargo:rustc-env=BUNDLED_ADB_VERSION={version}");

    // A key that cannot be read would only show up as every update being
    // refused, long after the build that carried it was shipped. Both of these
    // are read by option_env!, so a rebuild has to be asked for by name.
    println!("cargo:rerun-if-env-changed=MAZDA_EZ6_UPDATE_KEY");
    println!("cargo:rerun-if-env-changed=MAZDA_EZ6_RELEASE_REPOSITORY");
    if let Ok(key) = std::env::var("MAZDA_EZ6_UPDATE_KEY") {
        assert!(
            key.is_empty() || (key.len() == 128 && key.bytes().all(|byte| byte.is_ascii_hexdigit())),
            "MAZDA_EZ6_UPDATE_KEY must be the 128 hexadecimal characters scripts/new-update-key.ps1 prints"
        );
    }

    let mut resources = winresource::WindowsResource::new();
    resources.set_manifest_file("Assets/MazdaEZ6Installer.manifest");
    resources.set_icon(APP_ICON);
    resources.set("ProductName", "EZ-6 APK Setup, Language & Time Zone");
    resources.set("FileDescription", "EZ-6 APK Setup, Language & Time Zone");
    resources.set("OriginalFilename", "EZ6APKSetup.exe");
    resources.compile().expect("compile Windows resources");
}
