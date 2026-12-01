//! Validation of the committed Mirpur-10 pedestrian walk graph.

use std::collections::{BTreeSet, VecDeque};
use std::path::PathBuf;

use game_protocol::{PoiKind, WalkGraph, WalkKind};
use game_world::geometry::point_in_polygon;
use game_world::{load_map, LoadedMap};

fn map() -> LoadedMap {
    load_map(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/maps/mirpur10/build")).unwrap()
}

fn graph(m: &LoadedMap) -> &WalkGraph {
    m.walk.as_ref().expect("map has a walk graph")
}

#[test]
fn graph_is_connected_and_inside_the_map() {
    let m = map();
    let g = graph(&m);
    assert!(g.nodes.len() > 1000, "{} nodes", g.nodes.len());
    let n = g.nodes.len();
    let mut adj = vec![Vec::new(); n];
    for e in &g.edges {
        assert!((e.a as usize) < n && (e.b as usize) < n && e.a != e.b);
        adj[e.a as usize].push(e.b as usize);
        adj[e.b as usize].push(e.a as usize);
    }
    let mut seen = vec![false; n];
    let mut q = VecDeque::from([0usize]);
    seen[0] = true;
    while let Some(i) = q.pop_front() {
        for &j in &adj[i] {
            if !seen[j] {
                seen[j] = true;
                q.push_back(j);
            }
        }
    }
    assert!(seen.iter().all(|s| *s), "walk graph is one component");
    let h = m.manifest.half_extent;
    assert!(g.nodes.iter().all(|p| p[0].abs() <= h && p[1].abs() <= h));
}

#[test]
fn walking_never_goes_through_solids() {
    let m = map();
    let g = graph(&m);
    let solids: Vec<Vec<[f64; 2]>> = m
        .prisms
        .iter()
        .filter(|p| p.top > 0.1 && p.base < 1.8)
        .map(|p| p.footprint.iter().map(|q| [f64::from(q[0]), f64::from(q[1])]).collect())
        .collect();
    let mut bad = Vec::new();
    for e in &g.edges {
        let (a, b) = (g.nodes[e.a as usize], g.nodes[e.b as usize]);
        let n = ((a[0] - b[0]).hypot(a[1] - b[1]) / 0.5).ceil().max(1.0) as usize;
        for k in 0..=n {
            let t = k as f32 / n as f32;
            let p = [f64::from(a[0] + (b[0] - a[0]) * t), f64::from(a[1] + (b[1] - a[1]) * t)];
            if solids.iter().any(|s| point_in_polygon(p, s)) {
                bad.push((e.a, e.b, e.kind));
                break;
            }
        }
    }
    assert!(bad.is_empty(), "{} edges pass through solids: {:?}", bad.len(), &bad[..bad.len().min(10)]);
}

#[test]
fn places_and_crossings_exist() {
    let m = map();
    let g = graph(&m);
    let kinds: BTreeSet<PoiKind> = g.pois.iter().map(|p| p.kind).collect();
    for k in [PoiKind::Home, PoiKind::Work, PoiKind::Shop, PoiKind::School, PoiKind::Worship, PoiKind::Transit] {
        assert!(kinds.contains(&k), "no {k:?}");
    }
    assert!(g.pois.iter().filter(|p| p.kind == PoiKind::Home).count() >= 50);
    for p in &g.pois {
        assert!((p.node as usize) < g.nodes.len());
        let n = g.nodes[p.node as usize];
        assert!((n[0] - p.door[0]).hypot(n[1] - p.door[1]) < 46.0);
    }
    let count = |k: WalkKind| g.edges.iter().filter(|e| e.kind == k).count();
    assert!(count(WalkKind::Marked) >= 1 && count(WalkKind::Signal) >= 1 && count(WalkKind::Informal) >= 10);
    let traffic = m.traffic.as_ref().unwrap();
    for e in g.edges.iter().filter(|e| e.kind == WalkKind::Signal) {
        let j = traffic.junctions.iter().find(|j| Some(j.id) == e.junction).expect("signal crossing junction");
        let plan = j.signal.expect("plan");
        let phase = e.phase.expect("phase");
        assert!(phase < plan.phases);
        // The pedestrian phase is one no vehicle connector uses.
        assert!(traffic.lanes.iter().filter(|l| l.junction == Some(j.id)).all(|l| l.phase != Some(phase)));
    }
}
