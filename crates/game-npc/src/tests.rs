//! Behaviour on a synthetic street: sidewalks at z = ±5.2 along x ∈ [−50, 50],
//! a zebra at x = 0, a signal crossing at x = −30, an informal one at x = 30.

use std::sync::Arc;

use game_protocol::{
    JunctionControl, NpcActivity, Poi, PoiKind, SignalPlan, TrafficJunction, TrafficNetwork, WalkEdge, WalkGraph,
    WalkKind,
};
use rand::rngs::StdRng;
use rand::SeedableRng;

use crate::net::dist;
use crate::{plan_day, Crowd, CrowdParams, Role, VehicleSeen, WalkNet};

const PLAN: SignalPlan = SignalPlan { phases: 2, green_ms: 10_000, amber_ms: 2000, all_red_ms: 1000, offset_ms: 0 };

fn street() -> WalkGraph {
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let xs: Vec<f32> = (0..=20).map(|k| -50.0 + 5.0 * k as f32).collect();
    for z in [-5.2f32, 5.2] {
        let base = nodes.len() as u32;
        for (k, x) in xs.iter().enumerate() {
            nodes.push([*x, z]);
            if k > 0 {
                edges.push(WalkEdge {
                    a: base + k as u32 - 1,
                    b: base + k as u32,
                    kind: WalkKind::Path,
                    junction: None,
                    phase: None,
                });
            }
        }
    }
    let n = xs.len() as u32;
    let at = |x: f32| xs.iter().position(|v| (*v - x).abs() < 0.1).unwrap() as u32;
    edges.push(WalkEdge { a: at(0.0), b: n + at(0.0), kind: WalkKind::Marked, junction: None, phase: None });
    edges.push(WalkEdge { a: at(-30.0), b: n + at(-30.0), kind: WalkKind::Signal, junction: Some(7), phase: Some(1) });
    edges.push(WalkEdge { a: at(30.0), b: n + at(30.0), kind: WalkKind::Informal, junction: None, phase: None });
    let poi = |kind, node: u32, door: [f32; 2]| Poi { kind, node, door };
    let pois = vec![
        poi(PoiKind::Home, at(-45.0), [-45.0, -8.0]),
        poi(PoiKind::Home, at(-20.0), [-20.0, -8.0]),
        poi(PoiKind::Home, at(10.0), [10.0, -8.0]),
        poi(PoiKind::Work, n + at(45.0), [45.0, 8.0]),
        poi(PoiKind::Shop, n + at(25.0), [25.0, 8.0]),
        poi(PoiKind::School, n + at(-10.0), [-10.0, 8.0]),
        poi(PoiKind::Worship, n + at(-40.0), [-40.0, 8.0]),
        poi(PoiKind::Transit, at(50.0), [50.0, -5.2]),
    ];
    WalkGraph { format_version: 1, nodes, edges, pois }
}

fn traffic() -> TrafficNetwork {
    TrafficNetwork {
        format_version: 1,
        lanes: vec![],
        junctions: vec![TrafficJunction {
            id: 7,
            center: [-30.0, 0.0],
            control: JunctionControl::Signal,
            signal: Some(PLAN),
            heads: vec![],
        }],
    }
}

fn net() -> Arc<WalkNet> {
    Arc::new(WalkNet::new(&street()).unwrap())
}

/// Distance from `p` to the nearest walk edge.
fn off_graph(net: &WalkNet, p: [f32; 2]) -> f32 {
    let legs = net.edges.iter().map(|e| (net.nodes[e.a as usize], net.nodes[e.b as usize]));
    let doors = net.pois.iter().map(|q| (q.door, net.nodes[q.node as usize]));
    legs.chain(doors)
        .map(|(a, b)| {
            let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
            let l2 = (dx * dx + dz * dz).max(1e-6);
            let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dz) / l2).clamp(0.0, 1.0);
            dist(p, [a[0] + dx * t, a[1] + dz * t])
        })
        .fold(f32::INFINITY, f32::min)
}

