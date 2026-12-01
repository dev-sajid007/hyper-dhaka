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
        }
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
    }
}
