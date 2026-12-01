//! End-to-end tests against a real server on an ephemeral port.

mod common;

use std::time::Duration;

use common::*;
use futures_util::SinkExt;
use game_protocol::*;
use game_server::{ServerConfig, WorldChoice};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

#[tokio::test]
async fn health_ready_and_config() {
    let srv = TestServer::start().await;
    let base = format!("http://{}", srv.addr);
    assert_eq!(reqwest::get(format!("{base}/healthz")).await.unwrap().status(), 200);
    assert_eq!(reqwest::get(format!("{base}/readyz")).await.unwrap().status(), 200);
    let body = reqwest::get(format!("{base}/api/v1/config")).await.unwrap().text().await.unwrap();
    let cfg: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(cfg["protocolVersion"], PROTOCOL_VERSION);
    assert_eq!(cfg["tickRate"], 30);
    assert_eq!(cfg["snapshotRate"], 20);
    assert_eq!(cfg["world"]["spawnPoints"].as_array().unwrap().len(), 2);
    srv.stop().await;
}

#[tokio::test]
async fn two_sessions_see_each_other_move_and_disconnect() {
    let srv = TestServer::start().await;
    let (mut a, wa) = handshake(&srv.ws_url()).await;
    let (mut b, wb) = handshake(&srv.ws_url()).await;
    assert_ne!(wa.player_id, wb.player_id);
    assert_ne!(wa.entity_id, wb.entity_id);
    assert_eq!((wa.tick_rate, wa.snapshot_rate), (30, 20));

    let both = |s: &Snapshot| {
        s.entities.iter().any(|e| e.id == wa.entity_id) && s.entities.iter().any(|e| e.id == wb.entity_id)
    };
    let s = snapshot_until(&mut b, both).await;
    let a_start = s.entities.iter().find(|e| e.id == wa.entity_id).unwrap().position;

    // A walks forward (−Z) for ~1 s; B must observe it.
    for seq in 1..=30 {
        send(&mut a, &input(seq, 1.0)).await;
        tokio::time::sleep(Duration::from_millis(33)).await;
    }
    let s =
        snapshot_until(&mut b, |s| s.entities.iter().any(|e| e.id == wa.entity_id && a_start.z - e.position.z > 2.0))
            .await;
    assert!(s.entities.iter().any(|e| e.id == wa.entity_id));
    let ack = snapshot_until(&mut a, |s| s.ack_seq == 30).await;
    assert_eq!(ack.ack_seq, 30);

    // A disconnects: B sees the removal and the entity disappears.
    a.close(None).await.unwrap();
    drop(a);
    let mut saw_removed = false;
    snapshot_until(&mut b, |s| {
        saw_removed |= s.removed.contains(&wa.entity_id);
        !s.entities.iter().any(|e| e.id == wa.entity_id)
    })
    .await;
    assert!(saw_removed, "removal was not broadcast");

    // Reconnect gets a fresh guest entity.
    let (_c, wc) = handshake(&srv.ws_url()).await;
    assert_ne!(wc.entity_id, wa.entity_id);
    assert_ne!(wc.player_id, wa.player_id);
    srv.stop().await;
}

#[tokio::test]
async fn duplicate_and_out_of_order_inputs_are_ignored() {
    let srv = TestServer::start().await;
    let (mut ws, _) = handshake(&srv.ws_url()).await;
    for seq in [1, 2, 5, 3, 5, 4, 2] {
        send(&mut ws, &input(seq, 1.0)).await;
    }
    let s = snapshot_until(&mut ws, |s| s.ack_seq == 5).await;
    assert_eq!(s.ack_seq, 5);
    // Ack never regresses afterwards and the connection stays healthy.
    for _ in 0..5 {
        assert_eq!(next_snapshot(&mut ws).await.ack_seq, 5);
    }
    srv.stop().await;
}

#[tokio::test]
async fn rejects_incompatible_version() {
    let srv = TestServer::start().await;
    let mut ws = connect(&srv.ws_url()).await;
    send(&mut ws, &ClientMessage::Hello(Hello { version: 99, session_ticket: None })).await;
    expect_error(&mut ws, ErrorCode::UnsupportedVersion).await;
    expect_closed(&mut ws).await;
    srv.stop().await;
}

