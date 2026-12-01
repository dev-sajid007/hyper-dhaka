//! The committed client assets must match the generator's output.

use std::path::PathBuf;

#[test]
fn committed_assets_are_up_to_date() {
    let out = std::env::temp_dir().join(format!("hyper-dhaka-assets-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let fresh = game_assets::generate(&out).unwrap();
    let a = game_assets::generate(&out.join("again")).unwrap();
    assert_eq!(fresh, a, "generator is not deterministic");
    let committed = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/game-client/public/assets");
    for (rel, sha) in &fresh.sha256 {
        let bytes = std::fs::read(committed.join(rel))
            .unwrap_or_else(|_| panic!("{rel} missing: run `cargo run -p game-assets --release`"));
        assert_eq!(&game_world::sha256_hex(&bytes), sha, "{rel} is stale: run `cargo run -p game-assets --release`");
    }
    let _ = std::fs::remove_dir_all(&out);
}
