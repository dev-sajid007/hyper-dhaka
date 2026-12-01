//! Axum gateway wiring: HTTP endpoints, WebSocket upgrade and the simulation
//! thread lifecycle.

mod auth;
mod config;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use axum::extract::{State, WebSocketUpgrade};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::routing::post;
use axum::{Json, Router};
use game_auth::TicketKey;
use game_core::{spawn_simulation, SimClient, SimConfig, SimThread};
use game_network::{run_connection, Authenticator, NetLimits};
use game_protocol::{AuthConfig, PublicConfig, MAX_CLIENT_MESSAGE_BYTES, PROTOCOL_VERSION};
use game_storage::Store;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::ServeDir;
use tower_http::trace::TraceLayer;

use crate::auth::{AuthOptions, AuthService};
pub use config::{ConfigError, Environment, Secret, ServerConfig, WorldChoice};

/// Transport-level frame cap. Kept above the protocol limit so oversized
/// messages get an explicit `message_too_large` error before the close.
const TRANSPORT_MAX_MESSAGE_BYTES: usize = 64 * 1024;

#[derive(Clone)]
struct AppState {
    sim: SimClient,
    limits: NetLimits,
    public: Arc<PublicConfig>,
    allowed_origins: Arc<Vec<String>>,
    connections: Arc<Semaphore>,
    auth: Arc<AuthService>,
    authenticator: Authenticator,
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("invalid configuration: {0}")]
    Config(#[from] ConfigError),
    #[error("invalid world: {0}")]
    World(#[from] game_world::WorldError),
    #[error("cannot load map: {0}")]
    Map(#[from] game_world::MapError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("database: {0}")]
    Storage(#[from] game_storage::StoreError),
}

/// A started server: the bound HTTP listener plus the simulation thread.
pub struct Server {
    pub addr: SocketAddr,
    listener: TcpListener,
    router: Router,
    sim_thread: SimThread,
}

impl Server {
    pub async fn bind(config: ServerConfig) -> Result<Self, StartError> {
        config.validate()?;
        let movement = game_player::default_movement();
        let mut traffic = None;
        let mut walk = None;
        let (world, map_dir) = match &config.world {
            WorldChoice::TestYard => (game_world::test_map(), None),
            WorldChoice::Map(name) => {
                let dir = config.assets_dir.join("maps").join(name).join("build");
                let map = game_world::load_map(&dir)?;
                tracing::info!(
                    map = %name,
                    chunks = map.manifest.chunks.len(),
                    prisms = map.prisms.len(),
                    osm = %map.manifest.source.osm_timestamp,
                    "loaded map"
                );
                traffic = map.traffic.clone().map(Arc::new);
                walk = map.walk.clone().map(Arc::new);
                (map.world_config(&format!("/maps/{name}")), Some((name.clone(), dir)))
            }
        };
        game_world::validate(&world, movement.capsule_radius)?;

        let store = match &config.database_url {
            Some(url) => {
                let store = Store::connect(&url.0, 16).await?;
                tracing::info!("database connected, migrations applied; accounts enabled");
                Some(store)
            }
            None => {
                tracing::warn!("DATABASE_URL not set: accounts disabled, guests only");
                None
            }
        };
        let key = match &config.auth_secret {
            Some(secret) => TicketKey::new(secret.0.as_bytes()),
            None => {
                tracing::warn!("GAME_AUTH_SECRET not set: using a random key; tickets do not survive restarts");
                TicketKey::random()
            }
        };
        let auth = Arc::new(AuthService::new(AuthOptions {
            store,
            key,
            guests: config.allow_guests,
            cookie_secure: config.cookie_secure,
            trust_proxy: config.trust_proxy,
        }));
        if let Some(store) = auth.store().cloned() {
            tokio::spawn(async move {
                let mut every = tokio::time::interval(std::time::Duration::from_secs(3600));
                loop {
                    every.tick().await;
                    match store.purge_expired().await {
                        Ok(n) if n > 0 => tracing::info!(purged = n, "expired refresh tokens removed"),
                        Ok(_) => {}
                        Err(e) => tracing::warn!("refresh token purge failed: {e}"),
                    }
                }
            });
        }

        // Finished missions of signed-in players go to the database off the
        // simulation thread; results are idempotent by mission id.
        let mission_sink = auth.store().cloned().map(|store| {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<game_mission::MissionRecord>();
            tokio::spawn(async move {
                while let Some(r) = rx.recv().await {
                    let Ok(user) = r.player.parse::<uuid::Uuid>() else { continue };
                    let kind = match r.kind {
                        game_protocol::MissionKind::Delivery => "delivery",
                        game_protocol::MissionKind::Passenger => "passenger",
                        game_protocol::MissionKind::Errand => "errand",
                    };
                    let outcome = match r.outcome {
                        game_protocol::MissionOutcome::Completed => "completed",
                        game_protocol::MissionOutcome::Failed => "failed",
                        game_protocol::MissionOutcome::Abandoned => "abandoned",
                    };
                    let duration = r.finished_ms.saturating_sub(r.started_ms);
                    if let Err(e) = store.record_mission(&r.id, user, kind, outcome, r.paid, duration).await {
                        tracing::error!(mission = %r.id, "could not record mission: {e}");
                    }
                }
            });
            tx
        });
        // The catalogue: in the public config, and in the database for the
        // inventory foreign keys.
        let catalog = game_economy::catalog();
        if let Some(store) = auth.store() {
            let rows: Vec<(String, String, String, u32)> = catalog
                .iter()
                .map(|i| {
                    let kind = match i.kind {
                        game_protocol::ItemKind::Food => "food",
                        game_protocol::ItemKind::Shirt => "shirt",
                        game_protocol::ItemKind::Trousers => "trousers",
                        game_protocol::ItemKind::Vehicle => "vehicle",
                    };
                    (i.id.clone(), i.name.clone(), kind.to_string(), i.price)
                })
                .collect();
            store.sync_items(&rows).await?;
        }
        // Economy changes of signed-in players, applied in order and
        // idempotently (ledger keys) off the simulation thread.
        let economy_sink = auth.store().cloned().map(|store| {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<game_core::EconomyWrite>();
            tokio::spawn(async move {
                while let Some(w) = rx.recv().await {
                    if let Err(e) = write_economy(&store, w).await {
                        tracing::error!("economy write failed: {e}");
                    }
                }
            });
            tx
        });
        let sim_config = SimConfig {
            tick_hz: config.tick_hz,
            snapshot_hz: config.snapshot_hz,
            interest_radius: config.interest_radius,
            traffic,
            traffic_vehicles: config.traffic_vehicles,
            mission_sink,
            economy_sink,
            walk,
            npcs: config.npcs,
            clock: game_protocol::GameClock {
                day_length_ms: config.day_minutes * 60 * 1000,
                start_minute: config.clock_start_minute,
            },
            ..SimConfig::default()
        };
        let (sim, sim_thread) = spawn_simulation(&world, movement.clone(), sim_config)?;

        let clock = game_protocol::GameClock {
            day_length_ms: config.day_minutes * 60 * 1000,
            start_minute: config.clock_start_minute,
        };
        let public = PublicConfig {
            protocol_version: PROTOCOL_VERSION,
            tick_rate: config.tick_hz as u16,
            snapshot_rate: config.snapshot_hz as u16,
            max_input_rate: u16::try_from(config.max_input_rate).unwrap_or(u16::MAX),
            max_message_bytes: MAX_CLIENT_MESSAGE_BYTES as u32,
            movement,
            vehicles: game_vehicle::all_specs(),
            auth: AuthConfig { accounts: auth.accounts(), guests: auth.guests() },
            clock,
            catalog,
            world,
        };
        let state = AppState {
            sim,
            limits: config.net_limits(),
            public: Arc::new(public),
            allowed_origins: Arc::new(config.allowed_origins.clone()),
            connections: Arc::new(Semaphore::new(config.max_connections)),
            authenticator: auth.authenticator(),
            auth,
        };
        let router = router(state, &config.allowed_origins, map_dir, config.metrics);
        let listener = TcpListener::bind(config.bind).await?;
        let addr = listener.local_addr()?;
        Ok(Self { addr, listener, router, sim_thread })
    }

    /// Serve until `shutdown` resolves, then stop the simulation.
    pub async fn run(self, shutdown: impl std::future::Future<Output = ()> + Send + 'static) -> std::io::Result<()> {
        tracing::info!(addr = %self.addr, "listening");
        let app = self.router.into_make_service_with_connect_info::<SocketAddr>();
        let result = axum::serve(self.listener, app).with_graceful_shutdown(shutdown).await;
        // Joining the simulation thread blocks; do it off the async workers.
        let thread = self.sim_thread;
        let _ = tokio::task::spawn_blocking(move || thread.shutdown()).await;
        result
    }
}

fn router(state: AppState, origins: &[String], map_dir: Option<(String, PathBuf)>, metrics: bool) -> Router {
    let allowed: Vec<HeaderValue> = origins.iter().filter_map(|o| HeaderValue::from_str(o).ok()).collect();
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(allowed))
        .allow_methods([Method::GET, Method::POST])
        .allow_headers([header::CONTENT_TYPE, header::AUTHORIZATION])
        .allow_credentials(true);
    let mut router = Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/api/v1/config", get(public_config))
        .route("/api/v1/auth/register", post(auth::register))
        .route("/api/v1/auth/login", post(auth::login))
        .route("/api/v1/auth/refresh", post(auth::refresh))
        .route("/api/v1/auth/logout", post(auth::logout))
        .route("/api/v1/auth/guest", post(auth::guest))
        .route("/api/v1/auth/me", get(auth::me))
        .route("/ws", get(ws_upgrade));
    if metrics {
        router = router.route("/metrics", get(metrics_text));
    }
    if let Some((name, dir)) = map_dir {
        // Only the active map's build directory is exposed (never `source/`
        // or anything above it). Chunk names are content-hashed.
        router = router.nest_service(&format!("/maps/{name}"), ServeDir::new(dir));
    }
    router.layer(cors).layer(TraceLayer::new_for_http()).with_state(state)
}

/// Apply one economy change to the database.
async fn write_economy(store: &Store, w: game_core::EconomyWrite) -> Result<(), game_storage::StoreError> {
    use game_economy::Op;
    use game_storage::{Applied, LedgerOp};
    let (character, op) = match w {
        game_core::EconomyWrite::Checkpoint { character, pos, facing, stamina } => {
            let Ok(id) = character.parse() else { return Ok(()) };
            return store.checkpoint(id, [pos.x, pos.y, pos.z], facing, stamina).await;
        }
        game_core::EconomyWrite::Op { character, op } => (character, op),
    };
    let Ok(id) = character.parse::<uuid::Uuid>() else { return Ok(()) };
    let ledger =
        |key: String, delta: i64, reason: String| LedgerOp { key, delta, reason, add_item: None, vehicle: None };
    let as_i64 = |v: u64| i64::try_from(v).unwrap_or(i64::MAX);
    let op = match op {
        Op::Purchase { key, item, qty, cost } => LedgerOp {
            add_item: Some((item.clone(), qty)),
            ..ledger(key, -as_i64(cost), format!("bought {qty} × {item}"))
        },
        Op::VehicleBought { key, vehicle, model, colour, cost } => {
            let Ok(vid) = uuid::Uuid::parse_str(&vehicle) else { return Ok(()) };
            let m = match model {
                game_protocol::VehicleModel::Car => "car",
                game_protocol::VehicleModel::Cng => "cng",
                game_protocol::VehicleModel::Bus => "bus",
            };
            LedgerOp { vehicle: Some((vid, m.into(), colour)), ..ledger(key, -as_i64(cost), format!("bought a {m}")) }
        }
        Op::Credit { key, amount, reason } => ledger(key, as_i64(amount), reason),
        Op::Debit { key, amount, reason } => ledger(key, -as_i64(amount), reason),
        Op::Consume { item, .. } => {
            store.consume_item(id, &item).await?;
            return Ok(());
        }
        Op::Equip { outfit } => {
            return store.set_outfit(id, outfit.shirt.as_deref(), outfit.trousers.as_deref()).await;
        }
    };
    match store.apply_ledger(id, &op).await? {
        Applied::Done { .. } | Applied::Duplicate => {}
        Applied::Insufficient => tracing::error!(character = %id, key = %op.key, "ledger refused an overdraft"),
    }
    Ok(())
}

async fn healthz() -> &'static str {
    "ok"
}

async fn readyz(State(s): State<AppState>) -> Response {
    if let Some(store) = s.auth.store() {
        if !store.ping().await {
            return (StatusCode::SERVICE_UNAVAILABLE, "database unavailable").into_response();
        }
    }
    if s.sim.is_ready() {
        (StatusCode::OK, "ready").into_response()
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "simulation not running").into_response()
    }
}

