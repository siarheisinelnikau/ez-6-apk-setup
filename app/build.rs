const APP_ICON: &str = "Assets/MazdaEZ6Installer-NightProfile.ico";

fn main() {
    println!("cargo:rerun-if-changed=Assets/MazdaEZ6Installer.manifest");
    println!("cargo:rerun-if-changed={APP_ICON}");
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

    let helper_assets = std::path::Path::new("Assets/helper");
    for name in ["InstallHelper.dex", "ez6_payload.txt", "ez6_unlock.sh"] {
        let path = helper_assets.join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        assert!(
            path.is_file(),
            "Missing {}. See docs/InstallHelper.java for the source.",
            path.display()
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
