//! Deterministic procedural client assets: tiling PBR surface textures
//! (albedo + normal) and an HDR sky with matching sun parameters.

pub mod canvas;
pub mod sky;
pub mod textures;

use std::collections::BTreeMap;
use std::path::Path;

use game_world::sha256_hex;
use serde::Serialize;

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TextureEntry {
    pub albedo: String,
    pub normal: Option<String>,
    /// Metres of surface covered by one repeat.
    pub width_m: f64,
    pub height_m: f64,
}

/// `index.json`: what was generated and the checksum of every file.
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AssetIndex {
    pub generator: String,
    pub textures: BTreeMap<String, TextureEntry>,
    pub sky: String,
    pub sky_info: sky::SkyInfo,
    pub sha256: BTreeMap<String, String>,
}

/// Generate everything into `out` (`textures/`, `sky/`, `index.json`).
pub fn generate(out: &Path) -> std::io::Result<AssetIndex> {
    std::fs::create_dir_all(out.join("textures"))?;
    std::fs::create_dir_all(out.join("sky"))?;
    let mut sha = BTreeMap::new();
    let mut write = |rel: String, bytes: Vec<u8>| -> std::io::Result<String> {
        std::fs::write(out.join(&rel), &bytes)?;
        sha.insert(rel.clone(), sha256_hex(&bytes));
        Ok(rel)
    };
    let mut entries = BTreeMap::new();
    for t in textures::all() {
        let albedo = write(format!("textures/{}.png", t.tile.name), t.canvas.png_rgb())?;
        let normal = match t.normal {
            Some(strength) => Some(write(format!("textures/{}_n.png", t.tile.name), t.canvas.png_normal(strength))?),
            None => None,
        };
        entries.insert(
            t.tile.name.to_string(),
            TextureEntry { albedo, normal, width_m: t.tile.width, height_m: t.tile.height },
        );
    }
    let hdr = canvas::encode_hdr(sky::WIDTH, sky::HEIGHT, &sky::render());
    let sky_file = write("sky/sky.hdr".into(), hdr)?;
    let index = AssetIndex {
        generator: "hyper-dhaka game-assets 1".into(),
        textures: entries,
        sky: sky_file,
        sky_info: sky::info(),
        sha256: sha,
    };
    std::fs::write(out.join("index.json"), serde_json::to_string_pretty(&index).expect("index serialises") + "\n")?;
    Ok(index)
}
