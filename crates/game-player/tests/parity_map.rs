//! Server trajectory on the real Mirpur-10 map for client-parity checks.
//! A single player random-walks from a spawn point through streets, into
//! buildings, pillars and the roundabout island. The TypeScript suite
//! (`apps/game-client/src/player/parity-map.test.ts`) replays it with the
//! same collision chunks and checks per-step agreement.

use std::path::PathBuf;

use game_physics::PhysicsWorld;
use game_player::{default_movement, step_player, PlayerKinematics};
use game_protocol::Input;
use serde_json::{json, Value};

const TICK_HZ: f32 = 30.0;
const TICKS: u32 = 1500;

fn round(v: &Value) -> Value {
    match v {
        Value::Number(n) if n.is_f64() => json!((n.as_f64().unwrap() * 1e5).round() / 1e5),
        Value::Array(a) => Value::Array(a.iter().map(round).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), round(v))).collect()),
        other => other.clone(),
    }
}

fn trajectory() -> (Value, u32) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/maps/mirpur10/build");
    let map = game_world::load_map(&dir).expect("committed map loads");
    let world = map.world_config("/maps/mirpur10");
    let cfg = default_movement();
    let physics = PhysicsWorld::new(&world, &cfg);
    let dt = 1.0 / TICK_HZ;
    let start = world.spawn_points[0];
    let mut s = PlayerKinematics::spawn_at(start);
    s.grounded = true;
    let mut rng: u64 = 0x00c0_ffee_d00d_0042;
    let mut next = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };
    let mut input = Input::default();
    let mut until = 0;
    let mut blocked = 0;
    let mut steps = Vec::new();
    for seq in 1..=TICKS {
        if seq >= until {
            until = seq + 45 + (next() % 75) as u32;
            let axis = |r: u64| [-1.0, 0.0, 1.0, 1.0][(r % 4) as usize];
            input = Input {
                seq,
                move_x: axis(next()),
                move_z: axis(next()),
                yaw: ((next() % 628) as f32 / 100.0) - std::f32::consts::PI,
                jump: false,
                sprint: next() % 2 == 0,
                interact: false,
                talk: false,
            };
        }
        let this = Input { seq, jump: next() % 25 == 0, ..input };
        let before = s.position;
        step_player(&physics, &cfg, &mut s, &this, dt);
        let moved = (s.position.x - before.x).hypot(s.position.z - before.z);
        if (this.move_x != 0.0 || this.move_z != 0.0) && moved < 0.5 * cfg.walk_speed * dt && seq > 10 {
            blocked += 1;
        }
        steps.push(json!({
            "input": { "seq": seq, "moveX": this.move_x, "moveZ": this.move_z, "yaw": this.yaw,
                       "jump": this.jump, "sprint": this.sprint },
            "position": [s.position.x, s.position.y, s.position.z],
            "velocity": [s.velocity.x, s.velocity.y, s.velocity.z],
            "facing": s.facing,
            "grounded": s.grounded,
        }));
    }
    let doc = json!({
        "map": map.manifest.name,
        "tickRate": TICK_HZ,
        "movement": cfg,
        "groundHalfExtent": world.ground_half_extent,
        "obstacles": world.obstacles,
        "start": [start.x, start.y, start.z],
        "steps": steps,
    });
    (round(&doc), blocked)
}

#[test]
fn mirpur_trajectory_fixture() {
    let (actual, blocked) = trajectory();
    assert!(blocked > 30, "trajectory barely touches geometry ({blocked} blocked steps)");
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/parity_mirpur10.json");
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        std::fs::write(&path, serde_json::to_string(&actual).unwrap() + "\n").unwrap();
        return;
    }
    let expected: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("fixture exists")).unwrap();
    assert_eq!(actual, expected, "server movement or map changed; rerun with UPDATE_FIXTURES=1");
}
