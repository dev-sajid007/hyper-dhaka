//! Procedural district generation from OSM features in the local frame.

use std::collections::{BTreeMap, HashMap};

use game_protocol::{Prism, Vec3, VehicleModel, VehicleSpawn};
use game_world::geometry::{
    centroid, closest_on_segment, convex_hull, cross, dist, distance_to_boundary, ensure_ccw, is_simple,
    point_in_polygon, signed_area, simplify, P2,
};
use game_world::surfaces::{self, FLOOR_HEIGHT};

use crate::mesh::{circle, oriented_rect, rgb8, rgba8, shade, Layer, MeshSet, Rgb, Vert};
use crate::osm::{OsmData, Way};
use crate::proj::LocalFrame;

/// Surface heights (m) chosen to avoid z-fighting between layered decals.
const Y_AREA: f32 = 0.010;
const Y_ROAD: f32 = 0.020;
const Y_FOOTWAY: f32 = 0.022;
const Y_MARKING: f32 = 0.026;
const Y_SIDEWALK: f32 = 0.05;

// Textured layers use vertex colours as tints over the generated textures.
const ASPHALT: Rgb = [1.0, 1.0, 1.0];
const PARKING: Rgb = [1.0, 0.98, 0.95];
const PAVING: Rgb = [0.92, 0.9, 0.88];
const SIDEWALK: Rgb = [1.0, 1.0, 1.0];
const CURB: Rgb = [1.0, 1.0, 1.0];
const MARKING: Rgb = [0.92, 0.9, 0.82];
const CONCRETE: Rgb = [1.0, 1.0, 1.0];
const GRASS: Rgb = [1.0, 1.0, 1.0];
const WOOD: Rgb = [0.72, 0.84, 0.7];
const WATER: Rgb = [0.24, 0.42, 0.5];
const FIELD: Rgb = [0.95, 1.0, 0.9];
const TANK: Rgb = [0.1, 0.1, 0.11];
/// Darkening at the foot of walls (baked ambient occlusion).
const WALL_AO: f32 = 0.6;
const CONTACT_SHADOW_WIDTH: f64 = 1.4;
const CONTACT_SHADOW_STRENGTH: f32 = 0.42;
const TRUNK: Rgb = [0.35, 0.26, 0.18];

const FACADES: [Rgb; 10] = [
    [0.93, 0.88, 0.76], // cream
    [0.95, 0.87, 0.6],  // pale yellow
    [0.92, 0.72, 0.66], // salmon
    [0.78, 0.78, 0.76], // concrete grey
    [0.95, 0.95, 0.93], // white
    [0.74, 0.45, 0.35], // terracotta brick
    [0.7, 0.85, 0.78],  // mint
    [0.67, 0.78, 0.88], // sky blue
    [0.86, 0.8, 0.7],   // sand
    [0.88, 0.62, 0.42], // ochre
];

#[derive(Debug, Clone)]
pub struct Spec {
    pub name: String,
    /// Way whose node centroid is the local origin (e.g. a roundabout).
    pub origin_way: i64,
    pub half_extent: f64,
    pub chunk_size: f64,
}

#[derive(Debug, Default, Clone)]
pub struct Stats {
    pub roads: usize,
    pub buildings: usize,
    pub elevated_buildings: usize,
    pub areas: usize,
    pub pillars: usize,
    pub trees: usize,
    pub crossings: usize,
    pub lanes: usize,
    pub signals: usize,
    pub roundabouts: usize,
    pub give_way: usize,
    pub blocked_roads: usize,
    pub walk_nodes: usize,
    pub walk_pois: usize,
    /// Marked, signal and informal crossings.
    pub walk_crossings: [usize; 3],
    pub skipped_ways: usize,
    /// Self-intersecting footprints replaced by their convex hull.
    pub repaired: usize,
}

pub struct District {
    pub frame: LocalFrame,
    pub mesh: MeshSet,
    pub prisms: Vec<Prism>,
    pub spawns: Vec<Vec3>,
    pub vehicles: Vec<VehicleSpawn>,
    pub traffic: game_protocol::TrafficNetwork,
    pub walk: game_protocol::WalkGraph,
    pub stats: Stats,
}

#[derive(Debug, thiserror::Error)]
pub enum GenError {
    #[error("origin way {0} not found or has no nodes")]
    MissingOrigin(i64),
    #[error("could not find two clear spawn points on primary roads near the origin")]
    NoSpawns,
}

