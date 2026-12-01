use std::path::PathBuf;
use std::process::ExitCode;

use game_gis::district::{generate, Spec};
use game_gis::export::{export, SourceInfo};
use game_gis::osm;
use game_world::sha256_hex;

const USAGE: &str = "usage: game-gis [--source FILE] [--out DIR] [--name NAME] [--origin-way ID] [--half-extent M]

Generates the chunked district map from a pinned Overpass JSON extract.
Defaults build the Mirpur-10 district into assets/maps/mirpur10/build.";

fn main() -> ExitCode {
    let mut source = PathBuf::from("assets/maps/mirpur10/source/overpass-2026-12-01.json");
    let mut out = PathBuf::from("assets/maps/mirpur10/build");
    let mut spec = Spec { name: "mirpur10".into(), origin_way: 24_787_810, half_extent: 256.0, chunk_size: 128.0 };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut val = || args.next().ok_or_else(|| format!("{a} needs a value"));
        let r: Result<(), String> = match a.as_str() {
            "--source" => val().map(|v| source = v.into()),
            "--out" => val().map(|v| out = v.into()),
            "--name" => val().map(|v| spec.name = v),
            "--origin-way" => val().and_then(|v| v.parse().map(|n| spec.origin_way = n).map_err(|e| format!("{e}"))),
            "--half-extent" => val().and_then(|v| v.parse().map(|n| spec.half_extent = n).map_err(|e| format!("{e}"))),
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other => Err(format!("unknown argument {other}")),
        };
        if let Err(e) = r {
            eprintln!("error: {e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    }

    let bytes = match std::fs::read(&source) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: cannot read {}: {e}", source.display());
            return ExitCode::FAILURE;
        }
    };
    let data = match osm::parse(&bytes) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let district = match generate(&data, &spec) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let info = SourceInfo {
        file: source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        sha256: sha256_hex(&bytes),
        osm_timestamp: data.timestamp.clone(),
    };
    match export(&district, &spec, &info, &out) {
        Ok(m) => {
            let s = &district.stats;
            println!(
                "{}: {} chunks, {} triangles, {} prisms | roads {} buildings {} (+{} elevated) areas {} pillars {} trees {} crossings {} skipped {} repaired {} | lanes {} junctions: {} signalised, {} roundabout, {} give-way, {} road sections without traffic | walk graph {} nodes, {} places, crossings {:?} (marked, signal, informal) | parked {} | spawns {:?}",
                m.name,
                m.chunks.len(),
                m.chunks.iter().map(|c| u64::from(c.triangles)).sum::<u64>(),
                district.prisms.len(),
                s.roads,
                s.buildings,
                s.elevated_buildings,
                s.areas,
                s.pillars,
                s.trees,
                s.crossings,
                s.skipped_ways,
                s.repaired,
                s.lanes,
                s.signals,
                s.roundabouts,
                s.give_way,
                s.blocked_roads,
                s.walk_nodes,
                s.walk_pois,
                s.walk_crossings,
                m.vehicles.len(),
                m.spawn_points
            );
            println!("wrote {}", out.join("manifest.json").display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