#[test]
fn routing_prefers_proper_crossings_unless_jaywalking() {
    let n = net();
    let from = n.pois[2].node as usize; // home at x = 10, south side
    let to = n.pois[4].node as usize; // shop at x = 25, north side
    let kinds = |path: &[usize]| -> Vec<WalkKind> {
        path.windows(2).map(|w| n.edges[n.edge_between(w[0], w[1]).unwrap()].kind).filter(|k| k.is_crossing()).collect()
    };
    let careful = n.route(from, to, false).unwrap();
    assert_eq!(kinds(&careful), vec![WalkKind::Marked], "walks back to the zebra");
    let jay = n.route(from, to, true).unwrap();
    assert_eq!(kinds(&jay), vec![WalkKind::Informal], "jaywalker cuts across");
    assert!(WalkNet::new(&WalkGraph {
        edges: vec![WalkEdge { a: 0, b: 999, kind: WalkKind::Path, junction: None, phase: None }],
        ..street()
    })
    .is_err());
}

#[test]
fn schedules_are_ordered_and_start_from_home() {
    let n = net();
    let mut rng = StdRng::seed_from_u64(5);
    let of_kind =
        |k: PoiKind| -> Vec<usize> { n.pois.iter().enumerate().filter(|(_, p)| p.kind == k).map(|(i, _)| i).collect() };
    let lists: Vec<(PoiKind, Vec<usize>)> = [
        PoiKind::Home,
        PoiKind::Work,
        PoiKind::Shop,
        PoiKind::School,
        PoiKind::Worship,
        PoiKind::Hospital,
        PoiKind::Transit,
    ]
    .into_iter()
    .map(|k| (k, of_kind(k)))
    .collect();
    let of = |k: PoiKind| -> &[usize] { &lists.iter().find(|(kk, _)| *kk == k).unwrap().1 };
    let nearest = |k: PoiKind, _from: usize| of(k).first().copied();
    let places = crate::schedule::Places { of: &of, nearest: &nearest };
    for role in [Role::Commuter, Role::Student, Role::Shopkeeper, Role::Worshipper, Role::Wanderer] {
        for _ in 0..20 {
            let trips = plan_day(role, 0, &places, &mut rng);
            assert!(trips.windows(2).all(|w| w[0].depart <= w[1].depart), "{role:?} sorted");
            assert!(trips.windows(2).all(|w| w[0].to != w[1].to), "{role:?} no empty trips");
            assert_ne!(trips.first().map(|t| t.to), Some(0), "{role:?} first trip leaves home");
        }
    }
    // Commuters leave in the morning; worshippers go at prayer times.
    let c = plan_day(Role::Commuter, 0, &places, &mut rng);
    assert!((450.0..570.0).contains(&c[0].depart));
    let w = plan_day(Role::Worshipper, 0, &places, &mut rng);
    assert!(w.iter().any(|t| (1060.0..1080.0).contains(&t.depart)), "Maghrib: {w:?}");
}

#[test]
fn morning_rush_fills_the_street_and_people_arrive() {
    let params = CrowdParams { cap: 40, residents: 120, jaywalkers: 0.2 };
    let mut c = Crowd::new(net(), Some(&traffic()), params, 3, 6.5 * 60.0);
    let n = c.net.clone();
    assert_eq!(c.residents(), 120);
    let (dt, per_step) = (0.1f32, 0.05f64); // 30× real time
    let mut now = 6.5 * 60.0;
    let (mut peak, mut arrived, mut far) = (0usize, 0usize, 0usize);
    let mut t_ms = 0u64;
    while now < 10.0 * 60.0 {
        let out = c.step(dt, now, t_ms, &[], &[]);
        arrived += out.gone.len();
        peak = peak.max(c.walkers());
        for (_, p, _) in c.positions() {
            if off_graph(&n, p) > 1.6 {
                far += 1;
            }
        }
        assert!(c.walkers() <= 40, "cap respected");
        now += per_step;
        t_ms += 100;
    }
    assert!(peak >= 15, "busy morning: peak {peak}");
    assert!(arrived >= 40, "people reached work and school: {arrived}");
    assert_eq!(far, 0, "walkers stay on the walk graph (plus doors)");
}

