use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::Vec3;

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
}

/// Movement rules shared by the server simulation and client prediction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MovementConfig {
    pub walk_speed: f32,
    pub sprint_speed: f32,
    pub jump_speed: f32,
    /// Downward acceleration, positive m/s².
    pub gravity: f32,
    pub max_fall_speed: f32,
    pub capsule_radius: f32,
    /// Half length of the capsule's straight segment.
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
    pub world: WorldConfig,
}
