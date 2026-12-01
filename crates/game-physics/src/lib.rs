//! Rapier integration. M01 uses static colliders for the map and a kinematic
//! character controller for players; dynamic bodies arrive with vehicles.

use game_protocol::{MovementConfig, Vec3, WorldConfig};
use rapier3d::control::{CharacterAutostep, CharacterLength, KinematicCharacterController};
use rapier3d::prelude::*;

/// Result of moving a character for one step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterMove {
    /// New feet position.
    pub position: Vec3,
    pub grounded: bool,
}

pub struct PhysicsWorld {
    bodies: RigidBodySet,
    colliders: ColliderSet,
    query: QueryPipeline,
    controller: KinematicCharacterController,
    capsule: Capsule,
    /// Distance from feet to capsule centre (includes the controller skin).
    center_height: f32,
    radius: f32,
    bound: f32,
}

impl PhysicsWorld {
    pub fn new(world: &WorldConfig, movement: &MovementConfig) -> Self {
        let bodies = RigidBodySet::new();
        let mut colliders = ColliderSet::new();
        let g = world.ground_half_extent;
        colliders.insert(ColliderBuilder::cuboid(g, 0.5, g).translation(vector![0.0, -0.5, 0.0]).build());
        for o in &world.obstacles {
            let (c, h) = (o.center, o.half_extents);
            colliders.insert(ColliderBuilder::cuboid(h.x, h.y, h.z).translation(vector![c.x, c.y, c.z]).build());
        }
        let mut query = QueryPipeline::new();
        query.update(&colliders);

        let offset = movement.controller_offset;
        let controller = KinematicCharacterController {
            up: Vector::y_axis(),
            offset: CharacterLength::Absolute(offset),
            slide: true,
            autostep: None::<CharacterAutostep>,
            max_slope_climb_angle: 45_f32.to_radians(),
            min_slope_slide_angle: 30_f32.to_radians(),
            snap_to_ground: Some(CharacterLength::Absolute(0.1)),
            ..Default::default()
        };

        Self {
            bodies,
            colliders,
            query,
            controller,
            capsule: Capsule::new_y(movement.capsule_half_height, movement.capsule_radius),
            center_height: movement.capsule_radius + movement.capsule_half_height + offset,
            radius: movement.capsule_radius,
            bound: g,
        }
    }

    fn center(&self, feet: Vec3) -> Isometry<Real> {
        Isometry::translation(feet.x, feet.y + self.center_height, feet.z)
    }

    /// Sweep the player capsule from `feet` by `desired`, sliding along static
    /// geometry. The result is clamped to the playable area as a last resort.
    pub fn move_character(&self, feet: Vec3, desired: Vec3, dt: f32) -> CharacterMove {
        let pos = self.center(feet);
        let mv = self.controller.move_shape(
            dt,
            &self.bodies,
            &self.colliders,
            &self.query,
            &self.capsule,
            &pos,
            vector![desired.x, desired.y, desired.z],
            QueryFilter::default(),
            |_| {},
        );
        let limit = self.bound - self.radius;
        let t = pos.translation.vector + mv.translation;
        CharacterMove {
            position: Vec3::new(t.x.clamp(-limit, limit), t.y - self.center_height, t.z.clamp(-limit, limit)),
            grounded: mv.grounded,
        }
    }

    /// True when a capsule at `feet` intersects any static collider other
    /// than by touching (used by tests and spawn checks).
    pub fn overlaps_static(&self, feet: Vec3) -> bool {
        // Shrink slightly so resting contact with the ground is not an overlap.
        let shape = Capsule::new_y(self.capsule.half_height(), self.radius - 0.01);
        let pos = Isometry::translation(feet.x, feet.y + self.center_height + 0.01, feet.z);
        self.query
            .intersection_with_shape(&self.bodies, &self.colliders, &pos, &shape, QueryFilter::default())
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn movement() -> MovementConfig {
        MovementConfig {
            walk_speed: 4.0,
            sprint_speed: 7.0,
            jump_speed: 6.0,
            gravity: 20.0,
            max_fall_speed: 30.0,
            capsule_radius: 0.35,
            capsule_half_height: 0.55,
            controller_offset: 0.02,
        }
    }

    #[test]
    fn ground_stops_falling_capsule() {
        let p = PhysicsWorld::new(&game_world::test_map(), &movement());
        let m = p.move_character(Vec3::new(0.0, 1.0, 10.0), Vec3::new(0.0, -5.0, 0.0), 1.0 / 30.0);
        assert!(m.position.y.abs() < 0.05, "landed at {:?}", m.position);
        assert!(m.grounded);
    }

    #[test]
    fn wall_blocks_horizontal_sweep() {
        let p = PhysicsWorld::new(&game_world::test_map(), &movement());
        // Wall spans z ∈ [-10.5, -9.5]; try to move straight through it.
        let m = p.move_character(Vec3::new(0.0, 0.0, -8.0), Vec3::new(0.0, 0.0, -5.0), 1.0 / 30.0);
        assert!(m.position.z > -9.5, "passed through wall: {:?}", m.position);
        assert!(!p.overlaps_static(m.position));
    }
}
