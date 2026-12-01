//! Realtime networking: WebSocket guest sessions, protocol handshake, input
//! admission (validation, ordering, rate limits) and snapshot delivery.

mod connection;
mod gate;

pub use connection::{run_connection, NetLimits};
pub use gate::{Admission, InputGate, Throttle, TokenBucket};
