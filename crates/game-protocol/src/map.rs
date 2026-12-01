//! Map asset contracts: the chunk manifest and per-chunk collision data
//! produced by `game-gis` and consumed by the server and the client.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{Vec3, VehicleSpawn};

/// Format version of `manifest.json` and chunk collision files.
///
/// v2 (M04): textured layers (TEXCOORD_0, RGBA vertex colours) and a
/// distant-LOD render mesh per chunk.
/// v3 (M08): a traffic lane graph (`MapManifest.traffic`) and parking
/// spots kept clear of the lanes.
/// v4 (M09): a pedestrian walk graph with points of interest
/// (`MapManifest.walk`).
pub const MAP_FORMAT_VERSION: u32 = 4;

/// Vertical extrusion of a simple polygon footprint (no holes). Used for
/// buildings, pillars and raised islands. Coordinates are local metres:
/// `[x, z]` pairs, counter-clockwise when viewed from above (+Y).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Prism {
    pub footprint: Vec<[f32; 2]>,
    /// Bottom of the solid (m).
    pub base: f32,
    /// Top of the solid (m).
    pub top: f32,
}

/// Collision file for one chunk (`*.collision.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ChunkCollision {
    pub format_version: u32,
    /// Chunk grid coordinates `[x, z]`.
    pub chunk: [i32; 2],
    pub prisms: Vec<Prism>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ChunkEntry {
    /// Grid coordinates; the chunk covers `[x·size, (x+1)·size) × [z·size, (z+1)·size)`.
    pub x: i32,
    pub z: i32,
    /// GLB render mesh, a plain file name relative to the manifest.
    pub render: String,
    pub render_sha256: String,
    /// Collision JSON, a plain file name relative to the manifest.
    pub collision: String,
    pub collision_sha256: String,
    pub triangles: u32,
    /// Simplified render mesh for distant viewing (no sidewalks, markings,
    /// props, vegetation or contact shadows).
    pub lod1: String,
    pub lod1_sha256: String,
    pub lod1_triangles: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MapSource {
    pub file: String,
    pub sha256: String,
    pub osm_timestamp: String,
}

/// Geographic anchor of the local frame (+X east, −Z north, Y up).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MapOrigin {
    pub lat: f64,
    pub lon: f64,
    pub utm_zone: u8,
    pub easting: f64,
    pub northing: f64,
}

/// `manifest.json` of a generated map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MapManifest {
    pub format_version: u32,
    pub name: String,
    /// Must be displayed while the map is in use.
    pub attribution: String,
    pub license: String,
    pub source: MapSource,
    pub origin: MapOrigin,
    pub chunk_size: f32,
    /// The playable district is `[-halfExtent, halfExtent]` on X and Z.
    pub half_extent: f32,
    pub spawn_points: Vec<Vec3>,
    /// Parked vehicles (optional; older manifests have none).
    #[serde(default)]
    pub vehicles: Vec<VehicleSpawn>,
    /// Content-hashed traffic network file (`TrafficNetwork`), if any.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub traffic: Option<String>,
    /// Content-hashed pedestrian walk graph file (`WalkGraph`), if any.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub walk: Option<String>,
    pub chunks: Vec<ChunkEntry>,
}

/// Reference from the public config to the active map's manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MapRef {
    /// Path of `manifest.json` on the game server, e.g. `/maps/mirpur10/manifest.json`.
    pub manifest_url: String,
    pub attribution: String,
}

impl Prism {
    pub fn is_valid(&self) -> bool {
        self.footprint.len() >= 3
            && self.base.is_finite()
            && self.top.is_finite()
            && self.top > self.base
            && self.footprint.iter().all(|p| p[0].is_finite() && p[1].is_finite())
    }
}

/// File names in a manifest must be plain names in the manifest's directory.
pub fn is_safe_asset_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_names() {
        assert!(is_safe_asset_name("chunk_-1_0.ab12cd34.glb"));
        for bad in ["", "../x.glb", "/etc/passwd", "a/b.glb", ".hidden", "https://x/y.glb", "a b.glb"] {
            assert!(!is_safe_asset_name(bad), "{bad}");
        }
    }

    #[test]
    fn prism_validity() {
        let p = Prism { footprint: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]], base: 0.0, top: 3.0 };
        assert!(p.is_valid());
        assert!(!Prism { top: 0.0, ..p.clone() }.is_valid());
        assert!(!Prism { footprint: vec![[0.0, 0.0], [f32::NAN, 0.0], [1.0, 1.0]], ..p }.is_valid());
    }
}
