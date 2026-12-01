//! Round-trip and cross-language fixtures.
//!
//! Each `fixtures/*.hex` file holds the exact MessagePack bytes for one
//! message. Rust encodes the expected value and compares byte-for-byte; the
//! TypeScript suite (`packages/game-types`) decodes the same files. Run with
//! `UPDATE_FIXTURES=1` to regenerate after an intentional protocol change.
//!
//! `js_*.hex` files are written by the TypeScript encoder (numbers as float64
//! or ints) and must decode on the Rust side.

use std::path::PathBuf;

use game_protocol::*;

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures")
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(s: &str) -> Vec<u8> {
    let s = s.trim();
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("valid hex")).collect()
}

fn read_fixture(name: &str) -> Vec<u8> {
    let path = fixture_dir().join(format!("{name}.hex"));
    from_hex(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display())))
}

fn check_fixture(name: &str, bytes: &[u8]) {
    let path = fixture_dir().join(format!("{name}.hex"));
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        std::fs::write(&path, to_hex(bytes) + "\n").expect("write fixture");
        return;
    }
    assert_eq!(to_hex(&read_fixture(name)), to_hex(bytes), "fixture {name} differs from encoder output");
}

fn client_cases() -> Vec<(&'static str, ClientMessage)> {
    vec![
        (
            "client_hello",
            ClientMessage::Hello(Hello { version: PROTOCOL_VERSION, session_ticket: Some("hd1.payload.sig".into()) }),
        ),
        (
            "client_input",
            ClientMessage::Input(Input {
                seq: 42,
                move_x: -1.0,
                move_z: 0.5,
                yaw: 1.25,
                jump: true,
                sprint: false,
                interact: true,
                talk: true,
            }),
        ),
        ("client_ping", ClientMessage::Ping(Ping { nonce: 7 })),
        ("client_mission", ClientMessage::Mission(MissionCommand { action: MissionAction::Accept, offer: Some(2) })),
    ]
}

fn server_cases() -> Vec<(&'static str, ServerMessage)> {
    vec![
        (
            "server_welcome",
            ServerMessage::Welcome(Welcome {
                version: PROTOCOL_VERSION,
                player_id: 3,
                entity_id: 5,
                tick_rate: 30,
                snapshot_rate: 20,
                name: "rahim".into(),
                guest: false,
            }),
        ),
        (
            "server_snapshot",
            ServerMessage::Snapshot(Snapshot {
                tick: 1234,
                ack_seq: 42,
                entities: vec![
                    EntityState {
                        id: 5,
                        kind: EntityKind::Player,
                        position: Vec3::new(1.5, 0.0, -2.25),
                        rotation: Quat::from_yaw(0.0),
                        velocity: Vec3::new(0.0, -0.5, 4.0),
                        vehicle: None,
                        seat: None,
                        name: Some("rahim".into()),
                        npc: None,
                        outfit: Some(Outfit { shirt: Some("shirt-maroon".into()), trousers: None }),
                    },
                    EntityState {
                        id: 6,
                        kind: EntityKind::Vehicle,
                        position: Vec3::new(10.0, 0.0, 4.0),
                        rotation: Quat::from_yaw(1.5),
                        velocity: Vec3::new(-3.0, 0.0, 0.0),
                        vehicle: Some(VehicleInfo {
                            model: VehicleModel::Cng,
                            driver: Some(5),
                            steer: 0.25,
                            speed: 3.0,
                            ai: true,
                            brake: true,
                            indicator: -1,
                            colour: Some(3),
                            owned: true,
                        }),
                        seat: None,
                        name: None,
                        npc: None,
                        outfit: None,
                    },
                    EntityState {
                        id: 11,
                        kind: EntityKind::Npc,
                        position: Vec3::new(-3.0, 0.0, 7.5),
                        rotation: Quat::from_yaw(-0.5),
                        velocity: Vec3::new(0.5, 0.0, 1.25),
                        vehicle: None,
                        seat: None,
                        name: None,
                        npc: Some(NpcInfo { look: 40_123, activity: NpcActivity::Crossing, giver: true }),
                        outfit: None,
                    },
                ],
                removed: vec![9],
            }),
        ),
        (
            "server_error",
            ServerMessage::Error(ErrorMessage { code: ErrorCode::UnsupportedVersion, message: "expected 5".into() }),
        ),
        ("server_pong", ServerMessage::Pong(Pong { nonce: 7 })),
        (
            "server_missions",
            ServerMessage::Missions(MissionState {
                active: Some(ActiveMission {
                    id: "m-1".into(),
                    kind: MissionKind::Delivery,
                    title: "Parcel for Rupnagar".into(),
                    stages: vec![MissionStage {
                        text: "Deliver the parcel".into(),
                        goal: StageGoal::Interact,
                        target: Vec3::new(12.0, 0.0, -40.5),
                        radius: 3.0,
                    }],
                    current: 0,
                    reward: 80,
                    bonus: 20,
                    deadline_ms: Some(123_456),
                    cargo: Some("parcel".into()),
                }),
                completed: 3,
                earned: 245,
            }),
        ),
        (
            "server_dialogue",
            ServerMessage::Dialogue(GiverDialogue {
                giver: 17,
                name: "Karim".into(),
                greeting: "Need work?".into(),
                offers: vec![MissionOffer {
                    id: 2,
                    kind: MissionKind::Passenger,
                    title: "Ride to the stadium".into(),
                    summary: "Pick up a passenger".into(),
                    reward: 120,
                    distance_m: 640,
                    time_limit_s: None,
                }],
            }),
        ),
        (
            "server_mission_notice",
            ServerMessage::MissionNotice(MissionNotice {
                outcome: MissionOutcome::Completed,
                title: "Parcel for Rupnagar".into(),
                text: "Delivered on time".into(),
                paid: 100,
            }),
        ),
    ]
}

