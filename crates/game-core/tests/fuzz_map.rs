//! Collision fuzzing on the real Mirpur-10 map: several players take
//! deterministic random walks (walk, sprint, jump, turn, start/stop) through
//! streets, buildings and metro pillars. Every tick is checked against
//! invariants computed independently of the physics code.

use std::path::PathBuf;

use game_core::Simulation;
use game_player::default_movement;
use game_protocol::{Input, Prism, Vec3};
use game_world::geometry::point_in_polygon;

const PLAYERS: usize = 8;
const TICKS: u32 = 2400; // 80 s at 30 Hz
const TICK_HZ: u32 = 30;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    fn axis(&mut self) -> f32 {
        [-1.0, 0.0, 0.0, 1.0, 1.0][(self.next() % 5) as usize]
    }
}

fn inside(prisms: &[(Vec<[f64; 2]>, f32, f32)], p: Vec3) -> Option<usize> {
    let q = [f64::from(p.x), f64::from(p.z)];
    prisms.iter().position(|(poly, base, top)| p.y < top - 0.05 && p.y + 1.8 > base + 0.05 && point_in_polygon(q, poly))
}

#[test]
fn random_walks_never_break_collision_invariants() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/maps/mirpur10/build");
    let map = game_world::load_map(&dir).expect("committed map loads");
    let world = map.world_config("/maps/mirpur10");
    let solids: Vec<(Vec<[f64; 2]>, f32, f32)> = world
        .prisms
        .iter()
        .map(|p: &Prism| (p.footprint.iter().map(|q| [f64::from(q[0]), f64::from(q[1])]).collect(), p.base, p.top))
        .collect();
    let cfg = default_movement();
    let mut sim = Simulation::new(&world, cfg.clone(), TICK_HZ);
    let ids: Vec<_> = (0..PLAYERS).map(|_| sim.spawn_player()).collect();

    let mut rng = Rng(0x5eed_1234_abcd_0001);
    let mut current: Vec<Input> = vec![Input::default(); PLAYERS];
    let mut until = [0u32; PLAYERS];
    let mut seq = [0u32; PLAYERS];
    let mut prev: Vec<Vec3> = ids.iter().map(|i| sim.player_state(i.player).unwrap().position).collect();
    let mut prev_seat: Vec<Option<u32>> = vec![None; PLAYERS];
    let mut entered = 0u32;
    let (mut max_y, mut travelled) = (0.0f32, 0.0f32);
    // Ticks where a player pushing at full walk speed moved less than half
    // that: evidence the walk really runs into walls, pillars and players.
    let mut blocked = 0u32;
    let mut close_encounters = 0u32;
    let apart = 2.0 * cfg.capsule_radius - 0.01;

    for tick in 0..TICKS {
        for (k, id) in ids.iter().enumerate() {
            if tick >= until[k] {
                until[k] = tick + 15 + (rng.next() % 45) as u32;
                current[k] = Input {
                    seq: 0,
                    move_x: rng.axis(),
                    move_z: rng.axis(),
                    yaw: (rng.unit() * 2.0 - 1.0) * std::f32::consts::PI,
                    jump: false,
                    sprint: rng.unit() < 0.5,
                    interact: false,
                    talk: false,
                };
            }
            seq[k] += 1;
            let jump = rng.unit() < 0.04;
            // Occasionally press E: gets into a nearby vehicle or out of one.
            let interact = rng.unit() < 0.03;
            sim.push_input(id.player, Input { seq: seq[k], jump, interact, ..current[k] });
        }
        sim.step();

        let recoveries = sim.take_recoveries();
        assert!(recoveries.is_empty(), "tick {tick}: invariant recoveries {recoveries:?}");
        let pos: Vec<Vec3> = ids.iter().map(|i| sim.player_state(i.player).unwrap().position).collect();
        let seats: Vec<Option<u32>> = ids.iter().map(|i| sim.seat_of(i.player)).collect();
        for (k, p) in pos.iter().enumerate() {
            let seat_changed = seats[k] != prev_seat[k];
            if seat_changed && seats[k].is_some() {
                entered += 1;
            }
            assert!(p.is_finite(), "tick {tick} player {k}: non-finite {p:?}");
            assert!(
                p.y > -0.05 && p.y < 8.0,
                "tick {tick} player {k}: height {p:?} prev {:?} seat {:?} -> {:?} input {:?}",
                prev[k],
                prev_seat[k],
                seats[k],
                current[k]
            );
            if let Some(s) = inside(&solids, *p) {
                panic!("tick {tick} player {k}: inside prism {s} at {p:?}");
            }
            let step = (p.x - prev[k].x).hypot(p.z - prev[k].z);
            // Up to two inputs may be consumed per tick when backlogged; drivers
            // move at vehicle speed; entering/leaving jumps to the seat/door.
            let top = if seats[k].is_some() { 16.7 } else { cfg.sprint_speed };
            assert!(
                seat_changed || step <= 2.0 * top / TICK_HZ as f32 * 1.25 + 0.05,
                "tick {tick} player {k}: moved {step} from {:?} to {p:?}, seat {:?}",
                prev[k],
                seats[k]
            );
            if seat_changed {
                continue;
            }
            travelled += step;
            let pushing = current[k].move_x != 0.0 || current[k].move_z != 0.0;
            if pushing && tick > 30 && step < 0.5 * cfg.walk_speed / TICK_HZ as f32 {
                blocked += 1;
            }
            max_y = max_y.max(p.y);
            for (j, q) in pos.iter().enumerate().skip(k + 1) {
                // Drivers are represented by their vehicle, checked by physics.
                if seats[k].is_none() && seats[j].is_none() && (p.y - q.y).abs() < 1.8 {
                    let d = (p.x - q.x).hypot(p.z - q.z);
                    assert!(d >= apart, "tick {tick}: players {k} and {j} overlap ({d:.3} m) at {p:?} / {q:?}");
                    if d < apart + 0.1 {
                        close_encounters += 1;
                    }
                }
            }
        }
        prev = pos;
        prev_seat = seats;
    }
    // The walk must actually exercise the map: distance covered and jumps.
    assert!(travelled > PLAYERS as f32 * 150.0, "players barely moved: {travelled:.0} m");
    assert!(max_y > 0.5, "nobody jumped");
    println!(
        "travelled {travelled:.0} m, blocked ticks {blocked}, player contacts {close_encounters}, \
         max y {max_y:.2}, vehicle entries {entered}"
    );
    assert!(entered > 0, "nobody ever got into a vehicle");
    assert!(blocked > 100, "walk never ran into anything ({blocked} blocked ticks)");
    assert!(close_encounters > 0, "players never touched");
}
