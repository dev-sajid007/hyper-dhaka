use std::collections::{HashMap, HashSet, VecDeque};

use bevy_ecs::prelude::*;
use game_physics::PhysicsWorld;
use game_player::{check_step, step_player_body, PlayerKinematics, Violation};
use game_protocol::{
    EntityId, EntityKind, EntityState, Input, MovementConfig, PlayerId, Vec3, VehicleInfo, VehicleSpec, WorldConfig,
};
use game_vehicle::{capsule, drive, settle, Controls, VehicleKinematics};

/// Inputs buffered per player before the oldest are discarded.
pub const MAX_PENDING_INPUTS: usize = 8;
/// Backlog above which two inputs are consumed in one tick.
const CATCH_UP_BACKLOG: usize = 2;
/// Players below this height are respawned (should never happen with the
/// ground collider; guards against tunnelling bugs).
const KILL_PLANE_Y: f32 = -20.0;
/// How close (feet to vehicle centre) a player must be to get in (m).
pub const ENTER_RADIUS: f32 = 3.5;
/// Fastest a vehicle may be moving for its driver to get out (m/s).
pub const EXIT_MAX_SPEED: f32 = 2.0;

#[derive(Component, Debug, Clone, Copy)]
pub struct NetId(pub EntityId);

#[derive(Component, Debug, Clone, Copy)]
pub struct PlayerTag {
    pub spawn: Vec3,
}

/// Who a player is: an account or a guest session.
#[derive(Component, Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// Stable unique key: the account id, or `guest:<uuid>`.
    pub key: String,
    pub name: String,
    pub guest: bool,
}

impl Identity {
    pub fn guest(n: u32) -> Self {
        Self { key: format!("guest:test-{n}"), name: format!("guest-{n}"), guest: true }
    }
}

#[derive(Component, Debug, Clone, Copy)]
pub struct Kinematics(pub PlayerKinematics);

/// Last state that passed the collision invariants; restored on violation.
#[derive(Component, Debug, Clone, Copy)]
pub struct LastSafe(pub PlayerKinematics);

/// The vehicle a player is driving, if any.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct Seat(pub Option<EntityId>);

#[derive(Component, Debug, Clone)]
pub struct Vehicle {
    pub spec: VehicleSpec,
    pub kin: VehicleKinematics,
    pub last_safe: VehicleKinematics,
    pub driver: Option<EntityId>,
}

/// A recovered invariant violation, reported to the runner for metrics/logs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Recovery {
    pub entity: EntityId,
    pub violation: Violation,
    pub at: Vec3,
}

#[derive(Resource, Default)]
struct Diagnostics {
    recoveries: Vec<Recovery>,
}

#[derive(Component, Debug, Default)]
pub struct InputQueue {
    pending: VecDeque<Input>,
    last: Input,
    ack_seq: u32,
    dropped: u64,
    /// `interact` of the last consumed input, for edge detection.
    prev_interact: bool,
}

#[derive(Resource)]
struct Physics(PhysicsWorld);

#[derive(Resource)]
struct Movement(MovementConfig);

#[derive(Resource, Clone, Copy)]
struct FixedDt(f32);

type PlayerQuery<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static NetId,
        &'static PlayerTag,
        &'static mut Kinematics,
        &'static mut InputQueue,
        &'static mut LastSafe,
        &'static mut Seat,
    ),
    Without<Vehicle>,
>;

/// Advance one vehicle by one step with collision and invariants.
fn step_vehicle(
    physics: &mut PhysicsWorld,
    id: EntityId,
    v: &mut Vehicle,
    c: Controls,
    dt: f32,
    diag: &mut Diagnostics,
) {
    let p = drive(&v.spec, &v.kin, c, dt);
    let (pos, yaw) = physics.move_vehicle(id, v.kin.position, v.kin.yaw, p.yaw, p.delta, dt);
    let next = settle(&v.kin, &p, pos, yaw, dt);
    let finite = next.position.is_finite() && next.yaw.is_finite() && next.speed.is_finite();
    if !finite || physics.inside_solid(next.position) {
        let violation = if finite { Violation::InsideSolid } else { Violation::NonFinite };
        diag.recoveries.push(Recovery { entity: id, violation, at: next.position });
        v.kin = VehicleKinematics { speed: 0.0, ..v.last_safe };
    } else {
        v.kin = next;
        v.last_safe = next;
    }
    physics.set_vehicle_pose(id, v.kin.position, v.kin.yaw);
}

