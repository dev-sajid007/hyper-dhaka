//! Missions: offers from giver NPCs, the active job's stages, outcomes and
//! the player's commands. Missions are private to each player and every
//! decision (progress, rewards) is made by the server.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{EntityId, Vec3};

/// Longest text a client may send in a mission command (none today; guards
/// future fields).
pub const MAX_MISSION_OFFERS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum MissionKind {
    /// Carry a parcel to a door before the deadline.
    Delivery,
    /// Pick a passenger up in a vehicle and drive them somewhere.
    Passenger,
    /// Fetch shopping from the market and bring it back.
    Errand,
}

/// A job a giver offers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MissionOffer {
    pub id: u32,
    pub kind: MissionKind,
    pub title: String,
    pub summary: String,
    /// Taka paid on completion (before any on-time bonus).
    pub reward: u32,
    /// Straight-line distance of the job (m).
    pub distance_m: u32,
    #[ts(optional = nullable)]
    pub time_limit_s: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum StageGoal {
    /// Get within the radius.
    Reach,
    /// Press talk (F) within the radius, on foot.
    Interact,
    /// Stop a vehicle you drive within the radius; the passenger gets in.
    PickUp,
    /// Stop a vehicle with the passenger within the radius.
    DropOff,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MissionStage {
    pub text: String,
    pub goal: StageGoal,
    pub target: Vec3,
    pub radius: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ActiveMission {
    pub id: String,
    pub kind: MissionKind,
    pub title: String,
    pub stages: Vec<MissionStage>,
    /// Index of the stage in progress.
    pub current: u8,
    pub reward: u32,
    /// Bonus for finishing before the deadline.
    pub bonus: u32,
    /// Server time (ms, as in snapshots: tick · 1000 / tickRate).
    #[ts(type = "number | null")]
    pub deadline_ms: Option<u64>,
    /// What the player is carrying for this job.
    #[ts(optional = nullable)]
    pub cargo: Option<String>,
}

/// S→C whenever the player's mission state changes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MissionState {
    #[ts(optional = nullable)]
    pub active: Option<ActiveMission>,
    /// Missions completed by this player (all sessions for accounts).
    pub completed: u32,
    /// Taka earned from missions (all sessions for accounts).
    #[ts(type = "number")]
    pub earned: u64,
}

/// S→C when the player talks to a giver.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GiverDialogue {
    pub giver: EntityId,
    pub name: String,
    pub greeting: String,
    pub offers: Vec<MissionOffer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum MissionOutcome {
    Completed,
    Failed,
    Abandoned,
}

/// S→C when a mission ends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MissionNotice {
    pub outcome: MissionOutcome,
    pub title: String,
    pub text: String,
    /// Taka paid (0 unless completed).
    pub paid: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum MissionAction {
    /// Take offer `offer` from the giver being talked to.
    Accept,
    /// Close the giver dialogue.
    Decline,
    /// Give up the active mission.
    Abandon,
}

/// C→S mission command.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MissionCommand {
    pub action: MissionAction,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub offer: Option<u32>,
}
