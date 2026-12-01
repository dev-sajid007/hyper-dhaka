mod economy;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use bevy_ecs::prelude::*;
pub use economy::{EconomyWrite, Profile, Purse};
use game_mission::{Event as MissionEvent, MissionRecord, Missions, PlayerCtx};
use game_npc::{Crowd, CrowdParams, VehicleSeen, WalkNet};
use game_physics::PhysicsWorld;
use game_player::{check_step, step_player_body, PlayerKinematics, Violation};
use game_protocol::{
    EntityId, EntityKind, EntityState, Input, MissionCommand, MovementConfig, PlayerId, ServerMessage, Vec3,
    VehicleInfo, VehicleModel, VehicleSpec, WorldConfig,
};
use game_protocol::{GameClock, NpcInfo, Quat, WalkGraph};
use game_traffic::{CarSpec, Network, NetworkError, Obstacle, Traffic};
use game_vehicle::{capsule, drive, settle, Controls, VehicleKinematics};
use rand::Rng;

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
/// An AI car stuck this long with no player nearby is removed (s).
const STUCK_REMOVE_S: f32 = 90.0;
/// Hijacked cars left alone this long with no player nearby are removed (s).
const ABANDONED_REMOVE_S: f32 = 120.0;
/// "Nobody nearby" for the clean-ups above (m).
const NOBODY_WITHIN: f32 = 60.0;

#[derive(Component, Debug, Clone, Copy)]
pub struct NetId(pub EntityId);

#[derive(Component, Debug, Clone, Copy)]
pub struct PlayerTag {
    pub spawn: Vec3,
}

/// Who a player is: an account or a guest session.
#[derive(Component, Debug, Clone, PartialEq)]
pub struct Identity {
    /// Stable unique key: the account id, or `guest:<uuid>`.
    pub key: String,
    pub name: String,
    pub guest: bool,
    /// Stored mission totals (accounts): completed count and taka earned.
    pub missions_completed: u32,
    pub missions_earned: u64,
    /// Money, belongings, look and resume point.
    pub profile: Profile,
}

