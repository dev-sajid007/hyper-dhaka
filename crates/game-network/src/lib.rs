//! Realtime networking: WebSocket sessions (ticket-authenticated), protocol handshake, input
//! admission (validation, ordering, rate limits) and snapshot delivery.

mod connection;
mod gate;

pub use connection::{run_connection, Authenticator, NetLimits};
pub use gate::{Admission, InputGate, Throttle, TokenBucket};
