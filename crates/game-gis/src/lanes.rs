//! Traffic lane graph from the OSM road network (left-hand traffic).
//!
//! 1. Drivable ways (primary / secondary / tertiary / residential /
//!    unclassified) are split into edges at shared nodes; junction nodes
//!    joined by a short edge are merged into one junction (divided roads).
//! 2. Edges are clipped to the map square: cut ends become sources / sinks.
//! 3. Each edge gets lanes left of its direction of travel (multi-lane
//!    carriageways are laid out from the median, leaving the kerb strip
//!    for parking), trimmed back from each junction.
//! 4. Junction connectors join incoming to outgoing lanes (left turns from
//!    the kerb lane, right turns from the median lane), with geometric
//!    conflicts and give-way priority; dead ends get a U-turn.
//! 5. Junctions are signalised at OSM `traffic_signals` nodes and where two
//!    major roads cross (one of them primary); roundabouts give way to the
//!    ring; everything else gives way to the bigger road.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use game_protocol::{JunctionControl, SignalHead, SignalPlan, TrafficJunction, TrafficLane, TrafficNetwork, Turn};
use game_traffic::geometry::{
    bezier, connectors_conflict, curve_speed, dist, end_dir, length, line_intersection, offset_polyline, start_dir,
    trim, turn_of, Pt,
};

use crate::district::{Road, RoadClass};
use crate::osm::OsmData;
use crate::proj::LocalFrame;

pub const TRAFFIC_FORMAT_VERSION: u32 = 1;
/// Junction nodes closer than this along a way form one junction (m).
const MERGE_DIST: f32 = 18.0;
/// Connector paths closer than this conflict (m).
const CONFLICT_CLEARANCE: f32 = 3.0;
const LANE_WIDTH: f32 = 3.3;

/// Lane centre offsets (left of travel, metres from the way's centre line)
/// for each direction, ordered from the median / centre line outwards
/// (index 0 = rightmost lane in left-hand traffic).
pub fn lane_layout(width: f64, oneway: bool, lanes_tag: Option<u32>) -> (Vec<f32>, Vec<f32>) {
    let width = width as f32;
    if oneway {
        // On carriageways of three or more lanes the kerb lane is left for
        // stopping buses, rickshaws and parked cars, as on Dhaka main roads.
        let n = lanes_tag.map_or_else(
            || ((width - 1.0) / LANE_WIDTH).floor().clamp(1.0, 3.0) as u32,
            |l| if l >= 3 { (l - 1).min(3) } else { l.max(1) },
        );
        let w = LANE_WIDTH.min((width - 0.5).max(2.5) / n as f32);
        let fwd = (0..n).map(|k| -width / 2.0 + 0.25 + w * (k as f32 + 0.5)).collect();
        (fwd, Vec::new())
    } else {
        let n = lanes_tag.map(|l| (l / 2).max(1)).unwrap_or(if width >= 10.0 { 2 } else { 1 }).min(3);
        let w = LANE_WIDTH.min(width / (2.0 * n as f32));
        let offs: Vec<f32> = (0..n).map(|k| w * (k as f32 + 0.5)).collect();
        (offs.clone(), offs)
    }
}

