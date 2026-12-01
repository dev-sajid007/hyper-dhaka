//! Pedestrians. Pure (no physics, no ECS): the game simulation feeds the
//! clock, players and vehicles in, applies the returned positions to NPC
//! bodies and vetoes moves that would push into a player or vehicle.

mod crowd;
mod net;
mod schedule;

pub use crowd::{Crowd, CrowdParams, Moved, StepOut, VehicleSeen};
pub use net::{NetError, WalkNet};
pub use schedule::{plan_day, Role, Trip};

#[cfg(test)]
mod tests;
