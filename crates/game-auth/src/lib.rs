//! Authentication primitives. No I/O: storage lives in `game-storage` and
//! HTTP in `game-server`.
//!
//! - Passwords: Argon2id (OWASP 2023 parameters: 19 MiB, t = 2, p = 1).
//! - Session tickets: `hd1.<payload>.<mac>`, base64url JSON claims signed
//!   with HMAC-SHA256; short-lived, presented once in the WebSocket `hello`.
//! - Refresh tokens: 256-bit random, stored only as SHA-256 hashes.

mod limiter;
mod password;
mod ticket;

pub use limiter::RateLimiter;
pub use password::{dummy_verify, hash_password, validate_password, validate_username, verify_password};
pub use ticket::{new_refresh_token, refresh_hash, Claims, TicketError, TicketKey, TICKET_TTL_MS};
