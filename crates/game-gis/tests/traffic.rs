//! Validation of the committed Mirpur-10 traffic lane graph.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;

use game_protocol::{JunctionControl, TrafficNetwork};
use game_traffic::geometry::{dist, polyline_distance, Pt};
use game_traffic::Network;
use game_world::geometry::point_in_polygon;
use game_world::{load_map, LoadedMap};

fn map() -> LoadedMap {
    load_map(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/maps/mirpur10/build")).unwrap()
}

fn net(m: &LoadedMap) -> &TrafficNetwork {
    m.traffic.as_ref().expect("map has a traffic network")
}

/// Points every `step` metres along a polyline.
fn samples(pts: &[Pt], step: f32) -> Vec<Pt> {
    let mut out = vec![pts[0]];
    for w in pts.windows(2) {
        let n = (dist(w[0], w[1]) / step).ceil().max(1.0) as usize;
        for k in 1..=n {
            let t = k as f32 / n as f32;
            out.push([w[0][0] + (w[1][0] - w[0][0]) * t, w[0][1] + (w[1][1] - w[0][1]) * t]);
        }
    }
    out
}

#[test]
fn network_is_valid_and_connected() {
    let m = map();
    let t = net(&m);
    let n = Network::new(t).expect("valid network");
    assert!(t.lanes.len() > 200, "{} lanes", t.lanes.len());
    let sources = t.lanes.iter().filter(|l| l.source).count();
    let sinks = t.lanes.iter().filter(|l| l.sink).count();
    assert!(sources >= 4 && sinks >= 4, "sources {sources} sinks {sinks}");
    for l in &t.lanes {
        assert!(l.sink || !l.next.is_empty(), "lane {} leads nowhere", l.id);
    }
    // Every lane can reach a sink (no traps).
    let mut can_exit: HashSet<usize> = (0..n.lanes.len()).filter(|&i| n.lanes[i].sink).collect();
    let mut queue: VecDeque<usize> = can_exit.iter().copied().collect();
    while let Some(i) = queue.pop_front() {
        for &p in &n.lanes[i].prev {
            if can_exit.insert(p) {
                queue.push_back(p);
            }
        }
    }
    let trapped: Vec<u32> = (0..n.lanes.len()).filter(|i| !can_exit.contains(i)).map(|i| n.lanes[i].id).collect();
    assert!(trapped.is_empty(), "lanes that can never leave the map: {trapped:?}");
    let h = m.manifest.half_extent;
    for l in &t.lanes {
        for p in &l.points {
            assert!(p[0].abs() <= h && p[1].abs() <= h, "lane {} leaves the map at {p:?}", l.id);
        }
    }
}

#[test]
fn lanes_avoid_buildings_and_pillars() {
    let m = map();
    let t = net(&m);
    let solids: Vec<Vec<[f64; 2]>> = m
        .prisms
        .iter()
        .filter(|p| p.top > 0.35 && p.base < 2.0)
        .map(|p| p.footprint.iter().map(|q| [f64::from(q[0]), f64::from(q[1])]).collect())
        .collect();
    let mut hits = Vec::new();
    for l in &t.lanes {
        for p in samples(&l.points, 1.0) {
            let q = [f64::from(p[0]), f64::from(p[1])];
            if solids.iter().any(|s| point_in_polygon(q, s)) {
                hits.push((l.id, l.junction.is_some(), p));
                break;
            }
        }
    }
    assert!(hits.is_empty(), "{} lanes run through solids: {:?}", hits.len(), &hits[..hits.len().min(12)]);
}

#[test]
fn junction_rules_are_consistent() {
    let m = map();
    let t = net(&m);
    let by_id = |id: u32| &t.lanes[id as usize];
    let signals: Vec<_> = t.junctions.iter().filter(|j| j.control == JunctionControl::Signal).collect();
    assert!(signals.len() >= 4, "only {} signalised junctions", signals.len());
    for j in &signals {
        let plan = j.signal.expect("signal plan");
        assert!(plan.phases >= 2 && plan.green_ms >= 10_000);
        assert!(!j.heads.is_empty(), "junction {} has no signal heads", j.id);
        for l in t.lanes.iter().filter(|l| l.junction == Some(j.id)) {
            assert!(l.phase.is_some_and(|p| p < plan.phases), "connector {} lacks a phase", l.id);
        }
    }
    for l in &t.lanes {
        for &y in &l.yields_to {
            assert!(l.conflicts.contains(&y), "lane {} yields to non-conflict {y}", l.id);
            assert!(!by_id(y).yields_to.contains(&l.id), "lanes {} and {y} yield to each other", l.id);
        }
        for &c in &l.conflicts {
            assert_eq!(by_id(c).junction, l.junction);
            assert!(by_id(c).conflicts.contains(&l.id), "conflict {} → {c} is one-sided", l.id);
        }
    }
    // Roundabouts: entering traffic gives way.
    let round = t.junctions.iter().filter(|j| j.control == JunctionControl::Roundabout).count();
    assert!(round >= 3);
}

#[test]
fn parked_vehicles_leave_room_for_traffic() {
    let m = map();
    let t = net(&m);
    assert!(m.manifest.vehicles.len() >= 4, "{} parked", m.manifest.vehicles.len());
    for v in &m.manifest.vehicles {
        let p = [v.position.x, v.position.z];
        for l in &t.lanes {
            let d = polyline_distance(&l.points, &[p, p]);
            assert!(d >= 2.4, "parked {:?} is {d:.2} m from lane {}", v.model, l.id);
        }
    }
}
