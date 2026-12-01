//! Road traffic simulation. Pure (no physics, no ECS): the game simulation
//! feeds it obstacles, applies the returned poses to vehicle bodies and
//! vetoes poses that would push into players.

pub mod geometry;
mod network;
mod traffic;

pub use network::{Junction, Lane, Network, NetworkError, MAX_JOIN_GAP};
pub use traffic::{Car, CarSpec, Obstacle, Params, Pose, StepOut, Traffic};

#[cfg(test)]
mod tests;