/// One walker going from home (x = 10, south) to the shop (north).
fn one_walker(jay: f64) -> Crowd {
    let mut g = street();
    // Only the x = 10 home and the shop.
    g.pois = vec![g.pois[2], g.pois[4]];
    let net = Arc::new(WalkNet::new(&g).unwrap());
    Crowd::new(net, Some(&traffic()), CrowdParams { cap: 5, residents: 0, jaywalkers: jay }, 1, 0.0)
}

#[test]
fn waits_for_a_gap_before_crossing_and_evades_vehicles() {
    // Drive the walker by hand: spawn through a schedule-less path.
    let mut c = one_walker(0.0);
    let mut plan = crate::crowd::test_support::add_walker(&mut c, 0, 1);
    // Car approaching the zebra from the west at 10 m/s, 25 m away.
    let car = |x: f32| VehicleSeen {
        x,
        z: -1.6,
        vx: 10.0,
        vz: 0.0,
        yaw: -std::f32::consts::FRAC_PI_2,
        half_len: 2.1,
        half_width: 0.9,
    };
    let mut waited = false;
    let mut crossed_ahead_of_car = false;
    let mut car_x = -110.0f32;
    for _ in 0..600 {
        let out = c.step(0.1, 0.0, 0, &[], &[car(car_x)]);
        car_x += 1.0;
        if let Some(m) = out.moved.iter().find(|m| m.key == plan) {
            if m.activity == NpcActivity::Waiting && (m.x).abs() < 1.0 {
                waited = true;
            }
            // On the road surface (|z| < 4) while the car is within 2 s of the zebra.
            if m.z.abs() < 3.5 && (-20.0..2.0).contains(&car_x) && m.x.abs() < 2.0 {
                crossed_ahead_of_car = true;
            }
        }
        if out.gone.contains(&plan) {
            plan = 0;
            break;
        }
    }
    assert!(waited, "waited at the kerb for the car");
    assert!(!crossed_ahead_of_car, "never stepped out in front of it");
    assert_eq!(plan, 0, "eventually crossed and arrived");
}

#[test]
fn signal_crossing_waits_for_green() {
    let mut c = one_walker(0.0);
    let net = c.net.clone();
    // Route via the signal crossing: from the south node at x = −30 to the north one.
    let key = crate::crowd::test_support::add_walker_nodes(&mut c, &net, -30.0);
    // t = 0: phase 0 is green, the pedestrian phase (1) is red until 13 s.
    let mut crossed_at = None;
    for step in 0..400u64 {
        let t_ms = step * 100;
        let out = c.step(0.1, 0.0, t_ms, &[], &[]);
        if let Some(m) = out.moved.iter().find(|m| m.key == key) {
            if m.z > -3.5 && crossed_at.is_none() {
                crossed_at = Some(t_ms);
            }
        }
    }
    let t = crossed_at.expect("crossed");
    assert!(t >= 13_000, "stepped onto the road at {t} ms, before the pedestrian phase");
}

#[test]
fn rejected_moves_are_undone_and_lead_to_a_sidestep() {
    let mut c = one_walker(0.0);
    let key = crate::crowd::test_support::add_walker(&mut c, 0, 1);
    let before = c.positions()[0].1;
    c.step(0.1, 0.0, 0, &[], &[]);
    let back = c.reject(key, 0.1).unwrap();
    assert_eq!(back, before);
    // A player standing in the way makes the walker veer.
    let ahead = c.positions()[0].1;
    let out = c.step(0.1, 0.0, 0, &[[ahead[0] + 0.8, ahead[1]]], &[]);
    assert!(out.moved.iter().any(|m| m.key == key));
}