#[tokio::test]
async fn rejects_malformed_frames() {
    let srv = TestServer::start().await;
    // Before handshake.
    let mut ws = connect(&srv.ws_url()).await;
    ws.send(Message::Binary(vec![0xc1, 0x00, 0xff].into())).await.unwrap();
    expect_error(&mut ws, ErrorCode::MalformedFrame).await;
    expect_closed(&mut ws).await;
    // After handshake.
    let (mut ws, _) = handshake(&srv.ws_url()).await;
    ws.send(Message::Binary(b"\x81\xa4type\xa5bogus".to_vec().into())).await.unwrap();
    expect_error(&mut ws, ErrorCode::MalformedFrame).await;
    expect_closed(&mut ws).await;
    // Text frames.
    let (mut ws, _) = handshake(&srv.ws_url()).await;
    ws.send(Message::Text("{\"type\":\"ping\"}".into())).await.unwrap();
    expect_error(&mut ws, ErrorCode::MalformedFrame).await;
    srv.stop().await;
}

#[tokio::test]
async fn rejects_oversized_messages() {
    let srv = TestServer::start().await;
    let (mut ws, _) = handshake(&srv.ws_url()).await;
    ws.send(Message::Binary(vec![0u8; MAX_CLIENT_MESSAGE_BYTES + 1].into())).await.unwrap();
    expect_error(&mut ws, ErrorCode::MessageTooLarge).await;
    expect_closed(&mut ws).await;
    srv.stop().await;
}

#[tokio::test]
async fn rejects_invalid_input_values_and_keeps_session() {
    let srv = TestServer::start().await;
    let (mut ws, w) = handshake(&srv.ws_url()).await;
    let bad = ClientMessage::Input(Input {
        seq: 1,
        move_x: f32::NAN,
        move_z: 0.0,
        yaw: 0.0,
        jump: false,
        sprint: false,
        interact: false,
        talk: false,
    });
    send(&mut ws, &bad).await;
    expect_error(&mut ws, ErrorCode::InvalidInput).await;
    let bad = ClientMessage::Input(Input {
        seq: 2,
        move_x: 5.0,
        move_z: 0.0,
        yaw: 0.0,
        jump: false,
        sprint: false,
        interact: false,
        talk: false,
    });
    send(&mut ws, &bad).await;
    // Valid input still works and is acknowledged.
    send(&mut ws, &input(3, 1.0)).await;
    let s = snapshot_until(&mut ws, |s| s.ack_seq == 3).await;
    assert!(s.entities.iter().any(|e| e.id == w.entity_id));
    srv.stop().await;
}

#[tokio::test]
async fn rate_limits_input_floods() {
    let srv = TestServer::start().await;
    let (mut ws, _) = handshake(&srv.ws_url()).await;
    for seq in 1..=100 {
        send(&mut ws, &input(seq, 1.0)).await;
    }
    expect_error(&mut ws, ErrorCode::RateLimited).await;
    srv.stop().await;
}

#[tokio::test]
async fn ping_pong_and_handshake_rules() {
    let srv = TestServer::start().await;
    // Input before hello is a protocol violation.
    let mut ws = connect(&srv.ws_url()).await;
    send(&mut ws, &input(1, 1.0)).await;
    expect_error(&mut ws, ErrorCode::ProtocolViolation).await;
    // Ping after handshake answers with the same nonce.
    let (mut ws, _) = handshake(&srv.ws_url()).await;
    send(&mut ws, &ClientMessage::Ping(Ping { nonce: 4242 })).await;
    loop {
        match recv(&mut ws).await {
            Some(ServerMessage::Pong(p)) => {
                assert_eq!(p.nonce, 4242);
                break;
            }
            Some(_) => continue,
            None => panic!("closed before pong"),
        }
    }
    srv.stop().await;
}

#[tokio::test]
async fn rejects_disallowed_origin() {
    let srv = TestServer::start().await;
    let mut req = srv.ws_url().into_client_request().unwrap();
    req.headers_mut().insert("Origin", "http://evil.example".parse().unwrap());
    let err = tokio_tungstenite::connect_async(req).await.expect_err("should be rejected");
    assert!(err.to_string().contains("403"), "{err}");

    let mut req = srv.ws_url().into_client_request().unwrap();
    req.headers_mut().insert("Origin", "http://localhost:5173".parse().unwrap());
    assert!(tokio_tungstenite::connect_async(req).await.is_ok());
    srv.stop().await;
}

