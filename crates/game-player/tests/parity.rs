//! Writes the authoritative trajectory for a scripted input sequence on open
//! ground. `apps/game-client/src/player/parity.test.ts` replays the same
//! inputs through the TypeScript prediction model and must match, so the two
//! movement implementations cannot silently drift apart.
//!
//! The fixture is regenerated with `UPDATE_FIXTURES=1`; otherwise this test
//! fails if the server's behaviour changed without updating it.

use std::path::PathBuf;

use game_physics::PhysicsWorld;
use game_player::{default_movement, step_player, PlayerKinematics};
use game_protocol::{Input, Vec3};
use serde_json::{json, Value};

const TICK_HZ: f32 = 30.0;

fn scripted(seq: u32) -> Input {
    let t = seq as f32 / TICK_HZ;
    let mut i =
        Input { seq, move_x: 0.0, move_z: 0.0, yaw: 0.0, jump: false, sprint: false, interact: false, talk: false };
    match t {
        t if t < 1.0 => i.move_z = 1.0,
        t if t < 1.5 => {}
        t if t < 2.5 => {
            i.move_x = 1.0;
            i.yaw = 0.6;
        }
        t if t < 3.5 => {
            i.move_x = -0.7;
            i.move_z = -0.7;
            i.yaw = -2.5;
            i.sprint = true;
            i.jump = seq.is_multiple_of(12);
        }
        t if t < 4.0 => {
            i.move_z = 1.0;
            i.yaw = 3.0;
        }
        _ => i.yaw = 3.0,
    }
    i
}

fn trajectory() -> Value {
    let cfg = default_movement();
    let physics = PhysicsWorld::new(&game_world::test_map(), &cfg);
    let dt = 1.0 / TICK_HZ;
    let start = Vec3::new(0.0, 0.0, 25.0);
    let mut s = PlayerKinematics::spawn_at(start);
    s.grounded = true;
    let mut steps = Vec::new();
    for seq in 1..=150 {
        let input = scripted(seq);
        step_player(&physics, &cfg, &mut s, &input, dt);
        steps.push(json!({
            "input": { "seq": seq, "moveX": input.move_x, "moveZ": input.move_z, "yaw": input.yaw,
                       "jump": input.jump, "sprint": input.sprint },
            "position": [s.position.x, s.position.y, s.position.z],
            "velocity": [s.velocity.x, s.velocity.y, s.velocity.z],
            "facing": s.facing,
            "grounded": s.grounded,
        }));
    }
    json!({ "tickRate": TICK_HZ, "movement": cfg, "start": [start.x, start.y, start.z], "steps": steps })
}

fn round(v: &Value) -> Value {
    match v {
        Value::Number(n) if n.is_f64() => json!((n.as_f64().unwrap() * 1e5).round() / 1e5),
        Value::Array(a) => Value::Array(a.iter().map(round).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), round(v))).collect()),
        other => other.clone(),
    }
}

#[test]
fn open_ground_trajectory_fixture() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/parity_open_ground.json");
    let actual = round(&trajectory());
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        std::fs::write(&path, serde_json::to_string_pretty(&actual).unwrap() + "\n").unwrap();
        return;
    }
    let expected: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("fixture exists")).unwrap();
    assert_eq!(actual, expected, "server movement changed; rerun with UPDATE_FIXTURES=1 and update the client");
}
