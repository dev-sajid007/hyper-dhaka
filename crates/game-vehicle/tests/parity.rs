//! Server vehicle trajectory on open ground (through the real physics move)
//! for `apps/game-client/src/vehicle/parity.test.ts`.

use std::path::PathBuf;

use game_physics::PhysicsWorld;
use game_protocol::{Vec3, VehicleModel};
use game_vehicle::{capsule, drive, settle, spec, Controls, VehicleKinematics};
use serde_json::{json, Value};

fn round(v: &Value) -> Value {
    match v {
        Value::Number(n) if n.is_f64() => json!((n.as_f64().unwrap() * 1e5).round() / 1e5),
        Value::Array(a) => Value::Array(a.iter().map(round).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), round(v))).collect()),
        other => other.clone(),
    }
}

fn controls(t: u32) -> Controls {
    let s = t as f32 / 30.0;
    match s {
        s if s < 3.0 => Controls { throttle: 1.0, steer: 0.0, handbrake: false },
        s if s < 5.0 => Controls { throttle: 0.6, steer: 1.0, handbrake: false },
        s if s < 6.0 => Controls { throttle: 0.0, steer: -0.5, handbrake: false },
        s if s < 7.0 => Controls { throttle: -1.0, steer: 0.0, handbrake: false },
        s if s < 8.5 => Controls { throttle: -1.0, steer: -1.0, handbrake: false },
        s if s < 9.0 => Controls { throttle: 0.0, steer: 0.0, handbrake: true },
        _ => Controls::default(),
    }
}

#[test]
fn open_ground_vehicle_fixture() {
    // Empty ground: the client replays this without obstacles.
    let world = game_protocol::WorldConfig {
        name: "open".into(),
        ground_half_extent: 200.0,
        obstacles: Vec::new(),
        spawn_points: Vec::new(),
        map: None,
        prisms: Vec::new(),
        vehicles: Vec::new(),
    };
    let cfg = game_player_free_movement();
    let mut physics = PhysicsWorld::new(&world, &cfg);
    let mut steps = Vec::new();
    let mut runs = Vec::new();
    for (vid, model) in [(1u32, VehicleModel::Car), (2u32, VehicleModel::Cng)] {
        let s = spec(model);
        let (r, h) = capsule(&s);
        let start = Vec3::new(0.0, 0.0, 60.0 * vid as f32);
        physics.add_vehicle(vid, r, h, start, 0.0);
        let mut k = VehicleKinematics::parked(start, 0.0);
        steps.clear();
        for t in 0..300 {
            let c = controls(t);
            let p = drive(&s, &k, c, 1.0 / 30.0);
            let (pos, yaw) = physics.move_vehicle(vid, k.position, k.yaw, p.yaw, p.delta, 1.0 / 30.0);
            k = settle(&k, &p, pos, yaw, 1.0 / 30.0);
            physics.set_vehicle_pose(vid, k.position, k.yaw);
            steps.push(json!({
                "controls": { "throttle": c.throttle, "steer": c.steer, "handbrake": c.handbrake },
                "position": [k.position.x, k.position.z],
                "yaw": k.yaw, "speed": k.speed, "steer": k.steer,
            }));
        }
        physics.remove_vehicle(vid);
        runs.push(json!({ "spec": s, "start": [start.x, start.z], "steps": steps.clone() }));
    }
    let actual = round(&json!({ "tickRate": 30, "runs": runs }));
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/parity_open_ground.json");
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        std::fs::write(&path, serde_json::to_string(&actual).unwrap() + "\n").unwrap();
        return;
    }
    let expected: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("fixture exists")).unwrap();
    assert_eq!(actual, expected, "vehicle model changed; rerun with UPDATE_FIXTURES=1 and update the client");
}

/// Movement config only matters for player bodies, which this test has none of.
fn game_player_free_movement() -> game_protocol::MovementConfig {
    game_protocol::MovementConfig {
        walk_speed: 4.0,
        sprint_speed: 7.0,
        ground_acceleration: 30.0,
        ground_deceleration: 40.0,
        air_acceleration: 6.0,
        turn_speed: 10.0,
        step_height: 0.3,
        jump_speed: 6.0,
        gravity: 20.0,
        max_fall_speed: 30.0,
        capsule_radius: 0.35,
        capsule_half_height: 0.55,
        controller_offset: 0.02,
    }
}
