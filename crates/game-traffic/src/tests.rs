//! Behaviour tests on small synthetic networks.

use std::sync::Arc;

use game_protocol::{
    JunctionControl, SignalLight, SignalPlan, TrafficJunction, TrafficLane, TrafficNetwork, Turn, VehicleModel,
    VehicleSpec,
};

use crate::geometry::{bezier, connectors_conflict, curve_speed, end_dir, line_intersection, start_dir, turn_of, Pt};
use crate::{CarSpec, Network, Obstacle, Traffic};

fn spec(model: VehicleModel, length: f32, width: f32) -> CarSpec {
    CarSpec::from_spec(&VehicleSpec {
        model,
        length,
        width,
        height: 1.5,
        wheelbase: length * 0.6,
        max_speed: 14.0,
        max_reverse: 3.0,
        acceleration: 4.0,
        brake: 8.0,
        drag: 1.0,
        handbrake: 9.0,
        steer_max: 0.6,
        steer_rate: 2.0,
    })
}

fn car() -> CarSpec {
    spec(VehicleModel::Car, 4.2, 1.75)
}

fn lane(id: u32, points: Vec<Pt>, speed: f32) -> TrafficLane {
    TrafficLane {
        id,
        points,
        speed_limit: speed,
        major: true,
        next: vec![],
        junction: None,
        turn: None,
        phase: None,
        conflicts: vec![],
        yields_to: vec![],
        sink: false,
        source: false,
    }
}