/// Where a driver can step out: left door, right door, rear, front.
fn exit_candidates(v: &Vehicle, player_radius: f32) -> [Vec3; 4] {
    let (fx, fz) = v.kin.forward();
    let (rx, rz) = (-fz, fx); // right of the facing direction
    let side = v.spec.width / 2.0 + player_radius + 0.25;
    let end = v.spec.length / 2.0 + player_radius + 0.3;
    let at = |dx: f32, dz: f32| Vec3::new(v.kin.position.x + dx, v.kin.position.y, v.kin.position.z + dz);
    [at(-rx * side, -rz * side), at(rx * side, rz * side), at(-fx * end, -fz * end), at(fx * end, fz * end)]
}

fn simulate(
    mut physics: ResMut<Physics>,
    movement: Res<Movement>,
    dt: Res<FixedDt>,
    mut diagnostics: ResMut<Diagnostics>,
    mut players: PlayerQuery,
    mut vehicles: Query<(Entity, &NetId, &mut Vehicle)>,
) {
    let dt = dt.0;
    let vmap: HashMap<EntityId, Entity> = vehicles.iter().map(|(e, id, _)| (id.0, e)).collect();
    let mut driven: HashSet<EntityId> = HashSet::new();
    // Deterministic order: players move one after another, each seeing the
    // others' already-updated positions.
    let mut order: Vec<(EntityId, Entity)> = players.iter().map(|(e, id, ..)| (id.0, e)).collect();
    order.sort_unstable_by_key(|(id, _)| *id);
    for (id, e) in order {
        let Ok((_, _, tag, mut kin, mut queue, mut safe, mut seat)) = players.get_mut(e) else { continue };
        let steps = if queue.pending.len() > CATCH_UP_BACKLOG { 2 } else { 1 };
        for _ in 0..steps {
            let (input, fresh) = match queue.pending.pop_front() {
                Some(input) => {
                    queue.ack_seq = input.seq;
                    queue.last = input;
                    (input, true)
                }
                // Starved: keep moving as last requested, but never re-jump or re-interact.
                None => (Input { jump: false, ..queue.last }, false),
            };
            let pressed = fresh && input.interact && !queue.prev_interact;
            if fresh {
                queue.prev_interact = input.interact;
            }

            if pressed {
                match seat.0 {
                    None => {
                        // Get into the nearest free vehicle in reach.
                        let me = kin.0.position;
                        let mut best: Option<(f32, EntityId)> = None;
                        for (_, vid, v) in vehicles.iter() {
                            let d = (v.kin.position.x - me.x).hypot(v.kin.position.z - me.z);
                            if v.driver.is_none() && d <= ENTER_RADIUS && best.is_none_or(|(bd, _)| d < bd) {
                                best = Some((d, vid.0));
                            }
                        }
                        if let Some((_, vid)) = best {
                            if let Ok((_, _, mut v)) = vehicles.get_mut(vmap[&vid]) {
                                v.driver = Some(id);
                                seat.0 = Some(vid);
                                physics.0.remove_player(id);
                            }
                        }
                    }
                    Some(vid) => {
                        // Get out at the first clear spot if slow enough.
                        if let Ok((_, _, mut v)) = vehicles.get_mut(vmap[&vid]) {
                            if v.kin.speed.abs() <= EXIT_MAX_SPEED {
                                let spot = exit_candidates(&v, movement.0.capsule_radius)
                                    .into_iter()
                                    .find(|p| !physics.0.blocked(*p, None));
                                if let Some(p) = spot {
                                    v.driver = None;
                                    seat.0 = None;
                                    kin.0 = PlayerKinematics {
                                        facing: v.kin.yaw,
                                        grounded: true,
                                        ..PlayerKinematics::spawn_at(p)
                                    };
                                    safe.0 = kin.0;
                                    physics.0.add_player(id, p);
                                }
                            }
                        }
                    }
                }
            }

            if let Some(vid) = seat.0 {
                let Ok((_, _, mut v)) = vehicles.get_mut(vmap[&vid]) else {
                    seat.0 = None;
                    continue;
                };
                step_vehicle(&mut physics.0, vid, &mut v, Controls::from(&input), dt, &mut diagnostics);
                driven.insert(vid);
                // The driver rides along: their entity mirrors the vehicle.
                kin.0 = PlayerKinematics {
                    position: v.kin.position,
                    velocity: v.kin.velocity(),
                    facing: v.kin.yaw,
                    grounded: true,
                };
                safe.0 = kin.0;
                continue;
            }

            let before = kin.0;
            step_player_body(&physics.0, Some(id), &movement.0, &mut kin.0, &input, dt);
            match check_step(&physics.0, &movement.0, &before, &kin.0, dt) {
                Ok(()) => {
                    if kin.0.grounded {
                        safe.0 = kin.0;
                    }
                }
                Err(violation) => {
                    diagnostics.recoveries.push(Recovery { entity: id, violation, at: kin.0.position });
                    kin.0 = PlayerKinematics { velocity: Vec3::ZERO, ..safe.0 };
                }
            }
        }
        if seat.0.is_none() {
            if kin.0.position.y < KILL_PLANE_Y {
                kin.0 = PlayerKinematics::spawn_at(tag.spawn);
            }
            physics.0.set_player_position(id, kin.0.position);
        }
    }

    // Vehicles nobody drove this tick coast to a stop.
    for (_, vid, mut v) in vehicles.iter_mut() {
        if driven.contains(&vid.0) || (v.kin.speed == 0.0 && v.kin.steer == 0.0) {
            continue;
        }
        step_vehicle(&mut physics.0, vid.0, &mut v, Controls::default(), dt, &mut diagnostics);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spawned {
    pub player: PlayerId,
    pub entity: EntityId,
}

/// Headless authoritative simulation. Owns the ECS world; not thread-safe by
/// design — it lives on the simulation thread.
pub struct Simulation {
    world: World,
    schedule: Schedule,
    tick: u32,
    next_player: PlayerId,
    next_entity: EntityId,
    players: HashMap<PlayerId, Entity>,
    spawns: Vec<Vec3>,
    removed: Vec<EntityId>,
}

impl Simulation {
    pub fn new(world_cfg: &WorldConfig, movement: MovementConfig, tick_hz: u32) -> Self {
        let mut world = World::new();
        world.insert_resource(Physics(PhysicsWorld::new(world_cfg, &movement)));
        world.insert_resource(Movement(movement));
        world.insert_resource(FixedDt(1.0 / tick_hz as f32));
        world.insert_resource(Diagnostics::default());
        let mut schedule = Schedule::default();
        schedule.add_systems(simulate);
        let mut sim = Self {
            world,
            schedule,
            tick: 0,
            next_player: 1,
            next_entity: 1,
            players: HashMap::new(),
            spawns: world_cfg.spawn_points.clone(),
            removed: Vec::new(),
        };
        for v in &world_cfg.vehicles {
            sim.spawn_vehicle(game_vehicle::spec(v.model), v.position, v.yaw);
        }
        sim
    }

    /// Place a parked vehicle; returns its entity id.
    pub fn spawn_vehicle(&mut self, spec: VehicleSpec, position: Vec3, yaw: f32) -> EntityId {
        let id = self.next_entity;
        self.next_entity += 1;
        let (r, half) = capsule(&spec);
        let kin = VehicleKinematics::parked(position, yaw);
        self.world.resource_mut::<Physics>().0.add_vehicle(id, r, half, position, yaw);
        self.world.spawn((NetId(id), Vehicle { spec, kin, last_safe: kin, driver: None }));
        id
    }

    pub fn tick(&self) -> u32 {
        self.tick
    }

    pub fn player_count(&self) -> usize {
        self.players.len()
    }

    /// The spawn point farthest from existing players, nudged outwards in
    /// rings until the body fits without touching anyone or anything.
    fn pick_spawn(&mut self) -> Vec3 {
        let occupied: Vec<Vec3> = self.world.query::<&Kinematics>().iter(&self.world).map(|k| k.0.position).collect();
        let score = |s: &Vec3| occupied.iter().map(|p| (p.x - s.x).hypot(p.z - s.z)).fold(f32::INFINITY, f32::min);
        let mut spawns = self.spawns.clone();
        spawns.sort_by(|a, b| score(b).total_cmp(&score(a)));
        let physics = &self.world.resource::<Physics>().0;
        for base in &spawns {
            for ring in 0..8 {
                let r = ring as f32 * 1.0;
                let tries = if ring == 0 { 1 } else { 8 };
                for k in 0..tries {
                    let a = k as f32 * std::f32::consts::TAU / tries as f32;
                    let p = Vec3::new(base.x + r * a.cos(), base.y, base.z + r * a.sin());
                    if !physics.blocked(p, None) {
                        return p;
                    }
                }
            }
        }
        spawns.first().copied().unwrap_or(Vec3::ZERO)
    }

    /// Spawn an anonymous test player (unique guest identity).
    pub fn spawn_player(&mut self) -> Spawned {
        let n = self.next_player;
        self.spawn_identified(Identity::guest(n))
    }

    /// The player currently connected with identity `key`, if any.
    pub fn player_with_key(&mut self, key: &str) -> Option<PlayerId> {
        let entity = self.world.query::<(Entity, &Identity)>().iter(&self.world).find(|(_, i)| i.key == key)?.0;
        self.players.iter().find(|(_, e)| **e == entity).map(|(p, _)| *p)
    }

    /// Where a player is (their vehicle's position while driving).
    pub fn focus(&self, player: PlayerId) -> Option<(EntityId, Vec3, Option<EntityId>)> {
        let &e = self.players.get(&player)?;
        let net = self.world.get::<NetId>(e)?.0;
        let pos = self.world.get::<Kinematics>(e)?.0.position;
        let seat = self.world.get::<Seat>(e).and_then(|s| s.0);
        Some((net, pos, seat))
    }

    pub fn spawn_identified(&mut self, identity: Identity) -> Spawned {
        let spawn = self.pick_spawn();
        let player = self.next_player;
        let entity = self.next_entity;
        self.next_player += 1;
        self.next_entity += 1;
        let start = PlayerKinematics::spawn_at(spawn);
        let e = self
            .world
            .spawn((
                NetId(entity),
                PlayerTag { spawn },
                Kinematics(start),
                InputQueue::default(),
                LastSafe(start),
                Seat::default(),
                identity,
            ))
            .id();
        self.world.resource_mut::<Physics>().0.add_player(entity, spawn);
        self.players.insert(player, e);
        Spawned { player, entity }
    }

    /// Remove a player's entity; returns false if it was already gone. A
    /// driver's vehicle is left parked where it is.
    pub fn despawn_player(&mut self, player: PlayerId) -> bool {
        let Some(e) = self.players.remove(&player) else { return false };
        if let Some(net) = self.world.get::<NetId>(e).copied() {
            self.removed.push(net.0);
            self.world.resource_mut::<Physics>().0.remove_player(net.0);
            if let Some(Seat(Some(vid))) = self.world.get::<Seat>(e).copied() {
                let mut q = self.world.query::<(&NetId, &mut Vehicle)>();
                for (id, mut v) in q.iter_mut(&mut self.world) {
                    if id.0 == vid {
                        v.driver = None;
                    }
                }
            }
        }
        self.world.despawn(e)
    }

    /// Queue an already validated, in-order input.
    pub fn push_input(&mut self, player: PlayerId, input: Input) {
        let Some(&e) = self.players.get(&player) else { return };
        if let Some(mut q) = self.world.get_mut::<InputQueue>(e) {
            if q.pending.back().is_some_and(|last| input.seq <= last.seq) || input.seq <= q.ack_seq {
                return;
            }
            if q.pending.len() >= MAX_PENDING_INPUTS {
                q.pending.pop_front();
                q.dropped += 1;
            }
            q.pending.push_back(input);
        }
    }

    pub fn ack_seq(&self, player: PlayerId) -> u32 {
        self.players.get(&player).and_then(|&e| self.world.get::<InputQueue>(e)).map_or(0, |q| q.ack_seq)
    }

    pub fn step(&mut self) {
        self.schedule.run(&mut self.world);
        self.tick = self.tick.wrapping_add(1);
    }

    pub fn entity_states(&mut self) -> Vec<EntityState> {
        let mut out: Vec<EntityState> = self
            .world
            .query::<(&NetId, &Kinematics, &Seat, &Identity)>()
            .iter(&self.world)
            .map(|(id, k, seat, who)| EntityState {
                id: id.0,
                kind: EntityKind::Player,
                position: k.0.position,
                rotation: k.0.rotation(),
                velocity: k.0.velocity,
                vehicle: None,
                seat: seat.0,
                name: Some(who.name.clone()),
            })
            .collect();
        out.extend(self.world.query::<(&NetId, &Vehicle)>().iter(&self.world).map(|(id, v)| EntityState {
            id: id.0,
            kind: EntityKind::Vehicle,
            position: v.kin.position,
            rotation: v.kin.rotation(),
            velocity: v.kin.velocity(),
            vehicle: Some(VehicleInfo {
                model: v.spec.model,
                driver: v.driver,
                steer: v.kin.steer,
                speed: v.kin.speed,
            }),
            seat: None,
            name: None,
        }));
        out.sort_by_key(|e| e.id);
        out
    }

    /// Invariant violations recovered since the last call.
    pub fn take_recoveries(&mut self) -> Vec<Recovery> {
        std::mem::take(&mut self.world.resource_mut::<Diagnostics>().recoveries)
    }

    /// Body count in the physics world (for tests and diagnostics).
    pub fn physics_players(&self) -> usize {
        self.world.resource::<Physics>().0.player_count()
    }

    /// Entities removed since the last call.
    pub fn take_removed(&mut self) -> Vec<EntityId> {
        std::mem::take(&mut self.removed)
    }

    pub fn player_state(&self, player: PlayerId) -> Option<PlayerKinematics> {
        self.players.get(&player).and_then(|&e| self.world.get::<Kinematics>(e)).map(|k| k.0)
    }

    /// The vehicle a player is driving.
    pub fn seat_of(&self, player: PlayerId) -> Option<EntityId> {
        self.players.get(&player).and_then(|&e| self.world.get::<Seat>(e)).and_then(|s| s.0)
    }

    pub fn vehicle_state(&mut self, id: EntityId) -> Option<(VehicleKinematics, Option<EntityId>)> {
        self.world
            .query::<(&NetId, &Vehicle)>()
            .iter(&self.world)
            .find(|(n, _)| n.0 == id)
            .map(|(_, v)| (v.kin, v.driver))
    }

    /// Entity ids of all vehicles.
    pub fn vehicle_ids(&mut self) -> Vec<EntityId> {
        let mut ids: Vec<EntityId> =
            self.world.query::<(&NetId, &Vehicle)>().iter(&self.world).map(|(n, _)| n.0).collect();
        ids.sort_unstable();
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use game_player::default_movement;

    fn sim() -> Simulation {
        Simulation::new(&game_world::test_map(), default_movement(), 30)
    }

    fn fwd(seq: u32) -> Input {
        Input { seq, move_x: 0.0, move_z: 1.0, yaw: 0.0, jump: false, sprint: false, interact: false }
    }

    #[test]
    fn players_get_distinct_ids_and_spawns() {
        let mut s = sim();
        let a = s.spawn_player();
        let b = s.spawn_player();
        assert_ne!(a.player, b.player);
        assert_ne!(a.entity, b.entity);
        let (pa, pb) = (s.player_state(a.player).unwrap(), s.player_state(b.player).unwrap());
        assert_ne!(pa.position, pb.position);
    }

    #[test]
    fn players_collide_and_never_overlap() {
        let mut s = sim();
        let a = s.spawn_player();
        let b = s.spawn_player();
        assert_eq!(s.physics_players(), 2);
        for _ in 0..10 {
            s.step();
        }
        // Walk A straight at B along X.
        let (pa, pb) = (s.player_state(a.player).unwrap().position, s.player_state(b.player).unwrap().position);
        let toward = Input {
            seq: 0,
            move_x: (pb.x - pa.x).signum(),
            move_z: 0.0,
            yaw: 0.0,
            jump: false,
            sprint: true,
            interact: false,
        };
        for seq in 1..=90 {
            s.push_input(a.player, Input { seq, ..toward });
            s.step();
            let (pa, pb) = (s.player_state(a.player).unwrap().position, s.player_state(b.player).unwrap().position);
            assert!((pa.x - pb.x).hypot(pa.z - pb.z) >= 0.69, "overlap at seq {seq}: {pa:?} {pb:?}");
        }
        assert!(s.take_recoveries().is_empty());
        s.despawn_player(b.player);
        assert_eq!(s.physics_players(), 1);
    }

    #[test]
    fn spawns_do_not_overlap_when_crowded() {
        let mut s = sim();
        let ids: Vec<_> = (0..6).map(|_| s.spawn_player()).collect();
        let pos: Vec<Vec3> = ids.iter().map(|i| s.player_state(i.player).unwrap().position).collect();
        for i in 0..pos.len() {
            for j in i + 1..pos.len() {
                assert!((pos[i].x - pos[j].x).hypot(pos[i].z - pos[j].z) >= 0.7, "{i} and {j} overlap");
            }
        }
    }

    fn walk_to(s: &mut Simulation, p: PlayerId, target: Vec3, seq: &mut u32) {
        for _ in 0..300 {
            let me = s.player_state(p).unwrap().position;
            let (dx, dz) = (target.x - me.x, target.z - me.z);
            if dx.hypot(dz) < 2.0 {
                break;
            }
            *seq += 1;
            let yaw = (-dx).atan2(-dz);
            s.push_input(
                p,
                Input { seq: *seq, move_x: 0.0, move_z: 1.0, yaw, jump: false, sprint: false, interact: false },
            );
            s.step();
        }
    }

    fn press(s: &mut Simulation, p: PlayerId, seq: &mut u32, base: Input) {
        *seq += 1;
        s.push_input(p, Input { seq: *seq, interact: true, ..base });
        s.step();
        *seq += 1;
        s.push_input(p, Input { seq: *seq, interact: false, ..base });
        s.step();
    }

    #[test]
    fn enter_drive_and_exit_a_vehicle() {
        let mut s = sim();
        let car = s.vehicle_ids()[0];
        let a = s.spawn_player();
        let mut seq = 0;
        let (k, _) = s.vehicle_state(car).unwrap();
        walk_to(&mut s, a.player, k.position, &mut seq);
        let idle = Input { seq: 0, move_x: 0.0, move_z: 0.0, yaw: 0.0, jump: false, sprint: false, interact: false };
        press(&mut s, a.player, &mut seq, idle);
        assert_eq!(s.seat_of(a.player), Some(car));
        assert_eq!(s.vehicle_state(car).unwrap().1, Some(a.entity));
        assert_eq!(s.physics_players(), 0, "driver's body leaves the physics world");
        // Holding interact toggles once (here: out), not every tick.
        for _ in 0..3 {
            seq += 1;
            s.push_input(a.player, Input { seq, interact: true, ..idle });
            s.step();
        }
        assert_eq!(s.seat_of(a.player), None, "held E got out once and stayed out");
        seq += 1;
        s.push_input(a.player, Input { seq, ..idle }); // release
        s.step();
        press(&mut s, a.player, &mut seq, idle);
        assert_eq!(s.seat_of(a.player), Some(car), "a fresh press gets back in");

        // Drive forward for 2 s: the car moves and the driver rides along.
        let start = s.vehicle_state(car).unwrap().0.position;
        for _ in 0..60 {
            seq += 1;
            s.push_input(a.player, Input { seq, move_z: 1.0, ..idle });
            s.step();
        }
        let (k, _) = s.vehicle_state(car).unwrap();
        assert!(k.speed > 5.0, "speed {}", k.speed);
        assert!((k.position.z - start.z).abs() > 5.0, "car moved: {:?}", k.position);
        assert_eq!(s.player_state(a.player).unwrap().position, k.position);
        // Too fast to get out.
        press(&mut s, a.player, &mut seq, Input { move_z: 1.0, ..idle });
        assert_eq!(s.seat_of(a.player), Some(car));
        // Brake to a stop, then get out beside the car.
        for _ in 0..90 {
            seq += 1;
            s.push_input(a.player, Input { seq, move_z: -1.0, ..idle });
            s.step();
            if s.vehicle_state(car).unwrap().0.speed <= 0.0 {
                break;
            }
        }
        press(&mut s, a.player, &mut seq, idle);
        assert_eq!(s.seat_of(a.player), None);
        assert_eq!(s.vehicle_state(car).unwrap().1, None);
        assert_eq!(s.physics_players(), 1);
        let p = s.player_state(a.player).unwrap().position;
        let (k, _) = s.vehicle_state(car).unwrap();
        let d = (p.x - k.position.x).hypot(p.z - k.position.z);
        assert!(d > 1.0 && d < 2.5, "exited {d} m from the car centre");
        assert!(s.take_recoveries().is_empty());
    }

    #[test]
    fn cannot_enter_from_afar_or_an_occupied_vehicle() {
        let mut s = sim();
        let car = s.vehicle_ids()[0];
        let a = s.spawn_player();
        let b = s.spawn_player();
        let idle = Input { seq: 0, move_x: 0.0, move_z: 0.0, yaw: 0.0, jump: false, sprint: false, interact: false };
        let mut seq_a = 0;
        press(&mut s, a.player, &mut seq_a, idle);
        assert_eq!(s.seat_of(a.player), None, "spawn is > 3.5 m from every vehicle");
        let (k, _) = s.vehicle_state(car).unwrap();
        walk_to(&mut s, a.player, k.position, &mut seq_a);
        press(&mut s, a.player, &mut seq_a, idle);
        assert_eq!(s.seat_of(a.player), Some(car));
        let mut seq_b = 0;
        walk_to(&mut s, b.player, k.position, &mut seq_b);
        press(&mut s, b.player, &mut seq_b, idle);
        assert_ne!(s.seat_of(b.player), Some(car), "car already has a driver");
        // Driver disconnects: the car stays, without a driver.
        s.despawn_player(a.player);
        assert_eq!(s.vehicle_state(car).unwrap().1, None);
        press(&mut s, b.player, &mut seq_b, idle);
        assert_eq!(s.seat_of(b.player), Some(car));
    }

    #[test]
    fn snapshots_carry_vehicles_and_seats() {
        let mut s = sim();
        let ids = s.vehicle_ids();
        assert_eq!(ids.len(), 2, "test yard has a car and a CNG");
        let states = s.entity_states();
        let v = states.iter().find(|e| e.id == ids[1]).unwrap();
        assert_eq!(v.kind, EntityKind::Vehicle);
        assert_eq!(v.vehicle.unwrap().model, game_protocol::VehicleModel::Cng);
    }

    #[test]
    fn despawn_reports_removal_once() {
        let mut s = sim();
        let a = s.spawn_player();
        let b = s.spawn_player();
        assert!(s.despawn_player(a.player));
        assert!(!s.despawn_player(a.player));
        assert_eq!(s.take_removed(), vec![a.entity]);
        assert!(s.take_removed().is_empty());
        let ids: Vec<_> = s.entity_states().iter().filter(|e| e.kind == EntityKind::Player).map(|e| e.id).collect();
        assert_eq!(ids, vec![b.entity]);
    }

    #[test]
    fn inputs_consumed_in_order_and_acked() {
        let mut s = sim();
        let a = s.spawn_player();
        for seq in 1..=3 {
            s.push_input(a.player, fwd(seq));
        }
        // Duplicate and out-of-order are ignored.
        s.push_input(a.player, fwd(2));
        s.push_input(a.player, fwd(3));
        s.step();
        assert!(s.ack_seq(a.player) >= 1);
        s.step();
        s.step();
        assert_eq!(s.ack_seq(a.player), 3);
        s.push_input(a.player, fwd(1));
        s.step();
        assert_eq!(s.ack_seq(a.player), 3);
    }

    #[test]
    fn queue_is_bounded() {
        let mut s = sim();
        let a = s.spawn_player();
        for seq in 1..=50 {
            s.push_input(a.player, fwd(seq));
        }
        s.step();
        // Oldest dropped: the first consumed input is from the newest window.
        assert!(s.ack_seq(a.player) > 50 - MAX_PENDING_INPUTS as u32);
    }

    #[test]
    fn player_moves_forward_with_input() {
        let mut s = sim();
        let a = s.spawn_player();
        for _ in 0..10 {
            s.step();
        }
        let z0 = s.player_state(a.player).unwrap().position.z;
        for seq in 1..=30 {
            s.push_input(a.player, fwd(seq));
            s.step();
        }
        let z1 = s.player_state(a.player).unwrap().position.z;
        assert!(z0 - z1 > 3.5, "moved {}", z0 - z1);
        assert_eq!(s.tick(), 40);
    }
}