async fn public_config(State(s): State<AppState>) -> Json<PublicConfig> {
    Json((*s.public).clone())
}

/// Simulation counters in Prometheus text format (development by default).
async fn metrics_text(State(s): State<AppState>) -> Response {
    let m = s.sim.metrics();
    let load = |a: &std::sync::atomic::AtomicU64| a.load(Ordering::Relaxed);
    let rows = [
        ("hd_tick", "gauge", load(&m.tick)),
        ("hd_players", "gauge", load(&m.players)),
        ("hd_connections", "gauge", load(&m.connections)),
        ("hd_last_snapshot_bytes", "gauge", load(&m.last_snapshot_bytes)),
        ("hd_snapshot_bytes_total", "counter", load(&m.snapshot_bytes_total)),
        ("hd_snapshot_entities_sent", "gauge", load(&m.snapshot_entities_sent)),
        ("hd_tick_us_total", "counter", load(&m.tick_us_total)),
        ("hd_tick_us_max", "gauge", load(&m.tick_us_max)),
        ("hd_broadcast_us_total", "counter", load(&m.broadcast_us_total)),
        ("hd_broadcasts_total", "counter", load(&m.broadcasts)),
        ("hd_inputs_accepted_total", "counter", load(&m.inputs_accepted)),
        ("hd_inputs_rejected_total", "counter", load(&m.inputs_rejected)),
        ("hd_inputs_dropped_total", "counter", load(&m.inputs_dropped_queue_full)),
        ("hd_slow_consumer_kicks_total", "counter", load(&m.slow_consumer_kicks)),
        ("hd_ticks_dropped_total", "counter", load(&m.ticks_dropped)),
        ("hd_collision_recoveries_total", "counter", load(&m.collision_recoveries)),
        ("hd_sessions_replaced_total", "counter", load(&m.sessions_replaced)),
        ("hd_auth_rejected_total", "counter", load(&m.auth_rejected)),
        ("hd_traffic_vehicles", "gauge", load(&m.traffic_vehicles)),
        ("hd_npcs", "gauge", load(&m.npcs)),
    ];
    let mut out = String::new();
    for (name, kind, v) in rows {
        out.push_str(&format!("# TYPE {name} {kind}\n{name} {v}\n"));
    }
    ([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], out).into_response()
}

