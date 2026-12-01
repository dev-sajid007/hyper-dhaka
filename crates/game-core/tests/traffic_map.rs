//! AI traffic on the real Mirpur-10 lane graph for three simulated minutes,
//! with players standing and walking around: no AI car ever overlaps a
//! player, a player vehicle or (beyond a small tolerance) another AI car; no
//! car enters a junction on red; traffic keeps flowing and keeps its numbers.

use std::path::PathBuf;
use std::time::Instant;

use game_core::Simulation;
use game_player::default_movement;
use game_protocol::{EntityKind, EntityState, Input, SignalLight, VehicleModel};
use game_traffic::Network;

const TICK_HZ: u32 = 30;
const CARS: usize = 40;

fn capsule(e: &EntityState) -> ([f32; 2], [f32; 2], f32) {
    let v = e.vehicle.unwrap();
    let s = game_vehicle::spec(v.model);
    let (r, half) = game_vehicle::capsule(&s);
    let yaw = 2.0 * e.rotation.y.atan2(e.rotation.w);
    let (fx, fz) = (-yaw.sin(), -yaw.cos());
    let p = e.position;
    ([p.x - fx * half, p.z - fz * half], [p.x + fx * half, p.z + fz * half], r)
}

fn seg_dist(a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]) -> f32 {
    game_traffic::geometry::polyline_distance(&[a, b], &[c, d])
}

#[test]
fn traffic_flows_safely_on_the_real_map() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/maps/mirpur10/build");
    let map = game_world::load_map(&dir).expect("committed map loads");
    let net_data = map.traffic.clone().expect("lane graph");
    let net = Network::new(&net_data).unwrap();
    let world = map.world_config("/maps/mirpur10");
    let movement = default_movement();
    let mut sim = Simulation::new(&world, movement.clone(), TICK_HZ);
    let walker = sim.spawn_player();
    let stander = sim.spawn_player();
    sim.enable_traffic(&net_data, CARS, 42).unwrap();
    assert!(sim.traffic_count() >= CARS * 9 / 10, "initial fill {}", sim.traffic_count());

    let (mut ai_overlaps, mut player_hits, mut red_runs, mut ticks_low) = (0, 0, 0, 0);
    let mut worst_ai = 0.0f32;
    let mut travelled = 0.0f32;
    let mut models = std::collections::BTreeSet::new();
    let mut last: std::collections::HashMap<u32, EntityState> = Default::default();
    let t0 = Instant::now();
    let ticks = TICK_HZ * 180;
    for tick in 0..ticks {
        // The walker strolls around the spawn; the other player stands still.
        let seq = tick + 1;
        let yaw = (tick as f32 / 300.0).sin() * 3.0;
        sim.push_input(walker.player, Input { seq, move_z: 1.0, yaw, ..Input::default() });
        sim.step();
        let states = sim.entity_states();
        let ai: Vec<&EntityState> = states.iter().filter(|e| e.vehicle.is_some_and(|v| v.ai)).collect();
        if ai.len() < CARS * 7 / 10 {
            ticks_low += 1;
        }
        let players: Vec<&EntityState> =
            states.iter().filter(|e| e.kind == EntityKind::Player && e.seat.is_none()).collect();
        for (i, a) in ai.iter().enumerate() {
            models.insert(a.vehicle.unwrap().model);
            let (a0, a1, ra) = capsule(a);
            for b in &ai[i + 1..] {
                let (b0, b1, rb) = capsule(b);
                let pen = ra + rb - seg_dist(a0, a1, b0, b1);
                if pen > 0.3 {
                    ai_overlaps += 1;
                    worst_ai = worst_ai.max(pen);
                }
            }
            for p in &players {
                let q = [p.position.x, p.position.z];
                if seg_dist(a0, a1, q, q) < ra + movement.capsule_radius - 0.02 {
                    player_hits += 1;
                }
            }
            if let Some(prev) = last.get(&a.id) {
                travelled += (a.position.x - prev.position.x).hypot(a.position.z - prev.position.z);
            }
        }
        // Red-light check: an AI car whose front is within a metre past a
        // signalised stop line while that approach shows red.
        // The simulation stepped traffic at the tick before increment.
        let t_ms = u64::from(tick) * 1000 / u64::from(TICK_HZ);
        for a in &ai {
            let Some(prev) = last.get(&a.id) else { continue };
            for (li, l) in net.lanes.iter().enumerate() {
                if l.phase.is_none() {
                    continue;
                }
                let line = l.pts[0];
                let spec = game_vehicle::spec(a.vehicle.unwrap().model);
                let yaw = 2.0 * a.rotation.y.atan2(a.rotation.w);
                let (fx, fz) = (-yaw.sin(), -yaw.cos());
                let front =
                    |e: &EntityState| [e.position.x + fx * spec.length / 2.0, e.position.z + fz * spec.length / 2.0];
                let (f0, f1) = (front(prev), front(a));
                let d0 = (f0[0] - line[0]).hypot(f0[1] - line[1]);
                let d1 = (f1[0] - line[0]).hypot(f1[1] - line[1]);
                // Crossing the line = moving from just before to just after, along the connector.
                let dir = [l.pts[1][0] - line[0], l.pts[1][1] - line[1]];
                let side = |f: [f32; 2]| (f[0] - line[0]) * dir[0] + (f[1] - line[1]) * dir[1];
                if d0 < 2.5 && d1 < 2.5 && side(f0) < 0.0 && side(f1) >= 0.0 && net.light(li, t_ms) == SignalLight::Red
                {
                    red_runs += 1;
                    let (_, left) = net.light_left(li, t_ms);
                    eprintln!(
                        "RED tick {tick} car {} lane {} junction {:?} v={:.2} d0={d0:.2} d1={d1:.2} light->{:?} remaining {left} ms; amber before: {:?}",
                        a.id, l.id, l.junction, a.vehicle.unwrap().speed, net.light(li, t_ms), net.light(li, t_ms.saturating_sub(500))
                    );
                }
            }
        }
        last = ai.iter().map(|a| (a.id, (*a).clone())).collect();
        let _ = stander;
    }
    for w in sim.explain_waiting(60.0) {
        eprintln!("long wait: {w}");
    }
    let per_tick = t0.elapsed().as_secs_f64() / f64::from(ticks);
    eprintln!(
        "traffic soak: {per_tick:.4} s/tick (debug build), travelled {travelled:.0} m, AI overlaps {ai_overlaps} (worst {worst_ai:.2} m), player hits {player_hits}, red runs {red_runs}, low ticks {ticks_low}, models {models:?}, removed {}",
        sim.take_removed().len()
    );
    assert_eq!(player_hits, 0, "AI car overlapped a player");
    assert_eq!(red_runs, 0, "AI car entered on red");
    assert_eq!(ai_overlaps, 0, "AI cars overlapped by more than 0.3 m");
    assert!(travelled > 40.0 * 180.0 * 2.0, "traffic barely moved: {travelled} m");
    assert!(ticks_low < ticks / 20, "traffic fell below 70 % of its target for {ticks_low} ticks");
    assert!(
        models.contains(&VehicleModel::Bus)
            && models.contains(&VehicleModel::Cng)
            && models.contains(&VehicleModel::Car)
    );
}