#[tokio::test]
async fn serves_generated_map_and_collides_with_it() {
    let srv = TestServer::start_with(WorldChoice::Map("mirpur10".into())).await;
    let base = format!("http://{}", srv.addr);
    let cfg: serde_json::Value =
        serde_json::from_str(&reqwest::get(format!("{base}/api/v1/config")).await.unwrap().text().await.unwrap())
            .unwrap();
    assert_eq!(cfg["world"]["name"], "mirpur10");
    let manifest_url = cfg["world"]["map"]["manifestUrl"].as_str().unwrap().to_string();
    assert_eq!(manifest_url, "/maps/mirpur10/manifest.json");
    assert!(cfg["world"].get("prisms").is_none(), "prisms must not be in the public config");

    let manifest: MapManifest =
        serde_json::from_str(&reqwest::get(format!("{base}{manifest_url}")).await.unwrap().text().await.unwrap())
            .unwrap();
    let chunk = &manifest.chunks[0];
    let glb = reqwest::get(format!("{base}/maps/mirpur10/{}", chunk.render)).await.unwrap().bytes().await.unwrap();
    assert_eq!(&glb[..4], b"glTF");
    assert_eq!(game_world::sha256_hex(&glb), chunk.render_sha256);

    // Nothing outside the build directory is reachable.
    for path in [
        "/maps/mirpur10/../source/query.overpassql",
        "/maps/mirpur10/%2e%2e/source/query.overpassql",
        "/maps/other/manifest.json",
    ] {
        let status = reqwest::get(format!("{base}{path}")).await.unwrap().status();
        assert!(status == 404 || status == 400, "{path} -> {status}");
    }

    // A player spawned on the map sees a world snapshot.
    let (mut ws, w) = handshake(&srv.ws_url()).await;
    let s = snapshot_until(&mut ws, |s| s.entities.iter().any(|e| e.id == w.entity_id)).await;
    let me = s.entities.iter().find(|e| e.id == w.entity_id).unwrap();
    assert!(manifest
        .spawn_points
        .iter()
        .any(|p| (p.x - me.position.x).abs() < 0.5 && (p.z - me.position.z).abs() < 0.5));
    srv.stop().await;
}

#[tokio::test]
async fn players_cannot_walk_through_each_other() {
    let srv = TestServer::start().await;
    let (mut a, wa) = handshake(&srv.ws_url()).await;
    let (b, wb) = handshake(&srv.ws_url()).await;
    let both = |s: &Snapshot| s.entities.iter().filter(|e| e.kind == EntityKind::Player).count() == 2;
    let s = snapshot_until(&mut a, both).await;
    let pa = s.entities.iter().find(|e| e.id == wa.entity_id).unwrap().position;
    let pb = s.entities.iter().find(|e| e.id == wb.entity_id).unwrap().position;
    // Camera yaw so that "forward" points from A to B.
    let yaw = (-(pb.x - pa.x)).atan2(-(pb.z - pa.z));
    for seq in 1..=60 {
        send(
            &mut a,
            &ClientMessage::Input(Input {
                seq,
                move_x: 0.0,
                move_z: 1.0,
                yaw,
                jump: false,
                sprint: true,
                interact: false,
                talk: false,
            }),
        )
        .await;
        tokio::time::sleep(Duration::from_millis(33)).await;
    }
    // Wait until the server has applied every input (older snapshots are still queued).
    let s = snapshot_until(&mut a, |s| s.ack_seq == 60).await;
    let pa = s.entities.iter().find(|e| e.id == wa.entity_id).unwrap().position;
    let pb2 = s.entities.iter().find(|e| e.id == wb.entity_id).unwrap().position;
    drop(b);
    let d = (pa.x - pb2.x).hypot(pa.z - pb2.z);
    assert!(d >= 0.69, "players overlap: {d}");
    // A really did walk up to B (it was ~8 m away).
    assert!(d < 1.5, "A never reached B: {d}");
    srv.stop().await;
}

