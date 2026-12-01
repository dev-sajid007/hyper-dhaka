//! Pedestrian walk graph and points of interest.
//!
//! 1. Runs: sidewalk centre lines where sidewalks are drawn, the edges of
//!    roads without sidewalks ("shoulders") and footways / paths.
//! 2. Run ends are linked to the nearest points of other runs; a link that
//!    passes over a carriageway is an informal crossing.
//! 3. Explicit crossings: zebra crossings at OSM `crossing` nodes, signal
//!    crossings (pedestrian phase) at mid-road signals, and informal
//!    mid-block crossings every 30 m where both sides are walkable.
//! 4. Doors: buildings classified by their tags (homes, work, shops,
//!    schools, worship, hospitals) and transit stops, each linked to the
//!    nearest walk node.
//! 5. Only the largest connected component is kept.

use std::collections::{BTreeMap, HashMap};

use game_protocol::{Poi, PoiKind, TrafficNetwork, WalkEdge, WalkGraph, WalkKind};
use game_world::geometry::{centroid, closest_on_segment, dist, P2};

use crate::district::{PolyGrid, Road, RoadClass, SegGrid};
use crate::lanes::Solids;
use crate::osm::{OsmData, Way};
use crate::proj::LocalFrame;

pub const WALK_FORMAT_VERSION: u32 = 1;
const SIDEWALK_WIDTH: f64 = 2.4;
const SAMPLE: f64 = 3.0;
const LINK_RADIUS: f64 = 10.0;
const MIDBLOCK_SPACING: f64 = 30.0;

/// (node a, node b, kind, signal junction, pedestrian phase)
type RawEdge = (usize, usize, WalkKind, Option<u32>, Option<u8>);

struct Builder {
    nodes: Vec<P2>,
    edges: Vec<RawEdge>,
    run_of: Vec<usize>,
    cell: HashMap<(i64, i64), Vec<usize>>,
}

impl Builder {
    fn key(p: P2) -> (i64, i64) {
        ((p[0] / 8.0).floor() as i64, (p[1] / 8.0).floor() as i64)
    }

    fn add(&mut self, p: P2, run: usize) -> usize {
        let i = self.nodes.len();
        self.nodes.push(p);
        self.run_of.push(run);
        self.cell.entry(Self::key(p)).or_default().push(i);
        i
    }

