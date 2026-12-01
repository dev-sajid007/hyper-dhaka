//! Authoritative simulation core: ECS world, fixed-step scheduling, entity
//! lifecycle and the simulation thread. Has no HTTP or database dependency.

mod runner;
mod scheduler;
mod sim;

pub use runner::{
    spawn_simulation, Frame, JoinRequest, Metrics, SimClient, SimCommand, SimConfig, SimThread, SimUnavailable,
};
pub use scheduler::{Advance, TickScheduler};
pub use sim::{Recovery, Simulation, Spawned, MAX_PENDING_INPUTS};
