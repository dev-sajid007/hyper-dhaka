//! Authentication and interest management, end to end. The account tests
//! need PostgreSQL in `TEST_DATABASE_URL` and are skipped (with a notice)
//! without it; everything else runs everywhere.

mod common;

use common::*;
use game_protocol::*;
use game_server::{Secret, ServerConfig, WorldChoice};
use serde_json::json;

fn database() -> Option<Secret> {
    match std::env::var("TEST_DATABASE_URL") {
        Ok(url) => Some(Secret(url)),
        Err(_) => {
            eprintln!("TEST_DATABASE_URL not set; skipping account tests");
            None
        }
    }
}

fn unique(prefix: &str) -> String {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    format!("{prefix}_{}", n % 1_000_000_000_000)
}

fn cookie_value(set_cookie: &[String]) -> String {
    let c = set_cookie.iter().find(|c| c.starts_with("hd_refresh=")).expect("refresh cookie set");
    c.split(';').next().unwrap().to_string()
}

#[tokio::test]
async fn websocket_requires_a_valid_ticket() {
    let srv = TestServer::start().await;
    let cfg: serde_json::Value =
        serde_json::from_str(&reqwest::get(srv.http("/api/v1/config")).await.unwrap().text().await.unwrap()).unwrap();
    assert_eq!(cfg["auth"], json!({ "accounts": false, "guests": true }));

    for ticket in [None, Some("hd1.e30.AAAA"), Some("nonsense")] {
        let mut ws = connect(&srv.ws_url()).await;
        send(
            &mut ws,
            &ClientMessage::Hello(Hello { version: PROTOCOL_VERSION, session_ticket: ticket.map(Into::into) }),
        )
        .await;
        expect_error(&mut ws, ErrorCode::Unauthorized).await;
        expect_closed(&mut ws).await;
    }

    // A ticket signed by another server (another key) is refused too.
    let other = TestServer::start().await;
    let (_, foreign) = post_json(&other.http("/api/v1/auth/guest"), None).await;
    let mut ws = connect(&srv.ws_url()).await;
    let hello = Hello { version: PROTOCOL_VERSION, session_ticket: foreign["ticket"].as_str().map(Into::into) };
    send(&mut ws, &ClientMessage::Hello(hello)).await;
    expect_error(&mut ws, ErrorCode::Unauthorized).await;

    // Guests get a name and the guest flag.
    let (status, session) = post_json(&srv.http("/api/v1/auth/guest"), None).await;
    assert_eq!(status, 200);
    assert_eq!(session["user"]["guest"], true);
    assert_eq!(session["ticketExpiresInMs"], 600_000);
    let (_ws, welcome) = handshake_with(&srv.ws_url(), session["ticket"].as_str()).await;
    assert!(welcome.guest);
    assert_eq!(welcome.name, session["user"]["username"].as_str().unwrap());
    assert!(welcome.name.starts_with("guest-"));
    other.stop().await;
    srv.stop().await;
}

#[tokio::test]
async fn guests_can_be_disabled_and_accounts_need_a_database() {
    let srv = TestServer::start_config(ServerConfig { allow_guests: false, ..test_config() }).await;
    let (status, body) = post_json(&srv.http("/api/v1/auth/guest"), None).await;
    assert_eq!((status, body["code"].as_str()), (403, Some("guests_disabled")));
    let creds = json!({ "username": "rahim", "password": "correct horse" });
    let (status, body) = post_json(&srv.http("/api/v1/auth/register"), Some(creds)).await;
    assert_eq!((status, body["code"].as_str()), (503, Some("accounts_disabled")));
    srv.stop().await;
}

