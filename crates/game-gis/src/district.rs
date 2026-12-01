//! Procedural district generation from OSM features in the local frame.

use std::collections::{BTreeMap, HashMap};

use game_protocol::{Prism, Vec3};
use game_world::geometry::{
    centroid, closest_on_segment, dist, distance_to_boundary, ensure_ccw, point_in_polygon, signed_area, simplify, P2,
};

use crate::mesh::{circle, oriented_rect, shade, Layer, MeshSet, Rgb};
use crate::osm::{OsmData, Way};
use crate::proj::LocalFrame;

/// Surface heights (m) chosen to avoid z-fighting between layered decals.
const Y_AREA: f32 = 0.010;
const Y_ROAD: f32 = 0.020;
const Y_FOOTWAY: f32 = 0.022;
const Y_MARKING: f32 = 0.026;
const Y_SIDEWALK: f32 = 0.05;
const FLOOR_HEIGHT: f64 = 3.2;

const ASPHALT: Rgb = [0.24, 0.245, 0.25];
const PAVING: Rgb = [0.6, 0.57, 0.52];
const SIDEWALK: Rgb = [0.66, 0.64, 0.6];
const CURB: Rgb = [0.75, 0.74, 0.7];
const MARKING: Rgb = [0.92, 0.9, 0.82];
const CONCRETE: Rgb = [0.7, 0.69, 0.66];
const GRASS: Rgb = [0.36, 0.5, 0.27];
const WOOD: Rgb = [0.27, 0.42, 0.22];
const WATER: Rgb = [0.24, 0.42, 0.5];
const FIELD: Rgb = [0.4, 0.56, 0.3];
const GLASS: Rgb = [0.2, 0.25, 0.3];
const SHUTTER: Rgb = [0.46, 0.48, 0.5];
const TANK: Rgb = [0.1, 0.1, 0.11];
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
    pub skipped_ways: usize,
}

