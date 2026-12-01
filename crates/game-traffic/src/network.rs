//! Validated, index-based runtime form of a [`TrafficNetwork`].

use std::collections::HashMap;

use game_protocol::{JunctionControl, SignalLight, SignalPlan, TrafficNetwork, Turn};

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum NetworkError {
    #[error("lane {0}: needs at least two finite points and a positive length")]
    BadGeometry(u32),
    #[error("lane {0}: duplicate id")]
    Duplicate(u32),
    #[error("lane {lane}: unknown {what} {id}")]
    Unknown { lane: u32, what: &'static str, id: u32 },
    #[error("lane {lane}: next lane {next} starts {gap:.2} m from where it ends")]
    Discontinuous { lane: u32, next: u32, gap: f32 },
    #[error("lane {0}: phase set but its junction has no signal plan")]
    PhaseWithoutSignal(u32),
    #[error("lane {0}: speed limit must be positive")]
    BadSpeed(u32),
}

/// Largest gap between a lane's end and a successor's start.
pub const MAX_JOIN_GAP: f32 = 0.6;

#[derive(Debug, Clone)]
pub struct Lane {
    pub id: u32,
    pub pts: Vec<[f32; 2]>,
    /// Cumulative length at each point.
    pub cum: Vec<f32>,
    pub length: f32,
    pub speed: f32,
    pub major: bool,
    pub next: Vec<usize>,
    pub prev: Vec<usize>,
    pub junction: Option<usize>,
    pub turn: Option<Turn>,
    pub phase: Option<u8>,
    pub conflicts: Vec<usize>,
    pub yields_to: Vec<usize>,
    pub sink: bool,
    pub source: bool,
}

#[derive(Debug, Clone)]
pub struct Junction {
    pub id: u32,
    pub control: JunctionControl,
    pub signal: Option<SignalPlan>,
}

#[derive(Debug, Clone)]
pub struct Network {
    pub lanes: Vec<Lane>,
    pub junctions: Vec<Junction>,
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl Network {
    pub fn new(data: &TrafficNetwork) -> Result<Self, NetworkError> {
        let mut lane_ix: HashMap<u32, usize> = HashMap::new();
        for (i, l) in data.lanes.iter().enumerate() {
            if lane_ix.insert(l.id, i).is_some() {
                return Err(NetworkError::Duplicate(l.id));
            }
        }
        let junction_ix: HashMap<u32, usize> = data.junctions.iter().enumerate().map(|(i, j)| (j.id, i)).collect();
        let find = |lane: u32, what: &'static str, id: u32| {
            lane_ix.get(&id).copied().ok_or(NetworkError::Unknown { lane, what, id })
        };
        let mut lanes = Vec::with_capacity(data.lanes.len());
        for l in &data.lanes {
            let finite = l.points.iter().all(|p| p[0].is_finite() && p[1].is_finite());
            if l.points.len() < 2 || !finite {
                return Err(NetworkError::BadGeometry(l.id));
            }
            if !(l.speed_limit.is_finite() && l.speed_limit > 0.0) {
                return Err(NetworkError::BadSpeed(l.id));
            }
            let mut cum = vec![0.0];
            for w in l.points.windows(2) {
                cum.push(cum.last().unwrap() + dist(w[0], w[1]));
            }
            let length = *cum.last().unwrap();
            if length < 0.05 {
                return Err(NetworkError::BadGeometry(l.id));
            }
            let junction = match l.junction {
                Some(j) => {
                    Some(*junction_ix.get(&j).ok_or(NetworkError::Unknown { lane: l.id, what: "junction", id: j })?)
                }
                None => None,
            };
            if l.phase.is_some() && junction.is_none_or(|j| data.junctions[j].signal.is_none()) {
                return Err(NetworkError::PhaseWithoutSignal(l.id));
            }
            lanes.push(Lane {
                id: l.id,
                pts: l.points.clone(),
                cum,
                length,
                speed: l.speed_limit,
                major: l.major,
                next: l.next.iter().map(|&n| find(l.id, "next lane", n)).collect::<Result<_, _>>()?,
                prev: Vec::new(),
                junction,
                turn: l.turn,
                phase: l.phase,
                conflicts: l.conflicts.iter().map(|&n| find(l.id, "conflict", n)).collect::<Result<_, _>>()?,
                yields_to: l.yields_to.iter().map(|&n| find(l.id, "yield", n)).collect::<Result<_, _>>()?,
                sink: l.sink,
                source: l.source,
            });
        }
        for i in 0..lanes.len() {
            let end = *lanes[i].pts.last().unwrap();
            for k in 0..lanes[i].next.len() {
                let n = lanes[i].next[k];
                let gap = dist(end, lanes[n].pts[0]);
                if gap > MAX_JOIN_GAP {
                    return Err(NetworkError::Discontinuous { lane: lanes[i].id, next: lanes[n].id, gap });
                }
                lanes[n].prev.push(i);
            }
        }
        let junctions =
            data.junctions.iter().map(|j| Junction { id: j.id, control: j.control, signal: j.signal }).collect();
        Ok(Self { lanes, junctions })
    }

    /// Point and unit direction at distance `s` along lane `l` (clamped).
    pub fn at(&self, l: usize, s: f32) -> ([f32; 2], [f32; 2]) {
        let lane = &self.lanes[l];
        let s = s.clamp(0.0, lane.length);
        let i = match lane.cum.binary_search_by(|c| c.total_cmp(&s)) {
            Ok(i) => i.min(lane.pts.len() - 2),
            Err(i) => i.saturating_sub(1).min(lane.pts.len() - 2),
        };
        let (a, b) = (lane.pts[i], lane.pts[i + 1]);
        let seg = lane.cum[i + 1] - lane.cum[i];
        let t = if seg > 1e-6 { (s - lane.cum[i]) / seg } else { 0.0 };
        let d = if seg > 1e-6 { [(b[0] - a[0]) / seg, (b[1] - a[1]) / seg] } else { [0.0, -1.0] };
        ([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t], d)
    }

    /// Signal shown to connector `l` at `t_ms` (green when unsignalised).
    pub fn light(&self, l: usize, t_ms: u64) -> SignalLight {
        let lane = &self.lanes[l];
        match (lane.junction.and_then(|j| self.junctions[j].signal), lane.phase) {
            (Some(plan), Some(phase)) => plan.light(phase, t_ms),
            _ => SignalLight::Green,
        }
    }

    /// Light and milliseconds until it changes (`u64::MAX` when unsignalised).
    pub fn light_left(&self, l: usize, t_ms: u64) -> (SignalLight, u64) {
        let lane = &self.lanes[l];
        match (lane.junction.and_then(|j| self.junctions[j].signal), lane.phase) {
            (Some(plan), Some(phase)) => (plan.light(phase, t_ms), plan.remaining_ms(phase, t_ms)),
            _ => (SignalLight::Green, u64::MAX),
        }
    }

    pub fn is_connector(&self, l: usize) -> bool {
        self.lanes[l].junction.is_some()
    }
}