#[tokio::test]
async fn auth_posts_check_origin() {
    let srv = TestServer::start().await;
    let evil = reqwest::Client::new().post(srv.http("/api/v1/auth/guest")).header("origin", "http://evil.example");
    let (status, _, body) = request(evil, None).await;
    assert_eq!((status, body["code"].as_str()), (403, Some("origin_not_allowed")));
    let ok = reqwest::Client::new().post(srv.http("/api/v1/auth/guest")).header("origin", "http://localhost:5173");
    let res = ok.send().await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["access-control-allow-origin"], "http://localhost:5173");
    assert_eq!(res.headers()["access-control-allow-credentials"], "true");
    srv.stop().await;
}

#[tokio::test]
async fn account_lifecycle_over_http_and_websocket() {
    let Some(db) = database() else { return };
    let srv = TestServer::start_config(ServerConfig { database_url: Some(db), ..test_config() }).await;
    let client = reqwest::Client::new();
    let name = unique("Rahim");
    let creds = json!({ "username": name, "password": "correct horse" });

    // Validation.
    let (status, body) =
        post_json(&srv.http("/api/v1/auth/register"), Some(json!({"username": "x", "password": "correct horse"})))
            .await;
    assert_eq!((status, body["code"].as_str()), (400, Some("invalid_username")));
    let (status, body) =
        post_json(&srv.http("/api/v1/auth/register"), Some(json!({"username": name, "password": "short"}))).await;
    assert_eq!((status, body["code"].as_str()), (400, Some("invalid_password")));

    // Register: session + HttpOnly refresh cookie; never the token in the body.
    let (status, cookies, session) = request(client.post(srv.http("/api/v1/auth/register")), Some(creds.clone())).await;
    assert_eq!(status, 201, "{session}");
    assert_eq!(session["user"]["username"], name.as_str());
    assert_eq!(session["user"]["guest"], false);
    let set = cookies.iter().find(|c| c.starts_with("hd_refresh=")).unwrap();
    for attr in ["HttpOnly", "SameSite=Strict", "Path=/api/v1/auth", "Max-Age=2592000"] {
        assert!(set.contains(attr), "{set} lacks {attr}");
    }
    assert!(!session.to_string().contains(&cookie_value(&cookies)["hd_refresh=".len()..]));
    let (status, body) = post_json(
        &srv.http("/api/v1/auth/register"),
        Some(json!({"username": name.to_uppercase(), "password": "another pw"})),
    )
    .await;
    assert_eq!((status, body["code"].as_str()), (409, Some("username_taken")));

    // Login (case-insensitive username); wrong password is a generic 401.
    let (status, body) =
        post_json(&srv.http("/api/v1/auth/login"), Some(json!({"username": name, "password": "wrong horse"}))).await;
    assert_eq!((status, body["code"].as_str()), (401, Some("invalid_credentials")));
    let (status, body) = post_json(
        &srv.http("/api/v1/auth/login"),
        Some(json!({"username": unique("ghost"), "password": "wrong horse"})),
    )
    .await;
    assert_eq!((status, body["code"].as_str()), (401, Some("invalid_credentials")));
    let lower = json!({ "username": name.to_lowercase(), "password": "correct horse" });
    let (status, cookies, session) = request(client.post(srv.http("/api/v1/auth/login")), Some(lower)).await;
    assert_eq!(status, 200);
    let ticket = session["ticket"].as_str().unwrap().to_string();

    // /me with the ticket.
    let (status, _, me) = request(client.get(srv.http("/api/v1/auth/me")).bearer_auth(&ticket), None).await;
    assert_eq!((status, me["username"].as_str()), (200, Some(name.as_str())));
    let (status, _, _) = request(client.get(srv.http("/api/v1/auth/me")).bearer_auth("hd1.x.y"), None).await;
    assert_eq!(status, 401);

    // Refresh rotates the cookie; replaying the old one revokes everything.
    let c1 = cookie_value(&cookies);
    let (status, cookies, refreshed) =
        request(client.post(srv.http("/api/v1/auth/refresh")).header("cookie", &c1), None).await;
    assert_eq!(status, 200);
    assert_eq!(refreshed["user"]["id"], session["user"]["id"]);
    let c2 = cookie_value(&cookies);
    assert_ne!(c1, c2);
    // Two tabs refreshing at once: the second, moments later, still succeeds.
    let (status, _, _) = request(client.post(srv.http("/api/v1/auth/refresh")).header("cookie", &c1), None).await;
    assert_eq!(status, 200, "concurrent refresh within the grace window");
    // Later, a replay of c1 is theft.
    let store = game_storage::Store::connect(&std::env::var("TEST_DATABASE_URL").unwrap(), 2).await.unwrap();
    let token = &c1["hd_refresh=".len()..];
    sqlx::query("UPDATE refresh_tokens SET rotated_at = now() - interval '60 seconds' WHERE token_hash = $1")
        .bind(game_auth::refresh_hash(token).as_slice())
        .execute(store.pool())
        .await
        .unwrap();
    let (status, cookies, _) = request(client.post(srv.http("/api/v1/auth/refresh")).header("cookie", &c1), None).await;
    assert_eq!(status, 401, "replayed refresh token must be refused");
    assert!(cookies[0].contains("Max-Age=0"), "cookie cleared");
    let (status, _, _) = request(client.post(srv.http("/api/v1/auth/refresh")).header("cookie", &c2), None).await;
    assert_eq!(status, 401, "reuse detection revokes the successor too");

    // Logout revokes the family and clears the cookie.
    let (_, cookies, _) = request(client.post(srv.http("/api/v1/auth/login")), Some(creds.clone())).await;
    let c3 = cookie_value(&cookies);
    let (status, cleared, _) = request(client.post(srv.http("/api/v1/auth/logout")).header("cookie", &c3), None).await;
    assert_eq!(status, 204);
    assert!(cleared[0].starts_with("hd_refresh=;") && cleared[0].contains("Max-Age=0"));
    let (status, _, _) = request(client.post(srv.http("/api/v1/auth/refresh")).header("cookie", &c3), None).await;
    assert_eq!(status, 401);
    let (status, _, _) = request(client.post(srv.http("/api/v1/auth/refresh")), None).await;
    assert_eq!(status, 401, "no cookie");

    // WebSocket: an account session; a second login replaces the first.
    let (mut first, welcome) = handshake_with(&srv.ws_url(), Some(&ticket)).await;
    assert_eq!((welcome.name.as_str(), welcome.guest), (name.as_str(), false));
    let s = next_snapshot(&mut first).await;
    let me = s.entities.iter().find(|e| e.id == welcome.entity_id).unwrap();
    assert_eq!(me.name.as_deref(), Some(name.as_str()), "nameplate");
    let (_, _, again) = request(client.post(srv.http("/api/v1/auth/login")), Some(creds.clone())).await;
    let (mut second, w2) = handshake_with(&srv.ws_url(), again["ticket"].as_str()).await;
    expect_error(&mut first, ErrorCode::SessionReplaced).await;
    expect_closed(&mut first).await;
    let s = snapshot_until(&mut second, |s| !s.entities.iter().any(|e| e.id == welcome.entity_id)).await;
    assert_eq!(s.entities.iter().filter(|e| e.name.as_deref() == Some(name.as_str())).count(), 1);
    assert_ne!(w2.entity_id, welcome.entity_id);

    // Per-username login limit: 5 attempts, then 429 even with the right password.
    let mut codes = Vec::new();
    for _ in 0..6 {
        codes.push(
            post_json(&srv.http("/api/v1/auth/login"), Some(json!({"username": name, "password": "wrong horse"})))
                .await
                .0,
        );
    }
    assert!(codes.contains(&429), "{codes:?}");
    let (status, _) = post_json(&srv.http("/api/v1/auth/login"), Some(creds)).await;
    assert_eq!(status, 429);
    srv.stop().await;
}

