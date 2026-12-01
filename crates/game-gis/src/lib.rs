//! Offline OpenStreetMap importer for Hyper Dhaka districts.
//!
//! Pipeline: pinned Overpass JSON → UTM 46N local frame → procedural roads,
//! sidewalks, buildings, metro viaduct and vegetation → 128 m chunks of GLB
//! render meshes plus prism collision files → versioned `manifest.json`.
//! The importer never touches the network and is deterministic.

pub mod district;
pub mod export;
pub mod glb;
pub mod lanes;
pub mod mesh;
pub mod osm;
pub mod proj;
pub mod walk;
