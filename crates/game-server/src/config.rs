use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use game_network::NetLimits;
use game_protocol::MAX_CLIENT_MESSAGE_BYTES;

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub bind: SocketAddr,
    pub tick_hz: u32,
    pub snapshot_hz: u32,
    /// Exact `Origin` values allowed to open `/ws` and read the API via CORS.
    pub allowed_origins: Vec<String>,
    pub max_connections: usize,
    pub max_input_rate: u32,
    pub world: WorldChoice,
    /// Directory containing `maps/<name>/build`.
    pub assets_dir: PathBuf,
    pub env: Environment,
    /// PostgreSQL URL. Without one, accounts are disabled (guests only).
    pub database_url: Option<Secret>,
    /// HMAC key for session tickets (≥ 32 bytes). Random per process if unset
    /// in development.
    pub auth_secret: Option<Secret>,
    pub allow_guests: bool,
    /// Mark the refresh cookie `Secure` (HTTPS only).
    pub cookie_secure: bool,
    /// Take the client IP for rate limits from `X-Forwarded-For`.
    pub trust_proxy: bool,
    /// Snapshot interest radius (m).
    pub interest_radius: f32,
    /// Serve `/metrics` (Prometheus text).
    pub metrics: bool,
    /// AI vehicles kept on the roads of maps with a lane graph.
    pub traffic_vehicles: usize,
    /// Most pedestrians outdoors at once on maps with a walk graph.
    pub npcs: usize,
    /// Real minutes per game day.
    pub day_minutes: u32,
    /// Game time (minute of day) when the server starts.
    pub clock_start_minute: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Environment {
    Development,
    Production,
}

/// A configuration value that must never be logged.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// Which world the server simulates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorldChoice {
    /// Hand-authored M01/M02 test yard.
    TestYard,
    /// Generated chunk map at `<assets>/maps/<name>/build`.
    Map(String),
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ConfigError {
    #[error("{var}: cannot parse {value:?}: {reason}")]
    Parse { var: &'static str, value: String, reason: String },
    #[error("{var} must be between {min} and {max}, got {value}")]
    Range { var: &'static str, value: u64, min: u64, max: u64 },
    #[error("GAME_SNAPSHOT_HZ ({snapshot}) must not exceed GAME_TICK_HZ ({tick})")]
    SnapshotFasterThanTick { snapshot: u32, tick: u32 },
    #[error("GAME_ALLOWED_ORIGINS entry {0:?} must look like scheme://host[:port] without a path")]
    BadOrigin(String),
    #[error("GAME_WORLD {0:?} must be `test-yard` or a map name of letters, digits, '-' or '_'")]
    BadWorld(String),
    #[error("GAME_AUTH_SECRET must be at least 32 bytes")]
    WeakSecret,
    #[error("GAME_ENV=production requires {0}")]
    Production(&'static str),
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([127, 0, 0, 1], 8080)),
            tick_hz: 30,
            snapshot_hz: 20,
            allowed_origins: vec!["http://localhost:5173".into(), "http://127.0.0.1:5173".into()],
            max_connections: 64,
            max_input_rate: 60,
            world: WorldChoice::Map("mirpur10".into()),
            assets_dir: PathBuf::from("assets"),
            env: Environment::Development,
            database_url: None,
            auth_secret: None,
            allow_guests: true,
            cookie_secure: false,
            trust_proxy: false,
            interest_radius: 160.0,
            metrics: true,
            traffic_vehicles: 40,
            npcs: 120,
            day_minutes: 48,
            clock_start_minute: 8 * 60,
        }
    }
}

fn parse_bool(var: &'static str, value: &str) -> Result<bool, ConfigError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(ConfigError::Parse { var, value: value.into(), reason: "expected true or false".into() }),
    }
}

