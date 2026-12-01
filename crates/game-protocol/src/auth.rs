//! HTTP authentication contracts (JSON over `/api/v1/auth/*`).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Body of `POST /api/v1/auth/register` and `/login`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UserInfo {
    /// Account UUID, or `guest:<uuid>` for guests.
    pub id: String,
    pub username: String,
    pub guest: bool,
}

/// Response of register / login / refresh / guest. The refresh token is
/// delivered only as an HttpOnly cookie, never in this body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Session {
    pub user: UserInfo,
    /// Short-lived signed ticket for the WebSocket `hello`.
    pub ticket: String,
    /// Ticket lifetime from issue, in milliseconds.
    pub ticket_expires_in_ms: u32,
}

/// Error body of every non-2xx auth response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AuthError {
    /// Stable machine-readable code, e.g. `invalid_credentials`.
    pub code: String,
    pub message: String,
}

/// Auth capabilities advertised in `PublicConfig.auth`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AuthConfig {
    /// Register/login available (a database is configured).
    pub accounts: bool,
    /// Anonymous guest sessions allowed (development only in production setups).
    pub guests: bool,
}