/// Stable 64-bit hash (FNV-1a) for deterministic per-feature variation.
fn hash(id: i64, salt: u64) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ salt;
    for b in id.to_le_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn unit(h: u64) -> f64 {
    (h >> 11) as f64 / (1u64 << 53) as f64
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RoadClass {
    Primary,
    Secondary,
    Tertiary,
    Minor,
    Service,
    Foot,
}

#[derive(Debug, Clone)]
pub(crate) struct Road {
    pub id: i64,
    pub nodes: Vec<i64>,
    pub pts: Vec<P2>,
    pub width: f64,
    pub class: RoadClass,
    pub oneway: bool,
    pub sidewalks: bool,
    pub elevated: bool,
    pub roundabout: bool,
    /// OSM `lanes` tag.
    pub lanes: Option<u32>,
}

fn parse_f(s: Option<&str>) -> Option<f64> {
    s.and_then(|v| v.trim().trim_end_matches(" m").trim_end_matches('m').trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
}

fn road_class(w: &Way) -> Option<(RoadClass, f64)> {
    let hw = w.tag("highway")?;
    if w.tag("area") == Some("yes") || w.tag("tunnel").is_some_and(|t| t != "no") {
        return None;
    }
    if w.tag("layer").and_then(|l| l.parse::<i32>().ok()).is_some_and(|l| l < 0) {
        return None;
    }
    let (class, default_w) = match hw {
        "trunk" | "primary" => (RoadClass::Primary, 14.0),
        "trunk_link" | "primary_link" => (RoadClass::Primary, 7.0),
        "secondary" | "secondary_link" => (RoadClass::Secondary, 11.0),
        "tertiary" | "tertiary_link" => (RoadClass::Tertiary, 9.0),
        "unclassified" | "residential" => (RoadClass::Minor, 6.0),
        "living_street" => (RoadClass::Minor, 5.0),
        "service" => (RoadClass::Service, 4.0),
        "pedestrian" => (RoadClass::Foot, 4.0),
        "footway" | "path" | "steps" | "cycleway" => (RoadClass::Foot, 2.0),
        "track" => (RoadClass::Service, 3.0),
        _ => return None,
    };
    let lanes = w.tag("lanes").and_then(|l| l.parse::<f64>().ok());
    let oneway = w.tag("oneway") == Some("yes") || w.tag("junction") == Some("roundabout");
    let width = parse_f(w.tag("width"))
        .or_else(|| lanes.map(|l| l * 3.5 + if oneway { 1.0 } else { 1.5 }))
        .unwrap_or(default_w);
    Some((class, width.clamp(1.5, 30.0)))
}

/// Uniform grid over segments for clearance queries.
pub(crate) struct SegGrid {
    cell: f64,
    cells: HashMap<(i64, i64), Vec<usize>>,
    segs: Vec<(P2, P2, f64, usize)>,
}

impl SegGrid {
    fn new(cell: f64) -> Self {
        Self { cell, cells: HashMap::new(), segs: Vec::new() }
    }

    fn key(&self, p: P2) -> (i64, i64) {
        ((p[0] / self.cell).floor() as i64, (p[1] / self.cell).floor() as i64)
    }

    fn insert(&mut self, a: P2, b: P2, half_width: f64, owner: usize) {
        let i = self.segs.len();
        self.segs.push((a, b, half_width, owner));
        let pad = half_width + 4.0;
        let (k0, k1) = (
            self.key([a[0].min(b[0]) - pad, a[1].min(b[1]) - pad]),
            self.key([a[0].max(b[0]) + pad, a[1].max(b[1]) + pad]),
        );
        for x in k0.0..=k1.0 {
            for z in k0.1..=k1.1 {
                self.cells.entry((x, z)).or_default().push(i);
            }
        }
    }

    /// Smallest (distance − half width) to any segment not owned by `skip`.
    pub(crate) fn clearance(&self, p: P2, skip: Option<usize>) -> f64 {
        self.cells
            .get(&self.key(p))
            .into_iter()
            .flatten()
            .map(|&i| &self.segs[i])
            .filter(|s| Some(s.3) != skip)
            .map(|(a, b, hw, _)| dist(p, closest_on_segment(p, *a, *b)) - hw)
            .fold(f64::INFINITY, f64::min)
    }
}

/// Grid over polygons for containment / proximity queries.
pub(crate) struct PolyGrid {
    cell: f64,
    cells: HashMap<(i64, i64), Vec<usize>>,
    polys: Vec<Vec<P2>>,
}

impl PolyGrid {
    fn new(cell: f64) -> Self {
        Self { cell, cells: HashMap::new(), polys: Vec::new() }
    }

    fn insert(&mut self, poly: Vec<P2>) {
        let i = self.polys.len();
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in &poly {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
        for x in ((lo[0] - 3.0) / self.cell).floor() as i64..=((hi[0] + 3.0) / self.cell).floor() as i64 {
            for z in ((lo[1] - 3.0) / self.cell).floor() as i64..=((hi[1] + 3.0) / self.cell).floor() as i64 {
                self.cells.entry((x, z)).or_default().push(i);
            }
        }
        self.polys.push(poly);
    }

    /// Distance to the nearest polygon (0 when inside one).
    pub(crate) fn distance(&self, p: P2) -> f64 {
        let key = ((p[0] / self.cell).floor() as i64, (p[1] / self.cell).floor() as i64);
        self.cells
            .get(&key)
            .into_iter()
            .flatten()
            .map(|&i| {
                let poly = &self.polys[i];
                if point_in_polygon(p, poly) {
                    0.0
                } else {
                    distance_to_boundary(p, poly)
                }
            })
            .fold(f64::INFINITY, f64::min)
    }
}

fn yaw_of(d: P2) -> f64 {
    (-d[1]).atan2(d[0])
}

fn to_prism(poly: &[P2], base: f64, top: f64) -> Prism {
    let r = |v: f64| ((v * 1000.0).round() / 1000.0) as f32;
    Prism { footprint: poly.iter().map(|p| [r(p[0]), r(p[1])]).collect(), base: r(base), top: r(top) }
}

pub struct Generator<'a> {
    osm: &'a OsmData,
    frame: LocalFrame,
    mesh: MeshSet,
    prisms: Vec<Prism>,
    stats: Stats,
}

impl<'a> Generator<'a> {
    fn project_way(&self, w: &Way) -> Vec<P2> {
        w.nodes.iter().filter_map(|id| self.osm.nodes.get(id)).map(|n| self.frame.project(n.lat, n.lon)).collect()
    }

    /// Closed way → simple CCW polygon. Self-intersecting footprints (mapping
    /// errors) are repaired with their convex hull so render and collision
    /// shapes stay identical and valid.
    fn polygon(&mut self, w: &Way) -> Option<Vec<P2>> {
        if !w.is_closed() {
            return None;
        }
        let mut pts = self.project_way(w);
        pts.pop();
        let mut pts = simplify(&pts, 0.05);
        if pts.len() < 3 {
            return None;
        }
        // Repair before measuring: a self-intersecting ring's signed area is
        // meaningless (a symmetric bowtie sums to zero).
        if !is_simple(&pts) {
            pts = convex_hull(&pts);
            self.stats.repaired += 1;
        }
        (pts.len() >= 3 && signed_area(&pts).abs() > 1.0).then(|| ensure_ccw(pts))
    }
}

pub fn generate(osm: &OsmData, spec: &Spec) -> Result<District, GenError> {
    let origin = osm.ways.iter().find(|w| w.id == spec.origin_way).ok_or(GenError::MissingOrigin(spec.origin_way))?;
    let mut ids: Vec<i64> = origin.nodes.clone();
    if origin.is_closed() {
        ids.pop();
    }
    let pts: Vec<_> = ids.iter().filter_map(|id| osm.nodes.get(id)).collect();
    if pts.is_empty() {
        return Err(GenError::MissingOrigin(spec.origin_way));
    }
    let lat = pts.iter().map(|n| n.lat).sum::<f64>() / pts.len() as f64;
    let lon = pts.iter().map(|n| n.lon).sum::<f64>() / pts.len() as f64;
    // Round the origin so the frame is stable and readable in the manifest.
    let frame = LocalFrame::new((lat * 1e6).round() / 1e6, (lon * 1e6).round() / 1e6);
    let mut g = Generator { osm, frame, mesh: MeshSet::default(), prisms: Vec::new(), stats: Stats::default() };

    let roads = collect_roads(&mut g);
    let mut road_grid = SegGrid::new(16.0);
    for (ri, r) in roads.iter().enumerate().filter(|(_, r)| !r.elevated) {
        for s in r.pts.windows(2) {
            road_grid.insert(s[0], s[1], r.width / 2.0, ri);
        }
    }
    let junctions = junction_points(&g, &roads);

    areas(&mut g, &road_grid);
    for r in &roads {
        road_surface(&mut g, r);
    }
    for r in roads.iter().filter(|r| !r.elevated) {
        markings(&mut g, r, &junctions);
    }
    crossings(&mut g, &roads);
    let islands = roundabout_islands(&mut g, &roads);

    let mut building_grid = PolyGrid::new(16.0);
    buildings(&mut g, &mut building_grid, &road_grid);
    sidewalks(&mut g, &roads, &road_grid, &building_grid);
    metro(&mut g, &road_grid);

    let mut obstacle_grid = PolyGrid::new(16.0);
    for p in &g.prisms {
        if p.top > 0.35 {
            obstacle_grid.insert(p.footprint.iter().map(|q| [f64::from(q[0]), f64::from(q[1])]).collect());
        }
    }
    let spawns = spawn_points(&g, &roads, &obstacle_grid, &islands)?;
    let solids = crate::lanes::Solids::new(
        g.prisms
            .iter()
            .filter(|p| p.top > 0.35 && p.base < 2.0)
            .map(|p| p.footprint.iter().map(|q| [f64::from(q[0]), f64::from(q[1])]).collect())
            .collect(),
        0.5,
    );
    let lanes = crate::lanes::build(g.osm, &g.frame, &roads, spec.half_extent, &solids);
    g.stats.blocked_roads = lanes.blocked_edges;
    g.stats.lanes = lanes.network.lanes.len();
    g.stats.signals = lanes.signals;
    g.stats.roundabouts = lanes.roundabouts;
    g.stats.give_way = lanes.give_way;
    let lane_lines: Vec<Vec<P2>> = lanes
        .network
        .lanes
        .iter()
        .map(|l| l.points.iter().map(|p| [f64::from(p[0]), f64::from(p[1])]).collect())
        .collect();
    let vehicles = parking_spots(&roads, &obstacle_grid, &islands, &junctions, &spawns, &lane_lines);
    // Pedestrians: anything taller than a kerb blocks walking.
    let walk_solids = crate::lanes::Solids::new(
        g.prisms
            .iter()
            .filter(|p| p.top > 0.1 && p.base < 1.8)
            .map(|p| p.footprint.iter().map(|q| [f64::from(q[0]), f64::from(q[1])]).collect())
            .collect(),
        0.3,
    );
    let walk = crate::walk::build(
        g.osm,
        &g.frame,
        &roads,
        &road_grid,
        &building_grid,
        &walk_solids,
        &lanes.network,
        spec.half_extent,
    );
    g.stats.walk_nodes = walk.graph.nodes.len();
    g.stats.walk_pois = walk.graph.pois.len();
    g.stats.walk_crossings = walk.crossings;
    Ok(District {
        frame: g.frame,
        mesh: g.mesh,
        prisms: g.prisms,
        spawns,
        vehicles,
        traffic: lanes.network,
        walk: walk.graph,
        stats: g.stats,
    })
}

fn collect_roads(g: &mut Generator) -> Vec<Road> {
    let mut roads = Vec::new();
    for w in &g.osm.ways {
        let Some((class, width)) = road_class(w) else { continue };
        let pts = g.project_way(w);
        if pts.len() < 2 {
            g.stats.skipped_ways += 1;
            continue;
        }
        let elevated = w.tag("bridge").is_some_and(|b| b != "no")
            && w.tag("layer").and_then(|l| l.parse::<i32>().ok()).unwrap_or(1) >= 1;
        roads.push(Road {
            id: w.id,
            nodes: w.nodes.clone(),
            pts,
            width,
            class,
            oneway: w.tag("oneway") == Some("yes") || w.tag("junction") == Some("roundabout"),
            sidewalks: class <= RoadClass::Tertiary && !matches!(w.tag("sidewalk"), Some("no" | "none")),
            elevated,
            roundabout: w.tag("junction") == Some("roundabout"),
            lanes: w.tag("lanes").and_then(|l| l.parse().ok()),
        });
    }
    g.stats.roads = roads.len();
    roads
}

/// Nodes shared by two or more drivable ways.
fn junction_points(g: &Generator, roads: &[Road]) -> Vec<P2> {
    let mut count: BTreeMap<i64, usize> = BTreeMap::new();
    for r in roads.iter().filter(|r| r.class != RoadClass::Foot && !r.elevated) {
        let mut ids = r.nodes.clone();
        ids.sort_unstable();
        ids.dedup();
        for id in ids {
            *count.entry(id).or_default() += 1;
        }
    }
    count
        .into_iter()
        .filter(|(_, c)| *c >= 2)
        .filter_map(|(id, _)| g.osm.nodes.get(&id).map(|n| g.frame.project(n.lat, n.lon)))
        .collect()
}

fn areas(g: &mut Generator, road_grid: &SegGrid) {
    let ways: Vec<&Way> = g.osm.ways.iter().collect();
    for w in ways {
        let (layer, color, y_off, trees) =
            match (w.tag("leisure"), w.tag("landuse"), w.tag("natural"), w.tag("amenity")) {
                (Some("park" | "garden" | "playground"), _, _, _) | (_, Some("grass" | "recreation_ground"), _, _) => {
                    (Layer::Grass, GRASS, 0.0, true)
                }
                (_, _, Some("wood" | "scrub" | "grassland"), _) => (Layer::Grass, WOOD, 0.0, true),
                (Some("pitch"), _, _, _) => (Layer::Grass, FIELD, 0.001, false),
                (Some("stadium"), _, _, _) => (Layer::Grass, FIELD, 0.0, false),
                (Some("swimming_pool"), _, _, _) | (_, _, Some("water"), _) => (Layer::Water, WATER, 0.003, false),
                (_, _, _, Some("parking")) => (Layer::Roads, PARKING, 0.0, false),
                _ => continue,
            };
        if w.tag("building").is_some() {
            continue;
        }
        let Some(poly) = g.polygon(w) else { continue };
        g.stats.areas += 1;
        g.mesh.flat_polygon(layer, &poly, Y_AREA + y_off, color);
        if trees {
            plant_trees(g, w.id, &poly, road_grid);
        }
    }
}

fn plant_trees(g: &mut Generator, id: i64, poly: &[P2], road_grid: &SegGrid) {
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in poly {
        lo = [lo[0].min(p[0]), lo[1].min(p[1])];
        hi = [hi[0].max(p[0]), hi[1].max(p[1])];
    }
    let spacing = 9.0;
    let mut k = 0i64;
    let mut x = lo[0] + spacing / 2.0;
    while x < hi[0] {
        let mut z = lo[1] + spacing / 2.0;
        while z < hi[1] {
            k += 1;
            let h = hash(id * 1000 + k, 7);
            let p = [x + (unit(h) - 0.5) * 4.0, z + (unit(h.rotate_left(7)) - 0.5) * 4.0];
            if point_in_polygon(p, poly) && distance_to_boundary(p, poly) > 1.5 && road_grid.clearance(p, None) > 1.5 {
                tree(g, p, h);
            }
            z += spacing;
        }
        x += spacing;
    }
}

fn tree(g: &mut Generator, p: P2, h: u64) {
    g.stats.trees += 1;
    g.mesh.anchor = Some(p);
    let height = 4.0 + unit(h.rotate_left(13)) * 3.0;
    let r = 1.6 + unit(h.rotate_left(19)) * 1.0;
    let trunk = oriented_rect(p[0], p[1], 0.18, 0.18, unit(h.rotate_left(23)));
    g.mesh.prism(Layer::Vegetation, Layer::Vegetation, &trunk, 0.0, (height * 0.45) as f32, TRUNK, TRUNK);
    let green = shade([0.22, 0.45, 0.2], 0.85 + unit(h.rotate_left(29)) as f32 * 0.3);
    let crown = circle(p[0], p[1], r, 7);
    g.mesh.prism(
        Layer::Vegetation,
        Layer::Vegetation,
        &crown,
        (height * 0.4) as f32,
        height as f32,
        green,
        shade(green, 1.12),
    );
    g.prisms.push(to_prism(&trunk, 0.0, height * 0.45));
    g.mesh.anchor = None;
}

/// Split segments longer than `max` so per-triangle chunk assignment and
/// boundary clipping stay fine-grained.
fn subdivide(pts: &[P2], max: f64) -> Vec<P2> {
    let mut out = Vec::with_capacity(pts.len());
    for s in pts.windows(2) {
        let n = (dist(s[0], s[1]) / max).ceil().max(1.0) as usize;
        for k in 0..n {
            let t = k as f64 / n as f64;
            out.push([s[0][0] + (s[1][0] - s[0][0]) * t, s[0][1] + (s[1][1] - s[0][1]) * t]);
        }
    }
    if let Some(last) = pts.last() {
        out.push(*last);
    }
    out
}

const MAX_PIECE: f64 = 8.0;

fn ribbon(mesh: &mut MeshSet, layer: Layer, pts: &[P2], half: f64, y: f32, color: Rgb, round_joins: bool) {
    for s in subdivide(pts, MAX_PIECE).windows(2) {
        let (a, b) = (s[0], s[1]);
        let len = dist(a, b);
        if len < 1e-6 {
            continue;
        }
        let n = [-(b[1] - a[1]) / len * half, (b[0] - a[0]) / len * half];
        let v = |p: P2| [p[0] as f32, y, p[1] as f32];
        mesh.quad(
            layer,
            v([a[0] + n[0], a[1] + n[1]]),
            v([b[0] + n[0], b[1] + n[1]]),
            v([b[0] - n[0], b[1] - n[1]]),
            v([a[0] - n[0], a[1] - n[1]]),
            [0.0, 1.0, 0.0],
            color,
        );
    }
    if round_joins {
        for p in pts {
            mesh.flat_polygon(layer, &circle(p[0], p[1], half, 12), y, color);
        }
    }
}

fn road_surface(g: &mut Generator, r: &Road) {
    if r.elevated {
        // Footbridge / flyover deck: render only, people walk underneath.
        let deck_y = if r.class == RoadClass::Foot { 5.6 } else { 7.0 };
        for s in subdivide(&r.pts, MAX_PIECE).windows(2) {
            let (a, b) = (s[0], s[1]);
            let len = dist(a, b);
            if len < 0.1 {
                continue;
            }
            let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
            let d = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
            g.mesh.oriented_box(
                Layer::Metro,
                mid[0],
                mid[1],
                len / 2.0 + 0.2,
                r.width.max(3.0) / 2.0,
                yaw_of(d),
                deck_y,
                deck_y + 0.5,
                CONCRETE,
            );
        }
        return;
    }
    let (color, y) = if r.class == RoadClass::Foot { (PAVING, Y_FOOTWAY) } else { (ASPHALT, Y_ROAD) };
    let layer = if r.class == RoadClass::Foot { Layer::Sidewalks } else { Layer::Roads };
    ribbon(&mut g.mesh, layer, &r.pts, r.width / 2.0, y, color, true);
}

fn markings(g: &mut Generator, r: &Road, junctions: &[P2]) {
    if r.class > RoadClass::Tertiary || r.roundabout {
        return;
    }
    let (dash, gap, half_w): (f64, f64, f64) = (3.0, 4.0, 0.075);
    // Centre line on two-way roads and dividers between lanes, from the
    // same layout the traffic lanes use.
    let offsets = crate::lanes::divider_offsets(r.width, r.oneway, r.lanes);
    let mut s0: f64 = 0.0;
    for s in r.pts.windows(2) {
        let (a, b) = (s[0], s[1]);
        let len = dist(a, b);
        if len < 1e-6 {
            continue;
        }
        let d = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
        let mut t = (-s0).rem_euclid(dash + gap);
        while t < len {
            let t1 = (t + dash).min(len);
            let mid = [a[0] + d[0] * (t + t1) / 2.0, a[1] + d[1] * (t + t1) / 2.0];
            if junctions.iter().all(|j| dist(*j, mid) > 12.0) {
                for off in &offsets {
                    let c = [mid[0] - d[1] * off, mid[1] + d[0] * off];
                    let rect = oriented_rect(c[0], c[1], (t1 - t) / 2.0, half_w, yaw_of(d));
                    g.mesh.flat_polygon(Layer::Markings, &rect, Y_MARKING, MARKING);
                }
            }
            t += dash + gap;
        }
        s0 += len;
    }
}

fn crossings(g: &mut Generator, roads: &[Road]) {
    let mut done = std::collections::BTreeSet::new();
    for r in roads.iter().filter(|r| r.class != RoadClass::Foot && !r.elevated) {
        for (i, id) in r.nodes.iter().enumerate() {
            let Some(n) = g.osm.nodes.get(id) else { continue };
            if n.tags.get("highway").map(String::as_str) != Some("crossing") || !done.insert(*id) {
                continue;
            }
            let (Some(prev), Some(next)) = (r.nodes.get(i.saturating_sub(1)), r.nodes.get(i + 1).or(r.nodes.get(i)))
            else {
                continue;
            };
            let (Some(pa), Some(pb)) = (g.osm.nodes.get(prev), g.osm.nodes.get(next)) else { continue };
            let (a, b) = (g.frame.project(pa.lat, pa.lon), g.frame.project(pb.lat, pb.lon));
            let len = dist(a, b);
            if len < 1e-3 {
                continue;
            }
            let d = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
            let c = g.frame.project(n.lat, n.lon);
            let stripes = (r.width / 1.0).floor() as i32;
            for k in 0..stripes {
                let off = -r.width / 2.0 + 0.5 + f64::from(k);
                let p = [c[0] - d[1] * off, c[1] + d[0] * off];
                let rect = oriented_rect(p[0], p[1], 1.5, 0.25, yaw_of(d));
                g.mesh.flat_polygon(Layer::Markings, &rect, Y_MARKING, MARKING);
            }
            g.stats.crossings += 1;
        }
    }
}

fn roundabout_islands(g: &mut Generator, roads: &[Road]) -> Vec<Vec<P2>> {
    let mut islands = Vec::new();
    for r in roads.iter().filter(|r| r.roundabout && r.nodes.first() == r.nodes.last()) {
        let mut pts = r.pts.clone();
        pts.pop();
        let c = centroid(&ensure_ccw(pts.clone()));
        let radius = pts.iter().map(|p| dist(*p, c)).sum::<f64>() / pts.len() as f64;
        let ir = radius - r.width / 2.0 - 0.3;
        if ir < 2.0 {
            continue;
        }
        let island = circle(c[0], c[1], ir, 32);
        let top = 0.25;
        g.mesh.anchor = Some(c);
        g.mesh.prism(Layer::Sidewalks, Layer::Grass, &island, 0.0, top as f32, CURB, GRASS);
        // A small central plinth with a lamp-post-like column.
        let plinth = circle(c[0], c[1], (ir * 0.25).clamp(1.0, 3.0), 12);
        g.mesh.prism(Layer::Props, Layer::Props, &plinth, top as f32, 1.2, CONCRETE, shade(CONCRETE, 1.1));
        g.mesh.anchor = None;
        g.prisms.push(to_prism(&island, 0.0, top));
        g.prisms.push(to_prism(&plinth, 0.0, 1.2));
        islands.push(island);
    }
    islands
}

fn building_levels(w: &Way, area: f64, seed: u64) -> f64 {
    if let Some(l) = w.tag("building:levels").and_then(|l| l.parse::<f64>().ok()).filter(|l| *l >= 1.0) {
        return l.min(40.0);
    }
    if area < 25.0 {
        return 1.0;
    }
    let pick = |lo: u64, span: u64| (lo + seed % span) as f64;
    match w.tag("building").unwrap_or("yes") {
        "house" | "hut" | "shed" | "kiosk" => pick(1, 3),
        "construction" => pick(1, 4),
        "mosque" | "church" | "temple" | "industrial" | "warehouse" => pick(2, 2),
        "school" | "college" | "hospital" | "university" => pick(3, 3),
        _ => pick(3, 5),
    }
}

fn facade_style(kind: &str, levels: f64, seed: u64) -> Layer {
    let office_roll = unit(seed.rotate_left(5));
    match kind {
        "construction" | "industrial" | "warehouse" | "grandstand" | "train_station" | "mosque" | "church"
        | "temple" => Layer::FacadePlain,
        "commercial" | "retail" | "office" | "hospital" | "college" | "school"
            if levels >= 4.0 && office_roll < 0.6 =>
        {
            Layer::FacadeOffice
        }
        _ if levels >= 9.0 && office_roll < 0.5 => Layer::FacadeOffice,
        _ => Layer::FacadeResidential,
    }
}

fn tile_of(layer: Layer) -> surfaces::Tile {
    layer.tile().unwrap_or(surfaces::FACADE_PLAIN)
}

fn buildings(g: &mut Generator, grid: &mut PolyGrid, road_grid: &SegGrid) {
    let ways: Vec<&Way> = g.osm.ways.iter().filter(|w| w.tag("building").is_some_and(|b| b != "no")).collect();
    for w in ways {
        let Some(poly) = g.polygon(w) else {
            g.stats.skipped_ways += 1;
            continue;
        };
        let area = signed_area(&poly);
        let seed = hash(w.id, 1);
        // Keep the whole building (walls, roof, props, contact shadow) in one
        // chunk, the same chunk export assigns its collision prism to.
        g.mesh.anchor = Some(centroid(&poly));
        let layer_tag = w.tag("layer").and_then(|l| l.parse::<i32>().ok()).unwrap_or(0);
        let kind = w.tag("building").unwrap_or("yes");
        let levels = building_levels(w, area, seed);
        let mut height = parse_f(w.tag("height")).unwrap_or(levels * FLOOR_HEIGHT + 0.6);
        if kind == "grandstand" {
            height = 9.0;
        }
        let base = if layer_tag >= 2 { 7.5 } else { parse_f(w.tag("min_height")).unwrap_or(0.0) };
        let top = base + height.max(2.5);
        let mut wall = FACADES[(seed % FACADES.len() as u64) as usize];
        if kind == "construction" {
            wall = [0.82, 0.8, 0.77];
        } else if kind == "mosque" {
            wall = [1.0, 0.99, 0.96];
        } else if kind == "train_station" {
            wall = [0.92, 0.93, 0.95];
        }
        let weather = 0.9 + unit(seed.rotate_left(17)) as f32 * 0.1;
        let style = facade_style(kind, levels, seed);
        // Glass and concrete take only a hint of the palette.
        let tint = match style {
            Layer::FacadeOffice => shade(mix3(wall, [1.0; 3], 0.75), weather),
            _ => shade(wall, weather),
        };
        let grounded = base < 0.5;
        let shops = grounded
            && style != Layer::FacadePlain
            && !matches!(kind, "house" | "school" | "college" | "hospital" | "apartments_private");
        facade_walls(g, &poly, base, top, style, tint, shops, road_grid);
        g.mesh.flat_polygon(Layer::Roofs, &poly, top as f32, shade([0.95, 0.94, 0.92], weather));
        if !grounded {
            g.mesh.ceiling_polygon(style, &poly, base as f32, shade(tint, 0.6));
        } else {
            contact_shadow(&mut g.mesh, &poly, CONTACT_SHADOW_WIDTH, CONTACT_SHADOW_STRENGTH);
        }
        roof_props(g, &poly, top, area, seed);
        g.mesh.anchor = None;
        if base < 2.0 {
            g.prisms.push(to_prism(&poly, 0.0, top));
            grid.insert(poly.clone());
            g.stats.buildings += 1;
        } else {
            g.stats.elevated_buildings += 1;
        }
    }
}

fn mix3(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Façade walls: UVs run continuously around the perimeter in façade tiles
/// (one tile = one bay group × one storey). The ground storey becomes a
/// shopfront on edges that face a road. Wall feet are darkened (baked AO).
#[allow(clippy::too_many_arguments)]
fn facade_walls(
    g: &mut Generator,
    poly: &[P2],
    base: f64,
    top: f64,
    style: Layer,
    tint: Rgb,
    shops: bool,
    road_grid: &SegGrid,
) {
    let n = poly.len();
    let mut along = 0.0;
    let ground_top = (base + FLOOR_HEIGHT).min(top);
    let v = |y: f64| (-(y - base) / FLOOR_HEIGHT) as f32;
    let ao = if base < 0.5 { WALL_AO } else { 1.0 };
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        let len = dist(a, b);
        if len < 1e-3 {
            continue;
        }
        let out = [(b[1] - a[1]) as f32, 0.0, -(b[0] - a[0]) as f32];
        let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
        let shop_edge = shops && len >= 2.5 && road_grid.clearance(mid, None) < 4.0;
        let ground_layer = if shop_edge { Layer::FacadeShop } else { style };
        let ground_tint = if shop_edge { [1.0; 3] } else { tint };
        let u = |layer: Layer| {
            let w = tile_of(layer).width;
            [(along / w) as f32, ((along + len) / w) as f32]
        };
        g.mesh.wall_uv(
            ground_layer,
            a,
            b,
            base as f32,
            ground_top as f32,
            u(ground_layer),
            [0.0, v(ground_top)],
            rgb8(shade(ground_tint, ao)),
            rgb8(ground_tint),
            out,
        );
        if top > ground_top + 1e-3 {
            g.mesh.wall_uv(
                style,
                a,
                b,
                ground_top as f32,
                top as f32,
                u(style),
                [v(ground_top), v(top)],
                rgb8(tint),
                rgb8(tint),
                out,
            );
        }
        along += len;
    }
}

/// Soft dark ring on the ground around a CCW footprint (baked contact AO).
/// Rendered with multiply blending, so the colour *is* the darkening:
/// `1 − strength` at the wall fading to white (no effect) at `width`.
pub fn contact_shadow(mesh: &mut MeshSet, poly: &[P2], width: f64, strength: f32) {
    let n = poly.len();
    let y = 0.008_f32;
    let inner = rgba8([1.0 - strength; 3], 1.0);
    let outer = rgba8([1.0; 3], 1.0);
    let vert = |p: P2, c: [u8; 4]| Vert { p: [p[0] as f32, y, p[1] as f32], c, uv: [0.0, 0.0] };
    let up = [0.0, 1.0, 0.0];
    let normal = |a: P2, b: P2| {
        let l = dist(a, b).max(1e-9);
        [(b[1] - a[1]) / l, -(b[0] - a[0]) / l]
    };
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if dist(a, b) < 1e-3 {
            continue;
        }
        let nn = normal(a, b);
        let off = |p: P2| [p[0] + nn[0] * width, p[1] + nn[1] * width];
        mesh.quad_verts(
            Layer::ContactShadow,
            [vert(a, inner), vert(b, inner), vert(off(b), outer), vert(off(a), outer)],
            up,
        );
        // Rounded fill at convex corners.
        let c = poly[(i + 2) % n];
        if cross(a, b, c) > 0.0 {
            let n2 = normal(b, c);
            let (a0, a1) = (nn[1].atan2(nn[0]), n2[1].atan2(n2[0]));
            let mut sweep = a1 - a0;
            while sweep < 0.0 {
                sweep += std::f64::consts::TAU;
            }
            let steps = ((sweep / 0.4).ceil() as usize).max(1);
            for k in 0..steps {
                let (t0, t1) = (a0 + sweep * k as f64 / steps as f64, a0 + sweep * (k + 1) as f64 / steps as f64);
                let p0 = [b[0] + t0.cos() * width, b[1] + t0.sin() * width];
                let p1 = [b[0] + t1.cos() * width, b[1] + t1.sin() * width];
                mesh.tri_verts(Layer::ContactShadow, [vert(b, inner), vert(p0, outer), vert(p1, outer)], up);
            }
        }
    }
}

fn roof_props(g: &mut Generator, poly: &[P2], top: f64, area: f64, seed: u64) {
    let c = centroid(poly);
    if area < 60.0 || !point_in_polygon(c, poly) || distance_to_boundary(c, poly) < 2.0 {
        return;
    }
    // Black plastic water tanks are a Dhaka rooftop signature.
    if !seed.is_multiple_of(3) {
        let off = [(unit(seed.rotate_left(3)) - 0.5) * 2.0, (unit(seed.rotate_left(9)) - 0.5) * 2.0];
        let p = [c[0] + off[0], c[1] + off[1]];
        if point_in_polygon(p, poly) && distance_to_boundary(p, poly) > 1.0 {
            g.mesh.prism(
                Layer::Props,
                Layer::Props,
                &circle(p[0], p[1], 0.7, 10),
                top as f32,
                (top + 1.3) as f32,
                TANK,
                shade(TANK, 1.4),
            );
        }
    }
    // Stair head-room on taller blocks.
    if top > 12.0 && seed.is_multiple_of(2) && area > 100.0 {
        let p = [c[0] - 1.5, c[1] + 1.5];
        if point_in_polygon(p, poly) && distance_to_boundary(p, poly) > 1.8 {
            let rect = oriented_rect(p[0], p[1], 1.4, 1.4, 0.0);
            g.mesh.prism(
                Layer::Props,
                Layer::Props,
                &rect,
                top as f32,
                (top + 2.6) as f32,
                [0.8, 0.79, 0.75],
                [0.7, 0.69, 0.66],
            );
        }
    }
}

fn sidewalks(g: &mut Generator, roads: &[Road], road_grid: &SegGrid, building_grid: &PolyGrid) {
    let width = 2.4;
    for (ri, r) in roads.iter().enumerate().filter(|(_, r)| r.sidewalks && !r.elevated && !r.roundabout) {
        let offset = r.width / 2.0 + width / 2.0;
        for side in [-1.0, 1.0] {
            for s in r.pts.windows(2) {
                let (a, b) = (s[0], s[1]);
                let len = dist(a, b);
                if len < 0.5 {
                    continue;
                }
                let d = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
                let nrm = [-d[1] * side, d[0] * side];
                let pieces = (len / 2.0).ceil() as usize;
                for k in 0..pieces {
                    let t0 = len * k as f64 / pieces as f64;
                    let t1 = len * (k + 1) as f64 / pieces as f64;
                    let mid_t = (t0 + t1) / 2.0;
                    let mid = [a[0] + d[0] * mid_t + nrm[0] * offset, a[1] + d[1] * mid_t + nrm[1] * offset];
                    // Drop pieces that run over another road or into a building.
                    if road_grid.clearance(mid, Some(ri)) < width / 2.0 + 0.2 || building_grid.distance(mid) < 0.3 {
                        continue;
                    }
                    let p0 = [a[0] + d[0] * t0, a[1] + d[1] * t0];
                    let p1 = [a[0] + d[0] * t1, a[1] + d[1] * t1];
                    let inner = |p: P2, o: f64| [p[0] + nrm[0] * o, p[1] + nrm[1] * o];
                    let v = |p: P2, y: f32| [p[0] as f32, y, p[1] as f32];
                    let (i0, i1) = (inner(p0, r.width / 2.0), inner(p1, r.width / 2.0));
                    let (o0, o1) = (inner(p0, r.width / 2.0 + width), inner(p1, r.width / 2.0 + width));
                    g.mesh.quad(
                        Layer::Sidewalks,
                        v(i0, Y_SIDEWALK),
                        v(i1, Y_SIDEWALK),
                        v(o1, Y_SIDEWALK),
                        v(o0, Y_SIDEWALK),
                        [0.0, 1.0, 0.0],
                        SIDEWALK,
                    );
                    // Curb face towards the carriageway.
                    let toward_road = [-(nrm[0]) as f32, 0.0, -(nrm[1]) as f32];
                    g.mesh.quad(
                        Layer::Sidewalks,
                        v(i0, Y_ROAD),
                        v(i1, Y_ROAD),
                        v(i1, Y_SIDEWALK),
                        v(i0, Y_SIDEWALK),
                        toward_road,
                        CURB,
                    );
                }
            }
        }
    }
}

fn metro(g: &mut Generator, road_grid: &SegGrid) {
    let ways: Vec<&Way> = g
        .osm
        .ways
        .iter()
        .filter(|w| {
            matches!(w.tag("railway"), Some("subway" | "light_rail" | "rail")) && w.tag("bridge") == Some("viaduct")
        })
        .collect();
    let (deck_bottom, deck_top) = (11.2_f64, 12.6_f64);
    let mut pillars: Vec<P2> = Vec::new();
    for w in ways {
        let pts = subdivide(&g.project_way(w), MAX_PIECE);
        let mut since: f64 = 12.0;
        for s in pts.windows(2) {
            let (a, b) = (s[0], s[1]);
            let len = dist(a, b);
            if len < 0.1 {
                continue;
            }
            let d = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
            let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
            g.mesh.oriented_box(
                Layer::Metro,
                mid[0],
                mid[1],
                len / 2.0 + 0.3,
                2.4,
                yaw_of(d),
                deck_bottom as f32,
                deck_top as f32,
                CONCRETE,
            );
            // Parapet walls.
            for side in [-1.0, 1.0] {
                let c = [mid[0] - d[1] * 2.25 * side, mid[1] + d[0] * 2.25 * side];
                g.mesh.oriented_box(
                    Layer::Metro,
                    c[0],
                    c[1],
                    len / 2.0 + 0.3,
                    0.15,
                    yaw_of(d),
                    deck_top as f32,
                    (deck_top + 1.1) as f32,
                    shade(CONCRETE, 1.05),
                );
            }
            let mut t = 0.0;
            while t < len {
                let step = (24.0 - since).max(0.0);
                if t + step > len {
                    since += len - t;
                    break;
                }
                t += step;
                since = 0.0;
                let p = [a[0] + d[0] * t, a[1] + d[1] * t];
                if pillars.iter().any(|q| dist(*q, p) < 10.0) {
                    continue;
                }
                pillars.push(p);
                let fp = oriented_rect(p[0], p[1], 0.9, 1.2, yaw_of(d));
                g.mesh.anchor = Some(p);
                g.mesh.prism(Layer::Metro, Layer::Metro, &fp, 0.0, deck_bottom as f32, shade(CONCRETE, 0.95), CONCRETE);
                contact_shadow(&mut g.mesh, &fp, 0.9, 0.38);
                // Pier cap.
                g.mesh.oriented_box(
                    Layer::Metro,
                    p[0],
                    p[1],
                    1.4,
                    2.6,
                    yaw_of(d),
                    (deck_bottom - 1.0) as f32,
                    deck_bottom as f32,
                    shade(CONCRETE, 0.92),
                );
                g.mesh.anchor = None;
                g.prisms.push(to_prism(&fp, 0.0, deck_bottom));
                let _ = road_grid;
            }
        }
    }
    g.stats.pillars = pillars.len();
}

/// Parked vehicles at the curb of primary/secondary roads near the player
/// spawns: aligned with the road, clear of buildings, pillars, islands,
/// junctions, spawns and each other. Alternates car and CNG.
fn parking_spots(
    roads: &[Road],
    obstacles: &PolyGrid,
    islands: &[Vec<P2>],
    junctions: &[P2],
    spawns: &[Vec3],
    lanes: &[Vec<P2>],
) -> Vec<VehicleSpawn> {
    // Parked cars keep clear of every traffic lane, wide enough for a bus to pass.
    const LANE_CLEARANCE: f64 = 0.875 + 1.25 + 0.35;
    let clear_of_lanes = |p: P2| {
        lanes.iter().all(|l| {
            l.windows(2).all(|w| {
                let q = closest_on_segment(p, w[0], w[1]);
                dist(p, q) >= LANE_CLEARANCE
            })
        })
    };
    const WANT: usize = 6;
    let spawn_pts: Vec<P2> = spawns.iter().map(|s| [f64::from(s.x), f64::from(s.z)]).collect();
    let mut cands: Vec<(f64, P2, f64)> = Vec::new();
    for r in roads.iter().filter(|r| r.class <= RoadClass::Secondary && !r.roundabout && !r.elevated) {
        for s in subdivide(&r.pts, 6.0).windows(2) {
            let (a, b) = (s[0], s[1]);
            let len = dist(a, b);
            if len < 1e-3 {
                continue;
            }
            let d = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
            let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
            // Kerb side: right-hand side of travel (Bangladesh drives on the left,
            // but either side is a plausible parking spot; use both directions).
            for side in [-1.0, 1.0] {
                let off = (r.width / 2.0 - 1.3).max(0.0);
                let p = [mid[0] - d[1] * off * side, mid[1] + d[0] * off * side];
                let near_spawn = spawn_pts.iter().map(|q| dist(*q, p)).fold(f64::INFINITY, f64::min);
                let clear = obstacles.distance(p) > 3.0
                    && islands.iter().all(|i| !point_in_polygon(p, i) && distance_to_boundary(p, i) > 3.0)
                    && junctions.iter().all(|j| dist(*j, p) > 14.0)
                    && near_spawn > 6.0
                    && clear_of_lanes(p);
                if clear && near_spawn < 120.0 {
                    // Facing along the road (−Z is yaw 0).
                    let yaw = (-d[0] * side).atan2(-d[1] * side);
                    cands.push((near_spawn, p, yaw));
                }
            }
        }
    }
    cands.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1[0].total_cmp(&b.1[0])).then(a.1[1].total_cmp(&b.1[1])));
    let mut out: Vec<(P2, f64)> = Vec::new();
    for (_, p, yaw) in cands {
        if out.iter().all(|(q, _)| dist(*q, p) > 12.0) {
            out.push((p, yaw));
        }
        if out.len() == WANT {
            break;
        }
    }
    let r = |v: f64| ((v * 100.0).round() / 100.0) as f32;
    out.into_iter()
        .enumerate()
        .map(|(i, (p, yaw))| VehicleSpawn {
            model: if i % 2 == 0 { VehicleModel::Car } else { VehicleModel::Cng },
            position: Vec3::new(r(p[0]), 0.0, r(p[1])),
            yaw: r(yaw),
        })
        .collect()
}