/// With a 20 m interest radius on the real map, a client receives only
/// nearby entities: every entity it is sent is within 20 m, and parked
/// vehicles farther away are withheld.
#[tokio::test]
async fn snapshots_only_carry_nearby_entities() {
    let near = TestServer::start_config(ServerConfig {
        world: WorldChoice::Map("mirpur10".into()),
        interest_radius: 20.0,
        traffic_vehicles: 0,
        ..test_config()
    })
    .await;
    let far = TestServer::start_config(ServerConfig {
        world: WorldChoice::Map("mirpur10".into()),
        interest_radius: 5000.0,
        traffic_vehicles: 0,
        ..test_config()
    })
    .await;
    let (mut a, wa) = handshake(&near.ws_url()).await;
    let (mut b, _) = handshake(&far.ws_url()).await;
    let s_near = next_snapshot(&mut a).await;
    let s_all = next_snapshot(&mut b).await;
    let vehicles = |s: &Snapshot| s.entities.iter().filter(|e| e.kind == EntityKind::Vehicle).count();
    assert_eq!(vehicles(&s_all), 6, "large radius sees every parked vehicle");
    assert!(vehicles(&s_near) < 6, "far vehicles withheld: {}", vehicles(&s_near));
    let me = s_near.entities.iter().find(|e| e.id == wa.entity_id).expect("own entity always sent").position;
    for e in &s_near.entities {
        let d = ((e.position.x - me.x).powi(2) + (e.position.z - me.z).powi(2)).sqrt();
        assert!(d <= 20.0 + 1e-3, "entity {} at {d} m was sent", e.id);
    }
    near.stop().await;
    far.stop().await;
}

