//! Pedestrians and traffic together on the real Mirpur-10 map during the
//! morning rush (one simulated minute = 30 game minutes from 07:50): NPCs never overlap players, vehicles or buildings, the
//! street fills up and people reach their destinations.

use std::path::PathBuf;
use std::time::Instant;

use game_core::Simulation;
use game_player::default_movement;
use game_protocol::{EntityKind, EntityState, GameClock, Input, NpcActivity, Prism};
use game_world::geometry::point_in_polygon;

const TICK_HZ: u32 = 30;

fn capsule(e: &EntityState) -> ([f32; 2], [f32; 2], f32) {
    let v = e.vehicle.unwrap();
    let s = game_vehicle::spec(v.model);
    let (r, half) = game_vehicle::capsule(&s);
    let yaw = 2.0 * e.rotation.y.atan2(e.rotation.w);
    let (fx, fz) = (-yaw.sin(), -yaw.cos());
    let p = e.position;
    ([p.x - fx * half, p.z - fz * half], [p.x + fx * half, p.z + fz * half], r)
}

fn seg_point(a: [f32; 2], b: [f32; 2], p: [f32; 2]) -> f32 {
    game_traffic::geometry::polyline_distance(&[a, b], &[p, p])
}

#[test]
fn pedestrians_walk_the_morning_rush_safely() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/maps/mirpur10/build");
    let map = game_world::load_map(&dir).expect("committed map loads");
    let world = map.world_config("/maps/mirpur10");
    let movement = default_movement();
    let solids: Vec<Vec<[f64; 2]>> = world
        .prisms
        .iter()
        .filter(|p: &&Prism| p.top > 0.1 && p.base < 1.8)
        .map(|p| p.footprint.iter().map(|q| [f64::from(q[0]), f64::from(q[1])]).collect())
        .collect();
    let mut sim = Simulation::new(&world, movement.clone(), TICK_HZ);
    sim.set_clock(GameClock { day_length_ms: 48 * 60 * 1000, start_minute: 7 * 60 + 50 });
    let walker = sim.spawn_player();
    let _stander = sim.spawn_player();
    sim.enable_traffic(map.traffic.as_ref().unwrap(), 30, 7).unwrap();
    sim.enable_npcs(map.walk.as_ref().unwrap(), map.traffic.as_ref(), 120, 11).unwrap();

    let r_npc = movement.capsule_radius;
    let (mut peak, mut hits_player, mut hits_vehicle, mut in_solid, mut removed) = (0, 0, 0, 0, 0);
    let mut activities = std::collections::BTreeSet::new();
    let t0 = Instant::now();
    let ticks = TICK_HZ * 60;
    for tick in 0..ticks {
        let yaw = (tick as f32 / 400.0).sin() * 3.0;
        sim.push_input(walker.player, Input { seq: tick + 1, move_z: 1.0, yaw, ..Input::default() });
        sim.step();
        removed += sim.take_removed().len();
        let states = sim.entity_states();
        let npcs: Vec<&EntityState> = states.iter().filter(|e| e.kind == EntityKind::Npc).collect();
        peak = peak.max(npcs.len());
        if tick % 3 != 0 {
            continue;
        }
        let players: Vec<&EntityState> =
            states.iter().filter(|e| e.kind == EntityKind::Player && e.seat.is_none()).collect();
        let vehicles: Vec<_> = states.iter().filter(|e| e.vehicle.is_some()).map(capsule).collect();
        for n in &npcs {
            activities.insert(n.npc.unwrap().activity);
            let p = [n.position.x, n.position.z];
            for q in &players {
                if (q.position.x - p[0]).hypot(q.position.z - p[1]) < r_npc + movement.capsule_radius - 0.02 {
                    hits_player += 1;
                }
            }
            for (a, b, r) in &vehicles {
                if seg_point(*a, *b, p) < r + r_npc - 0.05 {
                    hits_vehicle += 1;
                }
            }
            let q = [f64::from(p[0]), f64::from(p[1])];
            if solids.iter().any(|s| point_in_polygon(q, s)) {
                in_solid += 1;
            }
        }
    }
    let per_tick = t0.elapsed().as_secs_f64() / f64::from(ticks);
    eprintln!(
        "npc soak: {per_tick:.4} s/tick, peak {peak} outdoors, now {}, removed {removed}, hits player {hits_player} vehicle {hits_vehicle}, in solid {in_solid}, activities {activities:?}",
        sim.npc_count()
    );
    assert_eq!(hits_player, 0, "NPC overlapped a player");
    assert_eq!(hits_vehicle, 0, "NPC overlapped a vehicle");
    assert_eq!(in_solid, 0, "NPC inside a building");
    assert!(peak >= 40, "the morning rush should bring people out: peak {peak}");
    assert!(removed >= 15, "people reach their destinations (and cars leave): {removed}");
    assert!(activities.contains(&NpcActivity::Walking) && activities.contains(&NpcActivity::Crossing));
}