fn spawn_points(
    g: &Generator,
    roads: &[Road],
    obstacles: &PolyGrid,
    islands: &[Vec<P2>],
) -> Result<Vec<Vec3>, GenError> {
    let mut cands: Vec<(f64, i64, P2)> = Vec::new();
    for r in roads.iter().filter(|r| r.class == RoadClass::Primary && !r.roundabout && !r.elevated) {
        for (id, p) in r.nodes.iter().zip(&r.pts) {
            let d = dist(*p, [0.0, 0.0]);
            let clear = obstacles.distance(*p) > 2.5 && islands.iter().all(|i| !point_in_polygon(*p, i));
            if (30.0..=90.0).contains(&d) && clear {
                cands.push((d, *id, *p));
            }
        }
        // Mid-segment points too, for sparse ways.
        for (k, s) in r.pts.windows(2).enumerate() {
            let p = [(s[0][0] + s[1][0]) / 2.0, (s[0][1] + s[1][1]) / 2.0];
            let d = dist(p, [0.0, 0.0]);
            if (30.0..=90.0).contains(&d)
                && obstacles.distance(p) > 2.5
                && islands.iter().all(|i| !point_in_polygon(p, i))
            {
                cands.push((d, r.id * 1000 + k as i64, p));
            }
        }
    }
    cands.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    cands.dedup_by(|a, b| dist(a.2, b.2) < 0.5);
    let first = cands.first().ok_or(GenError::NoSpawns)?.2;
    let second =
        cands.iter().map(|c| c.2).find(|p| (4.0..=20.0).contains(&dist(*p, first))).ok_or(GenError::NoSpawns)?;
    let r = |v: f64| ((v * 100.0).round() / 100.0) as f32;
    let _ = g;
    Ok(vec![Vec3::new(r(first[0]), 0.0, r(first[1])), Vec3::new(r(second[0]), 0.0, r(second[1]))])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subdivide_caps_segment_length() {
        let pts = subdivide(&[[0.0, 0.0], [20.0, 0.0], [20.0, 3.0]], 8.0);
        assert_eq!(pts.first(), Some(&[0.0, 0.0]));
        assert_eq!(pts.last(), Some(&[20.0, 3.0]));
        assert!(pts.windows(2).all(|s| dist(s[0], s[1]) <= 8.0 + 1e-9));
        assert_eq!(pts.len(), 3 + 1 + 1); // 20 m → 3 pieces, 3 m → 1 piece, plus the end point
    }

    #[test]
    fn contact_shadow_fades_outwards_and_wraps_corners() {
        let mut m = MeshSet::default();
        let sq = vec![[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]];
        contact_shadow(&mut m, &sq, 1.0, 0.5);
        let tris = &m.layers[&Layer::ContactShadow];
        // 4 edge quads (8 tris) + 4 convex corners with ≥ 4 fan triangles each.
        assert!(tris.len() >= 8 + 16, "{}", tris.len());
        for t in tris {
            assert!(t.n[1] > 0.99);
            for v in &t.v {
                let p = [f64::from(v.p[0]), f64::from(v.p[2])];
                let on_wall = distance_to_boundary(p, &sq) < 1e-4;
                assert_eq!(v.c[0] < 255, on_wall, "shade {} at {p:?}", v.c[0]);
                assert_eq!(v.c[3], 255);
                assert!(!point_in_polygon([p[0] + 1e-3 * (p[0] - 2.0), p[1] + 1e-3 * (p[1] - 2.0)], &sq) || on_wall);
            }
        }
    }

    #[test]
    fn self_intersecting_footprint_is_repaired_into_a_valid_collider() {
        use crate::osm::{Node, OsmData};
        let mut nodes = std::collections::HashMap::new();
        let node = |lat: f64, lon: f64| Node { lat, lon, tags: Default::default() };
        // A primary road running north–south through the origin, a node every ~11 m.
        let road: Vec<i64> = (0..21).map(|i| 100 + i).collect();
        for (k, id) in road.iter().enumerate() {
            nodes.insert(*id, node(23.8 + (k as f64 - 10.0) * 1e-4, 90.37));
        }
        // A bowtie "building" ~30 m east of the road.
        let (la, lo) = (23.8, 90.3703);
        for (id, (dlat, dlon)) in [(1, (0.0, 0.0)), (2, (1e-4, 1e-4)), (3, (0.0, 1e-4)), (4, (1e-4, 0.0))] {
            nodes.insert(id, node(la + dlat, lo + dlon));
        }
        let tags = |kv: &[(&str, &str)]| kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let osm = OsmData {
            nodes,
            ways: vec![
                Way { id: 10, nodes: vec![1, 2, 3, 4, 1], tags: tags(&[("building", "yes")]) },
                Way { id: 20, nodes: road, tags: tags(&[("highway", "primary")]) },
            ],
            timestamp: String::new(),
            relations_skipped: 0,
        };
        let spec = Spec { name: "t".into(), origin_way: 20, half_extent: 200.0, chunk_size: 128.0 };
        let d = generate(&osm, &spec).expect("generates");
        assert_eq!(d.stats.repaired, 1);
        let building = d.prisms.iter().find(|p| p.top > 3.0).expect("building collider");
        assert_eq!(game_world::validate_prism(building), Ok(()));
        assert!(d.prisms.iter().all(|p| game_world::validate_prism(p).is_ok()));
    }

    #[test]
    fn facade_styles() {
        assert_eq!(facade_style("construction", 5.0, 1), Layer::FacadePlain);
        assert_eq!(facade_style("mosque", 2.0, 1), Layer::FacadePlain);
        assert_eq!(facade_style("apartments", 5.0, 1), Layer::FacadeResidential);
        let offices = (0..200).filter(|s| facade_style("commercial", 6.0, hash(*s, 1)) == Layer::FacadeOffice).count();
        assert!((80..160).contains(&offices), "{offices}");
    }

    #[test]
    fn hash_is_stable_and_spread() {
        assert_eq!(hash(42, 1), hash(42, 1));
        assert_ne!(hash(42, 1), hash(43, 1));
        let u = unit(hash(7, 3));
        assert!((0.0..1.0).contains(&u));
    }

    #[test]
    fn road_classes_and_widths() {
        let way = |tags: &[(&str, &str)]| Way {
            id: 1,
            nodes: vec![1, 2],
            tags: tags.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        };
        assert_eq!(road_class(&way(&[("highway", "primary")])), Some((RoadClass::Primary, 14.0)));
        assert_eq!(
            road_class(&way(&[("highway", "primary"), ("lanes", "2"), ("oneway", "yes")])),
            Some((RoadClass::Primary, 8.0))
        );
        assert_eq!(road_class(&way(&[("highway", "residential"), ("width", "5 m")])), Some((RoadClass::Minor, 5.0)));
        assert_eq!(road_class(&way(&[("highway", "footway"), ("tunnel", "yes")])), None);
        assert_eq!(road_class(&way(&[("highway", "bus_stop")])), None);
    }

    #[test]
    fn levels_prefer_tags_then_type() {
        let way = |tags: &[(&str, &str)]| Way {
            id: 1,
            nodes: vec![],
            tags: tags.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        };
        assert_eq!(building_levels(&way(&[("building", "yes"), ("building:levels", "9")]), 200.0, 0), 9.0);
        assert_eq!(building_levels(&way(&[("building", "yes")]), 10.0, 3), 1.0);
        let l = building_levels(&way(&[("building", "apartments")]), 200.0, 12345);
        assert!((3.0..=7.0).contains(&l));
    }
}
