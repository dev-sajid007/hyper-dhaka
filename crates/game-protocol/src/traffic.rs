//! Road traffic contracts (map format v3): the lane graph the importer
//! writes to `traffic-<hash>.json`, and the signal timing both the server
//! and the client evaluate.
//!
//! Traffic drives on the left (Bangladesh). Lanes are directed polylines in
//! map coordinates `[x, z]`; a lane's `next` lanes start where it ends.
//! Lanes inside a junction ("connectors") carry the junction id, their
//! signal phase and the conflict / give-way relations between them.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum Turn {
    Straight,
    Left,
    Right,
    UTurn,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TrafficLane {
    pub id: u32,
    /// Centre line, `[x, z]`, in driving order (≥ 2 points).
    pub points: Vec<[f32; 2]>,
    /// m/s; on connectors already reduced for the curve.
    pub speed_limit: f32,
    /// Part of a primary/secondary/tertiary road (buses keep to these).
    pub major: bool,
    /// Lanes this one leads into.
    pub next: Vec<u32>,
    /// Set on connectors: the junction they cross.
    #[ts(optional = nullable)]
    pub junction: Option<u32>,
    #[ts(optional = nullable)]
    pub turn: Option<Turn>,
    /// Signal phase that releases this connector (signalised junctions).
    #[ts(optional = nullable)]
    pub phase: Option<u8>,
    /// Connectors of the same junction whose paths cross or merge with this one.
    #[serde(default)]
    pub conflicts: Vec<u32>,
    /// Subset of `conflicts` with priority: wait while traffic is on or
    /// approaching them.
    #[serde(default)]
    pub yields_to: Vec<u32>,
    /// Ends at the edge of the map: vehicles leave the world here.
    #[serde(default)]
    pub sink: bool,
    /// Starts at the edge of the map: vehicles may enter the world here.
    #[serde(default)]
    pub source: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum JunctionControl {
    /// Traffic lights.
    Signal,
    /// Priority road; minor approaches give way.
    GiveWay,
    /// Entering traffic gives way to traffic on the ring.
    Roundabout,
}

/// Fixed-time signal plan: phases run in order, each `green` then `amber`,
/// followed by `allRed`, offset so neighbouring junctions differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SignalPlan {
    pub phases: u8,
    pub green_ms: u32,
    pub amber_ms: u32,
    pub all_red_ms: u32,
    pub offset_ms: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SignalLight {
    Red,
    Amber,
    Green,
}

impl SignalPlan {
    pub fn cycle_ms(&self) -> u64 {
        u64::from(self.phases) * u64::from(self.green_ms + self.amber_ms + self.all_red_ms)
    }

    /// Milliseconds until `phase`'s light next changes.
    pub fn remaining_ms(&self, phase: u8, t_ms: u64) -> u64 {
        let cycle = self.cycle_ms();
        if cycle == 0 || phase >= self.phases {
            return u64::MAX;
        }
        let slot = u64::from(self.green_ms + self.amber_ms + self.all_red_ms);
        let t = (t_ms + u64::from(self.offset_ms)) % cycle;
        let start = u64::from(phase) * slot;
        let (g, a) = (start + u64::from(self.green_ms), start + u64::from(self.green_ms + self.amber_ms));
        if t >= start && t < g {
            g - t
        } else if t >= g && t < a {
            a - t
        } else {
            // Red until this phase's green comes round again.
            (start + cycle - t) % cycle
        }
    }

    /// Light shown to `phase` at server time `t_ms` (integer arithmetic so
    /// every client agrees exactly; mirrored in the client's `signals.ts`).
    pub fn light(&self, phase: u8, t_ms: u64) -> SignalLight {
        let cycle = self.cycle_ms();
        if cycle == 0 || phase >= self.phases {
            return SignalLight::Red;
        }
        let slot = u64::from(self.green_ms + self.amber_ms + self.all_red_ms);
        let t = (t_ms + u64::from(self.offset_ms)) % cycle;
        if t / slot != u64::from(phase) {
            return SignalLight::Red;
        }
        let within = t % slot;
        if within < u64::from(self.green_ms) {
            SignalLight::Green
        } else if within < u64::from(self.green_ms + self.amber_ms) {
            SignalLight::Amber
        } else {
            SignalLight::Red
        }
    }
}

/// A signal head for the client to draw at a stop line.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SignalHead {
    /// Pole base `[x, z]` (kerb side of the approach).
    pub position: [f32; 2],
    /// Direction the lamps face (towards approaching traffic).
    pub yaw: f32,
    pub phase: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TrafficJunction {
    pub id: u32,
    pub center: [f32; 2],
    pub control: JunctionControl,
    #[ts(optional = nullable)]
    pub signal: Option<SignalPlan>,
    #[serde(default)]
    pub heads: Vec<SignalHead>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TrafficNetwork {
    pub format_version: u32,
    pub lanes: Vec<TrafficLane>,
    pub junctions: Vec<TrafficJunction>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_plan_cycles_through_phases() {
        let p = SignalPlan { phases: 2, green_ms: 1000, amber_ms: 300, all_red_ms: 200, offset_ms: 0 };
        assert_eq!(p.cycle_ms(), 3000);
        let at = |phase, t| p.light(phase, t);
        assert_eq!((at(0, 0), at(1, 0)), (SignalLight::Green, SignalLight::Red));
        assert_eq!(at(0, 999), SignalLight::Green);
        assert_eq!(at(0, 1000), SignalLight::Amber);
        assert_eq!(at(0, 1300), SignalLight::Red);
        assert_eq!((at(0, 1500), at(1, 1500)), (SignalLight::Red, SignalLight::Green));
        assert_eq!(at(1, 2800), SignalLight::Red);
        assert_eq!(at(0, 3000), SignalLight::Green);
        assert_eq!(at(2, 0), SignalLight::Red, "unknown phase");
        // Never two phases green or amber at once.
        for t in (0..6000).step_by(7) {
            assert!([at(0, t), at(1, t)].iter().filter(|l| **l != SignalLight::Red).count() <= 1);
        }
        assert_eq!(p.remaining_ms(0, 0), 1000);
        assert_eq!(p.remaining_ms(0, 1100), 200);
        assert_eq!(p.remaining_ms(0, 1500), 1500);
        assert_eq!(p.remaining_ms(1, 0), 1500);
        let shifted = SignalPlan { offset_ms: 1500, ..p };
        assert_eq!(shifted.light(1, 0), SignalLight::Green);
    }
}
