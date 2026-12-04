use sha2::{Digest, Sha256};

// The source and bundled binary recorded together in 3d14e8c. CI must detect
// changes to either member of this pair before packaging the executable.
const SOURCE_SHA256: &str = "b9733f0111726834e3cbecf9dd4e2aaa250611f65f58b38933155be815e174e5";
const DEX_SHA256: &str = "bfd6b3c461e858bc972aeb0dc0eec95607f41728dd3a4d5a7872f4b2745fa7a5";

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
