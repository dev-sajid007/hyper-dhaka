//! End-to-end importer checks on the pinned Mirpur-10 extract.

use std::path::{Path, PathBuf};

use game_gis::district::{generate, Spec};
use game_gis::export::{export, SourceInfo};
use game_gis::osm;
use game_world::{load_map, sha256_hex};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn spec() -> Spec {
    Spec { name: "mirpur10".into(), origin_way: 24_787_810, half_extent: 256.0, chunk_size: 128.0 }
}

fn build_into(out: &Path) -> game_protocol::MapManifest {
    let src = repo().join("assets/maps/mirpur10/source/overpass-2026-12-01.json");
    let bytes = std::fs::read(&src).expect("pinned extract present");
    assert_eq!(
        sha256_hex(&bytes),
        "f81b4a2ad05a76cafd79eea03c9fc4e9e1305cbd5f9cade65dd3bca949c0b2b2",
        "pinned extract changed"
    );
    let data = osm::parse(&bytes).unwrap();
    let district = generate(&data, &spec()).unwrap();
    let info = SourceInfo {
        file: "overpass-2026-12-01.json".into(),
        sha256: sha256_hex(&bytes),
        osm_timestamp: data.timestamp,
    };
    export(&district, &spec(), &info, out).unwrap()
}

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hyper-dhaka-gis-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn build_is_deterministic_and_loads() {
    let (a, b) = (temp_dir("a"), temp_dir("b"));
    let ma = build_into(&a);
    let mb = build_into(&b);
    assert_eq!(ma, mb, "two builds differ");
    assert_eq!(ma.chunks.len(), 16, "512 m district in 128 m chunks");
    for c in &ma.chunks {
        assert!(c.lod1_triangles > 0 && c.lod1_triangles < c.triangles, "LOD1 of {},{} is not simpler", c.x, c.z);
        assert_ne!(c.lod1, c.render);
    }

    let loaded = load_map(&a).expect("generated map validates");
    assert!(loaded.prisms.len() > 500, "expected buildings, got {} prisms", loaded.prisms.len());
    let world = loaded.world_config("/maps/mirpur10");
    game_world::validate(&world, 0.35).expect("spawns are clear of buildings and pillars");

    let _ = std::fs::remove_dir_all(&a);
    let _ = std::fs::remove_dir_all(&b);
}

/// The committed build must match what the importer produces now.
#[test]
fn committed_build_is_up_to_date() {
    let out = temp_dir("committed");
    let fresh = build_into(&out);
    let committed = std::fs::read_to_string(repo().join("assets/maps/mirpur10/build/manifest.json"))
        .expect("committed manifest present");
    let committed: game_protocol::MapManifest = serde_json::from_str(&committed).unwrap();
    assert_eq!(fresh, committed, "assets/maps/mirpur10/build is stale: run `cargo run -p game-gis --release`");
    let _ = std::fs::remove_dir_all(&out);
}
