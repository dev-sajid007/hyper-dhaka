use std::collections::{HashMap, VecDeque};

use bevy_ecs::prelude::*;
use game_physics::PhysicsWorld;
use game_player::{check_step, step_player_body, PlayerKinematics, Violation};
use game_protocol::{EntityId, EntityKind, EntityState, Input, MovementConfig, PlayerId, Vec3, WorldConfig};

/// Inputs buffered per player before the oldest are discarded.
pub const MAX_PENDING_INPUTS: usize = 8;
/// Backlog above which two inputs are consumed in one tick.
const CATCH_UP_BACKLOG: usize = 2;
/// Players below this height are respawned (should never happen with the
/// ground collider; guards against tunnelling bugs).
const KILL_PLANE_Y: f32 = -20.0;

#[derive(Component, Debug, Clone, Copy)]
pub struct NetId(pub EntityId);

#[derive(Component, Debug, Clone, Copy)]
pub struct PlayerTag {
    pub spawn: Vec3,
}

#[derive(Component, Debug, Clone, Copy)]
pub struct Kinematics(pub PlayerKinematics);

/// Last state that passed the collision invariants; restored on violation.
#[derive(Component, Debug, Clone, Copy)]
pub struct LastSafe(pub PlayerKinematics);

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
}

#[derive(Resource)]
struct Physics(PhysicsWorld);

#[derive(Resource)]
struct Movement(MovementConfig);

#[derive(Resource, Clone, Copy)]
struct FixedDt(f32);

fn simulate_players(
    mut physics: ResMut<Physics>,
    movement: Res<Movement>,
    dt: Res<FixedDt>,
    mut diagnostics: ResMut<Diagnostics>,
    mut players: Query<(Entity, &NetId, &PlayerTag, &mut Kinematics, &mut InputQueue, &mut LastSafe)>,
) {
    // Deterministic order: players move one after another, each seeing the
    // others' already-updated positions.
    let mut order: Vec<(EntityId, Entity)> = players.iter().map(|(e, id, ..)| (id.0, e)).collect();
    order.sort_unstable_by_key(|(id, _)| *id);
    for (id, e) in order {
        let Ok((_, _, tag, mut kin, mut queue, mut safe)) = players.get_mut(e) else { continue };
        let steps = if queue.pending.len() > CATCH_UP_BACKLOG { 2 } else { 1 };
        for _ in 0..steps {
            let input = match queue.pending.pop_front() {
                Some(input) => {
                    queue.ack_seq = input.seq;
                    queue.last = input;
                    input
                }
                // Starved: keep moving as last requested, but never re-jump.
                None => Input { jump: false, ..queue.last },
            };
            let before = kin.0;
            step_player_body(&physics.0, Some(id), &movement.0, &mut kin.0, &input, dt.0);
            match check_step(&physics.0, &movement.0, &before, &kin.0, dt.0) {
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
        if kin.0.position.y < KILL_PLANE_Y {
            kin.0 = PlayerKinematics::spawn_at(tag.spawn);
        }
        physics.0.set_player_position(id, kin.0.position);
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
        schedule.add_systems(simulate_players);
        Self {
            world,
            schedule,
            tick: 0,
            next_player: 1,
            next_entity: 1,
            players: HashMap::new(),
            spawns: world_cfg.spawn_points.clone(),
            removed: Vec::new(),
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

    pub fn spawn_player(&mut self) -> Spawned {
        let spawn = self.pick_spawn();
        let player = self.next_player;
        let entity = self.next_entity;
        self.next_player += 1;
        self.next_entity += 1;
        let start = PlayerKinematics::spawn_at(spawn);
        let e = self
            .world
            .spawn((NetId(entity), PlayerTag { spawn }, Kinematics(start), InputQueue::default(), LastSafe(start)))
            .id();
        self.world.resource_mut::<Physics>().0.add_player(entity, spawn);
        self.players.insert(player, e);
        Spawned { player, entity }
    }

    /// Remove a player's entity; returns false if it was already gone.
    pub fn despawn_player(&mut self, player: PlayerId) -> bool {
        let Some(e) = self.players.remove(&player) else { return false };
        if let Some(net) = self.world.get::<NetId>(e).copied() {
            self.removed.push(net.0);
            self.world.resource_mut::<Physics>().0.remove_player(net.0);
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
            .query::<(&NetId, &Kinematics)>()
            .iter(&self.world)
            .map(|(id, k)| EntityState {
                id: id.0,
                kind: EntityKind::Player,
                position: k.0.position,
                rotation: k.0.rotation(),
                velocity: k.0.velocity,
            })
            .collect();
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use game_player::default_movement;

    fn sim() -> Simulation {
        Simulation::new(&game_world::test_map(), default_movement(), 30)
    }

    fn fwd(seq: u32) -> Input {
        Input { seq, move_x: 0.0, move_z: 1.0, yaw: 0.0, jump: false, sprint: false }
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
        let toward = Input { seq: 0, move_x: (pb.x - pa.x).signum(), move_z: 0.0, yaw: 0.0, jump: false, sprint: true };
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

    #[test]
    fn despawn_reports_removal_once() {
        let mut s = sim();
        let a = s.spawn_player();
        let b = s.spawn_player();
        assert!(s.despawn_player(a.player));
        assert!(!s.despawn_player(a.player));
        assert_eq!(s.take_removed(), vec![a.entity]);
        assert!(s.take_removed().is_empty());
        let ids: Vec<_> = s.entity_states().iter().map(|e| e.id).collect();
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
