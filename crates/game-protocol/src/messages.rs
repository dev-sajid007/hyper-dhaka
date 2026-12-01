use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Player identifier, unique per server process. Fits in a JS safe integer.
pub type PlayerId = u32;
/// Replicated entity identifier, unique per server process.
pub type EntityId = u32;

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const ZERO: Vec3 = Vec3 { x: 0.0, y: 0.0, z: 0.0 };

    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    pub fn is_finite(&self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }
}

/// Unit quaternion (x, y, z, w).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Quat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Quat {
    pub const IDENTITY: Quat = Quat { x: 0.0, y: 0.0, z: 0.0, w: 1.0 };

    /// Rotation of `yaw` radians about +Y.
    pub fn from_yaw(yaw: f32) -> Self {
        let half = yaw * 0.5;
        Self { x: 0.0, y: half.sin(), z: 0.0, w: half.cos() }
    }
}

impl Default for Quat {
    fn default() -> Self {
        Self::IDENTITY
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum EntityKind {
    Player,
    Vehicle,
    /// Simulated pedestrian.
    Npc,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct EntityState {
    pub id: EntityId,
    pub kind: EntityKind,
    /// Feet position (bottom of the capsule).
    pub position: Vec3,
    pub rotation: Quat,
    pub velocity: Vec3,
    /// Present on vehicles.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub vehicle: Option<crate::VehicleInfo>,
    /// Present on players sitting in a vehicle: that vehicle's entity id.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub seat: Option<EntityId>,
    /// Display name, present on players.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub name: Option<String>,
    /// Present on NPCs.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub npc: Option<crate::NpcInfo>,
    /// Players' bought clothing (absent = default look).
    #[serde(default)]
    #[ts(optional = nullable)]
    pub outfit: Option<crate::Outfit>,
}

/// C→S, first message on a connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Hello {
    pub version: u16,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub session_ticket: Option<String>,
}

/// S→C, reply to a compatible `hello`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Welcome {
    pub version: u16,
    pub player_id: PlayerId,
    /// Entity controlled by this player.
    pub entity_id: EntityId,
    pub tick_rate: u16,
    pub snapshot_rate: u16,
    /// Display name of this session's player.
    pub name: String,
    pub guest: bool,
}

/// C→S, one input sample covering one fixed simulation step.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Input {
    /// Strictly increasing per connection, starting at 1.
    pub seq: u32,
    /// Strafe axis, −1 (left) … +1 (right).
    pub move_x: f32,
    /// Forward axis, −1 (back) … +1 (forward).
    pub move_z: f32,
    /// Camera yaw in radians about +Y (0 looks along −Z). Movement axes are
    /// relative to it; the server turns the character towards the result.
    pub yaw: f32,
    pub jump: bool,
    pub sprint: bool,
    /// Enter/exit a vehicle; acts on the false → true transition.
    #[serde(default)]
    pub interact: bool,
    /// Talk / use (F): givers, doors; acts on the false → true transition.
    #[serde(default)]
    pub talk: bool,
}

/// S→C, full world state at `tick`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Snapshot {
    pub tick: u32,
    /// Highest input `seq` from the receiving client applied by the server (0 = none).
    pub ack_seq: u32,
    pub entities: Vec<EntityState>,
    /// Entities despawned since the previous snapshot.
    pub removed: Vec<EntityId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ErrorCode {
    MalformedFrame,
    UnsupportedVersion,
    MessageTooLarge,
    InvalidInput,
    RateLimited,
    ProtocolViolation,
    HandshakeTimeout,
    SlowConsumer,
    ServerUnavailable,
    /// Missing, invalid or expired session ticket.
    Unauthorized,
    /// The same account connected again elsewhere.
    SessionReplaced,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ErrorMessage {
    pub code: ErrorCode,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Ping {
    pub nonce: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Pong {
    pub nonce: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
#[ts(export)]
pub enum ClientMessage {
    Hello(Hello),
    Input(Input),
    Ping(Ping),
    Mission(crate::MissionCommand),
    Shop(crate::ShopCommand),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
#[ts(export)]
pub enum ServerMessage {
    Welcome(Welcome),
    Snapshot(Snapshot),
    Error(ErrorMessage),
    Pong(Pong),
    Missions(crate::MissionState),
    Dialogue(crate::GiverDialogue),
    MissionNotice(crate::MissionNotice),
    Wallet(crate::WalletState),
    Shop(crate::ShopView),
    Toast(crate::Toast),
}
