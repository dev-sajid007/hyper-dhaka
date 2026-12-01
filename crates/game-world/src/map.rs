//! Loading and validating a generated chunk map from disk.

use std::path::{Path, PathBuf};

use game_protocol::{
    is_safe_asset_name, ChunkCollision, MapManifest, MapRef, Obstacle, Prism, Vec3, WorldConfig, MAP_FORMAT_VERSION,
};
use sha2::{Digest, Sha256};

#[derive(Debug, thiserror::Error)]
pub enum MapError {
    #[error("cannot read {path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("invalid JSON in {path}: {source}")]
    Json { path: PathBuf, source: serde_json::Error },
    #[error("unsupported map format version {0} (expected {MAP_FORMAT_VERSION})")]
    FormatVersion(u32),
    #[error("unsafe asset file name {0:?} in manifest")]
    UnsafeName(String),
    #[error("checksum mismatch for {file}: manifest {expected}, file {actual}")]
    Checksum { file: String, expected: String, actual: String },
    #[error("chunk file {file} declares chunk {declared:?}, manifest says {expected:?}")]
    ChunkMismatch { file: String, declared: [i32; 2], expected: [i32; 2] },
    #[error("invalid prism #{index} in {file}")]
    InvalidPrism { file: String, index: usize },
    #[error("manifest has no spawn points or an invalid extent")]
    InvalidLayout,
}

/// A validated map: its manifest plus every collision prism.
#[derive(Debug, Clone)]
pub struct LoadedMap {
    pub dir: PathBuf,
    pub manifest: MapManifest,
    pub prisms: Vec<Prism>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn read(path: &Path) -> Result<Vec<u8>, MapError> {
    std::fs::read(path).map_err(|source| MapError::Io { path: path.to_path_buf(), source })
}

fn checked(dir: &Path, name: &str, expected: &str) -> Result<Vec<u8>, MapError> {
    if !is_safe_asset_name(name) {
        return Err(MapError::UnsafeName(name.to_string()));
    }
    let bytes = read(&dir.join(name))?;
    let actual = sha256_hex(&bytes);
    if actual != expected {
        return Err(MapError::Checksum { file: name.into(), expected: expected.into(), actual });
    }
    Ok(bytes)
}

/// Load `dir/manifest.json`, verify every chunk file's checksum and parse
/// all collision data. Render meshes are hashed but not parsed.
pub fn load_map(dir: &Path) -> Result<LoadedMap, MapError> {
    let manifest_path = dir.join("manifest.json");
    let manifest: MapManifest = serde_json::from_slice(&read(&manifest_path)?)
        .map_err(|source| MapError::Json { path: manifest_path.clone(), source })?;
    if manifest.format_version != MAP_FORMAT_VERSION {
        return Err(MapError::FormatVersion(manifest.format_version));
    }
    if manifest.spawn_points.len() < 2 || !(manifest.half_extent.is_finite() && manifest.half_extent > 0.0) {
        return Err(MapError::InvalidLayout);
    }
    let mut prisms = Vec::new();
    for c in &manifest.chunks {
        checked(dir, &c.render, &c.render_sha256)?;
        checked(dir, &c.lod1, &c.lod1_sha256)?;
        let bytes = checked(dir, &c.collision, &c.collision_sha256)?;
        let col: ChunkCollision =
            serde_json::from_slice(&bytes).map_err(|source| MapError::Json { path: dir.join(&c.collision), source })?;
        if col.format_version != MAP_FORMAT_VERSION {
            return Err(MapError::FormatVersion(col.format_version));
        }
        if col.chunk != [c.x, c.z] {
            return Err(MapError::ChunkMismatch {
                file: c.collision.clone(),
                declared: col.chunk,
                expected: [c.x, c.z],
            });
        }
        for (index, p) in col.prisms.iter().enumerate() {
            if !p.is_valid() {
                return Err(MapError::InvalidPrism { file: c.collision.clone(), index });
            }
        }
        prisms.extend(col.prisms);
    }
    Ok(LoadedMap { dir: dir.to_path_buf(), manifest, prisms })
}

impl LoadedMap {
    /// World configuration for this map: a walled square district whose
    /// static colliders are the map prisms. `url_base` is where the server
    /// serves the map directory (e.g. `/maps/mirpur10`).
    pub fn world_config(&self, url_base: &str) -> WorldConfig {
        let g = self.manifest.half_extent;
        let (hw, ht) = (1.5, 0.5);
        let wall = |cx: f32, cz: f32, hx: f32, hz: f32| Obstacle {
            center: Vec3::new(cx, hw, cz),
            half_extents: Vec3::new(hx, hw, hz),
        };
        WorldConfig {
            name: self.manifest.name.clone(),
            ground_half_extent: g,
            obstacles: vec![
                wall(0.0, -(g - ht), g, ht),
                wall(0.0, g - ht, g, ht),
                wall(-(g - ht), 0.0, ht, g),
                wall(g - ht, 0.0, ht, g),
            ],
            spawn_points: self.manifest.spawn_points.clone(),
            map: Some(MapRef {
                manifest_url: format!("{}/manifest.json", url_base.trim_end_matches('/')),
                attribution: self.manifest.attribution.clone(),
            }),
            prisms: self.prisms.clone(),
        }
    }
}
