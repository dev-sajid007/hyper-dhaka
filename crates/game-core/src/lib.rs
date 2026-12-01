//! Authoritative simulation core: ECS world, fixed-step scheduling, entity
//! lifecycle and the simulation thread. Has no HTTP or database dependency.

mod interest;
mod runner;
mod scheduler;
mod sim;

pub use interest::SpatialGrid;
pub use runner::{
    spawn_simulation, Frame, JoinRequest, KickReason, Metrics, SimClient, SimCommand, SimConfig, SimThread,
    SimUnavailable,
};
pub use scheduler::{Advance, TickScheduler};
pub use sim::{EconomyWrite, Identity, Profile, Recovery, Simulation, Spawned, MAX_PENDING_INPUTS};
