//! Rapier integration. The map uses static colliders for the map and a kinematic
//! character controller for players; dynamic bodies arrive with vehicles.

use game_protocol::{MovementConfig, Prism, Vec3, WorldConfig};
use game_world::geometry::{ensure_ccw, triangulate, P2};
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
    /// Collision shape: an upright cylinder spanning the full character
    /// height. A flat bottom lands on ledges and steps predictably, and the
    /// client's prediction model uses exactly the same footprint.
    body: Cylinder,
    /// Distance from feet to the shape centre (includes the controller skin).
    center_height: f32,
    radius: f32,
    bound: f32,
    step_height: f32,
    offset: f32,
}

/// Closed triangle mesh for an extruded footprint (walls plus both caps).
/// Trimeshes are surfaces, not solids: character sweeps stop at the walls,
/// and a single mesh per building has no internal seams to snag on.
fn prism_collider(p: &Prism) -> Option<Collider> {
    if !p.is_valid() {
        return None;
    }
    let poly = ensure_ccw(p.footprint.iter().map(|q| [f64::from(q[0]), f64::from(q[1])]).collect::<Vec<P2>>());
    let n = poly.len();
    let mut vertices = Vec::with_capacity(2 * n);
    for y in [p.base, p.top] {
        vertices.extend(poly.iter().map(|q| point![q[0] as f32, y, q[1] as f32]));
    }
    let (n32, mut indices) = (n as u32, Vec::with_capacity(4 * n));
    for i in 0..n32 {
        let j = (i + 1) % n32;
        // Outward-facing walls for a CCW footprint.
        indices.push([i, n32 + j, j]);
        indices.push([i, n32 + i, n32 + j]);
    }
    for t in triangulate(&poly) {
        let [a, b, c] = t.map(|k| k as u32);
        indices.push([n32 + a, n32 + c, n32 + b]); // top, facing +Y
        indices.push([a, b, c]); // bottom, facing −Y
    }
    Some(ColliderBuilder::trimesh(vertices, indices).build())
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
        for p in &world.prisms {
            if let Some(c) = prism_collider(p) {
                colliders.insert(c);
            }
        }
        let mut query = QueryPipeline::new();
        query.update(&colliders);

        let offset = movement.controller_offset;
        let controller = KinematicCharacterController {
            up: Vector::y_axis(),
            offset: CharacterLength::Absolute(offset),
            slide: true,
            // Steps are handled explicitly in `move_character` so the client
            // can mirror the rule exactly.
            autostep: None::<CharacterAutostep>,
            max_slope_climb_angle: 45_f32.to_radians(),
            min_slope_slide_angle: 30_f32.to_radians(),
            // Ground contact is resolved by an explicit downward cast.
            snap_to_ground: None,
            ..Default::default()
        };

        Self {
            bodies,
            colliders,
            query,
            controller,
            body: Cylinder::new(movement.capsule_radius + movement.capsule_half_height, movement.capsule_radius),
            center_height: movement.capsule_radius + movement.capsule_half_height + offset,
            radius: movement.capsule_radius,
            bound: g,
            step_height: movement.step_height,
            offset,
        }
    }

    fn center(&self, feet: Vec3) -> Isometry<Real> {
        Isometry::translation(feet.x, feet.y + self.center_height, feet.z)
    }

    fn sweep(&self, from: &Isometry<Real>, by: Vector<Real>, dt: f32) -> (Isometry<Real>, bool) {
        let mv = self.controller.move_shape(
            dt,
            &self.bodies,
            &self.colliders,
            &self.query,
            &self.body,
            from,
            by,
            QueryFilter::default(),
            |_| {},
        );
        (
            Isometry::translation(from.translation.x, from.translation.y, from.translation.z)
                * Translation::from(mv.translation),
            mv.grounded,
        )
    }

    /// Distance the body at `from` can move straight down before it is
    /// `offset` away from a collider, up to `max`.
    fn cast_down(&self, from: &Isometry<Real>, max: f32) -> Option<f32> {
        self.cast_vertical(from, -1.0, max)
    }

    fn cast_vertical(&self, from: &Isometry<Real>, dir: f32, max: f32) -> Option<f32> {
        let options = rapier3d::parry::query::ShapeCastOptions {
            max_time_of_impact: max,
            target_distance: self.offset,
            stop_at_penetration: false,
            compute_impact_geometry_on_penetration: false,
        };
        self.query
            .cast_shape(
                &self.bodies,
                &self.colliders,
                from,
                &vector![0.0, dir, 0.0],
                &self.body,
                options,
                QueryFilter::default(),
            )
            .map(|(_, hit)| hit.time_of_impact)
    }

    fn finish(&self, center: &Isometry<Real>, grounded: bool) -> CharacterMove {
        let limit = self.bound - self.radius;
        let t = center.translation.vector;
        CharacterMove {
            position: Vec3::new(t.x.clamp(-limit, limit), t.y - self.center_height, t.z.clamp(-limit, limit)),
            grounded,
        }
    }

    /// Move the player body from `feet` by `desired` in three phases:
    ///
    /// 1. **Horizontal** sweep that slides along walls.
    /// 2. **Step-up** when `on_ground` and the sweep was blocked: lift by
    ///    `step_height`, sweep across, settle down onto the ledge.
    /// 3. **Vertical**: rising sweeps stop at ceilings; falling uses a shape
    ///    cast so the feet land exactly on the surface. While `on_ground` the
    ///    cast reaches `step_height + 0.05` further to stick to steps going down.
    ///
    /// The same order is mirrored by the client's prediction model. The result
    /// is clamped to the playable area as a last resort.
    pub fn move_character(&self, feet: Vec3, desired: Vec3, dt: f32, on_ground: bool) -> CharacterMove {
        let start = self.center(feet);
        let want = desired.x.hypot(desired.z);
        let progress = |c: &Isometry<Real>| {
            let d = c.translation.vector - start.translation.vector;
            (d.x * desired.x + d.z * desired.z) / want.max(f32::EPSILON)
        };

        // Grounded bodies rest exactly `offset` above the floor, where the
        // controller counts the floor as a contact and deflects horizontal
        // sweeps along it. Sweep from slightly higher; the vertical phase
        // casts back down by the same amount.
        let skin = if on_ground { self.offset } else { 0.0 };
        let lifted = Isometry::translation(start.translation.x, start.translation.y + skin, start.translation.z);
        let mut at = lifted;
        if want > 1e-6 {
            let (plain, _) = self.sweep(&lifted, vector![desired.x, 0.0, desired.z], dt);
            at = plain;
            let got = progress(&plain);
            if on_ground && self.step_height > 0.0 && got < want * 0.9 {
                let (raised, _) = self.sweep(&start, vector![0.0, self.step_height, 0.0], dt);
                let lift = raised.translation.y - start.translation.y;
                let (across, _) = self.sweep(&raised, vector![desired.x, 0.0, desired.z], dt);
                // Settle straight down without sliding, so the body can rest on the step edge.
                if let Some(toi) = self.cast_down(&across, lift + 0.05) {
                    let settled =
                        Isometry::translation(across.translation.x, across.translation.y - toi, across.translation.z);
                    let rise = settled.translation.y - start.translation.y;
                    if progress(&settled) > got + 1e-3 && rise > 0.005 && rise <= self.step_height + 0.01 {
                        return self.finish(&settled, true);
                    }
                }
            }
        }

        if desired.y > 0.0 {
            // Straight up, stopping short of ceilings.
            let up_by = (desired.y - skin).max(0.0);
            let rise = self.cast_vertical(&at, 1.0, up_by).unwrap_or(up_by);
            let up = Isometry::translation(at.translation.x, at.translation.y + rise, at.translation.z);
            return self.finish(&up, false);
        }
        let fall = -desired.y + skin;
        let reach = if on_ground { fall + self.step_height + 0.05 } else { fall };
        match self.cast_down(&at, reach) {
            Some(toi) => {
                let landed = Isometry::translation(at.translation.x, at.translation.y - toi, at.translation.z);
                self.finish(&landed, true)
            }
            None => {
                let dropped = Isometry::translation(at.translation.x, at.translation.y - fall, at.translation.z);
                self.finish(&dropped, false)
            }
        }
    }

    /// True when the body at `feet` intersects any static collider other
    /// than by touching (used by tests and spawn checks).
    pub fn overlaps_static(&self, feet: Vec3) -> bool {
        // Shrink slightly so resting contact with the ground is not an overlap.
        let shape = Cylinder::new(self.body.half_height - 0.01, self.radius - 0.01);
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
            ground_acceleration: 30.0,
            ground_deceleration: 40.0,
            air_acceleration: 6.0,
            turn_speed: 10.0,
            step_height: 0.3,
        }
    }

    #[test]
    fn ground_stops_falling_body() {
        let p = PhysicsWorld::new(&game_world::test_map(), &movement());
        let m = p.move_character(Vec3::new(0.0, 1.0, 10.0), Vec3::new(0.0, -5.0, 0.0), 1.0 / 30.0, false);
        assert!(m.position.y.abs() < 0.05, "landed at {:?}", m.position);
        assert!(m.grounded);
    }

    #[test]
    fn prism_blocks_and_can_be_stood_on() {
        let mut world = game_world::test_map();
        // A 4 m tall L-shaped building and a 0.25 m island well away from the yard's obstacles.
        world.prisms.push(Prism {
            footprint: vec![[0.0, 20.0], [6.0, 20.0], [6.0, 22.0], [2.0, 22.0], [2.0, 26.0], [0.0, 26.0]],
            base: 0.0,
            top: 4.0,
        });
        world.prisms.push(Prism {
            footprint: vec![[-10.0, 20.0], [-6.0, 20.0], [-6.0, 24.0], [-10.0, 24.0]],
            base: 0.0,
            top: 0.25,
        });
        let p = PhysicsWorld::new(&world, &movement());
        // Walking east into the building's west wall (x = 0) is blocked.
        let m = p.move_character(Vec3::new(-1.0, 0.0, 23.0), Vec3::new(3.0, 0.0, 0.0), 1.0 / 30.0, true);
        assert!(m.position.x < -0.3, "entered building: {:?}", m.position);
        // Walking onto the island steps up and stays grounded.
        let m = p.move_character(Vec3::new(-5.5, 0.0, 22.0), Vec3::new(-0.6, 0.0, 0.0), 1.0 / 30.0, true);
        assert!((m.position.y - 0.25).abs() < 0.02 && m.grounded, "did not step onto island: {:?}", m);
        // Straddling the west wall overlaps (trimesh colliders are surfaces:
        // sweeps keep players out, so the hollow interior is never reached).
        assert!(p.overlaps_static(Vec3::new(0.1, 0.0, 23.0)));
        assert!(!p.overlaps_static(Vec3::new(4.0, 0.0, 24.5)), "concave notch is open space");
    }

    #[test]
    fn wall_blocks_horizontal_sweep() {
        let p = PhysicsWorld::new(&game_world::test_map(), &movement());
        // Wall spans z ∈ [-10.5, -9.5]; try to move straight through it.
        let m = p.move_character(Vec3::new(0.0, 0.0, -8.0), Vec3::new(0.0, 0.0, -5.0), 1.0 / 30.0, true);
        assert!(m.position.z > -9.5, "passed through wall: {:?}", m.position);
        assert!(!p.overlaps_static(m.position));
    }
}