pub struct District {
    pub frame: LocalFrame,
    pub mesh: MeshSet,
    pub prisms: Vec<Prism>,
    pub spawns: Vec<Vec3>,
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
enum RoadClass {
    Primary,
    Secondary,
    Tertiary,
    Minor,
    Service,
    Foot,
}

#[derive(Debug, Clone)]
struct Road {
    id: i64,
    nodes: Vec<i64>,
    pts: Vec<P2>,
    width: f64,
    class: RoadClass,
    oneway: bool,
    sidewalks: bool,
    elevated: bool,
    roundabout: bool,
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
struct SegGrid {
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
    fn clearance(&self, p: P2, skip: Option<usize>) -> f64 {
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
struct PolyGrid {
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
    fn distance(&self, p: P2) -> f64 {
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

    fn polygon(&self, w: &Way) -> Option<Vec<P2>> {
        if !w.is_closed() {
            return None;
        }
        let mut pts = self.project_way(w);
        pts.pop();
        let pts = simplify(&pts, 0.05);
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
    buildings(&mut g, &mut building_grid);
    sidewalks(&mut g, &roads, &road_grid, &building_grid);
    metro(&mut g, &road_grid);

    let mut obstacle_grid = PolyGrid::new(16.0);
    for p in &g.prisms {
        if p.top > 0.35 {
            obstacle_grid.insert(p.footprint.iter().map(|q| [f64::from(q[0]), f64::from(q[1])]).collect());
        }
    }
    let spawns = spawn_points(&g, &roads, &obstacle_grid, &islands)?;
    Ok(District { frame: g.frame, mesh: g.mesh, prisms: g.prisms, spawns, stats: g.stats })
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
        let (color, y_off, trees) = match (w.tag("leisure"), w.tag("landuse"), w.tag("natural"), w.tag("amenity")) {
            (Some("park" | "garden" | "playground"), _, _, _) | (_, Some("grass" | "recreation_ground"), _, _) => {
                (GRASS, 0.0, true)
            }
            (_, _, Some("wood" | "scrub" | "grassland"), _) => (WOOD, 0.0, true),
            (Some("pitch"), _, _, _) => (FIELD, 0.001, false),
            (Some("stadium"), _, _, _) => (FIELD, 0.0, false),
            (Some("swimming_pool"), _, _, _) | (_, _, Some("water"), _) => (WATER, 0.003, false),
            (_, _, _, Some("parking")) => (shade(ASPHALT, 1.3), 0.0, false),
            _ => continue,
        };
        if w.tag("building").is_some() {
            continue;
        }
        let Some(poly) = g.polygon(w) else { continue };
        g.stats.areas += 1;
        g.mesh.flat_polygon(Layer::Ground, &poly, Y_AREA + y_off, color);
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
            let p = [x + (unit(h) - 0.5) * 4.0, z + (unit(h >> 7) - 0.5) * 4.0];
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
    let height = 4.0 + unit(h >> 13) * 3.0;
    let r = 1.6 + unit(h >> 19) * 1.0;
    let trunk = oriented_rect(p[0], p[1], 0.18, 0.18, unit(h >> 23));
    g.mesh.prism(Layer::Vegetation, Layer::Vegetation, &trunk, 0.0, (height * 0.45) as f32, TRUNK, TRUNK);
    let green = shade([0.22, 0.45, 0.2], 0.85 + unit(h >> 29) as f32 * 0.3);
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
    // Centre line on two-way roads; on one-way carriageways a lane divider.
    let offsets: Vec<f64> = if r.oneway && r.width >= 7.0 {
        vec![0.0]
    } else if r.oneway {
        vec![]
    } else {
        vec![0.0]
    };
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
        g.mesh.prism(Layer::Sidewalks, Layer::Ground, &island, 0.0, top as f32, CURB, GRASS);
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

fn buildings(g: &mut Generator, grid: &mut PolyGrid) {
    let ways: Vec<&Way> = g.osm.ways.iter().filter(|w| w.tag("building").is_some_and(|b| b != "no")).collect();
    for w in ways {
        let Some(poly) = g.polygon(w) else {
            g.stats.skipped_ways += 1;
            continue;
        };
        let area = signed_area(&poly);
        let seed = hash(w.id, 1);
        // Keep the whole building (walls, windows, roof, props) in one chunk,
        // the same chunk export assigns its collision prism to.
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
            wall = [0.62, 0.6, 0.57];
        } else if kind == "mosque" {
            wall = [0.95, 0.94, 0.9];
        } else if kind == "train_station" {
            wall = [0.82, 0.83, 0.85];
        }
        let weather = 0.88 + unit(seed >> 17) as f32 * 0.12;
        let wall = shade(wall, weather);
        let n = poly.len();
        for i in 0..n {
            g.mesh.wall(Layer::Buildings, poly[i], poly[(i + 1) % n], base as f32, top as f32, shade(wall, 0.84), wall);
        }
        g.mesh.flat_polygon(Layer::Roofs, &poly, top as f32, shade(wall, 0.78));
        if base > 0.5 {
            g.mesh.ceiling_polygon(Layer::Buildings, &poly, base as f32, shade(wall, 0.6));
        }
        if kind != "construction" {
            window_bands(g, &poly, base, levels, kind, seed);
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

fn window_bands(g: &mut Generator, poly: &[P2], base: f64, levels: f64, kind: &str, seed: u64) {
    let n = poly.len();
    let floors = levels.round().max(1.0) as usize;
    let shopfront = !matches!(
        kind,
        "house" | "mosque" | "church" | "school" | "college" | "hospital" | "train_station" | "grandstand"
    );
    let glass = shade(GLASS, 0.9 + unit(seed >> 31) as f32 * 0.25);
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        let len = dist(a, b);
        if len < 3.0 {
            continue;
        }
        let d = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
        let out = [d[1] * 0.04, -d[0] * 0.04];
        let inset = 0.45;
        let a2 = [a[0] + d[0] * inset + out[0], a[1] + d[1] * inset + out[1]];
        let b2 = [b[0] - d[0] * inset + out[0], b[1] - d[1] * inset + out[1]];
        for f in 0..floors {
            let y = base + f as f64 * FLOOR_HEIGHT;
            let (y0, y1, color) =
                if f == 0 && shopfront { (y + 0.15, y + 2.7, SHUTTER) } else { (y + 1.0, y + 2.15, glass) };
            g.mesh.wall(Layer::Windows, a2, b2, y0 as f32, y1 as f32, color, color);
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
        let off = [(unit(seed >> 3) - 0.5) * 2.0, (unit(seed >> 9) - 0.5) * 2.0];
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
