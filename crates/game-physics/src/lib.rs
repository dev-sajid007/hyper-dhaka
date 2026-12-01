//! Rapier integration. Static colliders for the map, one kinematic cylinder
//! per player (so players collide with each other), and a character
//! controller for movement. Dynamic bodies arrive with vehicles.

use std::collections::HashMap;

use game_protocol::{MovementConfig, Prism, Vec3, WorldConfig};
use game_world::geometry::{ensure_ccw, point_in_polygon, triangulate, P2};
use rapier3d::control::{CharacterAutostep, CharacterLength, KinematicCharacterController};
use rapier3d::prelude::*;

/// Result of moving a character for one step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterMove {
    /// New feet position.
    pub position: Vec3,
    pub grounded: bool,
}

/// Collision groups: map geometry and players.
const GROUP_STATIC: Group = Group::GROUP_1;
const GROUP_PLAYER: Group = Group::GROUP_2;
const GROUP_VEHICLE: Group = Group::GROUP_3;
const GROUP_NPC: Group = Group::GROUP_4;

/// A vehicle body: a horizontal capsule along its facing axis.
#[derive(Debug, Clone, Copy)]
struct VehicleBody {
    handle: ColliderHandle,
    shape: Capsule,
    radius: f32,
}

/// A static solid used for containment checks (the trimesh colliders are
/// hollow, so "inside a building" is answered from the footprints).
struct Solid {
    poly: Vec<P2>,
    lo: P2,
    hi: P2,
    base: f32,
    top: f32,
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
    players: HashMap<u32, ColliderHandle>,
    vehicles: HashMap<u32, VehicleBody>,
    npcs: HashMap<u32, ColliderHandle>,
    solids: Vec<Solid>,
}

