//! Vehicle contracts: models, handling specs, spawn points and the
//! per-entity vehicle state carried in snapshots.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{EntityId, Vec3};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum VehicleModel {
    /// Compact car.
    Car,
    /// CNG auto-rickshaw (three-wheeler).
    Cng,
    /// City bus.
    Bus,
}

/// Handling and size of a vehicle model. Shared by the server simulation and
/// client prediction (sent in `PublicConfig.vehicles`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct VehicleSpec {
    pub model: VehicleModel,
    /// Body length along the facing direction (m).
    pub length: f32,
    pub width: f32,
    pub height: f32,
    /// Distance between front and rear axles (m).
    pub wheelbase: f32,
    /// Forward top speed (m/s).
    pub max_speed: f32,
    pub max_reverse: f32,
    /// Throttle acceleration (m/s²).
    pub acceleration: f32,
    /// Service brake deceleration (m/s²).
    pub brake: f32,
    /// Coasting deceleration with no throttle (m/s²).
    pub drag: f32,
    pub handbrake: f32,
    /// Maximum front-wheel angle (rad).
    pub steer_max: f32,
    /// How fast the wheels turn towards the target angle (rad/s).
    pub steer_rate: f32,
}

/// A parked vehicle placed when the world starts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct VehicleSpawn {
    pub model: VehicleModel,
    /// Centre of the vehicle footprint on the ground.
    pub position: Vec3,
    /// Facing (radians about +Y, 0 faces −Z).
    pub yaw: f32,
}

/// Vehicle-specific part of an entity in a snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct VehicleInfo {
    pub model: VehicleModel,
    /// Player entity driving it, if any.
    #[ts(optional = nullable)]
    pub driver: Option<EntityId>,
    /// Current front-wheel angle (rad, positive = left).
    pub steer: f32,
    /// Signed speed along the facing direction (m/s).
    pub speed: f32,
    /// Driven by the traffic simulation.
    #[serde(default)]
    pub ai: bool,
    /// Brake lights on.
    #[serde(default)]
    pub brake: bool,
    /// Turn indicator: −1 left, 0 off, 1 right.
    #[serde(default)]
    pub indicator: i8,
    /// Paint colour of an owned vehicle (index into the client's palette).
    #[serde(default)]
    #[ts(optional = nullable)]
    pub colour: Option<u8>,
    /// Owned by a player: only they can drive it.
    #[serde(default)]
    pub owned: bool,
}