#[test]
fn client_messages_match_fixtures_and_round_trip() {
    for (name, msg) in client_cases() {
        let bytes = encode_client(&msg).unwrap();
        check_fixture(name, &bytes);
        assert_eq!(decode_client(&bytes).unwrap(), msg, "{name} round trip");
    }
}

#[test]
fn server_messages_match_fixtures_and_round_trip() {
    for (name, msg) in server_cases() {
        let bytes = encode_server(&msg).unwrap();
        check_fixture(name, &bytes);
        assert_eq!(decode_server(&bytes).unwrap(), msg, "{name} round trip");
    }
}

#[test]
fn messages_are_maps_with_string_keys() {
    let bytes = encode_client(&client_cases()[1].1).unwrap();
    // fixmap marker with 9 entries (type + 8 fields), then "type".
    assert_eq!(bytes[0], 0x89);
    assert_eq!(&bytes[1..6], b"\xa4type");
}

#[test]
fn decodes_typescript_encoded_input() {
    let msg = decode_client(&read_fixture("js_client_input")).expect("decode JS input");
    assert_eq!(
        msg,
        ClientMessage::Input(Input {
            seq: 42,
            move_x: -1.0,
            move_z: 0.5,
            yaw: 1.25,
            jump: true,
            sprint: false,
            interact: true,
            talk: true
        })
    );
    let hello = decode_client(&read_fixture("js_client_hello")).expect("decode JS hello");
    assert_eq!(
        hello,
        ClientMessage::Hello(Hello { version: PROTOCOL_VERSION, session_ticket: Some("hd1.payload.sig".into()) })
    );
}

#[test]
fn rejects_malformed_and_oversized_frames() {
    assert!(matches!(decode_client(&[0xc1]), Err(DecodeError::Malformed(_))));
    assert!(matches!(decode_client(b"\x81\xa4type\xa7unknown"), Err(DecodeError::Malformed(_))));
    let missing_field = encode_client(&ClientMessage::Ping(Ping { nonce: 1 })).unwrap();
    assert!(matches!(decode_client(&missing_field[..missing_field.len() - 1]), Err(DecodeError::Malformed(_))));
    let big = vec![0u8; MAX_CLIENT_MESSAGE_BYTES + 1];
    assert!(matches!(decode_client(&big), Err(DecodeError::TooLarge(_))));
}

#[test]
fn public_config_json_is_camel_case() {
    let cfg = MovementConfig {
        walk_speed: 1.0,
        sprint_speed: 2.0,
        ground_acceleration: 30.0,
        ground_deceleration: 40.0,
        air_acceleration: 6.0,
        turn_speed: 10.0,
        step_height: 0.3,
        jump_speed: 3.0,
        gravity: 4.0,
        max_fall_speed: 5.0,
        capsule_radius: 0.3,
        capsule_half_height: 0.6,
        controller_offset: 0.02,
    };
    let json = serde_json::to_value(&cfg).unwrap();
    assert!(json.get("walkSpeed").is_some() && json.get("capsuleHalfHeight").is_some());
}

/// Writes protocol constants next to the ts-rs output so TypeScript never
/// hard-codes them.
#[test]
fn export_typescript_constants() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packages/game-types/src/generated");
    std::fs::create_dir_all(&dir).unwrap();
    let body = format!(
        "// This file was generated by crates/game-protocol/tests/fixtures.rs. Do not edit this file manually.\n\
         export const PROTOCOL_VERSION = {PROTOCOL_VERSION};\n\
         export const MAX_CLIENT_MESSAGE_BYTES = {MAX_CLIENT_MESSAGE_BYTES};\n"
    );
    let path = dir.join("constants.ts");
    if std::fs::read_to_string(&path).ok().as_deref() != Some(body.as_str()) {
        std::fs::write(path, body).unwrap();
    }
}

/// Signal timing samples the client's `signals.ts` must reproduce exactly.
#[test]
fn signal_timing_fixture() {
    let plans = [
        SignalPlan { phases: 2, green_ms: 18_000, amber_ms: 3000, all_red_ms: 2000, offset_ms: 7919 },
        SignalPlan { phases: 3, green_ms: 14_000, amber_ms: 3000, all_red_ms: 2000, offset_ms: 0 },
    ];
    let mut samples = Vec::new();
    for (pi, plan) in plans.iter().enumerate() {
        let mut t: u64 = 0;
        while t < 2 * plan.cycle_ms() + 5000 {
            for phase in 0..plan.phases {
                samples.push(serde_json::json!({
                    "plan": pi, "phase": phase, "tMs": t,
                    "light": plan.light(phase, t), "remainingMs": plan.remaining_ms(phase, t),
                }));
            }
            t += 977;
        }
    }
    let doc = serde_json::json!({ "plans": plans, "samples": samples });
    let text = serde_json::to_string_pretty(&doc).unwrap() + "\n";
    let path = fixture_dir().join("signal_timing.json");
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        std::fs::write(&path, &text).unwrap();
        return;
    }
    assert_eq!(std::fs::read_to_string(&path).expect("signal_timing.json"), text, "signal timing changed");
}