async fn missions_message(ws: &mut Ws) -> MissionState {
    for _ in 0..100 {
        match recv(ws).await {
            Some(ServerMessage::Missions(m)) => return m,
            Some(_) => continue,
            None => break,
        }
    }
    panic!("no missions message");
}

#[tokio::test]
async fn guests_get_mission_state_on_join() {
    let srv = TestServer::start_config(ServerConfig {
        world: WorldChoice::Map("mirpur10".into()),
        traffic_vehicles: 0,
        npcs: 0,
        ..test_config()
    })
    .await;
    let (mut ws, _) = handshake(&srv.ws_url()).await;
    let m = missions_message(&mut ws).await;
    assert_eq!((m.active, m.completed, m.earned), (None, 0, 0));
    srv.stop().await;
}

#[tokio::test]
async fn account_mission_totals_load_at_sign_in() {
    let Some(db) = database() else { return };
    let url = db.0.clone();
    let srv = TestServer::start_config(ServerConfig {
        database_url: Some(db),
        world: WorldChoice::Map("mirpur10".into()),
        traffic_vehicles: 0,
        npcs: 0,
        ..test_config()
    })
    .await;
    let name = unique("Jamal");
    let (status, session) =
        post_json(&srv.http("/api/v1/auth/register"), Some(json!({ "username": name, "password": "correct horse" })))
            .await;
    assert_eq!(status, 201);
    let user: uuid::Uuid = session["user"]["id"].as_str().unwrap().parse().unwrap();
    let store = game_storage::Store::connect(&url, 2).await.unwrap();
    store.record_mission(&unique("m"), user, "delivery", "completed", 90, 40_000).await.unwrap();
    store.record_mission(&unique("m"), user, "passenger", "failed", 0, 10_000).await.unwrap();
    let (mut ws, _) = handshake_with(&srv.ws_url(), session["ticket"].as_str()).await;
    let m = missions_message(&mut ws).await;
    assert_eq!((m.completed, m.earned), (1, 90));
    srv.stop().await;
}

async fn wallet_message(ws: &mut Ws) -> WalletState {
    for _ in 0..200 {
        match recv(ws).await {
            Some(ServerMessage::Wallet(w)) => return w,
            Some(_) => continue,
            None => break,
        }
    }
    panic!("no wallet message");
}