#[tokio::test]
async fn enter_drive_and_exit_over_the_network() {
    let srv = TestServer::start().await;
    let (mut ws, w) = handshake(&srv.ws_url()).await;
    let s = snapshot_until(&mut ws, |s| s.entities.iter().any(|e| e.kind == EntityKind::Vehicle)).await;
    let me = s.entities.iter().find(|e| e.id == w.entity_id).unwrap().position;
    let car = s
        .entities
        .iter()
        .filter(|e| e.kind == EntityKind::Vehicle)
        .min_by(|a, b| {
            let d = |e: &EntityState| (e.position.x - me.x).hypot(e.position.z - me.z);
            d(a).total_cmp(&d(b))
        })
        .unwrap()
        .clone();
    let mut seq = 0u32;
    let drive = |seq: &mut u32, move_z: f32, yaw: f32, interact: bool| {
        *seq += 1;
        ClientMessage::Input(Input {
            seq: *seq,
            move_x: 0.0,
            move_z,
            yaw,
            jump: false,
            sprint: true,
            interact,
            talk: false,
        })
    };
    // Walk to the vehicle.
    let yaw = (-(car.position.x - me.x)).atan2(-(car.position.z - me.z));
    let dist = (car.position.x - me.x).hypot(car.position.z - me.z);
    let ticks = ((dist - 2.5).max(0.0) / 7.0 * 30.0).ceil() as u32 + 3;
    for _ in 0..ticks {
        send(&mut ws, &drive(&mut seq, 1.0, yaw, false)).await;
        tokio::time::sleep(Duration::from_millis(33)).await;
    }
    // Press E (then release) and wait for the seat.
    send(&mut ws, &drive(&mut seq, 0.0, yaw, true)).await;
    send(&mut ws, &drive(&mut seq, 0.0, yaw, false)).await;
    let seated =
        snapshot_until(&mut ws, |s| s.entities.iter().any(|e| e.id == w.entity_id && e.seat == Some(car.id))).await;
    let v = seated.entities.iter().find(|e| e.id == car.id).unwrap();
    assert_eq!(v.vehicle.unwrap().driver, Some(w.entity_id));
    // Drive forward for a second.
    let mut last = 0;
    for _ in 0..30 {
        send(&mut ws, &drive(&mut seq, 1.0, 0.0, false)).await;
        last = seq;
        tokio::time::sleep(Duration::from_millis(33)).await;
    }
    let moving = snapshot_until(&mut ws, |s| s.ack_seq == last).await;
    let v = moving.entities.iter().find(|e| e.id == car.id).unwrap();
    assert!(v.vehicle.unwrap().speed > 2.0, "car is moving: {:?}", v.vehicle);
    assert!((v.position.x - car.position.x).hypot(v.position.z - car.position.z) > 1.0);
    // Brake (holding brake past a stop would reverse), coast, then get out.
    for k in 0..45 {
        let throttle = if k < 15 { -1.0 } else { 0.0 };
        send(&mut ws, &drive(&mut seq, throttle, 0.0, false)).await;
        last = seq;
        tokio::time::sleep(Duration::from_millis(33)).await;
    }
    let _ = snapshot_until(&mut ws, |s| s.ack_seq == last).await;
    send(&mut ws, &drive(&mut seq, 0.0, 0.0, true)).await;
    let out = snapshot_until(&mut ws, |s| s.entities.iter().any(|e| e.id == w.entity_id && e.seat.is_none())).await;
    assert_eq!(out.entities.iter().find(|e| e.id == car.id).unwrap().vehicle.unwrap().driver, None);
    srv.stop().await;
}

#[tokio::test]
async fn ai_traffic_drives_past_players() {
    let srv = TestServer::start_with(WorldChoice::Map("mirpur10".into())).await;
    let (mut ws, _) = handshake(&srv.ws_url()).await;
    let first = next_snapshot(&mut ws).await;
    let ai = |s: &Snapshot| {
        s.entities.iter().filter(|e| e.vehicle.is_some_and(|v| v.ai && v.driver.is_none())).cloned().collect::<Vec<_>>()
    };
    let before = ai(&first);
    assert!(!before.is_empty(), "AI vehicles within the interest radius");
    let mut moved = false;
    for _ in 0..60 {
        let s = next_snapshot(&mut ws).await;
        for e in ai(&s) {
            if let Some(b) = before.iter().find(|b| b.id == e.id) {
                if (e.position.x - b.position.x).hypot(e.position.z - b.position.z) > 3.0 {
                    moved = true;
                }
            }
        }
        if moved {
            break;
        }
    }
    assert!(moved, "traffic moves");
    srv.stop().await;
}

