//! Splits the district into chunks and writes GLB + collision + manifest.

use std::collections::BTreeMap;
use std::path::Path;

use game_protocol::{ChunkCollision, ChunkEntry, MapManifest, MapOrigin, MapSource, Prism, MAP_FORMAT_VERSION};
use game_world::geometry::{centroid, P2};
use game_world::sha256_hex;

use crate::district::{District, Spec};
use crate::glb::write_glb;
use crate::mesh::{Layer, Tri};

pub const ATTRIBUTION: &str = "© OpenStreetMap contributors";
pub const LICENSE: &str = "ODbL-1.0 (map data); see assets/maps/<name>/LICENSE.md";

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error("io error at {path}: {source}")]
    Io { path: String, source: std::io::Error },
}

fn io<T>(path: &Path, r: std::io::Result<T>) -> Result<T, ExportError> {
    r.map_err(|source| ExportError::Io { path: path.display().to_string(), source })
}

#[derive(Default)]
struct ChunkData {
    layers: BTreeMap<Layer, Vec<Tri>>,
    prisms: Vec<Prism>,
}

fn chunk_of(p: P2, size: f64) -> (i32, i32) {
    ((p[0] / size).floor() as i32, (p[1] / size).floor() as i32)
}

pub struct SourceInfo {
    pub file: String,
    pub sha256: String,
    pub osm_timestamp: String,
}

pub fn export(district: &District, spec: &Spec, source: &SourceInfo, out: &Path) -> Result<MapManifest, ExportError> {
    let h = spec.half_extent;
    let inside = |p: P2| p[0].abs() <= h && p[1].abs() <= h;
    let mut chunks: BTreeMap<(i32, i32), ChunkData> = BTreeMap::new();
    for (layer, tris) in &district.mesh.layers {
        for t in tris {
            let c = t.anchor_xz();
            if inside(c) {
                chunks.entry(chunk_of(c, spec.chunk_size)).or_default().layers.entry(*layer).or_default().push(*t);
            }
        }
    }
    for p in &district.prisms {
        let poly: Vec<P2> = p.footprint.iter().map(|q| [f64::from(q[0]), f64::from(q[1])]).collect();
        let c = centroid(&poly);
        if inside(c) {
            chunks.entry(chunk_of(c, spec.chunk_size)).or_default().prisms.push(p.clone());
        }
    }

    io(out, std::fs::create_dir_all(out))?;
    for entry in io(out, std::fs::read_dir(out))? {
        let path = io(out, entry)?.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with("chunk_")
            || name.starts_with("traffic.")
            || name.starts_with("walk.")
            || name == "manifest.json"
        {
            io(&path, std::fs::remove_file(&path))?;
        }
    }

    let mut entries = Vec::new();
    // Row-major from north-west for readability.
    let mut keys: Vec<_> = chunks.keys().copied().collect();
    keys.sort_by_key(|(x, z)| (*z, *x));
    for (x, z) in keys {
        let data = &chunks[&(x, z)];
        let layers: Vec<(&str, &[Tri])> = data.layers.iter().map(|(l, t)| (l.name(), t.as_slice())).collect();
        let glb = write_glb(&layers);
        let lod1_layers: Vec<(&str, &[Tri])> =
            data.layers.iter().filter(|(l, _)| l.in_lod1()).map(|(l, t)| (l.name(), t.as_slice())).collect();
        let lod1 = write_glb(&lod1_layers);
        let lod1_hash = sha256_hex(&lod1);
        let lod1_name = format!("chunk_{x}_{z}.{}.lod1.glb", &lod1_hash[..8]);
        io(&out.join(&lod1_name), std::fs::write(out.join(&lod1_name), &lod1))?;
        let collision =
            ChunkCollision { format_version: MAP_FORMAT_VERSION, chunk: [x, z], prisms: data.prisms.clone() };
        let col_bytes = serde_json::to_vec(&collision).expect("collision serialises");
        let (glb_hash, col_hash) = (sha256_hex(&glb), sha256_hex(&col_bytes));
        let render = format!("chunk_{x}_{z}.{}.glb", &glb_hash[..8]);
        let col_name = format!("chunk_{x}_{z}.{}.collision.json", &col_hash[..8]);
        io(&out.join(&render), std::fs::write(out.join(&render), &glb))?;
        io(&out.join(&col_name), std::fs::write(out.join(&col_name), &col_bytes))?;
        entries.push(ChunkEntry {
            x,
            z,
            render,
            render_sha256: glb_hash,
            collision: col_name,
            collision_sha256: col_hash,
            triangles: data.layers.values().map(Vec::len).sum::<usize>() as u32,
            lod1: lod1_name,
            lod1_sha256: lod1_hash,
            lod1_triangles: lod1_layers.iter().map(|(_, t)| t.len()).sum::<usize>() as u32,
        });
    }

    // Lane graph, content-hashed like the chunks.
    let traffic_bytes = serde_json::to_vec(&district.traffic).expect("traffic serialises");
    let traffic_name = format!("traffic.{}.json", &sha256_hex(&traffic_bytes)[..8]);
    io(&out.join(&traffic_name), std::fs::write(out.join(&traffic_name), &traffic_bytes))?;
    let walk_bytes = serde_json::to_vec(&district.walk).expect("walk graph serialises");
    let walk_name = format!("walk.{}.json", &sha256_hex(&walk_bytes)[..8]);
    io(&out.join(&walk_name), std::fs::write(out.join(&walk_name), &walk_bytes))?;

    let f = &district.frame;
    let manifest = MapManifest {
        traffic: Some(traffic_name),
        walk: Some(walk_name),
        format_version: MAP_FORMAT_VERSION,
        name: spec.name.clone(),
        attribution: ATTRIBUTION.into(),
        license: LICENSE.replace("<name>", &spec.name),
        source: MapSource {
            file: source.file.clone(),
            sha256: source.sha256.clone(),
            osm_timestamp: source.osm_timestamp.clone(),
        },
        origin: MapOrigin {
            lat: f.origin_lat,
            lon: f.origin_lon,
            utm_zone: f.zone,
            easting: round_mm(f.origin_e),
            northing: round_mm(f.origin_n),
        },
        chunk_size: spec.chunk_size as f32,
        half_extent: h as f32,
        spawn_points: district.spawns.clone(),
        vehicles: district.vehicles.clone(),
        chunks: entries,
    };
    let path = out.join("manifest.json");
    let json = serde_json::to_string_pretty(&manifest).expect("manifest serialises") + "\n";
    io(&path, std::fs::write(&path, json))?;
    Ok(manifest)
}

fn round_mm(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}