/// Walk straight towards `to` until within `r` metres.
async fn walk_near(ws: &mut Ws, me: u32, to: Vec3, r: f32, seq: &mut u32) -> Vec3 {
    for _ in 0..600 {
        let s = next_snapshot(ws).await;
        let p = s.entities.iter().find(|e| e.id == me).unwrap().position;
        let (dx, dz) = (to.x - p.x, to.z - p.z);
        if dx.hypot(dz) < r {
            return p;
        }
        *seq += 1;
        send(ws, &ClientMessage::Input(Input { seq: *seq, move_z: 0.7, yaw: (-dx).atan2(-dz), ..Input::default() }))
            .await;
    }
    panic!("could not reach {to:?}");
}

#[tokio::test]
async fn purchases_persist_and_players_resume_where_they_left() {
    let Some(db) = database() else { return };
    let url = db.0.clone();
    let config = ServerConfig {
        database_url: Some(db),
        world: WorldChoice::Map("mirpur10".into()),
        traffic_vehicles: 0,
        npcs: 0,
        ..test_config()
    };
    let srv = TestServer::start_config(config.clone()).await;
    let name = unique("Habib");
    let creds = json!({ "username": name, "password": "correct horse" });
    let (_, session) = post_json(&srv.http("/api/v1/auth/register"), Some(creds.clone())).await;
    let user: uuid::Uuid = session["user"]["id"].as_str().unwrap().parse().unwrap();
    let (mut ws, welcome) = handshake_with(&srv.ws_url(), session["ticket"].as_str()).await;
    let w = wallet_message(&mut ws).await;
    assert_eq!((w.balance, w.persistent), (500, true));

    let first = next_snapshot(&mut ws).await;
    let tea = first
        .entities
        .iter()
        .find(|e| e.name.as_deref() == Some("Tea stall"))
        .expect("tea stall near the spawn")
        .position;
    let mut seq = 0;
    let stood = walk_near(&mut ws, welcome.entity_id, tea, 2.2, &mut seq).await;
    for talk in [true, false] {
        seq += 1;
        send(&mut ws, &ClientMessage::Input(Input { seq, talk, ..Input::default() })).await;
    }
    loop {
        if let Some(ServerMessage::Shop(v)) = recv(&mut ws).await {
            assert!(v.items.contains(&"cha".to_string()));
            break;
        }
    }
    let buy = ShopCommand { action: ShopAction::Buy, item: Some("cha".into()), qty: Some(2), vehicle: None };
    send(&mut ws, &ClientMessage::Shop(buy)).await;
    let w = loop {
        let w = wallet_message(&mut ws).await;
        if w.balance < 500 {
            break w;
        }
    };
    assert_eq!(w.balance, 470);
    assert_eq!(w.inventory, vec![InventoryEntry { item: "cha".into(), qty: 2 }]);
    ws.close(None).await.unwrap();
    drop(ws);

    // The writer applies the purchase and the logout checkpoint.
    let store = game_storage::Store::connect(&url, 2).await.unwrap();
    let mut row = None;
    for _ in 0..50 {
        let c = store.load_or_create_character(user, 500).await.unwrap();
        if c.balance == 470 && c.state.is_some() {
            row = Some(c);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let last = store.load_or_create_character(user, 500).await.unwrap();
    let row = row.unwrap_or_else(|| panic!("purchase and checkpoint not persisted: {last:?}"));
    assert_eq!(row.inventory, vec![("cha".to_string(), 2)]);
    assert!(store.ledger_consistent(row.id).await.unwrap());

    // Back again: same wallet, standing where they left off.
    let (_, again) = post_json(&srv.http("/api/v1/auth/login"), Some(creds)).await;
    let (mut ws, welcome) = handshake_with(&srv.ws_url(), again["ticket"].as_str()).await;
    let w = wallet_message(&mut ws).await;
    assert_eq!((w.balance, w.inventory.len()), (470, 1));
    let s = next_snapshot(&mut ws).await;
    let p = s.entities.iter().find(|e| e.id == welcome.entity_id).unwrap().position;
    assert!((p.x - stood.x).hypot(p.z - stood.z) < 3.0, "resumed at {p:?}, left at {stood:?}");
    srv.stop().await;
}