/// Dashed divider offsets (left-positive, from the centre line) for markings.
pub fn divider_offsets(width: f64, oneway: bool, lanes_tag: Option<u32>) -> Vec<f64> {
    let (fwd, bwd) = lane_layout(width, oneway, lanes_tag);
    let mut out: Vec<f64> = fwd.windows(2).map(|w| f64::from((w[0] + w[1]) / 2.0)).collect();
    if !oneway {
        out.push(0.0);
        out.extend(bwd.windows(2).map(|w| -f64::from((w[0] + w[1]) / 2.0)));
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Junction(usize),
    Dead,
    Boundary,
}

struct Edge {
    class: RoadClass,
    roundabout: bool,
    width: f64,
    oneway: bool,
    lanes_tag: Option<u32>,
    pts: Vec<Pt>,
    a: End,
    b: End,
}

struct LaneInfo {
    edge: usize,
    forward: bool,
    k: usize,
    n: usize,
    pts: Vec<Pt>,
    from: End,
    to: End,
}

fn class_speed(class: RoadClass, roundabout: bool) -> f32 {
    if roundabout {
        return 8.3;
    }
    match class {
        RoadClass::Primary => 13.9,
        RoadClass::Secondary => 12.5,
        RoadClass::Tertiary => 11.1,
        _ => 7.0,
    }
}

fn rank(class: RoadClass, roundabout: bool) -> i32 {
    if roundabout {
        return -1;
    }
    match class {
        RoadClass::Primary => 0,
        RoadClass::Secondary => 1,
        RoadClass::Tertiary => 2,
        _ => 3,
    }
}

fn find(parent: &mut [usize], x: usize) -> usize {
    let mut r = x;
    while parent[r] != r {
        r = parent[r];
    }
    let mut c = x;
    while parent[c] != r {
        let n = parent[c];
        parent[c] = r;
        c = n;
    }
    r
}

/// Contiguous runs of `pts` inside the square `|x|, |z| ≤ h`, each flagged
/// with whether it starts / ends at the original polyline's ends.
fn clip(pts: &[Pt], h: f32) -> Vec<(Vec<Pt>, bool, bool)> {
    let inside = |p: Pt| p[0].abs() <= h && p[1].abs() <= h;
    let mut runs = Vec::new();
    let mut cur: Vec<Pt> = Vec::new();
    let mut cur_from_start = false;
    for i in 0..pts.len() {
        let p = pts[i];
        if i == 0 {
            if inside(p) {
                cur.push(p);
                cur_from_start = true;
            }
            continue;
        }
        let a = pts[i - 1];
        // Liang–Barsky against the square.
        let (dx, dz) = (p[0] - a[0], p[1] - a[1]);
        let (mut t0, mut t1) = (0.0f32, 1.0f32);
        let mut ok = true;
        for (pp, q) in [(-dx, a[0] + h), (dx, h - a[0]), (-dz, a[1] + h), (dz, h - a[1])] {
            if pp.abs() < 1e-9 {
                if q < 0.0 {
                    ok = false;
                }
            } else {
                let r = q / pp;
                if pp < 0.0 {
                    t0 = t0.max(r);
                } else {
                    t1 = t1.min(r);
                }
            }
        }
        if !ok || t0 > t1 {
            continue;
        }
        let at = |t: f32| [a[0] + dx * t, a[1] + dz * t];
        if t0 > 0.0 {
            // Entering: a new run starts at the boundary.
            if cur.len() >= 2 {
                runs.push((std::mem::take(&mut cur), cur_from_start, false));
            }
            cur = vec![at(t0)];
            cur_from_start = false;
        } else if cur.is_empty() {
            cur.push(a);
        }
        cur.push(at(t1));
        if t1 < 1.0 {
            runs.push((std::mem::take(&mut cur), cur_from_start, false));
            cur_from_start = false;
        }
    }
    if cur.len() >= 2 {
        runs.push((cur, cur_from_start, true));
    }
    runs.into_iter()
        .map(|(mut r, s, e)| {
            r.dedup_by(|x, y| dist(*x, *y) < 1e-3);
            (r, s, e)
        })
        .filter(|(r, _, _)| r.len() >= 2 && length(r) > 1.0)
        .collect()
}

/// Distance along `pts` at which it leaves the circle (`c`, `r`), walking
/// from the start (0 when it starts outside).
fn exit_distance(pts: &[Pt], c: Pt, r: f32) -> f32 {
    let mut acc = 0.0;
    for w in pts.windows(2) {
        let l = dist(w[0], w[1]);
        if dist(w[1], c) >= r {
            if dist(w[0], c) >= r {
                return acc;
            }
            // Bisect within the segment.
            let (mut lo, mut hi) = (0.0f32, 1.0f32);
            for _ in 0..24 {
                let mid = (lo + hi) / 2.0;
                let p = [w[0][0] + (w[1][0] - w[0][0]) * mid, w[0][1] + (w[1][1] - w[0][1]) * mid];
                if dist(p, c) < r {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            return acc + l * hi;
        }
        acc += l;
    }
    acc
}

fn heading_axis(d: Pt) -> f32 {
    // Undirected heading in [0, π).
    let a = d[1].atan2(d[0]);
    a.rem_euclid(std::f32::consts::PI)
}

fn axis_diff(a: f32, b: f32) -> f32 {
    let d = (a - b).abs() % std::f32::consts::PI;
    d.min(std::f32::consts::PI - d)
}

pub struct LaneBuild {
    pub network: TrafficNetwork,
    /// Junction count by control type, for the importer summary.
    pub signals: usize,
    pub roundabouts: usize,
    pub give_way: usize,
    /// Road edges left without traffic because their lanes hit a building.
    pub blocked_edges: usize,
}

/// Building and pillar footprints lanes must keep out of (with a margin).
pub(crate) struct Solids {
    polys: Vec<(Vec<[f64; 2]>, [f64; 4])>,
    margin: f64,
}

impl Solids {
    pub(crate) fn new(polys: Vec<Vec<[f64; 2]>>, margin: f64) -> Self {
        let polys = polys
            .into_iter()
            .filter(|p| p.len() >= 3)
            .map(|p| {
                let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
                for q in &p {
                    for k in 0..2 {
                        lo[k] = lo[k].min(q[k]);
                        hi[k] = hi[k].max(q[k]);
                    }
                }
                (p, [lo[0] - margin, lo[1] - margin, hi[0] + margin, hi[1] + margin])
            })
            .collect();
        Self { polys, margin }
    }

    fn point_hits(&self, p: [f64; 2]) -> bool {
        self.polys.iter().any(|(poly, b)| {
            p[0] >= b[0]
                && p[0] <= b[2]
                && p[1] >= b[1]
                && p[1] <= b[3]
                && (game_world::geometry::point_in_polygon(p, poly)
                    || game_world::geometry::distance_to_boundary(p, poly) < self.margin)
        })
    }

    /// Does a lane (sampled every metre) touch a solid?
    pub(crate) fn hits(&self, pts: &[Pt]) -> bool {
        for w in pts.windows(2) {
            let n = (dist(w[0], w[1])).ceil().max(1.0) as usize;
            for k in 0..=n {
                let t = k as f32 / n as f32;
                let p = [w[0][0] + (w[1][0] - w[0][0]) * t, w[0][1] + (w[1][1] - w[0][1]) * t];
                if self.point_hits([f64::from(p[0]), f64::from(p[1])]) {
                    return true;
                }
            }
        }
        false
    }
}

pub(crate) fn build(osm: &OsmData, frame: &LocalFrame, roads: &[Road], half_extent: f64, solids: &Solids) -> LaneBuild {
    let ways: HashMap<i64, &crate::osm::Way> = osm.ways.iter().map(|w| (w.id, w)).collect();
    let drivable: Vec<&Road> = roads
        .iter()
        .filter(|r| {
            !r.elevated
                && matches!(r.class, RoadClass::Primary | RoadClass::Secondary | RoadClass::Tertiary | RoadClass::Minor)
                && ways.get(&r.id).and_then(|w| w.tag("highway")) != Some("living_street")
        })
        .collect();

    // Node positions and usage.
    let pos = |id: i64| {
        osm.nodes.get(&id).map(|n| {
            let p = frame.project(n.lat, n.lon);
            [p[0] as f32, p[1] as f32]
        })
    };
    let mut uses: BTreeMap<i64, usize> = BTreeMap::new();
    for r in &drivable {
        let mut ids: Vec<i64> = r.nodes.clone();
        ids.sort_unstable();
        ids.dedup();
        for id in ids {
            *uses.entry(id).or_default() += 1;
        }
    }
    // Signals in the middle of a way (stop lines on the approaches) split it.
    let signal_ids: BTreeSet<i64> = osm
        .nodes
        .iter()
        .filter(|(_, n)| n.tags.get("highway").map(String::as_str) == Some("traffic_signals"))
        .map(|(id, _)| *id)
        .collect();
    for id in &signal_ids {
        if let Some(c) = uses.get_mut(id) {
            *c += 2;
        }
    }
    let roundabout_nodes: BTreeSet<i64> =
        drivable.iter().filter(|r| r.roundabout).flat_map(|r| r.nodes.iter().copied()).collect();
    let is_junction = |id: i64| uses.get(&id).copied().unwrap_or(0) >= 2;

    // Raw edges between junction nodes / way ends.
    struct RawEdge {
        road: usize,
        nodes: Vec<i64>,
    }
    let mut raw: Vec<RawEdge> = Vec::new();
    for (ri, r) in drivable.iter().enumerate() {
        let ids: Vec<i64> = r.nodes.iter().copied().filter(|id| osm.nodes.contains_key(id)).collect();
        if ids.len() < 2 {
            continue;
        }
        let mut cur = vec![ids[0]];
        for &id in &ids[1..] {
            cur.push(id);
            if is_junction(id) {
                raw.push(RawEdge { road: ri, nodes: std::mem::replace(&mut cur, vec![id]) });
            }
        }
        if cur.len() >= 2 {
            raw.push(RawEdge { road: ri, nodes: cur });
        }
    }

    // Junction clusters: union junction nodes joined by a short raw edge.
    let jnodes: Vec<i64> = uses.iter().filter(|(_, c)| **c >= 2).map(|(id, _)| *id).collect();
    let jindex: HashMap<i64, usize> = jnodes.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let mut parent: Vec<usize> = (0..jnodes.len()).collect();
    for e in &raw {
        let (a, b) = (e.nodes[0], *e.nodes.last().unwrap());
        if a == b || roundabout_nodes.contains(&a) || roundabout_nodes.contains(&b) {
            continue;
        }
        if let (Some(&ia), Some(&ib)) = (jindex.get(&a), jindex.get(&b)) {
            let pts: Vec<Pt> = e.nodes.iter().filter_map(|&n| pos(n)).collect();
            if length(&pts) <= MERGE_DIST {
                let (ra, rb) = (find(&mut parent, ia), find(&mut parent, ib));
                parent[ra] = rb;
            }
        }
    }
    let mut cluster_of_root: BTreeMap<usize, usize> = BTreeMap::new();
    let mut cluster_nodes: Vec<Vec<i64>> = Vec::new();
    let mut cluster_of: HashMap<i64, usize> = HashMap::new();
    for (i, id) in jnodes.iter().enumerate() {
        let root = find(&mut parent, i);
        let c = *cluster_of_root.entry(root).or_insert_with(|| {
            cluster_nodes.push(Vec::new());
            cluster_nodes.len() - 1
        });
        cluster_nodes[c].push(*id);
        cluster_of.insert(*id, c);
    }
    let centers: Vec<Pt> = cluster_nodes
        .iter()
        .map(|ns| {
            let ps: Vec<Pt> = ns.iter().filter_map(|&n| pos(n)).collect();
            let n = ps.len().max(1) as f32;
            [ps.iter().map(|p| p[0]).sum::<f32>() / n, ps.iter().map(|p| p[1]).sum::<f32>() / n]
        })
        .collect();

    // Edges, clipped to the map.
    // Lanes sit up to ~6 m to the side of the centre line: clip inside that.
    let h = half_extent as f32 - 8.0;
    let mut edges: Vec<Edge> = Vec::new();
    for e in &raw {
        let r = drivable[e.road];
        let (na, nb) = (e.nodes[0], *e.nodes.last().unwrap());
        let (ca, cb) = (cluster_of.get(&na).copied(), cluster_of.get(&nb).copied());
        if ca.is_some() && ca == cb {
            continue; // inside one junction
        }
        let pts: Vec<Pt> = e.nodes.iter().filter_map(|&n| pos(n)).collect();
        let lanes_tag = ways.get(&r.id).and_then(|w| w.tag("lanes")).and_then(|l| l.parse().ok());
        for (run, from_start, to_end) in clip(&pts, h) {
            let end_of = |at_node: bool, c: Option<usize>| match (at_node, c) {
                (false, _) => End::Boundary,
                (true, Some(c)) => End::Junction(c),
                (true, None) => End::Dead,
            };
            edges.push(Edge {
                class: r.class,
                roundabout: r.roundabout,
                width: r.width,
                oneway: r.oneway,
                lanes_tag,
                pts: run,
                a: end_of(from_start, ca),
                b: end_of(to_end, cb),
            });
        }
    }

    // Junction radius: spread of its nodes plus the widest incident road.
    let mut incident: Vec<Vec<(usize, bool)>> = vec![Vec::new(); centers.len()];
    for (i, e) in edges.iter().enumerate() {
        if let End::Junction(c) = e.a {
            incident[c].push((i, true));
        }
        if let End::Junction(c) = e.b {
            incident[c].push((i, false));
        }
    }
    let radius: Vec<f32> = (0..centers.len())
        .map(|c| {
            let spread =
                cluster_nodes[c].iter().filter_map(|&n| pos(n)).map(|p| dist(p, centers[c])).fold(0.0, f32::max);
            let widest = incident[c].iter().map(|&(e, _)| edges[e].width as f32 / 2.0).fold(0.0, f32::max);
            (spread + widest + 1.0).clamp(4.0, 22.0)
        })
        .collect();
    // Lay out an edge's lanes, trimmed back from its junctions.
    let lay = |ei: usize, e: &Edge| -> Vec<LaneInfo> {
        let mut out = Vec::new();
        let total = length(&e.pts);
        let cut = |end: End, pts: &[Pt]| match end {
            End::Junction(c) => exit_distance(pts, centers[c], radius[c]),
            _ => 0.0,
        };
        let mut rev = e.pts.clone();
        rev.reverse();
        let (mut ca, mut cb) = (cut(e.a, &e.pts), cut(e.b, &rev));
        if ca + cb > total - 3.0 {
            let k = ((total - 3.0) / (ca + cb)).max(0.0);
            ca *= k;
            cb *= k;
        }
        let (fwd, bwd) = lane_layout(e.width, e.oneway, e.lanes_tag);
        let n = fwd.len();
        for (k, off) in fwd.iter().enumerate() {
            if let Some(pts) = trim(&offset_polyline(&e.pts, *off), ca, cb) {
                out.push(LaneInfo { edge: ei, forward: true, k, n, pts, from: e.a, to: e.b });
            }
        }
        let n = bwd.len();
        for (k, off) in bwd.iter().enumerate() {
            if let Some(pts) = trim(&offset_polyline(&rev, *off), cb, ca) {
                out.push(LaneInfo { edge: ei, forward: false, k, n, pts, from: e.b, to: e.a });
            }
        }
        out
    };

    // Roads whose lanes would run through a building (OSM widths or
    // footprints are off) carry no traffic.
    let mut dropped = 0;
    let keep: Vec<bool> = edges
        .iter()
        .enumerate()
        .map(|(ei, e)| {
            let ok = lay(ei, e).iter().all(|l| !solids.hits(&l.pts));
            dropped += usize::from(!ok);
            ok
        })
        .collect();

    // Dead ends: a junction left with a single road.
    let mut incident_kept = vec![0usize; centers.len()];
    for (e, _) in edges.iter().zip(&keep).filter(|(_, k)| **k) {
        for end in [e.a, e.b] {
            if let End::Junction(c) = end {
                incident_kept[c] += 1;
            }
        }
    }
    for e in edges.iter_mut() {
        for end in [&mut e.a, &mut e.b] {
            if let End::Junction(c) = *end {
                if incident_kept[c] < 2 {
                    *end = End::Dead;
                }
            }
        }
    }
    for (c, inc) in incident.iter_mut().enumerate() {
        inc.retain(|&(e, _)| keep[e] && (edges[e].a == End::Junction(c) || edges[e].b == End::Junction(c)));
    }

    // Lanes.
    let mut lanes: Vec<LaneInfo> = Vec::new();
    for (ei, e) in edges.iter().enumerate() {
        if keep[ei] {
            lanes.extend(lay(ei, e));
        }
    }

    let mut out: Vec<TrafficLane> = lanes
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let e = &edges[l.edge];
            TrafficLane {
                id: i as u32,
                points: l.pts.iter().map(|p| round_pt(*p)).collect(),
                speed_limit: class_speed(e.class, e.roundabout),
                major: e.class <= RoadClass::Tertiary,
                next: Vec::new(),
                junction: None,
                turn: None,
                phase: None,
                conflicts: Vec::new(),
                yields_to: Vec::new(),
                sink: l.to == End::Boundary,
                source: l.from == End::Boundary,
            }
        })
        .collect();

    // Junction control.
    let signal_nodes: Vec<Pt> = osm
        .nodes
        .values()
        .filter(|n| n.tags.get("highway").map(String::as_str) == Some("traffic_signals"))
        .map(|n| {
            let p = frame.project(n.lat, n.lon);
            [p[0] as f32, p[1] as f32]
        })
        .collect();
    let mut junctions: Vec<TrafficJunction> = Vec::new();
    let mut lane_phase: HashMap<usize, u8> = HashMap::new();
    let (mut n_signal, mut n_round, mut n_give) = (0, 0, 0);
    for c in 0..centers.len() {
        let inc: Vec<usize> = (0..lanes.len()).filter(|&i| lanes[i].to == End::Junction(c)).collect();
        let outg: Vec<usize> = (0..lanes.len()).filter(|&i| lanes[i].from == End::Junction(c)).collect();
        if inc.is_empty() || outg.is_empty() {
            continue;
        }
        // Axes of the incident edges (undirected headings away from the junction).
        let mut axes: Vec<(f32, bool, bool)> = Vec::new(); // (angle, major, primary)
        let mut edge_axis: HashMap<usize, usize> = HashMap::new();
        for &(ei, at_start) in &incident[c] {
            let e = &edges[ei];
            let d = if at_start {
                start_dir(&e.pts)
            } else {
                let d = end_dir(&e.pts);
                [-d[0], -d[1]]
            };
            let ang = heading_axis(d);
            let k = match axes.iter().position(|a| axis_diff(a.0, ang) < 0.5) {
                Some(k) => k,
                None => {
                    axes.push((ang, false, false));
                    axes.len() - 1
                }
            };
            axes[k].1 |= e.class <= RoadClass::Tertiary;
            axes[k].2 |= e.class == RoadClass::Primary;
            edge_axis.insert(ei, k);
        }
        let roundabout = cluster_nodes[c].iter().any(|n| roundabout_nodes.contains(n));
        let osm_signal = signal_nodes.iter().any(|s| dist(*s, centers[c]) <= radius[c] + 8.0);
        let major_axes = axes.iter().filter(|a| a.1).count();
        let crossing = incident[c].len() >= 3 && major_axes >= 2 && axes.iter().any(|a| a.2);
        let control = if roundabout {
            n_round += 1;
            JunctionControl::Roundabout
        } else if osm_signal || crossing {
            n_signal += 1;
            JunctionControl::Signal
        } else {
            n_give += 1;
            JunctionControl::GiveWay
        };
        let jid = junctions.len() as u32;
        let phases = axes.len().clamp(2, 4) as u8;
        let signal = (control == JunctionControl::Signal).then(|| {
            let green = if axes.iter().any(|a| a.2) { 18_000 } else { 14_000 };
            let mut plan = SignalPlan { phases, green_ms: green, amber_ms: 3000, all_red_ms: 2000, offset_ms: 0 };
            plan.offset_ms = ((jid as u64 * 7919) % plan.cycle_ms()) as u32;
            plan
        });

        // Connectors.
        let mut conns: Vec<usize> = Vec::new();
        for &i in &inc {
            let li = &lanes[i];
            let da = end_dir(&li.pts);
            let mut made = 0;
            let mut fallback: Vec<usize> = Vec::new();
            for &o in &outg {
                let lo = &lanes[o];
                if lo.edge == li.edge {
                    continue;
                }
                let db = start_dir(&lo.pts);
                let turn = turn_of(da, db);
                if turn == Turn::UTurn {
                    continue;
                }
                let allowed = match turn {
                    Turn::Straight => lo.k == li.k.min(lo.n - 1),
                    Turn::Left => li.k == li.n - 1 && lo.k == lo.n - 1,
                    Turn::Right => li.k == 0 && lo.k == 0,
                    Turn::UTurn => false,
                };
                if lo.k == li.k.min(lo.n - 1) {
                    fallback.push(o);
                }
                if allowed {
                    if let Some(k) = make_connector(&mut out, i, o, &lanes, jid, turn, &edges, solids) {
                        conns.push(k);
                        made += 1;
                    }
                }
            }
            if made == 0 {
                for o in fallback {
                    let turn = turn_of(da, start_dir(&lanes[o].pts));
                    if let Some(k) = make_connector(&mut out, i, o, &lanes, jid, turn, &edges, solids) {
                        conns.push(k);
                    }
                }
            }
        }
        // Phases, conflicts, priority.
        let source_lane: HashMap<usize, usize> = conns
            .iter()
            .map(|&k| (k, (0..lanes.len()).find(|&i| out[i].next.contains(&(k as u32))).unwrap()))
            .collect();
        for &k in &conns {
            let src = source_lane[&k];
            if control == JunctionControl::Signal {
                let p = edge_axis.get(&lanes[src].edge).copied().unwrap_or(0).min(usize::from(phases) - 1) as u8;
                out[k].phase = Some(p);
                lane_phase.insert(src, p);
            }
        }
        for &a in &conns {
            for &b in &conns {
                if a == b {
                    continue;
                }
                if !connectors_conflict(&out[a].points, &out[b].points, CONFLICT_CLEARANCE) {
                    continue;
                }
                out[a].conflicts.push(b as u32);
                let (sa, sb) = (source_lane[&a], source_lane[&b]);
                let (ea, eb) = (&edges[lanes[sa].edge], &edges[lanes[sb].edge]);
                let (ta, tb) = (out[a].turn.unwrap_or(Turn::Straight), out[b].turn.unwrap_or(Turn::Straight));
                let turning_across = ta == Turn::Right && tb != Turn::Right;
                let yields = match control {
                    JunctionControl::Signal => out[a].phase == out[b].phase && turning_across,
                    JunctionControl::Roundabout => !ea.roundabout && eb.roundabout,
                    JunctionControl::GiveWay => {
                        let (ra, rb) = (rank(ea.class, ea.roundabout), rank(eb.class, eb.roundabout));
                        ra > rb || (ra == rb && turning_across)
                    }
                };
                if yields {
                    out[a].yields_to.push(b as u32);
                }
            }
        }

        // Signal heads: one per approach, on the kerb side.
        let mut heads = Vec::new();
        if control == JunctionControl::Signal {
            let mut seen = BTreeSet::new();
            for &i in &inc {
                let l = &lanes[i];
                if l.k != l.n - 1 || !seen.insert((l.edge, l.forward)) {
                    continue;
                }
                let a = *l.pts.last().unwrap();
                let d = end_dir(&l.pts);
                let left = [d[1], -d[0]];
                let off = LANE_WIDTH / 2.0 + 1.0;
                heads.push(SignalHead {
                    position: round_pt([a[0] + left[0] * off, a[1] + left[1] * off]),
                    yaw: round3(d[0].atan2(d[1])),
                    phase: lane_phase.get(&i).copied().unwrap_or(0),
                });
            }
        }
        junctions.push(TrafficJunction { id: jid, center: round_pt(centers[c]), control, signal, heads });
    }

    // Plain lane-to-lane continuations do not exist (every edge end is a
    // junction, dead end or boundary). Dead ends of two-way roads U-turn.
    for i in 0..lanes.len() {
        let li = &lanes[i];
        if li.to != End::Dead {
            continue;
        }
        let back =
            (0..lanes.len()).find(|&j| lanes[j].edge == li.edge && lanes[j].forward != li.forward && lanes[j].k == 0);
        let uturn = back.and_then(|j| {
            let a = *li.pts.last().unwrap();
            let b = lanes[j].pts[0];
            let d = end_dir(&li.pts);
            // Widest loop that stays clear of buildings.
            [4.0f32, 2.5, 1.5].iter().find_map(|bulge| {
                let mid = [(a[0] + b[0]) / 2.0 + d[0] * bulge, (a[1] + b[1]) / 2.0 + d[1] * bulge];
                let pts = bezier(a, mid, b, 12);
                (!solids.hits(&pts)).then_some((j, pts))
            })
        });
        match uturn {
            Some((j, pts)) => {
                let id = out.len() as u32;
                out.push(TrafficLane {
                    id,
                    points: pts.iter().map(|p| round_pt(*p)).collect(),
                    speed_limit: 3.0,
                    major: false,
                    next: vec![j as u32],
                    junction: None,
                    turn: Some(Turn::UTurn),
                    phase: None,
                    conflicts: Vec::new(),
                    yields_to: Vec::new(),
                    sink: false,
                    source: false,
                });
                out[i].next.push(id);
            }
            None => out[i].sink = true,
        }
    }

    // Lanes that lead nowhere (e.g. a one-way street whose only exit was
    // filtered) become sinks so cars leave rather than stall.
    for l in out.iter_mut() {
        if l.next.is_empty() && !l.sink {
            l.sink = true;
        }
    }

    // Lanes from which no sink can be reached (a pocket whose exits were
    // removed) are dropped, so every car can always leave the map.
    let out = prune_traps(out);

    LaneBuild {
        network: TrafficNetwork { format_version: TRAFFIC_FORMAT_VERSION, lanes: out, junctions },
        blocked_edges: dropped,
        signals: n_signal,
        roundabouts: n_round,
        give_way: n_give,
    }
}

#[allow(clippy::too_many_arguments)]
fn make_connector(
    out: &mut Vec<TrafficLane>,
    from: usize,
    to: usize,
    lanes: &[LaneInfo],
    junction: u32,
    turn: Turn,
    edges: &[Edge],
    solids: &Solids,
) -> Option<usize> {
    let (li, lo) = (&lanes[from], &lanes[to]);
    let a = *li.pts.last().unwrap();
    let b = lo.pts[0];
    let (da, db) = (end_dir(&li.pts), start_dir(&lo.pts));
    let chord = dist(a, b).max(0.5);
    let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    let c = line_intersection(a, da, b, db)
        .filter(|c| {
            let ahead = (c[0] - a[0]) * da[0] + (c[1] - a[1]) * da[1] > 0.0;
            let before = (b[0] - c[0]) * db[0] + (b[1] - c[1]) * db[1] > 0.0;
            ahead && before && dist(a, *c) < 2.0 * chord && dist(b, *c) < 2.0 * chord
        })
        .unwrap_or(mid);
    let pts = bezier(a, c, b, 10);
    if solids.hits(&pts) {
        return None;
    }
    let cap = class_speed(edges[li.edge].class, edges[li.edge].roundabout)
        .min(class_speed(edges[lo.edge].class, edges[lo.edge].roundabout));
    let id = out.len();
    out.push(TrafficLane {
        id: id as u32,
        points: pts.iter().map(|p| round_pt(*p)).collect(),
        speed_limit: (curve_speed(&pts, 2.5, cap) * 100.0).round() / 100.0,
        major: edges[li.edge].class <= RoadClass::Tertiary && edges[lo.edge].class <= RoadClass::Tertiary,
        next: vec![to as u32],
        junction: Some(junction),
        turn: Some(turn),
        phase: None,
        conflicts: Vec::new(),
        yields_to: Vec::new(),
        sink: false,
        source: false,
    });
    out[from].next.push(id as u32);
    Some(id)
}

fn prune_traps(lanes: Vec<TrafficLane>) -> Vec<TrafficLane> {
    let n = lanes.len();
    let mut prev: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, l) in lanes.iter().enumerate() {
        for &m in &l.next {
            prev[m as usize].push(i);
        }
    }
    let mut ok = vec![false; n];
    let mut stack: Vec<usize> = (0..n).filter(|&i| lanes[i].sink).collect();
    for &i in &stack {
        ok[i] = true;
    }
    while let Some(i) = stack.pop() {
        for &p in &prev[i] {
            if !ok[p] {
                ok[p] = true;
                stack.push(p);
            }
        }
    }
    let remap: Vec<Option<u32>> = {
        let mut next_id = 0u32;
        ok.iter()
            .map(|&k| {
                k.then(|| {
                    next_id += 1;
                    next_id - 1
                })
            })
            .collect()
    };
    let map_ids = |v: &[u32]| v.iter().filter_map(|&x| remap[x as usize]).collect::<Vec<u32>>();
    lanes
        .iter()
        .enumerate()
        .filter(|(i, _)| ok[*i])
        .map(|(i, l)| TrafficLane {
            id: remap[i].unwrap(),
            next: map_ids(&l.next),
            conflicts: map_ids(&l.conflicts),
            yields_to: map_ids(&l.yields_to),
            ..l.clone()
        })
        .collect()
}

fn round3(v: f32) -> f32 {
    (v * 1000.0).round() / 1000.0
}

fn round_pt(p: Pt) -> Pt {
    [(p[0] * 100.0).round() / 100.0, (p[1] * 100.0).round() / 100.0]
}
