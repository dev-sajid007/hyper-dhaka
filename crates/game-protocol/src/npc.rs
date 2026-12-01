//! Pedestrians: the walk graph the importer writes to `walk-<hash>.json`,
//! the shared game clock and the per-entity NPC state in snapshots.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Minutes in a game day.
pub const DAY_MINUTES: u32 = 24 * 60;

/// The game's time of day, derived from the server tick so every client
/// agrees without extra messages: `minute = start + elapsed / dayLength · 1440`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GameClock {
    /// Real milliseconds per game day.
    pub day_length_ms: u32,
    /// Game minute of day (0–1439) at server tick 0.
    pub start_minute: u16,
}

impl GameClock {
    /// Game minutes since midnight (fractional, wraps at 1440) at server time `t_ms`.
    pub fn minute_of_day(&self, t_ms: u64) -> f64 {
        let elapsed = t_ms as f64 / f64::from(self.day_length_ms.max(1)) * f64::from(DAY_MINUTES);
        (f64::from(self.start_minute) + elapsed).rem_euclid(f64::from(DAY_MINUTES))
    }

    /// Game minutes since the start of day 0 (monotonic).
    pub fn game_minutes(&self, t_ms: u64) -> f64 {
        f64::from(self.start_minute) + t_ms as f64 / f64::from(self.day_length_ms.max(1)) * f64::from(DAY_MINUTES)
    }
}

/// What an NPC is doing (drives its animation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum NpcActivity {
    Walking,
    /// Waiting to cross or for someone to move.
    Waiting,
    Crossing,
    /// Hurrying out of a vehicle's way.
    Fleeing,
    /// Standing still (givers, waiting passengers).
    Idle,
}

/// NPC-specific part of an entity in a snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NpcInfo {
    /// Appearance seed (outfit, build).
    pub look: u32,
    pub activity: NpcActivity,
    /// Offers missions when talked to.
    #[serde(default)]
    pub giver: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum WalkKind {
    /// Sidewalk, footway or path.
    Path,
    /// Along the edge of a road without a sidewalk.
    Shoulder,
    /// Zebra crossing: drivers give way.
    Marked,
    /// Crossing controlled by a pedestrian signal phase.
    Signal,
    /// Across the road anywhere else (jaywalking).
    Informal,
}

impl WalkKind {
    pub fn is_crossing(self) -> bool {
        matches!(self, Self::Marked | Self::Signal | Self::Informal)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WalkEdge {
    pub a: u32,
    pub b: u32,
    pub kind: WalkKind,
    /// Signal crossings: traffic junction and its pedestrian phase.
    #[ts(optional = nullable)]
    pub junction: Option<u32>,
    #[ts(optional = nullable)]
    pub phase: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum PoiKind {
    Home,
    Work,
    Shop,
    School,
    Worship,
    Hospital,
    /// Bus stop or metro entrance: people arrive in and leave the district here.
    Transit,
}

/// A place people go: a building door (or stop) linked to a walk node.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Poi {
    pub kind: PoiKind,
    /// Walk node nearest the door.
    pub node: u32,
    /// Door position `[x, z]`.
    pub door: [f32; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WalkGraph {
    pub format_version: u32,
    /// Node positions `[x, z]` (ground level).
    pub nodes: Vec<[f32; 2]>,
    pub edges: Vec<WalkEdge>,
    pub pois: Vec<Poi>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_runs_and_wraps() {
        let c = GameClock { day_length_ms: 48 * 60 * 1000, start_minute: 8 * 60 };
        assert_eq!(c.minute_of_day(0), 480.0);
        // 48 real minutes per day: one real minute is 30 game minutes.
        assert!((c.minute_of_day(60_000) - 510.0).abs() < 1e-9);
        assert!((c.minute_of_day(48 * 60 * 1000) - 480.0).abs() < 1e-6, "a full day later");
        assert!((c.minute_of_day(32 * 60 * 1000) - 0.0).abs() < 1e-6, "midnight after 16 game hours");
        assert!(c.game_minutes(48 * 60 * 1000) > 1919.0);
    }
}
