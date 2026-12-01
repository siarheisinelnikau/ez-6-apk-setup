use sha2::{Digest, Sha256};

// The source and bundled binary recorded together in 3d14e8c. CI must detect
// changes to either member of this pair before packaging the executable.
const SOURCE_SHA256: &str = "50ad6e514d8f91764ece5a57523d530b4e862eee74427bcbc4111cd16a98fb11";
const DEX_SHA256: &str = "12667807e8e581588933e6c14405af83c2308e565c45c8a24a1b51a5669aae60";

#[test]
fn helper_assets_match_the_recorded_pair() {
    let source = include_str!("../../docs/InstallHelper.java").replace("\r\n", "\n");
    let dex = include_bytes!("../Assets/helper/InstallHelper.dex");
    assert_eq!(
        format!("{:x}", Sha256::digest(source.as_bytes())),
        SOURCE_SHA256,
        "InstallHelper.java differs from the source recorded with the bundled DEX"
    );
    assert_eq!(
        format!("{:x}", Sha256::digest(dex)),
        DEX_SHA256,
        "InstallHelper.dex differs from the bundled asset recorded with the source"
    );
}
