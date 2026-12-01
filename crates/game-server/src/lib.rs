//! Axum gateway wiring: HTTP endpoints, WebSocket upgrade and the simulation
//! thread lifecycle.

mod config;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use axum::extract::{State, WebSocketUpgrade};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use game_core::{spawn_simulation, SimClient, SimConfig, SimThread};
use game_network::{run_connection, NetLimits};
use game_protocol::{PublicConfig, MAX_CLIENT_MESSAGE_BYTES, PROTOCOL_VERSION};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::ServeDir;
use tower_http::trace::TraceLayer;

pub use config::{ConfigError, ServerConfig, WorldChoice};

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
                (map.world_config(&format!("/maps/{name}")), Some((name.clone(), dir)))
            }
        };
        game_world::validate(&world, movement.capsule_radius)?;

        let sim_config = SimConfig { tick_hz: config.tick_hz, snapshot_hz: config.snapshot_hz, ..SimConfig::default() };
        let (sim, sim_thread) = spawn_simulation(&world, movement.clone(), sim_config)?;

        let public = PublicConfig {
            protocol_version: PROTOCOL_VERSION,
            tick_rate: config.tick_hz as u16,
            snapshot_rate: config.snapshot_hz as u16,
            max_input_rate: u16::try_from(config.max_input_rate).unwrap_or(u16::MAX),
            max_message_bytes: MAX_CLIENT_MESSAGE_BYTES as u32,
            movement,
            vehicles: game_vehicle::all_specs(),
            world,
        };
        let state = AppState {
            sim,
            limits: config.net_limits(),
            public: Arc::new(public),
            allowed_origins: Arc::new(config.allowed_origins.clone()),
            connections: Arc::new(Semaphore::new(config.max_connections)),
        };
        let router = router(state, &config.allowed_origins, map_dir);
        let listener = TcpListener::bind(config.bind).await?;
        let addr = listener.local_addr()?;
        Ok(Self { addr, listener, router, sim_thread })
    }

    /// Serve until `shutdown` resolves, then stop the simulation.
    pub async fn run(self, shutdown: impl std::future::Future<Output = ()> + Send + 'static) -> std::io::Result<()> {
        tracing::info!(addr = %self.addr, "listening");
        let result = axum::serve(self.listener, self.router).with_graceful_shutdown(shutdown).await;
        // Joining the simulation thread blocks; do it off the async workers.
        let thread = self.sim_thread;
        let _ = tokio::task::spawn_blocking(move || thread.shutdown()).await;
        result
    }
}

fn router(state: AppState, origins: &[String], map_dir: Option<(String, PathBuf)>) -> Router {
    let allowed: Vec<HeaderValue> = origins.iter().filter_map(|o| HeaderValue::from_str(o).ok()).collect();
    let cors = CorsLayer::new().allow_origin(AllowOrigin::list(allowed)).allow_methods([Method::GET]);
    let mut router = Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/api/v1/config", get(public_config))
        .route("/ws", get(ws_upgrade));
    if let Some((name, dir)) = map_dir {
        // Only the active map's build directory is exposed (never `source/`
        // or anything above it). Chunk names are content-hashed.
        router = router.nest_service(&format!("/maps/{name}"), ServeDir::new(dir));
    }
    router.layer(cors).layer(TraceLayer::new_for_http()).with_state(state)
}

async fn healthz() -> &'static str {
    "ok"
}

async fn readyz(State(s): State<AppState>) -> Response {
    if s.sim.is_ready() {
        (StatusCode::OK, "ready").into_response()
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "simulation not running").into_response()
    }
}

async fn public_config(State(s): State<AppState>) -> Json<PublicConfig> {
    Json((*s.public).clone())
}

async fn ws_upgrade(State(s): State<AppState>, headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    // Browsers always send Origin; reject cross-site pages. Non-browser
    // clients without Origin are allowed in guest development mode.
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
    ws.max_message_size(TRANSPORT_MAX_MESSAGE_BYTES).max_frame_size(TRANSPORT_MAX_MESSAGE_BYTES).on_upgrade(
        move |socket| async move {
            let metrics = sim.metrics().clone();
            metrics.connections.fetch_add(1, Ordering::Relaxed);
            run_connection(socket, sim, limits).await;
            metrics.connections.fetch_sub(1, Ordering::Relaxed);
            drop(permit);
        },
    )
}