impl Identity {
    pub fn guest(n: u32) -> Self {
        Self {
            key: format!("guest:test-{n}"),
            name: format!("guest-{n}"),
            guest: true,
            missions_completed: 0,
            missions_earned: 0,
            profile: Profile::guest(),
        }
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
    /// Traffic-simulation key while an AI drives it.
    pub ai: Option<u64>,
    pub brake: bool,
    pub indicator: i8,
    /// For a hijacked (formerly AI) car: seconds left alone, for clean-up.
    pub abandoned: Option<f32>,
    /// Owned by this player (identity key): only they can drive it.
    pub owner: Option<String>,
    /// Owned-vehicle id (database).
    pub owned_id: Option<String>,
    pub colour: Option<u8>,
}

impl Vehicle {
    fn new(spec: VehicleSpec, kin: VehicleKinematics) -> Self {
        Self {
            spec,
            kin,
            last_safe: kin,
            driver: None,
            ai: None,
            brake: false,
            indicator: 0,
            abandoned: None,
            owner: None,
            owned_id: None,
            colour: None,
        }
    }
}

/// A pedestrian (only while outdoors).
#[derive(Component, Debug, Clone)]
pub struct Npc {
    pub info: NpcInfo,
    pub position: Vec3,
    pub facing: f32,
    pub velocity: Vec3,
    /// Shown over the head (givers, passengers).
    pub name: Option<String>,
}

/// Players who pressed talk (F) this tick.
#[derive(Resource, Default)]
struct Talked(Vec<EntityId>);

/// Players who tried to get into someone else's vehicle this tick.
#[derive(Resource, Default)]
struct Locked(Vec<EntityId>);

/// AI cars taken over by a player this tick (traffic keys).
#[derive(Resource, Default)]
struct Hijacked(Vec<u64>);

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
    prev_talk: bool,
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
        &'static mut Purse,
        &'static Identity,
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

// ECS systems take their resources and queries as parameters.
#[allow(clippy::too_many_arguments)]
fn simulate(
    mut physics: ResMut<Physics>,
    movement: Res<Movement>,
    dt: Res<FixedDt>,
    mut diagnostics: ResMut<Diagnostics>,
    mut hijacked: ResMut<Hijacked>,
    mut talked: ResMut<Talked>,
    mut locked: ResMut<Locked>,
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
        let Ok((_, _, tag, mut kin, mut queue, mut safe, mut seat, mut purse, who)) = players.get_mut(e) else {
            continue;
        };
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
            if fresh && input.talk && !queue.prev_talk {
                talked.0.push(id);
            }
            if fresh {
                queue.prev_interact = input.interact;
                queue.prev_talk = input.talk;
            }

            if pressed {
                match seat.0 {
                    None => {
                        // Get into the nearest free vehicle in reach.
                        let me = kin.0.position;
                        let mut best: Option<(f32, EntityId)> = None;
                        for (_, vid, v) in vehicles.iter() {
                            let d = (v.kin.position.x - me.x).hypot(v.kin.position.z - me.z);
                            // Moving AI traffic cannot be boarded; stopped traffic can.
                            let boardable = v.ai.is_none() || v.kin.speed.abs() <= EXIT_MAX_SPEED;
                            let mine = v.owner.as_ref().is_none_or(|o| *o == who.key);
                            if !mine && v.driver.is_none() && d <= ENTER_RADIUS {
                                locked.0.push(id);
                                continue;
                            }
                            if v.driver.is_none() && boardable && d <= ENTER_RADIUS && best.is_none_or(|(bd, _)| d < bd)
                            {
                                best = Some((d, vid.0));
                            }
                        }
                        if let Some((_, vid)) = best {
                            if let Ok((_, _, mut v)) = vehicles.get_mut(vmap[&vid]) {
                                if let Some(key) = v.ai.take() {
                                    // Take over an AI car: it stops being traffic.
                                    hijacked.0.push(key);
                                    v.kin.speed = 0.0;
                                    v.brake = false;
                                    v.indicator = 0;
                                    v.abandoned = Some(0.0);
                                }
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

            // Sprinting costs stamina; without it the sprint key does nothing.
            let moving = input.move_x != 0.0 || input.move_z != 0.0;
            let can_sprint = purse.0.tick_stamina(dt, input.sprint && moving);
            let input = if input.sprint && !can_sprint { Input { sprint: false, ..input } } else { input };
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
        if v.ai.is_some() || driven.contains(&vid.0) || (v.kin.speed == 0.0 && v.kin.steer == 0.0) {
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
    tick_hz: u32,
    vehicles: HashMap<EntityId, Entity>,
    traffic: Option<TrafficSim>,
    clock: GameClock,
    crowd: Option<CrowdSim>,
    missions: Option<Missions>,
    /// Static NPCs owned by the mission system: (entity id, ECS entity, remove at tick).
    mission_npcs: HashMap<String, (EntityId, Entity, Option<u32>)>,
    /// Messages for individual players (mission state, dialogue, notices).
    player_msgs: Vec<(PlayerId, ServerMessage)>,
    mission_records: Vec<(MissionRecord, bool)>,
    shops: Option<economy::Shops>,
    economy_writes: Vec<EconomyWrite>,
    econ_rng: rand::rngs::StdRng,
}

struct CrowdSim {
    crowd: Crowd,
    /// Walker key → (entity id, ECS entity).
    npcs: HashMap<u64, (EntityId, Entity)>,
}

struct TrafficSim {
    traffic: Traffic,
    target: usize,
    /// Traffic key → vehicle entity id.
    cars: HashMap<u64, EntityId>,
    next_key: u64,
}

impl Simulation {
    pub fn new(world_cfg: &WorldConfig, movement: MovementConfig, tick_hz: u32) -> Self {
        let mut world = World::new();
        world.insert_resource(Physics(PhysicsWorld::new(world_cfg, &movement)));
        world.insert_resource(Movement(movement));
        world.insert_resource(FixedDt(1.0 / tick_hz as f32));
        world.insert_resource(Diagnostics::default());
        world.insert_resource(Hijacked::default());
        world.insert_resource(Talked::default());
        world.insert_resource(Locked::default());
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
            tick_hz,
            vehicles: HashMap::new(),
            traffic: None,
            clock: GameClock { day_length_ms: 48 * 60 * 1000, start_minute: 8 * 60 },
            crowd: None,
            missions: None,
            mission_npcs: HashMap::new(),
            player_msgs: Vec::new(),
            mission_records: Vec::new(),
            shops: None,
            economy_writes: Vec::new(),
            // Ledger idempotency keys and vehicle ids must never repeat, even
            // across restarts: seed from the OS, not a constant.
            econ_rng: rand::SeedableRng::from_entropy(),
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
        let e = self.world.spawn((NetId(id), Vehicle::new(spec, kin))).id();
        self.vehicles.insert(id, e);
        id
    }

    fn despawn_vehicle(&mut self, id: EntityId) {
        if let Some(e) = self.vehicles.remove(&id) {
            self.world.resource_mut::<Physics>().0.remove_vehicle(id);
            self.world.despawn(e);
            self.removed.push(id);
        }
    }

    /// Start AI traffic on `net` with `target` cars.
    pub fn enable_traffic(
        &mut self,
        net: &game_protocol::TrafficNetwork,
        target: usize,
        seed: u64,
    ) -> Result<(), NetworkError> {
        let network = Arc::new(Network::new(net)?);
        self.traffic =
            Some(TrafficSim { traffic: Traffic::new(network, seed), target, cars: HashMap::new(), next_key: 1 });
        let mut attempts = 0;
        while self.traffic_count() < target && attempts < target * 30 {
            attempts += 1;
            self.try_spawn_car(true);
        }
        Ok(())
    }

    /// Diagnostics for cars waiting longer than `secs` (debugging aid).
    pub fn explain_waiting(&mut self, secs: f32) -> Vec<String> {
        let t_ms = u64::from(self.tick) * 1000 / u64::from(self.tick_hz);
        let Some(ts) = self.traffic.as_mut() else { return Vec::new() };
        let keys: Vec<u64> = ts.traffic.cars().iter().filter(|c| c.waiting > secs).map(|c| c.key).collect();
        keys.into_iter().map(|k| ts.traffic.explain(k, t_ms)).collect()
    }

    /// Set the game clock (before enabling NPCs).
    pub fn set_clock(&mut self, clock: GameClock) {
        self.clock = clock;
    }

    pub fn clock(&self) -> GameClock {
        self.clock
    }

    fn now_ms(&self) -> u64 {
        u64::from(self.tick) * 1000 / u64::from(self.tick_hz)
    }

    /// Start pedestrians on `walk` with at most `cap` outdoors at once.
    pub fn enable_npcs(
        &mut self,
        walk: &WalkGraph,
        traffic: Option<&game_protocol::TrafficNetwork>,
        cap: usize,
        seed: u64,
    ) -> Result<(), game_npc::NetError> {
        let net = Arc::new(WalkNet::new(walk)?);
        let params = CrowdParams { cap, residents: cap * 5, ..CrowdParams::default() };
        let now = self.clock.game_minutes(self.now_ms());
        let crowd = Crowd::new(net, traffic, params, seed, now);
        self.crowd = Some(CrowdSim { crowd, npcs: HashMap::new() });
        // People already on their way at start-up.
        let initial: Vec<(u64, [f32; 2])> =
            self.crowd.as_ref().unwrap().crowd.positions().iter().map(|(k, p, _)| (*k, *p)).collect();
        let looks = self.crowd.as_ref().unwrap().crowd.looks();
        for (key, p) in initial {
            let look = looks.get(&key).copied().unwrap_or(0);
            self.spawn_npc(key, look, p);
        }
        let moves = self.npc_moves();
        self.world.resource_mut::<Physics>().0.set_npc_positions(&moves);
        Ok(())
    }

    pub fn npc_count(&self) -> usize {
        self.crowd.as_ref().map_or(0, |c| c.npcs.len())
    }

    fn spawn_npc(&mut self, key: u64, look: u32, p: [f32; 2]) -> bool {
        let pos = Vec3::new(p[0], 0.0, p[1]);
        let id = self.next_entity;
        {
            let physics = &mut self.world.resource_mut::<Physics>().0;
            physics.add_npc(id, pos);
            if !physics.npc_clear(id, pos) {
                physics.remove_npc(id);
                return false;
            }
        }
        self.next_entity += 1;
        let info = NpcInfo { look, activity: game_protocol::NpcActivity::Walking, giver: false };
        let e = self
            .world
            .spawn((NetId(id), Npc { info, position: pos, facing: 0.0, velocity: Vec3::ZERO, name: None }))
            .id();
        if let Some(c) = self.crowd.as_mut() {
            c.npcs.insert(key, (id, e));
        }
        true
    }

    fn npc_moves(&mut self) -> Vec<(u32, Vec3)> {
        self.world.query::<(&NetId, &Npc)>().iter(&self.world).map(|(id, n)| (id.0, n.position)).collect()
    }

    fn step_npcs(&mut self) {
        let Some(mut cs) = self.crowd.take() else { return };
        let dt = self.world.resource::<FixedDt>().0;
        let t_ms = self.now_ms();
        let now = self.clock.game_minutes(t_ms);
        let players: Vec<[f32; 2]> = self
            .world
            .query::<(&Kinematics, &Seat)>()
            .iter(&self.world)
            .filter(|(_, s)| s.0.is_none())
            .map(|(k, _)| [k.0.position.x, k.0.position.z])
            .collect();
        let vehicles: Vec<VehicleSeen> = self
            .world
            .query::<&Vehicle>()
            .iter(&self.world)
            .map(|v| {
                let vel = v.kin.velocity();
                VehicleSeen {
                    x: v.kin.position.x,
                    z: v.kin.position.z,
                    vx: vel.x,
                    vz: vel.z,
                    yaw: v.kin.yaw,
                    half_len: v.spec.length / 2.0,
                    half_width: v.spec.width / 2.0,
                }
            })
            .collect();
        let out = cs.crowd.step(dt, now, t_ms, &players, &vehicles);
        self.crowd = Some(cs);
        // Exact clearance against players and vehicles as they are now (the
        // physics query structure is only rebuilt at the end of the tick).
        let r_body = self.world.resource::<Movement>().0.capsule_radius;
        let clear = |p: Vec3| {
            players.iter().all(|q| (q[0] - p.x).hypot(q[1] - p.z) >= 2.0 * r_body)
                && vehicles.iter().all(|v| {
                    let (fx, fz) = (-v.yaw.sin(), -v.yaw.cos());
                    let half = (v.half_len - v.half_width).max(0.0);
                    let a = [v.x - fx * half, v.z - fz * half];
                    let b = [v.x + fx * half, v.z + fz * half];
                    let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
                    let l2 = (dx * dx + dz * dz).max(1e-6);
                    let t = (((p.x - a[0]) * dx + (p.z - a[1]) * dz) / l2).clamp(0.0, 1.0);
                    (p.x - (a[0] + dx * t)).hypot(p.z - (a[1] + dz * t)) >= v.half_width + r_body
                })
        };
        for (key, look, p) in out.spawned {
            if !clear(Vec3::new(p[0], 0.0, p[1])) || !self.spawn_npc(key, look, p) {
                if let Some(c) = self.crowd.as_mut() {
                    c.crowd.cancel(key);
                }
            }
        }
        let mut cs = self.crowd.take().expect("crowd");
        for m in out.moved {
            let Some(&(_, e)) = cs.npcs.get(&m.key) else { continue };
            let mut pos = Vec3::new(m.x, 0.0, m.z);
            let mut vel = Vec3::new(m.vx, 0.0, m.vz);
            if !clear(pos) || self.world.resource::<Physics>().0.inside_solid(pos) {
                if let Some(back) = cs.crowd.reject(m.key, dt) {
                    pos = Vec3::new(back[0], 0.0, back[1]);
                    vel = Vec3::ZERO;
                }
            }
            if let Some(mut n) = self.world.get_mut::<Npc>(e) {
                n.position = pos;
                n.velocity = vel;
                n.facing = m.facing;
                n.info.activity = m.activity;
            }
        }
        for key in out.gone {
            if let Some((id, e)) = cs.npcs.remove(&key) {
                self.world.resource_mut::<Physics>().0.remove_npc(id);
                self.world.despawn(e);
                self.removed.push(id);
            }
        }
        self.crowd = Some(cs);
    }

    /// Start missions: givers stand near the spawns, jobs come from `walk`'s places.
    pub fn enable_missions(&mut self, walk: &WalkGraph, seed: u64) {
        let missions = Missions::new(walk, &self.spawns, seed);
        let givers: Vec<_> = missions.givers.clone();
        let mut rng: rand::rngs::StdRng = rand::SeedableRng::seed_from_u64(seed ^ 0x5348_4f50);
        let avoid: Vec<[f32; 2]> = givers.iter().map(|g| g.pos).collect();
        self.missions = Some(missions);
        for (i, g) in givers.iter().enumerate() {
            let info = NpcInfo { look: g.look, activity: game_protocol::NpcActivity::Idle, giver: true };
            if let Some((id, e)) = self.spawn_static_npc(info, g.pos, g.facing, Some(g.name.clone())) {
                self.mission_npcs.insert(format!("giver-{i}"), (id, e, None));
            }
        }
        self.enable_shops(walk, &avoid, &mut rng);
        // Players already connected join the mission system.
        let joined: Vec<(PlayerId, Entity)> = self.players.iter().map(|(p, e)| (*p, *e)).collect();
        for (p, e) in joined {
            if let Some(i) = self.world.get::<Identity>(e).cloned() {
                let events =
                    self.missions.as_mut().unwrap().join(&i.key, !i.guest, i.missions_completed, i.missions_earned);
                self.handle_mission_events(p, &i.key, events);
            }
        }
    }

    fn spawn_static_npc(
        &mut self,
        info: NpcInfo,
        p: [f32; 2],
        facing: f32,
        name: Option<String>,
    ) -> Option<(EntityId, Entity)> {
        let pos = Vec3::new(p[0], 0.0, p[1]);
        let id = self.next_entity;
        self.next_entity += 1;
        self.world.resource_mut::<Physics>().0.add_npc(id, pos);
        let e = self.world.spawn((NetId(id), Npc { info, position: pos, facing, velocity: Vec3::ZERO, name })).id();
        Some((id, e))
    }

    fn despawn_static_npc(&mut self, key: &str) {
        if let Some((id, e, _)) = self.mission_npcs.remove(key) {
            self.world.resource_mut::<Physics>().0.remove_npc(id);
            self.world.despawn(e);
            self.removed.push(id);
        }
    }

    /// A mission command from `player`.
    pub fn mission_command(&mut self, player: PlayerId, cmd: MissionCommand) {
        let Some(&e) = self.players.get(&player) else { return };
        let Some(key) = self.world.get::<Identity>(e).map(|i| i.key.clone()) else { return };
        let ctx = self.player_ctx(e, false);
        if let (Some(m), Some(ctx)) = (self.missions.as_mut(), ctx) {
            let events = m.command(&key, cmd, ctx);
            self.handle_mission_events(player, &key, events);
        }
    }

    fn player_ctx(&self, e: Entity, talk: bool) -> Option<PlayerCtx> {
        let k = self.world.get::<Kinematics>(e)?.0;
        let seat = self.world.get::<Seat>(e).and_then(|s| s.0);
        let driving = seat.and_then(|vid| {
            let ve = *self.vehicles.get(&vid)?;
            let v = self.world.get::<Vehicle>(ve)?;
            Some((vid, v.kin.speed.abs()))
        });
        let funds = self.world.get::<Purse>(e).map_or(0, |p| p.0.balance);
        Some(PlayerCtx { pos: [k.position.x, k.position.z], driving, talk_pressed: talk, t_ms: self.now_ms(), funds })
    }

    fn step_missions(&mut self) {
        let talked = std::mem::take(&mut self.world.resource_mut::<Talked>().0);
        let locked = std::mem::take(&mut self.world.resource_mut::<Locked>().0);
        // Passengers who got out disappear after a few seconds.
        let tick = self.tick;
        let expired: Vec<String> =
            self.mission_npcs.iter().filter(|(_, v)| v.2.is_some_and(|t| tick >= t)).map(|(k, _)| k.clone()).collect();
        for k in expired {
            self.despawn_static_npc(&k);
        }
        if self.missions.is_none() {
            return;
        }
        let players: Vec<(PlayerId, Entity)> = self.players.iter().map(|(p, e)| (*p, *e)).collect();
        let heartbeat = tick.is_multiple_of(self.tick_hz * 5);
        for (p, e) in players {
            let Some(key) = self.world.get::<Identity>(e).map(|i| i.key.clone()) else { continue };
            let net = self.world.get::<NetId>(e).map(|n| n.0);
            let talk = net.is_some_and(|n| talked.contains(&n));
            let Some(ctx) = self.player_ctx(e, talk) else { continue };
            let m = self.missions.as_mut().unwrap();
            let mut events = m.update(&key, ctx);
            // A talk press nothing mission-related used opens a nearby shop.
            let used = events.iter().any(|ev| {
                matches!(
                    ev,
                    MissionEvent::Dialogue(_)
                        | MissionEvent::State(_)
                        | MissionEvent::Info(_)
                        | MissionEvent::Notice(_)
                )
            });
            if talk && !used && ctx.driving.is_none() {
                self.open_shop(p, ctx.pos);
            }
            if net.is_some_and(|n| locked.contains(&n)) {
                self.toast(p, "That vehicle belongs to someone else.", game_protocol::ToastTone::Bad);
            }
            let m = self.missions.as_mut().unwrap();
            if heartbeat && !events.iter().any(|ev| matches!(ev, MissionEvent::State(_))) {
                if let Some(st) = m.state(&key) {
                    events.push(MissionEvent::State(st));
                }
            }
            self.handle_mission_events(p, &key, events);
        }
    }

    fn handle_mission_events(&mut self, player: PlayerId, key: &str, events: Vec<MissionEvent>) {
        let account = self.missions.as_ref().is_some_and(|m| m.is_account(key));
        for ev in events {
            match ev {
                MissionEvent::State(s) => self.player_msgs.push((player, ServerMessage::Missions(s))),
                MissionEvent::Dialogue(d) => self.player_msgs.push((player, ServerMessage::Dialogue(d))),
                MissionEvent::Notice(n) => self.player_msgs.push((player, ServerMessage::MissionNotice(n))),
                MissionEvent::Record(r) => {
                    if r.outcome == game_protocol::MissionOutcome::Completed && r.paid > 0 {
                        let reason = format!("Mission pay: {:?}", r.kind);
                        self.mission_money(player, true, u64::from(r.paid), format!("mission:{}", r.id), &reason);
                    }
                    self.mission_records.push((r, account));
                }
                MissionEvent::Spend { amount, key, reason } => self.mission_money(player, false, amount, key, &reason),
                MissionEvent::Info(text) => self.toast(player, text, game_protocol::ToastTone::Info),
                MissionEvent::PassengerWaiting { id, pos, look } => {
                    let info = NpcInfo { look, activity: game_protocol::NpcActivity::Idle, giver: false };
                    if let Some((nid, e)) = self.spawn_static_npc(info, pos, 0.0, Some("Passenger".into())) {
                        self.mission_npcs.insert(format!("passenger-{id}"), (nid, e, None));
                    }
                }
                MissionEvent::PassengerBoarded { id } => self.despawn_static_npc(&format!("passenger-{id}")),
                MissionEvent::PassengerAlighted { id, pos, look } => {
                    let info = NpcInfo { look, activity: game_protocol::NpcActivity::Idle, giver: false };
                    // Step out beside the vehicle, then leave after a few seconds.
                    let at = [pos[0] + 2.2, pos[1]];
                    let blocked = self.world.resource::<Physics>().0.inside_solid(Vec3::new(at[0], 0.0, at[1]));
                    let at = if blocked { [pos[0] - 2.2, pos[1]] } else { at };
                    if let Some((nid, e)) = self.spawn_static_npc(info, at, 0.0, None) {
                        let until = self.tick + self.tick_hz * 5;
                        self.mission_npcs.insert(format!("alighted-{id}"), (nid, e, Some(until)));
                    }
                }
            }
        }
    }

    /// Messages for individual players produced since the last call.
    pub fn take_player_messages(&mut self) -> Vec<(PlayerId, ServerMessage)> {
        std::mem::take(&mut self.player_msgs)
    }

    /// Finished missions since the last call, with whether the player has an account.
    pub fn take_mission_records(&mut self) -> Vec<(MissionRecord, bool)> {
        std::mem::take(&mut self.mission_records)
    }

    pub fn traffic_count(&self) -> usize {
        self.traffic.as_ref().map_or(0, |t| t.traffic.len())
    }

    /// Entity ids of AI-driven vehicles.
    pub fn ai_vehicle_ids(&self) -> Vec<EntityId> {
        let mut ids: Vec<EntityId> =
            self.traffic.as_ref().map(|t| t.cars.values().copied().collect()).unwrap_or_default();
        ids.sort_unstable();
        ids
    }

    /// Positions of players (their vehicle's while driving).
    fn player_positions(&mut self) -> Vec<Vec3> {
        self.world.query::<&Kinematics>().iter(&self.world).map(|k| k.0.position).collect()
    }

    /// Place one AI car: at a map-edge source lane or, at start-up or 40 %
    /// of the time, on any lane out of sight of players.
    fn try_spawn_car(&mut self, initial: bool) -> bool {
        let players = self.player_positions();
        let Some(mut ts) = self.traffic.take() else { return false };
        let placed = (|| {
            let rng = ts.traffic.rng();
            let roll: f32 = rng.gen();
            let model = if roll < 0.5 {
                VehicleModel::Cng
            } else if roll < 0.9 {
                VehicleModel::Car
            } else {
                VehicleModel::Bus
            };
            let use_source = !initial && rng.gen_bool(0.6);
            let spec = game_vehicle::spec(model);
            let cs = CarSpec::from_spec(&spec);
            let bus = model == VehicleModel::Bus;
            let net = ts.traffic.net.clone();
            let (lane, s, min_dist) = if use_source {
                let sources: Vec<usize> = net
                    .lanes
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| {
                        l.source && l.junction.is_none() && (!bus || l.major) && l.length > cs.half_len * 2.0 + 4.0
                    })
                    .map(|(i, _)| i)
                    .collect();
                if sources.is_empty() {
                    return None;
                }
                let lane = sources[ts.traffic.rng().gen_range(0..sources.len())];
                (lane, cs.half_len + 1.0, 30.0)
            } else {
                let weights = ts.traffic.spawn_weights(bus);
                let total: f32 = weights.iter().map(|w| w.1).sum();
                if total <= 0.0 {
                    return None;
                }
                let mut pick = ts.traffic.rng().gen_range(0.0..total);
                let mut lane = weights[0].0;
                for (l, w) in &weights {
                    if pick < *w {
                        lane = *l;
                        break;
                    }
                    pick -= w;
                }
                let len = net.lanes[lane].length;
                let (lo, hi) = (cs.half_len + 2.0, len - cs.half_len - 2.0);
                if hi <= lo {
                    return None;
                }
                (lane, ts.traffic.rng().gen_range(lo..hi), if initial { 8.0 } else { 70.0 })
            };
            if !ts.traffic.lane_clear(lane, s, &cs) {
                return None;
            }
            let (p, _) = net.at(lane, s);
            if players.iter().any(|q| (q.x - p[0]).hypot(q.z - p[1]) < min_dist) {
                return None;
            }
            Some((model, spec, cs, lane, s))
        })();
        let ok = if let Some((_, spec, cs, lane, s)) = placed {
            let key = ts.next_key;
            ts.next_key += 1;
            let pose = ts.traffic.spawn(key, cs, lane, s);
            let pos = Vec3::new(pose.x, 0.0, pose.z);
            let id = self.spawn_vehicle(spec, pos, pose.yaw);
            if self.world.resource::<Physics>().0.vehicle_pose_clear(id, pos, pose.yaw, &[]) {
                if let Some(&e) = self.vehicles.get(&id) {
                    if let Some(mut v) = self.world.get_mut::<Vehicle>(e) {
                        v.ai = Some(key);
                        v.kin.speed = pose.speed;
                        v.last_safe = v.kin;
                    }
                }
                ts.cars.insert(key, id);
                true
            } else {
                ts.traffic.remove(key);
                // Never sent to anyone: drop it without a removal notice.
                if let Some(e) = self.vehicles.remove(&id) {
                    self.world.resource_mut::<Physics>().0.remove_vehicle(id);
                    self.world.despawn(e);
                }
                false
            }
        } else {
            false
        };
        self.traffic = Some(ts);
        ok
    }

    fn step_traffic(&mut self) {
        let dt = self.world.resource::<FixedDt>().0;
        // Former AI cars: forget hijacked keys, count abandonment time.
        let hijacked = std::mem::take(&mut self.world.resource_mut::<Hijacked>().0);
        if let Some(ts) = self.traffic.as_mut() {
            for key in hijacked {
                ts.traffic.remove(key);
                ts.cars.remove(&key);
            }
        }
        let players = self.player_positions();
        let nobody_near = |p: Vec3| players.iter().all(|q| (q.x - p.x).hypot(q.z - p.z) > NOBODY_WITHIN);
        let mut expired = Vec::new();
        for (id, mut v) in self.world.query::<(&NetId, &mut Vehicle)>().iter_mut(&mut self.world) {
            if let Some(t) = v.abandoned {
                let alone = v.driver.is_none() && nobody_near(v.kin.position);
                let t = if alone { t + dt } else { 0.0 };
                v.abandoned = Some(t);
                if t > ABANDONED_REMOVE_S {
                    expired.push(id.0);
                }
            }
        }
        for id in expired {
            self.despawn_vehicle(id);
        }

        let Some(mut ts) = self.traffic.take() else { return };
        let movement = self.world.resource::<Movement>().0.clone();
        let mut obstacles: Vec<Obstacle> = self
            .world
            .query::<(&Kinematics, &Seat)>()
            .iter(&self.world)
            .filter(|(_, seat)| seat.0.is_none())
            .map(|(k, _)| Obstacle { x: k.0.position.x, z: k.0.position.z, radius: movement.capsule_radius })
            .collect();
        // Pedestrians too: drivers brake for anyone in their path.
        obstacles.extend(self.world.query::<&Npc>().iter(&self.world).map(|n| Obstacle {
            x: n.position.x,
            z: n.position.z,
            radius: movement.capsule_radius,
        }));
        for v in self.world.query::<&Vehicle>().iter(&self.world) {
            if v.ai.is_none() {
                let (r, half) = capsule(&v.spec);
                let (fx, fz) = v.kin.forward();
                for k in [-1.0, -0.5, 0.0, 0.5, 1.0] {
                    obstacles.push(Obstacle {
                        x: v.kin.position.x + fx * half * k,
                        z: v.kin.position.z + fz * half * k,
                        radius: r,
                    });
                }
            }
        }
        let t_ms = u64::from(self.tick) * 1000 / u64::from(self.tick_hz);
        let ai_ids: Vec<EntityId> = ts.cars.values().copied().collect();
        let out = ts.traffic.step(dt, t_ms, &obstacles);
        // Check every proposed pose against players and player vehicles
        // (which do not move during this phase), then move all bodies at once.
        let mut moves: Vec<(u32, Vec3, f32)> = Vec::with_capacity(out.moved.len());
        for (key, pose) in out.moved {
            let Some(&id) = ts.cars.get(&key) else { continue };
            let Some(&e) = self.vehicles.get(&id) else { continue };
            let pos = Vec3::new(pose.x, 0.0, pose.z);
            let clear = self.world.resource::<Physics>().0.vehicle_pose_clear(id, pos, pose.yaw, &ai_ids);
            let pose = if clear { pose } else { ts.traffic.reject(key).unwrap_or(pose) };
            let pos = Vec3::new(pose.x, 0.0, pose.z);
            moves.push((id, pos, pose.yaw));
            if let Some(mut v) = self.world.get_mut::<Vehicle>(e) {
                v.kin = VehicleKinematics { position: pos, yaw: pose.yaw, speed: pose.speed, steer: pose.steer };
                v.last_safe = v.kin;
                v.brake = pose.brake;
                v.indicator = pose.indicator;
            }
        }
        self.world.resource_mut::<Physics>().0.set_vehicle_poses(&moves);
        let mut gone: Vec<u64> = out.left_map;
        for c in ts.traffic.cars() {
            let p = Vec3::new(c.pose.x, 0.0, c.pose.z);
            if c.waiting > STUCK_REMOVE_S && nobody_near(p) {
                gone.push(c.key);
            }
        }
        let mut despawn = Vec::new();
        for key in gone {
            ts.traffic.remove(key);
            if let Some(id) = ts.cars.remove(&key) {
                despawn.push(id);
            }
        }
        let (count, target) = (ts.traffic.len(), ts.target);
        self.traffic = Some(ts);
        for id in despawn {
            self.despawn_vehicle(id);
        }
        if count < target && self.tick.is_multiple_of(10) {
            self.try_spawn_car(false);
        }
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
        // Resume where the character left off, if that spot is free.
        let resume = identity.profile.resume.filter(|(p, _)| {
            let physics = &self.world.resource::<Physics>().0;
            p.is_finite() && !physics.blocked(*p, None) && p.y > -1.0
        });
        let spawn = resume.map_or_else(|| self.pick_spawn(), |(p, _)| p);
        let purse = Purse(identity.profile.wallet());
        let player = self.next_player;
        let entity = self.next_entity;
        self.next_player += 1;
        self.next_entity += 1;
        let mut start = PlayerKinematics::spawn_at(spawn);
        if let Some((_, facing)) = resume {
            start.facing = facing;
        }
        let e = self
            .world
            .spawn((
                NetId(entity),
                PlayerTag { spawn },
                Kinematics(start),
                InputQueue::default(),
                LastSafe(start),
                Seat::default(),
                purse,
                identity,
            ))
            .id();
        self.world.resource_mut::<Physics>().0.add_player(entity, spawn);
        self.players.insert(player, e);
        let (key, guest, done, earned) = {
            let i = self.world.get::<Identity>(e).expect("identity");
            (i.key.clone(), i.guest, i.missions_completed, i.missions_earned)
        };
        if let Some(m) = self.missions.as_mut() {
            let events = m.join(&key, !guest, done, earned);
            self.handle_mission_events(player, &key, events);
        }
        self.send_wallet(player);
        Spawned { player, entity }
    }

    /// Remove a player's entity; returns false if it was already gone. A
    /// driver's vehicle is left parked where it is.
    pub fn despawn_player(&mut self, player: PlayerId) -> bool {
        let Some(&e) = self.players.get(&player) else { return false };
        if let Some(key) = self.world.get::<Identity>(e).map(|i| i.key.clone()) {
            let t = self.now_ms();
            if let Some(m) = self.missions.as_mut() {
                let events = m.leave(&key, t);
                self.handle_mission_events(player, &key, events);
            }
        }
        // Save where they were and put their own vehicles away.
        if self.world.get::<Seat>(e).is_none_or(|s| s.0.is_none()) {
            self.checkpoint(e);
        }
        self.park_owned_vehicles(e);
        if let Some(sh) = self.shops.as_mut() {
            sh.talking.remove(&player);
        }
        self.player_msgs.retain(|(p, _)| *p != player);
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
        self.step_traffic();
        self.step_npcs();
        self.step_missions();
        self.step_economy();
        // One query-structure rebuild for everything that moved in bulk.
        let moves = self.npc_moves();
        self.world.resource_mut::<Physics>().0.set_npc_positions(&moves);
        self.tick = self.tick.wrapping_add(1);
    }

    pub fn entity_states(&mut self) -> Vec<EntityState> {
        let mut out: Vec<EntityState> = self
            .world
            .query::<(&NetId, &Kinematics, &Seat, &Identity, Option<&Purse>)>()
            .iter(&self.world)
            .map(|(id, k, seat, who, purse)| EntityState {
                id: id.0,
                kind: EntityKind::Player,
                position: k.0.position,
                rotation: k.0.rotation(),
                velocity: k.0.velocity,
                vehicle: None,
                seat: seat.0,
                name: Some(who.name.clone()),
                npc: None,
                outfit: economy::outfit_of(purse),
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
                ai: v.ai.is_some(),
                brake: v.brake,
                indicator: v.indicator,
                colour: v.colour,
                owned: v.owner.is_some(),
            }),
            seat: None,
            name: None,
            npc: None,
            outfit: None,
        }));
        out.extend(self.world.query::<(&NetId, &Npc)>().iter(&self.world).map(|(id, n)| EntityState {
            id: id.0,
            kind: EntityKind::Npc,
            position: n.position,
            rotation: Quat::from_yaw(n.facing),
            velocity: n.velocity,
            vehicle: None,
            seat: None,
            name: n.name.clone(),
            npc: Some(n.info),
            outfit: None,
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
        Input { seq, move_x: 0.0, move_z: 1.0, yaw: 0.0, jump: false, sprint: false, interact: false, talk: false }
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
            talk: false,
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
                Input {
                    seq: *seq,
                    move_x: 0.0,
                    move_z: 1.0,
                    yaw,
                    jump: false,
                    sprint: false,
                    interact: false,
                    talk: false,
                },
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

    /// One straight northbound lane through the test yard past the west spawn.
    fn yard_lane() -> game_protocol::TrafficNetwork {
        game_protocol::TrafficNetwork {
            format_version: 1,
            lanes: vec![game_protocol::TrafficLane {
                id: 0,
                points: vec![[-4.0, 45.0], [-4.0, 8.0]],
                speed_limit: 8.0,
                major: true,
                next: vec![],
                junction: None,
                turn: None,
                phase: None,
                conflicts: vec![],
                yields_to: vec![],
                sink: true,
                source: true,
            }],
            junctions: vec![],
        }
    }

    #[test]
    fn traffic_stops_for_a_player_who_can_then_take_the_car() {
        let mut s = sim();
        let a = s.spawn_player();
        let start = s.player_state(a.player).unwrap().position;
        assert!((start.x + 4.0).abs() < 0.5, "west spawn is on the lane: {start:?}");
        s.enable_traffic(&yard_lane(), 1, 3).unwrap();
        assert_eq!(s.traffic_count(), 1);
        let car = s.ai_vehicle_ids()[0];
        for _ in 0..30 * 12 {
            s.step();
        }
        let (k, driver) = s.vehicle_state(car).unwrap();
        assert_eq!(driver, None);
        assert!(k.speed.abs() < 0.1, "car waits for the player: {k:?}");
        let gap = k.position.z - start.z;
        assert!(gap > 2.1 + 0.35 + 0.5 && gap < 9.0, "stopped {gap} m short of the player");
        let snap = s.entity_states();
        let info = snap.iter().find(|e| e.id == car).unwrap().vehicle.unwrap();
        assert!(info.ai && info.brake);

        // Walk up to it and take it.
        let mut seq = 0;
        walk_to(&mut s, a.player, k.position, &mut seq);
        press(&mut s, a.player, &mut seq, Input::default());
        assert_eq!(s.seat_of(a.player), Some(car), "player took the AI car");
        assert_eq!(s.traffic_count(), 0, "it is no longer traffic");
        let info = s.entity_states().into_iter().find(|e| e.id == car).unwrap().vehicle.unwrap();
        assert!(!info.ai && info.driver == Some(a.entity));
        // Drive it away (reverse, since a wall is ahead of the lane end).
        for _ in 0..30 {
            seq += 1;
            s.push_input(a.player, Input { seq, move_z: -1.0, ..Input::default() });
            s.step();
        }
        assert!(s.vehicle_state(car).unwrap().0.speed < -0.5, "drives under player control");
        // Traffic tops itself back up (the spawn is away from the player).
        assert!(s.ai_vehicle_ids().iter().all(|id| *id != car));
    }

    #[test]
    fn moving_traffic_cannot_be_boarded_and_leaves_at_sinks() {
        let mut s = sim();
        s.enable_traffic(&yard_lane(), 1, 9).unwrap();
        let car = s.ai_vehicle_ids()[0];
        let mut left = false;
        for _ in 0..30 * 20 {
            s.step();
            if s.take_removed().contains(&car) {
                left = true;
                break;
            }
        }
        assert!(left, "car drove off the end of the sink lane and was removed");
        assert!(s.vehicle_state(car).is_none());
    }

    /// Places around the test-yard spawns: a shop, a CNG stand and homes.
    fn yard_walk() -> game_protocol::WalkGraph {
        use game_protocol::{Poi, PoiKind, WalkGraph};
        let mut nodes = Vec::new();
        let mut pois = Vec::new();
        let mut add = |kind: PoiKind, x: f32, z: f32| {
            nodes.push([x, z]);
            pois.push(Poi { kind, node: (nodes.len() - 1) as u32, door: [x, z] });
        };
        add(PoiKind::Shop, -4.0, 18.0);
        add(PoiKind::Transit, 4.0, 18.0);
        add(PoiKind::Home, 10.0, 22.0);
        add(PoiKind::Home, -4.0, 40.0);
        add(PoiKind::Home, 30.0, 15.0);
        add(PoiKind::Shop, -30.0, 30.0);
        // 62 m from the shop: far enough for a delivery job.
        add(PoiKind::Home, 45.0, -20.0);
        // Market stalls and a dealer for the economy tests.
        add(PoiKind::Shop, -14.0, 22.0);
        add(PoiKind::Shop, 14.0, 26.0);
        add(PoiKind::Work, 24.0, 12.0);
        WalkGraph { format_version: 1, nodes, edges: vec![], pois }
    }

    fn talk_at(s: &mut Simulation, p: PlayerId, seq: &mut u32) {
        *seq += 1;
        s.push_input(p, Input { seq: *seq, talk: true, ..Input::default() });
        s.step();
        *seq += 1;
        s.push_input(p, Input { seq: *seq, talk: false, ..Input::default() });
        s.step();
    }

    #[test]
    fn talk_to_a_giver_accept_and_deliver_a_parcel() {
        use game_protocol::{MissionAction, MissionCommand, MissionOutcome};
        let mut s = sim();
        s.enable_missions(&yard_walk(), 4);
        let a = s.spawn_player();
        // Initial mission state for the new player.
        let msgs = s.take_player_messages();
        assert!(msgs
            .iter()
            .any(|(p, m)| *p == a.player && matches!(m, ServerMessage::Missions(st) if st.active.is_none())));
        // Givers are named NPC entities.
        let givers: Vec<EntityState> =
            s.entity_states().into_iter().filter(|e| e.npc.is_some_and(|n| n.giver)).collect();
        // Three mission givers ("Name (role)") and three shopkeepers.
        assert_eq!(givers.len(), 6);
        assert_eq!(givers.iter().filter(|g| g.name.as_deref().is_some_and(|n| n.contains('('))).count(), 3);
        let shop = givers.iter().find(|g| g.name.as_deref().unwrap().contains("shopkeeper")).unwrap().position;

        let mut seq = 0;
        walk_to(&mut s, a.player, shop, &mut seq);
        talk_at(&mut s, a.player, &mut seq);
        let offers = s
            .take_player_messages()
            .into_iter()
            .find_map(|(_, m)| if let ServerMessage::Dialogue(d) = m { Some(d.offers) } else { None })
            .expect("dialogue");
        assert!(!offers.is_empty());
        s.mission_command(a.player, MissionCommand { action: MissionAction::Accept, offer: Some(offers[0].id) });
        let active = s
            .take_player_messages()
            .into_iter()
            .find_map(|(_, m)| if let ServerMessage::Missions(st) = m { st.active } else { None })
            .expect("active mission");
        let door = active.stages[0].target;
        for _ in 0..3 {
            walk_to(&mut s, a.player, door, &mut seq);
        }
        // walk_to stops within 2 m; step closer.
        for _ in 0..30 {
            let me = s.player_state(a.player).unwrap().position;
            if (me.x - door.x).hypot(me.z - door.z) < 1.5 {
                break;
            }
            seq += 1;
            let yaw = (-(door.x - me.x)).atan2(-(door.z - me.z));
            s.push_input(a.player, Input { seq, move_z: 0.5, yaw, ..Input::default() });
            s.step();
        }
        talk_at(&mut s, a.player, &mut seq);
        let msgs = s.take_player_messages();
        let notice = msgs
            .iter()
            .find_map(|(_, m)| if let ServerMessage::MissionNotice(n) = m { Some(n.clone()) } else { None })
            .unwrap_or_else(|| {
                panic!("no notice; player at {:?}, door {door:?}", s.player_state(a.player).unwrap().position)
            });
        assert_eq!(notice.outcome, MissionOutcome::Completed);
        assert!(notice.paid >= offers[0].reward);
        let records = s.take_mission_records();
        assert_eq!(records.len(), 1);
        assert!(!records[0].1, "guests are not persisted");
        // Another player sees their own (empty) mission state only.
        let b = s.spawn_player();
        let msgs = s.take_player_messages();
        assert!(msgs.iter().all(|(p, _)| *p == b.player));
    }

    fn shop_at(s: &mut Simulation, name: &str) -> Vec3 {
        s.entity_states()
            .into_iter()
            .find(|e| e.name.as_deref().is_some_and(|n| n.starts_with(name)))
            .unwrap_or_else(|| panic!("no {name}"))
            .position
    }

    fn walk_close(s: &mut Simulation, p: PlayerId, to: Vec3, seq: &mut u32) {
        for _ in 0..4 {
            walk_to(s, p, to, seq);
        }
        for _ in 0..60 {
            let me = s.player_state(p).unwrap().position;
            if (me.x - to.x).hypot(me.z - to.z) < 1.8 {
                break;
            }
            *seq += 1;
            let yaw = (-(to.x - me.x)).atan2(-(to.z - me.z));
            s.push_input(p, Input { seq: *seq, move_z: 0.4, yaw, ..Input::default() });
            s.step();
        }
    }

    fn cmd(action: game_protocol::ShopAction, item: Option<&str>, qty: Option<u32>) -> game_protocol::ShopCommand {
        game_protocol::ShopCommand { action, item: item.map(String::from), qty, vehicle: None }
    }

    #[test]
    fn shops_sell_food_clothes_and_vehicles() {
        use game_protocol::ShopAction;
        let mut s = sim();
        s.enable_missions(&yard_walk(), 4);
        assert_eq!(s.shop_count(), 3);
        let rich = Identity {
            key: "acct-1".into(),
            name: "rahim".into(),
            guest: false,
            missions_completed: 0,
            missions_earned: 0,
            profile: Profile { character: Some("c-1".into()), balance: 20_000, ..Profile::guest() },
        };
        let a = s.spawn_identified(rich);
        let b = s.spawn_player();
        s.take_player_messages();
        let mut seq = 0;

        // Sprinting drains stamina until the sprint key stops working.
        for _ in 0..30 * 12 {
            seq += 1;
            s.push_input(
                a.player,
                Input { seq, move_z: 1.0, sprint: true, yaw: std::f32::consts::PI, ..Input::default() },
            );
            s.step();
        }
        let w = s.wallet_of(a.player).unwrap();
        assert!(w.stamina < 20.0 && !w.can_sprint(), "stamina {}", w.stamina);

        // Tea stall: talk opens the shop, buy two cha, drink one.
        let tea = shop_at(&mut s, "Tea stall");
        walk_close(&mut s, a.player, tea, &mut seq);
        talk_at(&mut s, a.player, &mut seq);
        let msgs = s.take_player_messages();
        assert!(msgs.iter().any(|(_, m)| matches!(m, ServerMessage::Shop(v) if v.items.contains(&"cha".to_string()))));
        s.shop_command(a.player, cmd(ShopAction::Buy, Some("cha"), Some(2)));
        s.shop_command(a.player, cmd(ShopAction::Buy, Some("shirt-sky"), None)); // not sold here
        let w = s.wallet_of(a.player).unwrap();
        assert_eq!((w.balance, w.inventory.get("cha").copied()), (19_970, Some(2)));
        let before = w.stamina;
        s.shop_command(a.player, cmd(ShopAction::Use, Some("cha"), None));
        let w = s.wallet_of(a.player).unwrap();
        assert!(w.stamina >= before + 19.0 && w.inventory["cha"] == 1);

        // Clothing: buy and wear a shirt; everyone sees it.
        let cloth = shop_at(&mut s, "Clothing");
        walk_close(&mut s, a.player, cloth, &mut seq);
        talk_at(&mut s, a.player, &mut seq);
        s.shop_command(a.player, cmd(ShopAction::Buy, Some("shirt-maroon"), None));
        s.shop_command(a.player, cmd(ShopAction::Equip, Some("shirt-maroon"), None));
        let me = s.entity_states().into_iter().find(|e| e.id == a.entity).unwrap();
        assert_eq!(me.outfit.unwrap().shirt.as_deref(), Some("shirt-maroon"));

        // Vehicle dealer: a CNG of your own, parked beside you, locked to others.
        let dealer = shop_at(&mut s, "Vehicle dealer");
        walk_close(&mut s, a.player, dealer, &mut seq);
        talk_at(&mut s, a.player, &mut seq);
        s.shop_command(a.player, cmd(ShopAction::Buy, Some("vehicle-cng"), None));
        let w = s.wallet_of(a.player).unwrap();
        assert_eq!(w.vehicles.len(), 1);
        let cng = w.vehicles[0].entity.expect("parked beside the owner");
        let info = s.entity_states().into_iter().find(|e| e.id == cng).unwrap().vehicle.unwrap();
        assert!(info.owned && info.colour.is_some() && !info.ai);
        // The other player cannot get in.
        let at = s.vehicle_state(cng).unwrap().0.position;
        let mut seq_b = 0;
        walk_to(&mut s, b.player, at, &mut seq_b);
        press(&mut s, b.player, &mut seq_b, Input::default());
        assert_eq!(s.seat_of(b.player), None);
        assert!(s
            .take_player_messages()
            .iter()
            .any(|(p, m)| *p == b.player && matches!(m, ServerMessage::Toast(t) if t.text.contains("someone else"))));
        // The owner can.
        walk_to(&mut s, a.player, at, &mut seq);
        press(&mut s, a.player, &mut seq, Input::default());
        assert_eq!(s.seat_of(a.player), Some(cng));

        // Everything was queued for the database; guests queue nothing.
        let writes = s.take_economy_writes();
        assert!(writes.iter().all(|w| matches!(w, EconomyWrite::Op { character, .. } | EconomyWrite::Checkpoint { character, .. } if character == "c-1")));
        let ops: Vec<&game_economy::Op> =
            writes.iter().filter_map(|w| if let EconomyWrite::Op { op, .. } = w { Some(op) } else { None }).collect();
        assert!(ops
            .iter()
            .any(|o| matches!(o, game_economy::Op::Purchase { item, qty: 2, cost: 30, .. } if item == "cha")));
        assert!(ops.iter().any(|o| matches!(o, game_economy::Op::Consume { .. })));
        assert!(ops.iter().any(|o| matches!(o, game_economy::Op::Equip { .. })));
        assert!(ops.iter().any(|o| matches!(o, game_economy::Op::VehicleBought { cost: 12_000, .. })));
        // Leaving puts the vehicle away and checkpoints (on foot only).
        press(&mut s, a.player, &mut seq, Input::default());
        assert!(s.despawn_player(a.player));
        assert!(s.vehicle_state(cng).is_none(), "owned vehicle leaves with its owner");
        assert!(s.take_economy_writes().iter().any(|w| matches!(w, EconomyWrite::Checkpoint { .. })));
    }

    #[test]
    fn enter_drive_and_exit_a_vehicle() {
        let mut s = sim();
        let car = s.vehicle_ids()[0];
        let a = s.spawn_player();
        let mut seq = 0;
        let (k, _) = s.vehicle_state(car).unwrap();
        walk_to(&mut s, a.player, k.position, &mut seq);
        let idle = Input {
            seq: 0,
            move_x: 0.0,
            move_z: 0.0,
            yaw: 0.0,
            jump: false,
            sprint: false,
            interact: false,
            talk: false,
        };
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
        let idle = Input {
            seq: 0,
            move_x: 0.0,
            move_z: 0.0,
            yaw: 0.0,
            jump: false,
            sprint: false,
            interact: false,
            talk: false,
        };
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
