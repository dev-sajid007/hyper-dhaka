use std::collections::{HashMap, VecDeque};

use bevy_ecs::prelude::*;
use game_physics::PhysicsWorld;
use game_player::{step_player, PlayerKinematics};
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
    physics: Res<Physics>,
    movement: Res<Movement>,
    dt: Res<FixedDt>,
    mut players: Query<(&PlayerTag, &mut Kinematics, &mut InputQueue)>,
) {
    for (tag, mut kin, mut queue) in &mut players {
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
            step_player(&physics.0, &movement.0, &mut kin.0, &input, dt.0);
        }
        if kin.0.position.y < KILL_PLANE_Y {
            kin.0 = PlayerKinematics::spawn_at(tag.spawn);
        }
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

    /// Choose the spawn point farthest from existing players.
    fn pick_spawn(&mut self) -> Vec3 {
        let occupied: Vec<Vec3> = self.world.query::<&Kinematics>().iter(&self.world).map(|k| k.0.position).collect();
        let score = |s: &Vec3| occupied.iter().map(|p| (p.x - s.x).hypot(p.z - s.z)).fold(f32::INFINITY, f32::min);
        self.spawns.iter().copied().max_by(|a, b| score(a).total_cmp(&score(b))).unwrap_or(Vec3::ZERO)
    }

    pub fn spawn_player(&mut self) -> Spawned {
        let spawn = self.pick_spawn();
        let player = self.next_player;
        let entity = self.next_entity;
        self.next_player += 1;
        self.next_entity += 1;
        let e = self
            .world
            .spawn((
                NetId(entity),
                PlayerTag { spawn },
                Kinematics(PlayerKinematics::spawn_at(spawn)),
                InputQueue::default(),
            ))
            .id();
        self.players.insert(player, e);
        Spawned { player, entity }
    }

    /// Remove a player's entity; returns false if it was already gone.
    pub fn despawn_player(&mut self, player: PlayerId) -> bool {
        let Some(e) = self.players.remove(&player) else { return false };
        if let Some(net) = self.world.get::<NetId>(e) {
            self.removed.push(net.0);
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