#[tokio::test]
async fn pedestrians_and_the_clock_reach_clients() {
    let srv = TestServer::start_with(WorldChoice::Map("mirpur10".into())).await;
    let body = reqwest::get(srv.http("/api/v1/config")).await.unwrap().text().await.unwrap();
    let cfg: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(cfg["clock"]["dayLengthMs"], 48 * 60 * 1000);
    assert_eq!(cfg["clock"]["startMinute"], 8 * 60);
    let (mut ws, _) = handshake(&srv.ws_url()).await;
    let mut saw = false;
    for _ in 0..40 {
        let s = next_snapshot(&mut ws).await;
        if s.entities.iter().any(|e| e.kind == EntityKind::Npc && e.npc.is_some()) {
            saw = true;
            break;
        }
    }
    assert!(saw, "pedestrians near the spawn at 08:00");
    srv.stop().await;
}

#[tokio::test]
async fn talk_to_a_giver_and_take_a_job_over_the_network() {
    let srv = TestServer::start_config(ServerConfig {
        world: WorldChoice::Map("mirpur10".into()),
        traffic_vehicles: 0,
        npcs: 0,
        ..test_config()
    })
    .await;
    let (mut ws, welcome) = handshake(&srv.ws_url()).await;
    let first = next_snapshot(&mut ws).await;
    let me = first.entities.iter().find(|e| e.id == welcome.entity_id).unwrap().position;
    let giver = first
        .entities
        .iter()
        .filter(|e| e.npc.is_some_and(|n| n.giver))
        .min_by(|a, b| {
            let d = |e: &EntityState| (e.position.x - me.x).hypot(e.position.z - me.z);
            d(a).total_cmp(&d(b))
        })
        .expect("a giver near the spawn")
        .clone();
    assert!(giver.name.as_deref().is_some_and(|n| n.contains('(')));
    // Walk straight at the giver until within talking range.
    let mut seq = 0;
    let mut near = false;
    for _ in 0..400 {
        let s = next_snapshot(&mut ws).await;
        let p = s.entities.iter().find(|e| e.id == welcome.entity_id).unwrap().position;
        let (dx, dz) = (giver.position.x - p.x, giver.position.z - p.z);
        if dx.hypot(dz) < 2.2 {
            near = true;
            break;
        }
        seq += 1;
        let yaw = (-dx).atan2(-dz);
        send(&mut ws, &ClientMessage::Input(Input { seq, move_z: 0.6, yaw, ..Input::default() })).await;
    }
    assert!(near, "reached the giver");
    for talk in [true, false] {
        seq += 1;
        send(&mut ws, &ClientMessage::Input(Input { seq, talk, ..Input::default() })).await;
    }
    let offers = loop {
        match recv(&mut ws).await {
            Some(ServerMessage::Dialogue(d)) => break d.offers,
            Some(_) => continue,
            None => panic!("closed"),
        }
    };
    assert!(!offers.is_empty(), "offers");
    send(&mut ws, &ClientMessage::Mission(MissionCommand { action: MissionAction::Accept, offer: Some(offers[0].id) }))
        .await;
    let active = loop {
        match recv(&mut ws).await {
            Some(ServerMessage::Missions(m)) if m.active.is_some() => break m.active.unwrap(),
            Some(_) => continue,
            None => panic!("closed"),
        }
    };
    assert_eq!(active.title, offers[0].title);
    send(&mut ws, &ClientMessage::Mission(MissionCommand { action: MissionAction::Abandon, offer: None })).await;
    let notice = loop {
        match recv(&mut ws).await {
            Some(ServerMessage::MissionNotice(n)) => break n,
            Some(_) => continue,
            None => panic!("closed"),
        }
    };
    assert_eq!(notice.outcome, MissionOutcome::Abandoned);
    srv.stop().await;
}