/// Four two-way arms of `arm` metres around a junction at the origin, lanes
/// 1.75 m left of each arm's centre line. `control` decides phases / priority
/// (east-west is the major road for give way).
fn crossroads(control: JunctionControl, arm: f32) -> TrafficNetwork {
    let inner = 9.0;
    // Arm directions (outwards): north, east, south, west.
    let dirs: [Pt; 4] = [[0.0, -1.0], [1.0, 0.0], [0.0, 1.0], [-1.0, 0.0]];
    let mut lanes = Vec::new();
    let mut incoming = Vec::new();
    let mut outgoing = Vec::new();
    let mut id = 0;
    for (k, d) in dirs.iter().enumerate() {
        let left_of = |t: Pt| [t[1], -t[0]];
        // Inbound travels towards the centre (−d); keep left of it.
        let inb = [-d[0], -d[1]];
        let li = left_of(inb);
        let a = [d[0] * arm + li[0] * 1.75, d[1] * arm + li[1] * 1.75];
        let b = [d[0] * inner + li[0] * 1.75, d[1] * inner + li[1] * 1.75];
        let mut l = lane(id, vec![a, b], 12.0);
        l.source = true;
        l.major = k % 2 == 1;
        lanes.push(l);
        incoming.push((id, k));
        id += 1;
        let lo = left_of(*d);
        let a = [d[0] * inner + lo[0] * 1.75, d[1] * inner + lo[1] * 1.75];
        let b = [d[0] * arm + lo[0] * 1.75, d[1] * arm + lo[1] * 1.75];
        let mut l = lane(id, vec![a, b], 12.0);
        l.sink = true;
        l.major = k % 2 == 1;
        lanes.push(l);
        outgoing.push((id, k));
        id += 1;
    }
    let plan = SignalPlan { phases: 2, green_ms: 8000, amber_ms: 2000, all_red_ms: 1500, offset_ms: 0 };
    let mut connectors = Vec::new();
    for &(i, ki) in &incoming {
        for &(o, ko) in &outgoing {
            if ki == ko {
                continue;
            }
            let a = *lanes[i as usize].points.last().unwrap();
            let b = lanes[o as usize].points[0];
            let da = end_dir(&lanes[i as usize].points);
            let db = start_dir(&lanes[o as usize].points);
            let c = line_intersection(a, da, b, db).unwrap_or([(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]);
            let pts = bezier(a, c, b, 10);
            let mut l = lane(id, pts.clone(), curve_speed(&pts, 2.5, 12.0));
            l.junction = Some(0);
            l.turn = Some(turn_of(da, db));
            if control == JunctionControl::Signal {
                l.phase = Some((ki % 2) as u8);
            }
            lanes[i as usize].next.push(id);
            l.next = vec![o];
            connectors.push((id, ki));
            lanes.push(l);
            id += 1;
        }
    }
    for &(c, kc) in &connectors {
        for &(e, ke) in &connectors {
            if c == e {
                continue;
            }
            let (pc, pe) = (&lanes[c as usize].points, &lanes[e as usize].points);
            if connectors_conflict(pc, pe, 2.4) {
                lanes[c as usize].conflicts.push(e);
                let (tc, te) = (lanes[c as usize].turn.unwrap(), lanes[e as usize].turn.unwrap());
                let yields = match control {
                    // Same phase: turning across (right) gives way to the opposite flow.
                    JunctionControl::Signal => kc % 2 == ke % 2 && tc == Turn::Right && te != Turn::Right,
                    _ => kc % 2 == 0 && ke % 2 == 1,
                };
                if yields {
                    lanes[c as usize].yields_to.push(e);
                }
            }
        }
    }
    TrafficNetwork {
        format_version: 1,
        lanes,
        junctions: vec![TrafficJunction {
            id: 0,
            center: [0.0, 0.0],
            control,
            signal: (control == JunctionControl::Signal).then_some(plan),
            heads: vec![],
        }],
    }
}

/// Capsule overlap between two cars (with `tol` metres of tolerance).
fn overlap(a: &crate::Car, b: &crate::Car, tol: f32) -> bool {
    let seg = |c: &crate::Car| {
        let h = (c.spec.half_len - c.spec.half_width).max(0.0);
        let (fx, fz) = (-c.pose.yaw.sin(), -c.pose.yaw.cos());
        ([c.pose.x - fx * h, c.pose.z - fz * h], [c.pose.x + fx * h, c.pose.z + fz * h])
    };
    let (a0, a1) = seg(a);
    let (b0, b1) = seg(b);
    let d = crate::geometry::polyline_distance(&[a0, a1], &[b0, b1]);
    d < a.spec.half_width + b.spec.half_width - tol
}

struct Run {
    t: Traffic,
    t_ms: u64,
    next_key: u64,
    exited: usize,
    overlaps: usize,
    red_runs: usize,
    max_wait: f32,
}

impl Run {
    fn new(net: TrafficNetwork) -> Self {
        Self {
            t: Traffic::new(Arc::new(Network::new(&net).unwrap()), 7),
            t_ms: 0,
            next_key: 1,
            exited: 0,
            overlaps: 0,
            red_runs: 0,
            max_wait: 0.0,
        }
    }

    fn feed(&mut self) {
        self.feed_where(|_| true);
    }

    fn feed_where(&mut self, pick: impl Fn(&crate::Lane) -> bool) {
        let sources: Vec<usize> =
            self.t.net.lanes.iter().enumerate().filter(|(_, l)| l.source && pick(l)).map(|(i, _)| i).collect();
        for l in sources {
            let s = car().half_len + 0.5;
            if self.t.lane_clear(l, s, &car()) {
                self.t.spawn(self.next_key, car(), l, s);
                self.next_key += 1;
            }
        }
    }

    fn step(&mut self, obstacles: &[Obstacle]) {
        let before: Vec<(u64, usize)> = self.t.cars().iter().map(|c| (c.key, c.lane)).collect();
        let out = self.t.step(1.0 / 30.0, self.t_ms, obstacles);
        self.exited += out.left_map.len();
        for c in self.t.cars() {
            let was = before.iter().find(|b| b.0 == c.key).map(|b| b.1);
            // Lane changes when the centre crosses; judge the light when the
            // front bumper crossed the stop line, half a car length earlier.
            let front_ms = self.t_ms.saturating_sub(((c.spec.half_len / c.v.max(0.5)) * 1000.0) as u64);
            if was.is_some_and(|w| w != c.lane) && self.t.net.light(c.lane, front_ms) == SignalLight::Red {
                self.red_runs += 1;
            }
            self.max_wait = self.max_wait.max(c.waiting);
        }
        let cars = self.t.cars();
        for i in 0..cars.len() {
            for j in i + 1..cars.len() {
                if overlap(&cars[i], &cars[j], 0.15) {
                    if self.overlaps < 6 {
                        let d = |c: &crate::Car| {
                            (
                                c.key,
                                c.lane,
                                self.t.net.lanes[c.lane].junction.is_some(),
                                c.prev_lane,
                                (c.s * 10.0).round() / 10.0,
                                (c.v * 10.0).round() / 10.0,
                                c.committed,
                            )
                        };
                        eprintln!("t={} overlap {:?} vs {:?}", self.t_ms, d(&cars[i]), d(&cars[j]));
                    }
                    self.overlaps += 1;
                }
            }
        }
        self.t_ms += 1000 / 30;
    }
}

#[test]
fn network_validation_rejects_bad_data() {
    let mut net = crossroads(JunctionControl::Signal, 60.0);
    assert!(Network::new(&net).is_ok());
    net.lanes[0].next.push(999);
    assert!(Network::new(&net).is_err());
    let mut net = crossroads(JunctionControl::Signal, 60.0);
    net.lanes[1].points = vec![[0.0, 0.0]];
    assert!(Network::new(&net).is_err());
    let mut net = crossroads(JunctionControl::GiveWay, 60.0);
    let c = net.lanes.iter().position(|l| l.junction.is_some()).unwrap();
    net.lanes[c].phase = Some(0);
    assert!(Network::new(&net).is_err(), "phase without a signal plan");
}

#[test]
fn queue_on_a_straight_road_flows_without_collisions() {
    let mut a = lane(0, vec![[0.0, 0.0], [0.0, -300.0]], 13.0);
    a.source = true;
    a.sink = true;
    let mut run = Run::new(TrafficNetwork { format_version: 1, lanes: vec![a], junctions: vec![] });
    for tick in 0..30 * 90 {
        if tick % 45 == 0 {
            run.feed();
        }
        run.step(&[]);
    }
    assert_eq!(run.overlaps, 0);
    assert!(run.exited > 25, "throughput {}", run.exited);
    let top = run.t.cars().iter().map(|c| c.v).fold(0.0, f32::max);
    assert!(top > 9.0 && top <= 13.0 * 1.05 + 0.1, "speed {top}");
}

#[test]
fn stops_for_a_player_and_continues_when_they_leave() {
    let mut a = lane(0, vec![[0.0, 0.0], [0.0, -200.0]], 13.0);
    a.sink = true;
    let mut run = Run::new(TrafficNetwork { format_version: 1, lanes: vec![a], junctions: vec![] });
    run.t.spawn(1, car(), 0, 5.0);
    let player = [Obstacle { x: 0.3, z: -80.0, radius: 0.35 }];
    for _ in 0..30 * 20 {
        run.step(&player);
    }
    let c = &run.t.cars()[0];
    assert!(c.v < 0.05, "stopped: {}", c.v);
    let front = -(c.pose.z) + c.spec.half_len;
    assert!((74.0..=79.7).contains(&front), "front bumper at {front} m before the player at 80 m");
    assert!(c.pose.brake);
    // A player beside the lane does not stop it.
    for _ in 0..30 * 15 {
        run.step(&[Obstacle { x: 4.0, z: -60.0, radius: 0.35 }]);
    }
    assert!(run.t.cars().is_empty() || run.t.cars()[0].pose.z < -100.0);
}

#[test]
fn signalised_crossroads_respects_lights_and_never_collides() {
    let mut run = Run::new(crossroads(JunctionControl::Signal, 80.0));
    for tick in 0..30 * 240 {
        if tick % 60 == 0 {
            run.feed();
        }
        run.step(&[]);
    }
    assert_eq!(run.red_runs, 0, "entered a junction on red");
    assert_eq!(run.overlaps, 0, "cars overlapped");
    assert!(run.exited > 60, "throughput {}", run.exited);
    assert!(run.max_wait < 60.0, "someone waited {} s", run.max_wait);
}

#[test]
fn give_way_crossroads_flows_without_collisions() {
    let mut run = Run::new(crossroads(JunctionControl::GiveWay, 80.0));
    for tick in 0..30 * 240 {
        // Major flow every 8 s per direction, minor every 2.5 s.
        if tick % 75 == 0 || tick % 240 == 0 {
            let major_too = tick % 240 == 0;
            run.feed_where(|l| major_too || !l.major);
        }
        run.step(&[]);
    }
    let worst: Vec<u64> = run.t.cars().iter().filter(|c| c.waiting > 60.0).map(|c| c.key).collect();
    for k in worst.iter().take(4) {
        eprintln!("{}", run.t.explain(*k, run.t_ms));
    }
    assert_eq!(run.overlaps, 0, "cars overlapped");
    assert!(run.exited > 40, "throughput {}", run.exited);
    assert!(run.max_wait < 90.0, "someone waited {} s", run.max_wait);
}

#[test]
fn minor_road_waits_for_approaching_major_traffic() {
    let net = crossroads(JunctionControl::GiveWay, 120.0);
    let mut run = Run::new(net);
    // Major car from the east heading west, 60 m out; minor car from the
    // south near its line, wanting to go straight across.
    let east_in = 2;
    let south_in = 4;
    run.t.spawn(1, car(), east_in, 50.0);
    let minor = run.t.spawn(2, car(), south_in, 100.0);
    let _ = minor;
    // Force the minor car's route straight across (to the north exit).
    let mut crossed_before_major = false;
    for _ in 0..30 * 20 {
        run.step(&[]);
        let m = run.t.car(2).map(|c| c.lane);
        let major_passed = run.t.car(1).is_none_or(|c| c.pose.x < -8.0);
        if let Some(l) = m {
            if run.t.net.is_connector(l) && !major_passed {
                let conflicts = &run.t.net.lanes[l].conflicts;
                let major_lane = run.t.car(1).map(|c| c.lane);
                if major_lane.is_some_and(|ml| conflicts.contains(&ml)) {
                    crossed_before_major = true;
                }
            }
        }
    }
    assert!(!crossed_before_major, "minor car pulled out into the major car");
    assert_eq!(run.overlaps, 0);
}

#[test]
fn rejected_moves_are_undone() {
    let mut a = lane(0, vec![[0.0, 0.0], [0.0, -200.0]], 13.0);
    a.sink = true;
    let mut t = Traffic::new(
        Arc::new(Network::new(&TrafficNetwork { format_version: 1, lanes: vec![a], junctions: vec![] }).unwrap()),
        1,
    );
    t.spawn(9, car(), 0, 20.0);
    let out = t.step(0.1, 0, &[]);
    assert_eq!(out.moved.len(), 1);
    assert!(t.car(9).unwrap().s > 20.0);
    let pose = t.reject(9).unwrap();
    assert!((t.car(9).unwrap().s - 20.0).abs() < 1e-5);
    assert_eq!(t.car(9).unwrap().v, 0.0);
    assert!((pose.z + 20.0).abs() < 1e-4);
    // Bus spec sanity.
    let bus = spec(VehicleModel::Bus, 10.5, 2.5);
    assert!(bus.half_len > 5.0);
}
