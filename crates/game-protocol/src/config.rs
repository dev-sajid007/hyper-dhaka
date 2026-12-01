use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{AuthConfig, MapRef, Prism, Vec3, VehicleSpawn, VehicleSpec};

/// Axis-aligned static box.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Obstacle {
    pub center: Vec3,
    pub half_extents: Vec3,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorldConfig {
    pub name: String,
    /// Ground plane spans `[-groundHalfExtent, groundHalfExtent]` on X and Z, top at y = 0.
    pub ground_half_extent: f32,
    pub obstacles: Vec<Obstacle>,
    pub spawn_points: Vec<Vec3>,
    /// Streamed chunk map, if this world has one. Clients load its prisms
    /// per chunk for prediction and rendering.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub map: Option<MapRef>,
    /// All map prism colliders, held by the server. Not serialised: clients
    /// stream them per chunk instead.
    #[serde(skip)]
    #[ts(skip)]
    pub prisms: Vec<Prism>,
    /// Parked vehicles placed at start (server-side; clients see vehicles in snapshots).
    #[serde(skip)]
    #[ts(skip)]
    pub vehicles: Vec<VehicleSpawn>,
}

/// Movement rules shared by the server simulation and client prediction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MovementConfig {
    pub walk_speed: f32,
    pub sprint_speed: f32,
    /// Horizontal acceleration towards the target velocity on the ground (m/s²).
    pub ground_acceleration: f32,
    /// Horizontal deceleration on the ground with no movement input (m/s²).
    pub ground_deceleration: f32,
    /// Horizontal acceleration while airborne (m/s²).
    pub air_acceleration: f32,
    /// Maximum facing turn rate (rad/s).
    pub turn_speed: f32,
    /// Highest ledge the character climbs without jumping (m).
    pub step_height: f32,
    pub jump_speed: f32,
    /// Downward acceleration, positive m/s².
    pub gravity: f32,
    pub max_fall_speed: f32,
    /// Character radius (collision footprint and avatar width).
    pub capsule_radius: f32,
    /// Half length of the straight middle section; total character height is
    /// `2 × (capsuleRadius + capsuleHalfHeight)`. The server collides with an
    /// upright cylinder of that height and radius.
    pub capsule_half_height: f32,
    /// Skin distance the character controller keeps from colliders.
    pub controller_offset: f32,
}

impl MovementConfig {
    /// Total capsule height.
    pub fn capsule_height(&self) -> f32 {
        2.0 * (self.capsule_radius + self.capsule_half_height)
    }
}

/// Body of `GET /api/v1/config`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PublicConfig {
    pub protocol_version: u16,
    pub tick_rate: u16,
    pub snapshot_rate: u16,
    pub max_input_rate: u16,
    pub max_message_bytes: u32,
    pub movement: MovementConfig,
    /// Handling specs for every vehicle model in the world.
    pub vehicles: Vec<VehicleSpec>,
    pub auth: AuthConfig,
    /// Time of day (derived from the server tick).
    pub clock: crate::GameClock,
    /// Everything shops sell.
    pub catalog: Vec<crate::ItemDef>,
    pub world: WorldConfig,
}