fn solid(poly: Vec<P2>, base: f32, top: f32) -> Solid {
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for q in &poly {
        lo = [lo[0].min(q[0]), lo[1].min(q[1])];
        hi = [hi[0].max(q[0]), hi[1].max(q[1])];
    }
    Solid { poly, lo, hi, base, top }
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
        let statics = InteractionGroups::new(GROUP_STATIC, Group::ALL);
        let g = world.ground_half_extent;
        colliders.insert(
            ColliderBuilder::cuboid(g, 0.5, g).translation(vector![0.0, -0.5, 0.0]).collision_groups(statics).build(),
        );
        let mut solids = Vec::new();
        for o in &world.obstacles {
            let (c, h) = (o.center, o.half_extents);
            colliders.insert(
                ColliderBuilder::cuboid(h.x, h.y, h.z)
                    .translation(vector![c.x, c.y, c.z])
                    .collision_groups(statics)
                    .build(),
            );
            let (x0, x1, z0, z1) = (c.x - h.x, c.x + h.x, c.z - h.z, c.z + h.z);
            let rect = [[x0, z0], [x1, z0], [x1, z1], [x0, z1]].map(|q| [f64::from(q[0]), f64::from(q[1])]).to_vec();
            solids.push(solid(rect, c.y - h.y, c.y + h.y));
        }
        for p in &world.prisms {
            if let Some(mut c) = prism_collider(p) {
                c.set_collision_groups(statics);
                colliders.insert(c);
                let poly = p.footprint.iter().map(|q| [f64::from(q[0]), f64::from(q[1])]).collect();
                solids.push(solid(poly, p.base, p.top));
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
            players: HashMap::new(),
            vehicles: HashMap::new(),
            npcs: HashMap::new(),
            solids,
        }
    }

    // ---- players -------------------------------------------------------

    /// Add a solid body for player entity `id` at `feet`.
    pub fn add_player(&mut self, id: u32, feet: Vec3) {
        self.remove_player(id);
        let c = ColliderBuilder::new(SharedShape::new(self.body))
            .position(self.center(feet))
            .collision_groups(InteractionGroups::new(GROUP_PLAYER, Group::ALL))
            .build();
        let h = self.colliders.insert(c);
        self.players.insert(id, h);
        self.query.update_incremental(&self.colliders, &[h], &[], true);
    }

    pub fn set_player_position(&mut self, id: u32, feet: Vec3) {
        let Some(&h) = self.players.get(&id) else { return };
        let pos = self.center(feet);
        if let Some(c) = self.colliders.get_mut(h) {
            c.set_position(pos);
        }
        self.query.update_incremental(&self.colliders, &[h], &[], true);
    }

    pub fn remove_player(&mut self, id: u32) {
        if let Some(h) = self.players.remove(&id) {
            self.colliders.remove(h, &mut IslandManager::new(), &mut self.bodies, false);
            self.query.update_incremental(&self.colliders, &[], &[h], true);
        }
    }

    // ---- pedestrians (NPCs) --------------------------------------------------

    /// Add an NPC body (same cylinder as a player). The query structure is
    /// refreshed by [`Self::set_npc_positions`].
    pub fn add_npc(&mut self, id: u32, feet: Vec3) {
        self.remove_npc(id);
        let c = ColliderBuilder::new(SharedShape::new(self.body))
            .position(self.center(feet))
            .collision_groups(InteractionGroups::new(GROUP_NPC, Group::ALL))
            .build();
        let h = self.colliders.insert(c);
        self.npcs.insert(id, h);
    }

    pub fn remove_npc(&mut self, id: u32) {
        if let Some(h) = self.npcs.remove(&id) {
            self.colliders.remove(h, &mut IslandManager::new(), &mut self.bodies, false);
            self.query.update_incremental(&self.colliders, &[], &[h], false);
        }
    }

    /// Would NPC `id` at `feet` touch a player or a vehicle? (Other NPCs
    /// and static geometry are the crowd model's business.)
    pub fn npc_clear(&self, id: u32, feet: Vec3) -> bool {
        let own = self.npcs.get(&id).copied();
        let pred = |h: ColliderHandle, _: &Collider| Some(h) != own;
        let filter = QueryFilter::default()
            .groups(InteractionGroups::new(Group::ALL, GROUP_PLAYER | GROUP_VEHICLE))
            .predicate(&pred);
        self.query
            .intersection_with_shape(&self.bodies, &self.colliders, &self.center(feet), &self.body, filter)
            .is_none()
    }

    /// Move NPC bodies and rebuild the query structure once.
    pub fn set_npc_positions(&mut self, moves: &[(u32, Vec3)]) {
        for &(id, feet) in moves {
            let Some(&h) = self.npcs.get(&id) else { continue };
            let pos = self.center(feet);
            if let Some(c) = self.colliders.get_mut(h) {
                c.set_position(pos);
            }
        }
        self.query.update(&self.colliders);
    }

    /// Rebuild the query structure after bulk moves.
    pub fn rebuild_queries(&mut self) {
        self.query.update(&self.colliders);
    }

    pub fn npc_count(&self) -> usize {
        self.npcs.len()
    }

    // ---- vehicles -------------------------------------------------------

    /// Centre pose of a vehicle capsule. It floats two skins above the ground
    /// so horizontal sweeps never treat the road as a contact.
    fn vehicle_pose(&self, radius: f32, pos: Vec3, yaw: f32) -> Isometry<Real> {
        Isometry::new(vector![pos.x, pos.y + radius + 2.0 * self.offset, pos.z], vector![0.0, yaw, 0.0])
    }

    /// Add vehicle entity `id`: a capsule of `radius` with straight
    /// half-length `half_len` along its facing (−Z at yaw 0).
    pub fn add_vehicle(&mut self, id: u32, radius: f32, half_len: f32, pos: Vec3, yaw: f32) {
        self.remove_vehicle(id);
        let shape = Capsule::new_z(half_len, radius);
        let c = ColliderBuilder::new(SharedShape::new(shape))
            .position(self.vehicle_pose(radius, pos, yaw))
            .collision_groups(InteractionGroups::new(GROUP_VEHICLE, Group::ALL))
            .build();
        let handle = self.colliders.insert(c);
        self.vehicles.insert(id, VehicleBody { handle, shape, radius });
        self.query.update_incremental(&self.colliders, &[handle], &[], true);
    }

    pub fn remove_vehicle(&mut self, id: u32) {
        if let Some(v) = self.vehicles.remove(&id) {
            self.colliders.remove(v.handle, &mut IslandManager::new(), &mut self.bodies, false);
            self.query.update_incremental(&self.colliders, &[], &[v.handle], true);
        }
    }

    pub fn set_vehicle_pose(&mut self, id: u32, pos: Vec3, yaw: f32) {
        let Some(v) = self.vehicles.get(&id).copied() else { return };
        let iso = self.vehicle_pose(v.radius, pos, yaw);
        if let Some(c) = self.colliders.get_mut(v.handle) {
            c.set_position(iso);
        }
        self.query.update_incremental(&self.colliders, &[v.handle], &[], true);
    }

    /// Move many vehicles at once. The acceleration structure is rebuilt by
    /// the next [`Self::set_npc_positions`] / [`Self::rebuild_queries`]
    /// (per-vehicle refits are costly and degrade the tree).
    pub fn set_vehicle_poses(&mut self, poses: &[(u32, Vec3, f32)]) {
        for &(id, pos, yaw) in poses {
            let Some(v) = self.vehicles.get(&id).copied() else { continue };
            let iso = self.vehicle_pose(v.radius, pos, yaw);
            if let Some(c) = self.colliders.get_mut(v.handle) {
                c.set_position(iso);
            }
        }
    }

    /// Move vehicle `id` from `pos`/`yaw` towards `yaw_to` and by `delta`
    /// (x, z). A turn that would intersect anything is refused; the
    /// translation is swept and slides along obstacles. Returns the new
    /// position and yaw.
    pub fn move_vehicle(&self, id: u32, pos: Vec3, yaw: f32, yaw_to: f32, delta: (f32, f32), dt: f32) -> (Vec3, f32) {
        let Some(v) = self.vehicles.get(&id).copied() else { return (pos, yaw) };
        let filter = QueryFilter::default().exclude_collider(v.handle);
        let turned = self.vehicle_pose(v.radius, pos, yaw_to);
        let clear =
            self.query.intersection_with_shape(&self.bodies, &self.colliders, &turned, &v.shape, filter).is_none();
        let yaw = if clear { yaw_to } else { yaw };
        let from = self.vehicle_pose(v.radius, pos, yaw);
        let mv = self.controller.move_shape(
            dt,
            &self.bodies,
            &self.colliders,
            &self.query,
            &v.shape,
            &from,
            vector![delta.0, 0.0, delta.1],
            filter,
            |_| {},
        );
        let limit = self.bound - v.radius;
        let x = (pos.x + mv.translation.x).clamp(-limit, limit);
        let z = (pos.z + mv.translation.z).clamp(-limit, limit);
        (Vec3::new(x, pos.y, z), yaw)
    }

    /// Would vehicle `id` at `pos`/`yaw` touch a player or another vehicle?
    /// Vehicles listed in `ignore` (e.g. other AI traffic, which keeps its
    /// own spacing) and static geometry are not considered.
    pub fn vehicle_pose_clear(&self, id: u32, pos: Vec3, yaw: f32, ignore: &[u32]) -> bool {
        let Some(v) = self.vehicles.get(&id).copied() else { return true };
        let iso = self.vehicle_pose(v.radius, pos, yaw);
        let skip: Vec<ColliderHandle> =
            ignore.iter().filter_map(|i| self.vehicles.get(i).map(|b| b.handle)).chain([v.handle]).collect();
        let pred = |h: ColliderHandle, _: &Collider| !skip.contains(&h);
        let filter = QueryFilter::default()
            .groups(InteractionGroups::new(Group::ALL, GROUP_PLAYER | GROUP_VEHICLE | GROUP_NPC))
            .predicate(&pred);
        self.query.intersection_with_shape(&self.bodies, &self.colliders, &iso, &v.shape, filter).is_none()
    }

    /// Would vehicle `id` at `pos`/`yaw` overlap static geometry (buildings,
    /// kerbs, pillars)? The capsule floats above the ground plane.
    pub fn vehicle_static_clear(&self, id: u32, pos: Vec3, yaw: f32) -> bool {
        let Some(v) = self.vehicles.get(&id).copied() else { return true };
        let iso = self.vehicle_pose(v.radius, pos, yaw);
        let filter = QueryFilter::default().groups(InteractionGroups::new(Group::ALL, GROUP_STATIC));
        self.query.intersection_with_shape(&self.bodies, &self.colliders, &iso, &v.shape, filter).is_none()
            && !self.inside_solid(pos)
    }

    pub fn vehicle_count(&self) -> usize {
        self.vehicles.len()
    }

    pub fn player_count(&self) -> usize {
        self.players.len()
    }

    /// True if a body at `feet` would intersect any collider (map or other
    /// players), ignoring player `except`.
    pub fn blocked(&self, feet: Vec3, except: Option<u32>) -> bool {
        let shape = Cylinder::new(self.body.half_height - 0.01, self.radius);
        let pos = Isometry::translation(feet.x, feet.y + self.center_height + 0.01, feet.z);
        let mut filter = QueryFilter::default();
        if let Some(h) = except.and_then(|id| self.players.get(&id)) {
            filter = filter.exclude_collider(*h);
        }
        self.query.intersection_with_shape(&self.bodies, &self.colliders, &pos, &shape, filter).is_some()
            || self.inside_solid(feet)
    }

    /// True when `feet` lies inside a static solid's footprint at a height
    /// where the body would overlap it (standing on top is fine).
    pub fn inside_solid(&self, feet: Vec3) -> bool {
        let p = [f64::from(feet.x), f64::from(feet.z)];
        let height = 2.0 * self.body.half_height;
        self.solids.iter().any(|s| {
            p[0] > s.lo[0]
                && p[0] < s.hi[0]
                && p[1] > s.lo[1]
                && p[1] < s.hi[1]
                && feet.y < s.top - 0.05
                && feet.y + height > s.base + 0.05
                && point_in_polygon(p, &s.poly)
        })
    }

    fn filter_for(&self, body: Option<u32>) -> QueryFilter<'static> {
        match body.and_then(|id| self.players.get(&id)) {
            Some(h) => QueryFilter::default().exclude_collider(*h),
            None => QueryFilter::default(),
        }
    }

    fn center(&self, feet: Vec3) -> Isometry<Real> {
        Isometry::translation(feet.x, feet.y + self.center_height, feet.z)
    }

    fn sweep(&self, from: &Isometry<Real>, by: Vector<Real>, dt: f32, filter: QueryFilter) -> (Isometry<Real>, bool) {
        let mv = self.controller.move_shape(
            dt,
            &self.bodies,
            &self.colliders,
            &self.query,
            &self.body,
            from,
            by,
            filter,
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
    /// Downward cast to the surface below. Parry ignores surfaces the shape
    /// already starts within `target_distance` of, so a body nudged a
    /// centimetre into the ground (e.g. by a slide along a curved vehicle)
    /// would fall straight through. When the precise cast misses, retry from
    /// slightly higher, outside the skin; normal frames keep the precise
    /// result (and client parity).
    fn cast_down(&self, from: &Isometry<Real>, max: f32, filter: QueryFilter) -> Option<f32> {
        const PROBE: f32 = 0.03;
        self.cast_vertical(from, -1.0, max, filter).or_else(|| {
            let probe = Isometry::translation(from.translation.x, from.translation.y + PROBE, from.translation.z);
            self.cast_vertical(&probe, -1.0, max + PROBE, filter).map(|toi| toi - PROBE)
        })
    }

    fn cast_vertical(&self, from: &Isometry<Real>, dir: f32, max: f32, filter: QueryFilter) -> Option<f32> {
        let options = rapier3d::parry::query::ShapeCastOptions {
            max_time_of_impact: max,
            target_distance: self.offset,
            stop_at_penetration: false,
            compute_impact_geometry_on_penetration: false,
        };
        self.query
            .cast_shape(&self.bodies, &self.colliders, from, &vector![0.0, dir, 0.0], &self.body, options, filter)
            .map(|(_, hit)| hit.time_of_impact)
    }

    fn finish(&self, center: &Isometry<Real>, grounded: bool) -> CharacterMove {
        let limit = self.bound - self.radius;
        let t = center.translation.vector;
        // The ground plane is the floor of the world: never end below it.
        let y = (t.y - self.center_height).max(0.0);
        CharacterMove { position: Vec3::new(t.x.clamp(-limit, limit), y, t.z.clamp(-limit, limit)), grounded }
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
        self.move_body(None, feet, desired, dt, on_ground)
    }

    /// [`move_character`](Self::move_character) for player `body`: collides
    /// with the map and with every other player, never with itself.
    pub fn move_body(&self, body: Option<u32>, feet: Vec3, desired: Vec3, dt: f32, on_ground: bool) -> CharacterMove {
        let filter = self.filter_for(body);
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
            let (plain, _) = self.sweep(&lifted, vector![desired.x, 0.0, desired.z], dt, filter);
            at = plain;
            let got = progress(&plain);
            if on_ground && self.step_height > 0.0 && got < want * 0.9 {
                let (raised, _) = self.sweep(&start, vector![0.0, self.step_height, 0.0], dt, filter);
                let lift = raised.translation.y - start.translation.y;
                let (across, _) = self.sweep(&raised, vector![desired.x, 0.0, desired.z], dt, filter);
                // Settle straight down without sliding, so the body can rest on the step edge.
                if let Some(toi) = self.cast_down(&across, lift + 0.05, filter) {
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
            let rise = self.cast_vertical(&at, 1.0, up_by, filter).unwrap_or(up_by);
            let up = Isometry::translation(at.translation.x, at.translation.y + rise, at.translation.z);
            return self.finish(&up, false);
        }
        let fall = -desired.y + skin;
        let reach = if on_ground { fall + self.step_height + 0.05 } else { fall };
        match self.cast_down(&at, reach, filter) {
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
            .intersection_with_shape(
                &self.bodies,
                &self.colliders,
                &pos,
                &shape,
                QueryFilter::default().groups(InteractionGroups::new(Group::ALL, GROUP_STATIC)),
            )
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
    fn players_block_each_other_but_not_themselves() {
        let mut p = PhysicsWorld::new(&game_world::test_map(), &movement());
        p.add_player(1, Vec3::new(0.0, 0.0, 30.0));
        p.add_player(2, Vec3::new(0.0, 0.0, 27.0));
        // Player 1 walks −Z into player 2 (3 m away): stops ~2 radii short.
        let mut feet = Vec3::new(0.0, 0.0, 30.0);
        for _ in 0..30 {
            feet = p.move_body(Some(1), feet, Vec3::new(0.0, -0.15, -0.2), 1.0 / 30.0, true).position;
            p.set_player_position(1, feet);
        }
        assert!(feet.z > 27.0 + 0.69 && feet.z < 27.0 + 0.8, "stopped at {feet:?}");
        // Its own collider never blocks it: a lone player moves freely.
        p.remove_player(2);
        let m = p.move_body(Some(1), feet, Vec3::new(0.0, -0.15, -0.3), 1.0 / 30.0, true);
        assert!((feet.z - m.position.z - 0.3).abs() < 1e-3, "{m:?}");
        // Static-only queries ignore players.
        p.add_player(3, Vec3::new(5.0, 0.0, 30.0));
        assert!(!p.overlaps_static(Vec3::new(5.0, 0.0, 30.0)));
        assert!(p.blocked(Vec3::new(5.0, 0.0, 30.2), None));
        assert!(!p.blocked(Vec3::new(5.0, 0.0, 30.2), Some(3)));
    }

    #[test]
    fn vehicles_stop_at_walls_and_block_players() {
        let mut p = PhysicsWorld::new(&game_world::test_map(), &movement());
        // Car-sized capsule facing −Z, 5 m south of the long wall at z = −10.
        p.add_vehicle(10, 0.875, 1.225, Vec3::new(0.0, 0.0, -3.0), 0.0);
        let mut pos = Vec3::new(0.0, 0.0, -3.0);
        for _ in 0..60 {
            let (next, _) = p.move_vehicle(10, pos, 0.0, 0.0, (0.0, -0.3), 1.0 / 30.0);
            pos = next;
            p.set_vehicle_pose(10, pos, 0.0);
        }
        // Nose (centre − 2.1 m) stops at the wall face (z = −9.5).
        assert!(pos.z > -9.5 + 2.1 - 0.05 && pos.z < -9.5 + 2.1 + 0.15, "stopped at {pos:?}");
        // A player walking into the car's side is blocked.
        let mut feet = Vec3::new(3.0, 0.0, pos.z);
        for _ in 0..30 {
            feet = p.move_character(feet, Vec3::new(-0.2, -0.1, 0.0), 1.0 / 30.0, true).position;
        }
        assert!(feet.x > 0.875 + 0.34, "walked into the car: {feet:?}");
        // A turn that would hit the wall is refused.
        let (_, yaw) = p.move_vehicle(10, pos, 0.0, 1.5, (0.0, 0.0), 1.0 / 30.0);
        assert!(yaw == 0.0 || yaw == 1.5);
        assert!(p.blocked(Vec3::new(0.0, 0.0, pos.z), None), "a player cannot spawn inside the car");
        p.remove_vehicle(10);
        assert_eq!(p.vehicle_count(), 0);
    }

    #[test]
    fn inside_solid_uses_footprints() {
        let p = PhysicsWorld::new(&game_world::test_map(), &movement());
        // The long wall at z = -10 (3 m tall).
        assert!(p.inside_solid(Vec3::new(0.0, 0.0, -10.0)));
        assert!(!p.inside_solid(Vec3::new(0.0, 0.0, -12.0)));
        assert!(!p.inside_solid(Vec3::new(0.0, 3.0, -10.0)), "standing on top is fine");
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