async fn ws_upgrade(State(s): State<AppState>, headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    // Browsers always send Origin; reject cross-site pages. Clients without
    // Origin (bots, tools) still need a valid ticket in their hello.
    if let Some(origin) = headers.get(header::ORIGIN) {
        let ok = origin.to_str().is_ok_and(|o| s.allowed_origins.iter().any(|a| a == o));
        if !ok {
            tracing::warn!(origin = ?origin, "rejected websocket origin");
            return (StatusCode::FORBIDDEN, "origin not allowed").into_response();
        }
    }
    if !s.sim.is_ready() {
        return (StatusCode::SERVICE_UNAVAILABLE, "simulation not running").into_response();
    }
    let Ok(permit) = s.connections.clone().try_acquire_owned() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "server full").into_response();
    };
    let sim = s.sim.clone();
    let limits = s.limits.clone();
    let authenticator = s.authenticator.clone();
    ws.max_message_size(TRANSPORT_MAX_MESSAGE_BYTES).max_frame_size(TRANSPORT_MAX_MESSAGE_BYTES).on_upgrade(
        move |socket| async move {
            let metrics = sim.metrics().clone();
            metrics.connections.fetch_add(1, Ordering::Relaxed);
            run_connection(socket, sim, limits, authenticator).await;
            metrics.connections.fetch_sub(1, Ordering::Relaxed);
            drop(permit);
        },
    )
}