    fn near(&self, p: P2, r: f64) -> Vec<(f64, usize)> {
        let (kx, kz) = Self::key(p);
        let span = (r / 8.0).ceil() as i64;
        let mut out = Vec::new();
        for dx in -span..=span {
            for dz in -span..=span {
                for &i in self.cell.get(&(kx + dx, kz + dz)).into_iter().flatten() {
                    let d = dist(self.nodes[i], p);
                    if d <= r {
                        out.push((d, i));
                    }
                }
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        out
    }

    fn connect(&mut self, a: usize, b: usize, kind: WalkKind, junction: Option<u32>, phase: Option<u8>) {
        if a != b {
            self.edges.push((a.min(b), a.max(b), kind, junction, phase));
        }
    }
}

fn samples(a: P2, b: P2, step: f64) -> Vec<P2> {
    let n = (dist(a, b) / step).ceil().max(1.0) as usize;
    (0..=n)
        .map(|k| {
            let t = k as f64 / n as f64;
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
        })
        .collect()
}

fn to_f32(p: P2) -> [f32; 2] {
    [((p[0] * 100.0).round() / 100.0) as f32, ((p[1] * 100.0).round() / 100.0) as f32]
}

fn blocked(solids: &Solids, a: P2, b: P2) -> bool {
    solids.hits(&[to_f32(a), to_f32(b)])
}

pub(crate) struct WalkBuild {
    pub graph: WalkGraph,
    pub crossings: [usize; 3],
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build(
    osm: &OsmData,
    frame: &LocalFrame,
    roads: &[Road],
    road_grid: &SegGrid,
    buildings: &PolyGrid,
    solids: &Solids,
    traffic: &TrafficNetwork,
    half_extent: f64,
) -> WalkBuild {
    let ways: HashMap<i64, &Way> = osm.ways.iter().map(|w| (w.id, w)).collect();
    let h = half_extent - 2.0;
    let inside = |p: P2| p[0].abs() <= h && p[1].abs() <= h;
    let on_road = |p: P2| road_grid.clearance(p, None) < -0.2;
    let mut b = Builder { nodes: Vec::new(), edges: Vec::new(), run_of: Vec::new(), cell: HashMap::new() };
    let mut run = 0;

    // A run of sampled points becomes a chain of nodes; gaps break it.
    let emit = |b: &mut Builder, pts: &[Option<P2>], kind: WalkKind, run: &mut usize| {
        let mut prev: Option<usize> = None;
        for p in pts {
            match p {
                Some(p) => {
                    let i = b.add(*p, *run);
                    if let Some(j) = prev {
                        if dist(b.nodes[j], *p) < SAMPLE * 2.5 && !blocked(solids, b.nodes[j], *p) {
                            b.connect(j, i, kind, None, None);
                        } else {
                            *run += 1;
                            b.run_of[i] = *run;
                        }
                    }
                    prev = Some(i);
                }
                None => {
                    if prev.is_some() {
                        *run += 1;
                    }
                    prev = None;
                }
            }
        }
        *run += 1;
    };

    // 1. Runs alongside roads.
    for (ri, r) in roads.iter().enumerate() {
        if r.elevated || r.roundabout || r.class == RoadClass::Foot {
            continue;
        }
        let walkable = r.class <= RoadClass::Service;
        // Narrow lanes and service roads: people walk down the middle.
        let narrow = !r.sidewalks && walkable && r.width < 7.0;
        let (offset, kind) = if r.sidewalks {
            (r.width / 2.0 + SIDEWALK_WIDTH / 2.0, WalkKind::Path)
        } else if narrow {
            (0.0, WalkKind::Shoulder)
        } else if walkable {
            ((r.width / 2.0 - 0.6).max(0.4), WalkKind::Shoulder)
        } else {
            continue;
        };
        let sides: &[f64] = if narrow { &[1.0] } else { &[-1.0, 1.0] };
        for &side in sides {
            let mut pts: Vec<Option<P2>> = Vec::new();
            for s in r.pts.windows(2) {
                let (a, c) = (s[0], s[1]);
                let len = dist(a, c);
                if len < 0.5 {
                    continue;
                }
                let d = [(c[0] - a[0]) / len, (c[1] - a[1]) / len];
                let nrm = [-d[1] * side, d[0] * side];
                for q in samples(a, c, SAMPLE) {
                    let p = [q[0] + nrm[0] * offset, q[1] + nrm[1] * offset];
                    let ok = inside(p)
                        && buildings.distance(p) >= if narrow { 0.3 } else { 0.6 }
                        && !solids.hits(&[to_f32(p), to_f32(p)])
                        && if kind == WalkKind::Path {
                            road_grid.clearance(p, Some(ri)) >= SIDEWALK_WIDTH / 2.0 + 0.2
                        } else {
                            road_grid.clearance(p, Some(ri)) >= -0.5
                        };
                    // Skip duplicates at polyline vertices.
                    if let Some(Some(last)) = pts.last() {
                        if ok && dist(*last, p) < 1.0 {
                            continue;
                        }
                    }
                    pts.push(ok.then_some(p));
                }
            }
            emit(&mut b, &pts, kind, &mut run);
        }
    }
    // Footways, paths, pedestrian streets and living streets (centre line).
    for r in roads.iter().filter(|r| !r.elevated) {
        let hw = ways.get(&r.id).and_then(|w| w.tag("highway")).unwrap_or("");
        if !matches!(hw, "footway" | "path" | "pedestrian" | "living_street") {
            continue;
        }
        let mut pts: Vec<Option<P2>> = Vec::new();
        for s in r.pts.windows(2) {
            for p in samples(s[0], s[1], SAMPLE) {
                let ok = inside(p) && buildings.distance(p) >= 0.4 && !solids.hits(&[to_f32(p), to_f32(p)]);
                if let Some(Some(last)) = pts.last() {
                    if ok && dist(*last, p) < 1.0 {
                        continue;
                    }
                }
                pts.push(ok.then_some(p));
            }
        }
        emit(&mut b, &pts, WalkKind::Path, &mut run);
    }

    // 2. Link run ends to nearby runs (corners, side streets).
    let mut degree = vec![0usize; b.nodes.len()];
    for &(x, y, ..) in &b.edges {
        degree[x] += 1;
        degree[y] += 1;
    }
    let crossings_osm: Vec<P2> = osm
        .nodes
        .values()
        .filter(|n| n.tags.get("highway").map(String::as_str) == Some("crossing"))
        .map(|n| frame.project(n.lat, n.lon))
        .collect();
    for i in 0..b.nodes.len() {
        if degree[i] > 1 {
            continue;
        }
        let p = b.nodes[i];
        let mut linked_runs = Vec::new();
        for (_, j) in b.near(p, LINK_RADIUS) {
            let rj = b.run_of[j];
            if rj == b.run_of[i] || linked_runs.contains(&rj) || linked_runs.len() >= 3 {
                continue;
            }
            let q = b.nodes[j];
            if blocked(solids, p, q) {
                continue;
            }
            let crosses = samples(p, q, 1.0).iter().any(|s| on_road(*s));
            let kind = if !crosses {
                WalkKind::Path
            } else if crossings_osm.iter().any(|c| dist(*c, [(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0]) < 6.0) {
                WalkKind::Marked
            } else {
                WalkKind::Informal
            };
            b.connect(i, j, kind, None, None);
            linked_runs.push(rj);
        }
    }

    // 3. Explicit crossings across roads.
    let signal_nodes: Vec<i64> = osm
        .nodes
        .iter()
        .filter(|(_, n)| n.tags.get("highway").map(String::as_str) == Some("traffic_signals"))
        .map(|(id, _)| *id)
        .collect();
    let crossing_ids: Vec<i64> = osm
        .nodes
        .iter()
        .filter(|(_, n)| n.tags.get("highway").map(String::as_str) == Some("crossing"))
        .map(|(id, _)| *id)
        .collect();
    let mut placed: Vec<P2> = Vec::new();
    let across =
        |b: &mut Builder, c: P2, nrm: P2, width: f64, kind: WalkKind, junction: Option<u32>, phase: Option<u8>| {
            let side = |s: f64| {
                let target = [c[0] + nrm[0] * s, c[1] + nrm[1] * s];
                b.near(target, 3.5).into_iter().map(|(_, i)| i).find(|&i| !on_road(b.nodes[i]))
            };
            let (Some(x), Some(y)) = (side(width / 2.0 + 1.2), side(-(width / 2.0 + 1.2))) else {
                // Shoulder-only roads: walk nodes sit on the road edge.
                let near_edge = |s: f64| {
                    let target = [c[0] + nrm[0] * s, c[1] + nrm[1] * s];
                    b.near(target, 2.5).first().map(|(_, i)| *i)
                };
                if let (Some(x), Some(y)) = (near_edge(width / 2.0 - 0.6), near_edge(-(width / 2.0 - 0.6))) {
                    if b.run_of[x] != b.run_of[y] || dist(b.nodes[x], b.nodes[y]) > 3.0 {
                        b.connect(x, y, kind, junction, phase);
                        return true;
                    }
                }
                return false;
            };
            if blocked(solids, b.nodes[x], b.nodes[y]) {
                return false;
            }
            b.connect(x, y, kind, junction, phase);
            true
        };
    let mut counts = [0usize; 3];
    for r in roads.iter().filter(|r| !r.elevated && r.class <= RoadClass::Minor) {
        for (k, id) in r.nodes.iter().enumerate() {
            let is_signal = signal_nodes.contains(id);
            if !is_signal && !crossing_ids.contains(id) {
                continue;
            }
            let Some(n) = osm.nodes.get(id) else { continue };
            let c = frame.project(n.lat, n.lon);
            let (pa, pb) = (r.pts[k.saturating_sub(1)], r.pts[(k + 1).min(r.pts.len() - 1)]);
            let len = dist(pa, pb).max(1e-6);
            let d = [(pb[0] - pa[0]) / len, (pb[1] - pa[1]) / len];
            let nrm = [-d[1], d[0]];
            let (kind, junction, phase) =
                if is_signal { signal_phase(traffic, c) } else { (WalkKind::Marked, None, None) };
            if across(&mut b, c, nrm, r.width, kind, junction, phase) {
                placed.push(c);
                counts[if kind == WalkKind::Signal { 1 } else { 0 }] += 1;
            }
        }
    }
    // Informal mid-block crossings.
    for r in roads.iter().filter(|r| !r.elevated && !r.roundabout && r.class <= RoadClass::Minor) {
        let mut since = MIDBLOCK_SPACING / 2.0;
        for s in r.pts.windows(2) {
            let (a, c) = (s[0], s[1]);
            let len = dist(a, c);
            if len < 0.5 {
                continue;
            }
            let d = [(c[0] - a[0]) / len, (c[1] - a[1]) / len];
            let mut t = 0.0;
            while t < len {
                let step = (MIDBLOCK_SPACING - since).min(len - t);
                t += step;
                since += step;
                if since >= MIDBLOCK_SPACING {
                    since = 0.0;
                    let p = [a[0] + d[0] * t, a[1] + d[1] * t];
                    if placed.iter().any(|q| dist(*q, p) < 15.0) {
                        continue;
                    }
                    if across(&mut b, p, [-d[1], d[0]], r.width, WalkKind::Informal, None, None) {
                        placed.push(p);
                        counts[2] += 1;
                    }
                }
            }
        }
    }

    // 4. Points of interest.
    let mut pois: Vec<(PoiKind, usize, P2)> = Vec::new();
    for w in &osm.ways {
        let Some(bt) = w.tag("building") else { continue };
        if !w.is_closed() || w.tag("layer").and_then(|l| l.parse::<i32>().ok()).is_some_and(|l| l != 0) {
            continue;
        }
        let poly: Vec<P2> =
            w.nodes.iter().filter_map(|id| osm.nodes.get(id)).map(|n| frame.project(n.lat, n.lon)).collect();
        if poly.len() < 4 {
            continue;
        }
        let c = centroid(&poly);
        if !inside(c) {
            continue;
        }
        let Some(kind) = poi_kind(w, bt) else { continue };
        let Some(&(_, node)) = b.near(c, 60.0).iter().find(|(_, i)| !on_road(b.nodes[*i])) else { continue };
        // Door: the point of the outline closest to that walk node.
        let np = b.nodes[node];
        let mut door = poly[0];
        let mut best = f64::INFINITY;
        for s in poly.windows(2) {
            let q = closest_on_segment(np, s[0], s[1]);
            let d = dist(q, np);
            if d < best {
                best = d;
                door = q;
            }
        }
        if best > 45.0 {
            continue;
        }
        // Step just outside the wall; if the way to the street is blocked
        // (inner-block building, unmapped alley) people appear at the street.
        let out =
            [door[0] + (np[0] - door[0]) * 0.4 / best.max(0.4), door[1] + (np[1] - door[1]) * 0.4 / best.max(0.4)];
        let door = if best < 0.5 || !blocked(solids, out, np) {
            if best < 0.5 {
                np
            } else {
                out
            }
        } else {
            np
        };
        pois.push((kind, node, door));
    }
    // Deterministic order (node maps are unordered).
    let mut node_ids: Vec<i64> = osm.nodes.keys().copied().collect();
    node_ids.sort_unstable();
    for n in node_ids.iter().filter_map(|id| osm.nodes.get(id)) {
        let t = |k: &str| n.tags.get(k).map(String::as_str);
        let transit = t("highway") == Some("bus_stop")
            || t("railway") == Some("subway_entrance")
            || (t("public_transport") == Some("platform") && t("bus") == Some("yes"));
        if !transit {
            continue;
        }
        let p = frame.project(n.lat, n.lon);
        if !inside(p) {
            continue;
        }
        if let Some(&(_, node)) = b.near(p, 20.0).iter().find(|(_, i)| !on_road(b.nodes[*i])) {
            pois.push((PoiKind::Transit, node, b.nodes[node]));
        }
    }

    // 5. Largest connected component.
    let n = b.nodes.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(p: &mut [usize], x: usize) -> usize {
        let mut r = x;
        while p[r] != r {
            r = p[r];
        }
        let mut c = x;
        while p[c] != r {
            let nx = p[c];
            p[c] = r;
            c = nx;
        }
        r
    }
    for &(x, y, ..) in &b.edges {
        let (rx, ry) = (root(&mut parent, x), root(&mut parent, y));
        parent[rx] = ry;
    }
    let mut size: BTreeMap<usize, usize> = BTreeMap::new();
    for i in 0..n {
        *size.entry(root(&mut parent, i)).or_default() += 1;
    }
    let main = size.iter().max_by_key(|(r, s)| (**s, std::cmp::Reverse(**r))).map(|(r, _)| *r).unwrap_or(0);
    let mut remap = vec![u32::MAX; n];
    let mut nodes = Vec::new();
    for i in 0..n {
        if root(&mut parent, i) == main {
            remap[i] = nodes.len() as u32;
            nodes.push(to_f32(b.nodes[i]));
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    let edges: Vec<WalkEdge> = b
        .edges
        .iter()
        .filter(|(x, y, ..)| remap[*x] != u32::MAX && remap[*y] != u32::MAX)
        .filter(|(x, y, ..)| seen.insert((*x, *y)))
        .map(|&(x, y, kind, junction, phase)| WalkEdge { a: remap[x], b: remap[y], kind, junction, phase })
        .collect();
    let pois: Vec<Poi> = pois
        .into_iter()
        .filter(|(_, node, _)| remap[*node] != u32::MAX)
        .map(|(kind, node, door)| Poi { kind, node: remap[node], door: to_f32(door) })
        .collect();
    WalkBuild { graph: WalkGraph { format_version: WALK_FORMAT_VERSION, nodes, edges, pois }, crossings: counts }
}

/// A mid-road signal's pedestrian crossing: the traffic junction there and
/// the phase no vehicle connector uses.
fn signal_phase(traffic: &TrafficNetwork, at: P2) -> (WalkKind, Option<u32>, Option<u8>) {
    let p = [at[0] as f32, at[1] as f32];
    for j in &traffic.junctions {
        let Some(plan) = j.signal else { continue };
        if (j.center[0] - p[0]).hypot(j.center[1] - p[1]) > 15.0 {
            continue;
        }
        let used: Vec<u8> = traffic.lanes.iter().filter(|l| l.junction == Some(j.id)).filter_map(|l| l.phase).collect();
        if let Some(free) = (0..plan.phases).find(|ph| !used.contains(ph)) {
            return (WalkKind::Signal, Some(j.id), Some(free));
        }
    }
    (WalkKind::Marked, None, None)
}

fn poi_kind(w: &Way, building: &str) -> Option<PoiKind> {
    let amenity = w.tag("amenity").unwrap_or("");
    Some(match (building, amenity) {
        (_, "school" | "college" | "university") | ("school" | "college" | "university", _) => PoiKind::School,
        (_, "place_of_worship") | ("mosque" | "church" | "temple", _) => PoiKind::Worship,
        (_, "hospital" | "clinic" | "doctors") | ("hospital", _) => PoiKind::Hospital,
        (_, "marketplace") | ("retail" | "supermarket", _) => PoiKind::Shop,
        _ if w.tag("shop").is_some() => PoiKind::Shop,
        ("commercial" | "office" | "industrial", _) => PoiKind::Work,
        ("house" | "apartments" | "residential" | "detached" | "dormitory", _) => PoiKind::Home,
        ("yes", _) => {
            // Untyped buildings: mostly homes, some ground-floor shops and offices.
            let h = (w.id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 58;
            match h {
                0..=47 => PoiKind::Home,
                48..=57 => PoiKind::Shop,
                _ => PoiKind::Work,
            }
        }
        _ => return None,
    })
}