fn parse_num(var: &'static str, value: &str, min: u64, max: u64) -> Result<u64, ConfigError> {
    let n: u64 = value.trim().parse().map_err(|e: std::num::ParseIntError| ConfigError::Parse {
        var,
        value: value.into(),
        reason: e.to_string(),
    })?;
    if n < min || n > max {
        return Err(ConfigError::Range { var, value: n, min, max });
    }
    Ok(n)
}

impl ServerConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    /// Build from an arbitrary variable source (testable).
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let mut c = Self::default();
        // The environment sets the defaults the other variables override.
        if let Some(v) = get("GAME_ENV") {
            c.env = match v.trim() {
                "development" | "dev" | "test" => Environment::Development,
                "production" | "prod" => Environment::Production,
                _ => {
                    return Err(ConfigError::Parse {
                        var: "GAME_ENV",
                        value: v,
                        reason: "expected development or production".into(),
                    })
                }
            };
        }
        if c.env == Environment::Production {
            c.allow_guests = false;
            c.cookie_secure = true;
            c.metrics = false;
        }
        let non_empty = |k: &str| get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        c.database_url = non_empty("DATABASE_URL").map(Secret);
        c.auth_secret = non_empty("GAME_AUTH_SECRET").map(Secret);
        if let Some(v) = get("GAME_ALLOW_GUESTS") {
            c.allow_guests = parse_bool("GAME_ALLOW_GUESTS", &v)?;
        }
        if let Some(v) = get("GAME_COOKIE_SECURE") {
            c.cookie_secure = parse_bool("GAME_COOKIE_SECURE", &v)?;
        }
        if let Some(v) = get("GAME_TRUST_PROXY") {
            c.trust_proxy = parse_bool("GAME_TRUST_PROXY", &v)?;
        }
        if let Some(v) = get("GAME_METRICS") {
            c.metrics = parse_bool("GAME_METRICS", &v)?;
        }
        if let Some(v) = get("GAME_TRAFFIC_VEHICLES") {
            c.traffic_vehicles = parse_num("GAME_TRAFFIC_VEHICLES", &v, 0, 500)? as usize;
        }
        if let Some(v) = get("GAME_NPCS") {
            c.npcs = parse_num("GAME_NPCS", &v, 0, 1000)? as usize;
        }
        if let Some(v) = get("GAME_DAY_MINUTES") {
            c.day_minutes = parse_num("GAME_DAY_MINUTES", &v, 1, 1440)? as u32;
        }
        if let Some(v) = get("GAME_CLOCK_START") {
            let bad =
                || ConfigError::Parse { var: "GAME_CLOCK_START", value: v.clone(), reason: "expected HH:MM".into() };
            let (h, m) = v.trim().split_once(':').ok_or_else(bad)?;
            let (h, m): (u16, u16) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
            if h > 23 || m > 59 {
                return Err(bad());
            }
            c.clock_start_minute = h * 60 + m;
        }
        if let Some(v) = get("GAME_INTEREST_RADIUS") {
            c.interest_radius = parse_num("GAME_INTEREST_RADIUS", &v, 20, 5000)? as f32;
        }
        if let Some(v) = get("GAME_BIND") {
            c.bind = v.trim().parse().map_err(|e: std::net::AddrParseError| ConfigError::Parse {
                var: "GAME_BIND",
                value: v.clone(),
                reason: e.to_string(),
            })?;
        }
        if let Some(v) = get("GAME_TICK_HZ") {
            c.tick_hz = parse_num("GAME_TICK_HZ", &v, 1, 240)? as u32;
        }
        if let Some(v) = get("GAME_SNAPSHOT_HZ") {
            c.snapshot_hz = parse_num("GAME_SNAPSHOT_HZ", &v, 1, 240)? as u32;
        }
        if let Some(v) = get("GAME_MAX_CONNECTIONS") {
            c.max_connections = parse_num("GAME_MAX_CONNECTIONS", &v, 1, 10_000)? as usize;
        }
        if let Some(v) = get("GAME_MAX_INPUT_RATE") {
            c.max_input_rate = parse_num("GAME_MAX_INPUT_RATE", &v, 1, 1000)? as u32;
        }
        if let Some(v) = get("GAME_WORLD") {
            let v = v.trim();
            c.world = if v == "test-yard" { WorldChoice::TestYard } else { WorldChoice::Map(v.to_string()) };
        }
        if let Some(v) = get("GAME_ASSETS_DIR") {
            c.assets_dir = PathBuf::from(v.trim());
        }
        if let Some(v) = get("GAME_ALLOWED_ORIGINS") {
            c.allowed_origins =
                v.split(',').map(|s| s.trim().trim_end_matches('/').to_string()).filter(|s| !s.is_empty()).collect();
        }
        c.validate()?;
        Ok(c)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.snapshot_hz > self.tick_hz {
            return Err(ConfigError::SnapshotFasterThanTick { snapshot: self.snapshot_hz, tick: self.tick_hz });
        }
        if let WorldChoice::Map(name) = &self.world {
            let ok = !name.is_empty()
                && name.len() <= 64
                && name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
            if !ok {
                return Err(ConfigError::BadWorld(name.clone()));
            }
        }
        if self.auth_secret.as_ref().is_some_and(|s| s.0.len() < 32) {
            return Err(ConfigError::WeakSecret);
        }
        if self.env == Environment::Production {
            if self.auth_secret.is_none() {
                return Err(ConfigError::Production("GAME_AUTH_SECRET"));
            }
            if self.database_url.is_none() {
                return Err(ConfigError::Production("DATABASE_URL"));
            }
            if self.allow_guests {
                return Err(ConfigError::Production("GAME_ALLOW_GUESTS=false (guest play is development-only)"));
            }
            if !self.cookie_secure {
                return Err(ConfigError::Production("GAME_COOKIE_SECURE=true"));
            }
            if self.allowed_origins.iter().any(|o| !o.starts_with("https://")) {
                return Err(ConfigError::Production("https:// origins in GAME_ALLOWED_ORIGINS"));
            }
        }
        for o in &self.allowed_origins {
            let ok = o.split_once("://").is_some_and(|(scheme, rest)| {
                matches!(scheme, "http" | "https") && !rest.is_empty() && !rest.contains('/')
            });
            if !ok {
                return Err(ConfigError::BadOrigin(o.clone()));
            }
        }
        Ok(())
    }

    pub fn net_limits(&self) -> NetLimits {
        NetLimits {
            max_message_bytes: MAX_CLIENT_MESSAGE_BYTES,
            max_input_rate: self.max_input_rate,
            handshake_timeout: Duration::from_secs(5),
            ..NetLimits::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn from(pairs: &[(&str, &str)]) -> Result<ServerConfig, ConfigError> {
        let m: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        ServerConfig::from_lookup(|k| m.get(k).cloned())
    }

    #[test]
    fn defaults_match_spec() {
        let c = from(&[]).unwrap();
        assert_eq!(c.bind.to_string(), "127.0.0.1:8080");
        assert_eq!((c.tick_hz, c.snapshot_hz, c.max_input_rate), (30, 20, 60));
        assert_eq!(c.world, WorldChoice::Map("mirpur10".into()));
        let c = from(&[("GAME_WORLD", "test-yard"), ("GAME_ASSETS_DIR", "/srv/assets")]).unwrap();
        assert_eq!((c.world, c.assets_dir), (WorldChoice::TestYard, PathBuf::from("/srv/assets")));
    }

    #[test]
    fn parses_env() {
        let c = from(&[
            ("GAME_BIND", "0.0.0.0:9000"),
            ("GAME_TICK_HZ", "60"),
            ("GAME_SNAPSHOT_HZ", "30"),
            ("GAME_ALLOWED_ORIGINS", "http://a.test:5173/, https://b.test"),
        ])
        .unwrap();
        assert_eq!(c.bind.port(), 9000);
        assert_eq!(c.allowed_origins, vec!["http://a.test:5173", "https://b.test"]);
    }

    #[test]
    fn rejects_bad_values() {
        assert!(matches!(from(&[("GAME_TICK_HZ", "fast")]), Err(ConfigError::Parse { .. })));
        assert!(matches!(from(&[("GAME_TICK_HZ", "0")]), Err(ConfigError::Range { .. })));
        assert!(matches!(
            from(&[("GAME_TICK_HZ", "20"), ("GAME_SNAPSHOT_HZ", "30")]),
            Err(ConfigError::SnapshotFasterThanTick { .. })
        ));
        assert!(matches!(from(&[("GAME_ALLOWED_ORIGINS", "localhost:5173")]), Err(ConfigError::BadOrigin(_))));
        assert!(matches!(from(&[("GAME_BIND", "nope")]), Err(ConfigError::Parse { .. })));
        assert!(matches!(from(&[("GAME_WORLD", "../etc")]), Err(ConfigError::BadWorld(_))));
        assert!(matches!(from(&[("GAME_AUTH_SECRET", "short")]), Err(ConfigError::WeakSecret)));
        assert!(matches!(from(&[("GAME_ALLOW_GUESTS", "maybe")]), Err(ConfigError::Parse { .. })));
        assert!(matches!(from(&[("GAME_ENV", "staging")]), Err(ConfigError::Parse { .. })));
        assert!(matches!(from(&[("GAME_INTEREST_RADIUS", "5")]), Err(ConfigError::Range { .. })));
        assert!(matches!(from(&[("GAME_TRAFFIC_VEHICLES", "900")]), Err(ConfigError::Range { .. })));
        assert_eq!(from(&[("GAME_TRAFFIC_VEHICLES", "0")]).unwrap().traffic_vehicles, 0);
        assert_eq!(from(&[("GAME_CLOCK_START", "18:30")]).unwrap().clock_start_minute, 18 * 60 + 30);
        for bad in ["25:00", "7", "ab:cd", "12:60"] {
            assert!(matches!(from(&[("GAME_CLOCK_START", bad)]), Err(ConfigError::Parse { .. })), "{bad}");
        }
        assert!(matches!(from(&[("GAME_DAY_MINUTES", "0")]), Err(ConfigError::Range { .. })));
    }

    #[test]
    fn development_defaults_allow_guests() {
        let c = from(&[]).unwrap();
        assert_eq!(c.env, Environment::Development);
        assert!(c.allow_guests && !c.cookie_secure && c.metrics);
        assert_eq!((c.database_url, c.auth_secret), (None, None));
        assert_eq!(c.interest_radius, 160.0);
    }

    #[test]
    fn production_is_locked_down() {
        let secret = "s".repeat(32);
        let base = [
            ("GAME_ENV", "production"),
            ("GAME_AUTH_SECRET", secret.as_str()),
            ("DATABASE_URL", "postgres://u:p@db/hd"),
            ("GAME_ALLOWED_ORIGINS", "https://play.example"),
        ];
        let c = from(&base).unwrap();
        assert!(!c.allow_guests && c.cookie_secure && !c.metrics);
        assert_eq!(format!("{:?}", c.database_url), "Some(Secret(<redacted>))");
        for missing in ["GAME_AUTH_SECRET", "DATABASE_URL"] {
            let pairs: Vec<_> = base.iter().copied().filter(|(k, _)| *k != missing).collect();
            assert!(matches!(from(&pairs), Err(ConfigError::Production(_))), "{missing}");
        }
        let mut guests = base.to_vec();
        guests.push(("GAME_ALLOW_GUESTS", "true"));
        assert!(matches!(from(&guests), Err(ConfigError::Production(_))));
        let mut insecure = base.to_vec();
        insecure.push(("GAME_COOKIE_SECURE", "false"));
        assert!(matches!(from(&insecure), Err(ConfigError::Production(_))));
        let mut http = base.to_vec();
        http[3] = ("GAME_ALLOWED_ORIGINS", "http://play.example");
        assert!(matches!(from(&http), Err(ConfigError::Production(_))));
    }
}
