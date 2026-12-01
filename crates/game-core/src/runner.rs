//! The simulation thread. It owns the [`Simulation`]; network tasks talk to
//! it only through a bounded command channel and receive encoded snapshots
//! through bounded per-client outboxes. No locks are shared with async code.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use game_protocol::{encode_server, Input, MovementConfig, PlayerId, ServerMessage, Snapshot, WorldConfig};
use tokio::sync::{mpsc, oneshot};

use crate::{Identity, Simulation, SpatialGrid, Spawned, TickScheduler};

/// Encoded server→client frame.
pub type Frame = Vec<u8>;

#[derive(Debug, Clone)]
pub struct SimConfig {
    pub tick_hz: u32,
    pub snapshot_hz: u32,
    pub max_catch_up: u32,
    /// Capacity of the network→simulation command channel.
    pub command_capacity: usize,
    /// Consecutive snapshots a client may fail to accept before it is
    /// disconnected as a slow consumer.
    pub slow_consumer_snapshots: u32,
    pub metrics_interval: Duration,
    /// Clients receive entities within this distance of their player (m).
    pub interest_radius: f32,
    /// Road network for AI traffic, if the map has one.
    pub traffic: Option<Arc<game_protocol::TrafficNetwork>>,
    /// AI vehicles to keep on the roads (0 disables traffic).
    pub traffic_vehicles: usize,
    /// Pedestrian walk graph, if the map has one.
    pub walk: Option<Arc<game_protocol::WalkGraph>>,
    /// Most pedestrians outdoors at once (0 disables NPCs).
    pub npcs: usize,
    pub clock: game_protocol::GameClock,
    /// Finished missions of signed-in players, for persistence.
    pub mission_sink: Option<mpsc::UnboundedSender<game_mission::MissionRecord>>,
    /// Money, inventory, outfit and checkpoint changes of signed-in players.
    pub economy_sink: Option<mpsc::UnboundedSender<crate::EconomyWrite>>,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            tick_hz: 30,
            snapshot_hz: 20,
            max_catch_up: 5,
            command_capacity: 4096,
            slow_consumer_snapshots: 40,
            metrics_interval: Duration::from_secs(10),
            interest_radius: 160.0,
            traffic: None,
            traffic_vehicles: 40,
            walk: None,
            npcs: 120,
            clock: game_protocol::GameClock { day_length_ms: 48 * 60 * 1000, start_minute: 8 * 60 },
            mission_sink: None,
            economy_sink: None,
        }
    }
}

/// Counters shared with the HTTP layer and logged periodically.
#[derive(Debug, Default)]
pub struct Metrics {
    pub tick: AtomicU64,
    pub players: AtomicU64,
    pub connections: AtomicU64,
    pub last_snapshot_bytes: AtomicU64,
    pub inputs_accepted: AtomicU64,
    pub inputs_rejected: AtomicU64,
    pub inputs_dropped_queue_full: AtomicU64,
    pub slow_consumer_kicks: AtomicU64,
    pub ticks_dropped: AtomicU64,
    /// Player steps rejected by the collision invariants and rolled back.
    pub collision_recoveries: AtomicU64,
    /// Older sessions disconnected because the same account joined again.
    pub sessions_replaced: AtomicU64,
    /// Total snapshot bytes sent since start (all clients).
    pub snapshot_bytes_total: AtomicU64,
    /// Entities in the most recent snapshot, summed over clients.
    pub snapshot_entities_sent: AtomicU64,
    /// WebSocket handshakes refused for a missing or bad session ticket.
    pub auth_rejected: AtomicU64,
    /// Cumulative simulation step time (µs) and the slowest step since start.
    pub tick_us_total: AtomicU64,
    pub tick_us_max: AtomicU64,
    /// Cumulative snapshot build + encode + send time (µs) and broadcast count.
    pub broadcast_us_total: AtomicU64,
    pub broadcasts: AtomicU64,
    /// AI vehicles on the roads.
    pub traffic_vehicles: AtomicU64,
    /// Pedestrians outdoors.
    pub npcs: AtomicU64,
    /// Missions finished (completed, failed or abandoned).
    pub missions_finished: AtomicU64,
}

/// Why the simulation disconnected a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KickReason {
    SlowConsumer,
    SessionReplaced,
}

pub struct JoinRequest {
    /// Bounded outbox the connection's writer task drains.
    pub outbox: mpsc::Sender<Frame>,
    /// Fired when the simulation disconnects this client. Dropped without
    /// firing when the player is removed for other reasons.
    pub kick: oneshot::Sender<KickReason>,
    pub identity: Identity,
    pub reply: oneshot::Sender<Spawned>,
}

pub enum SimCommand {
    Join(JoinRequest),
    Input { player: PlayerId, input: Input },
    Mission { player: PlayerId, cmd: game_protocol::MissionCommand },
    Shop { player: PlayerId, cmd: game_protocol::ShopCommand },
    Leave { player: PlayerId },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("simulation is not running")]
pub struct SimUnavailable;

/// Cloneable handle used by network tasks.
#[derive(Clone)]
pub struct SimClient {
    tx: mpsc::Sender<SimCommand>,
    ready: Arc<AtomicBool>,
    metrics: Arc<Metrics>,
    tick_hz: u32,
    snapshot_hz: u32,
}

impl SimClient {
    pub async fn join(
        &self,
        identity: Identity,
        outbox: mpsc::Sender<Frame>,
        kick: oneshot::Sender<KickReason>,
    ) -> Result<Spawned, SimUnavailable> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(SimCommand::Join(JoinRequest { outbox, kick, identity, reply }))
            .await
            .map_err(|_| SimUnavailable)?;
        rx.await.map_err(|_| SimUnavailable)
    }

    /// Non-blocking; returns false if the command channel is full or closed.
    pub fn try_input(&self, player: PlayerId, input: Input) -> bool {
        self.tx.try_send(SimCommand::Input { player, input }).is_ok()
    }

    /// Queue a shop / inventory command; false if the queue is full.
    pub fn try_shop(&self, player: PlayerId, cmd: game_protocol::ShopCommand) -> bool {
        self.tx.try_send(SimCommand::Shop { player, cmd }).is_ok()
    }

    /// Queue a mission command; false if the queue is full.
    pub fn try_mission(&self, player: PlayerId, cmd: game_protocol::MissionCommand) -> bool {
        self.tx.try_send(SimCommand::Mission { player, cmd }).is_ok()
    }

    pub async fn leave(&self, player: PlayerId) {
        let _ = self.tx.send(SimCommand::Leave { player }).await;
    }

    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    pub fn metrics(&self) -> &Arc<Metrics> {
        &self.metrics
    }

    pub fn tick_hz(&self) -> u32 {
        self.tick_hz
    }

    pub fn snapshot_hz(&self) -> u32 {
        self.snapshot_hz
    }
}

/// Owner handle for the simulation thread.
pub struct SimThread {
    shutdown: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl SimThread {
    /// Stop the loop and wait for the thread to exit.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            if h.join().is_err() {
                tracing::error!("simulation thread panicked");
            }
        }
        self.ready.store(false, Ordering::Release);
    }
}

impl Drop for SimThread {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn spawn_simulation(
    world: &WorldConfig,
    movement: MovementConfig,
    config: SimConfig,
) -> std::io::Result<(SimClient, SimThread)> {
    let (tx, rx) = mpsc::channel(config.command_capacity);
    let ready = Arc::new(AtomicBool::new(false));
    let shutdown = Arc::new(AtomicBool::new(false));
    let metrics = Arc::new(Metrics::default());
    let mut sim = Simulation::new(world, movement, config.tick_hz);
    sim.set_clock(config.clock);
    if let (Some(net), n) = (&config.traffic, config.traffic_vehicles) {
        if n > 0 {
            sim.enable_traffic(net, n, 0x4d49_5250)
                .map_err(|e| std::io::Error::other(format!("traffic network: {e}")))?;
            tracing::info!(vehicles = sim.traffic_count(), lanes = net.lanes.len(), "traffic started");
        }
    }
    if let Some(walk) = &config.walk {
        sim.enable_missions(walk, 0x4d49_5353);
    }
    if let (Some(walk), n) = (&config.walk, config.npcs) {
        if n > 0 {
            sim.enable_npcs(walk, config.traffic.as_deref(), n, 0x4e50_4353)
                .map_err(|e| std::io::Error::other(format!("walk graph: {e}")))?;
            tracing::info!(outdoors = sim.npc_count(), places = walk.pois.len(), "pedestrians started");
        }
    }

    let client = SimClient {
        tx,
        ready: ready.clone(),
        metrics: metrics.clone(),
        tick_hz: config.tick_hz,
        snapshot_hz: config.snapshot_hz,
    };
    let loop_state =
        Loop { sim, rx, config, clients: HashMap::new(), metrics, ready: ready.clone(), shutdown: shutdown.clone() };
    let handle = std::thread::Builder::new().name("simulation".into()).spawn(move || loop_state.run())?;
    Ok((client, SimThread { shutdown, ready, handle: Some(handle) }))
}

struct ClientSlot {
    outbox: mpsc::Sender<Frame>,
    kick: Option<oneshot::Sender<KickReason>>,
    full_streak: u32,
}

struct Loop {
    sim: Simulation,
    rx: mpsc::Receiver<SimCommand>,
    config: SimConfig,
    clients: HashMap<PlayerId, ClientSlot>,
    metrics: Arc<Metrics>,
    ready: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
}

impl Loop {
    fn run(mut self) {
        let mut sched = TickScheduler::new(self.config.tick_hz, self.config.snapshot_hz, self.config.max_catch_up);
        let mut last = Instant::now();
        let mut report_at = last + self.config.metrics_interval;
        let mut window_max = Duration::ZERO;
        let mut window_sum = Duration::ZERO;
        let mut window_ticks = 0u32;
        let mut last_recovery_log: Option<Instant> = None;
        self.ready.store(true, Ordering::Release);
        tracing::info!(tick_hz = self.config.tick_hz, snapshot_hz = self.config.snapshot_hz, "simulation started");

        while !self.shutdown.load(Ordering::Acquire) {
            if !self.drain_commands() {
                break;
            }
            let now = Instant::now();
            let adv = sched.advance(now - last);
            last = now;
            if !adv.dropped.is_zero() {
                let n = (adv.dropped.as_nanos() / sched.step_duration().as_nanos()) as u64;
                self.metrics.ticks_dropped.fetch_add(n, Ordering::Relaxed);
                tracing::warn!(dropped_ticks = n, "simulation fell behind; dropping ticks");
            }
            for _ in 0..adv.steps {
                let t0 = Instant::now();
                self.sim.step();
                let d = t0.elapsed();
                let recoveries = self.sim.take_recoveries();
                if !recoveries.is_empty() {
                    self.metrics.collision_recoveries.fetch_add(recoveries.len() as u64, Ordering::Relaxed);
                    if last_recovery_log.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
                        last_recovery_log = Some(Instant::now());
                        let r = recoveries[0];
                        tracing::warn!(
                            entity = r.entity,
                            violation = r.violation.as_str(),
                            x = r.at.x,
                            y = r.at.y,
                            z = r.at.z,
                            count = recoveries.len(),
                            "collision invariant violated; restored last safe position"
                        );
                    }
                }
                let us = d.as_micros() as u64;
                self.metrics.tick_us_total.fetch_add(us, Ordering::Relaxed);
                self.metrics.tick_us_max.fetch_max(us, Ordering::Relaxed);
                window_max = window_max.max(d);
                window_sum += d;
                window_ticks += 1;
            }
            self.metrics.tick.store(u64::from(self.sim.tick()), Ordering::Relaxed);
            self.metrics.traffic_vehicles.store(self.sim.traffic_count() as u64, Ordering::Relaxed);
            self.metrics.npcs.store(self.sim.npc_count() as u64, Ordering::Relaxed);
            self.deliver_player_messages();
            if adv.snapshot {
                let t0 = Instant::now();
                self.broadcast();
                self.metrics.broadcast_us_total.fetch_add(t0.elapsed().as_micros() as u64, Ordering::Relaxed);
                self.metrics.broadcasts.fetch_add(1, Ordering::Relaxed);
            }
            if now >= report_at {
                let m = &self.metrics;
                tracing::info!(
                    tick = self.sim.tick(),
                    players = self.sim.player_count(),
                    connections = m.connections.load(Ordering::Relaxed),
                    tick_avg_us = window_sum.as_micros() / u128::from(window_ticks.max(1)),
                    tick_max_us = window_max.as_micros(),
                    snapshot_bytes = m.last_snapshot_bytes.load(Ordering::Relaxed),
                    command_queue_depth = self.config.command_capacity - self.rx.capacity(),
                    inputs_accepted = m.inputs_accepted.load(Ordering::Relaxed),
                    inputs_rejected = m.inputs_rejected.load(Ordering::Relaxed),
                    slow_consumer_kicks = m.slow_consumer_kicks.load(Ordering::Relaxed),
                    collision_recoveries = m.collision_recoveries.load(Ordering::Relaxed),
                    "simulation metrics"
                );
                report_at = now + self.config.metrics_interval;
                window_max = Duration::ZERO;
                window_sum = Duration::ZERO;
                window_ticks = 0;
            }
            std::thread::sleep(sched.until_next());
        }
        self.ready.store(false, Ordering::Release);
        tracing::info!("simulation stopped");
    }

    /// Returns false when every sender is gone.
    fn drain_commands(&mut self) -> bool {
        loop {
            match self.rx.try_recv() {
                Ok(cmd) => self.handle(cmd),
                Err(mpsc::error::TryRecvError::Empty) => return true,
                Err(mpsc::error::TryRecvError::Disconnected) => return false,
            }
        }
    }

    fn handle(&mut self, cmd: SimCommand) {
        match cmd {
            SimCommand::Join(req) => {
                // One live session per identity: the newest wins.
                if let Some(old) = self.sim.player_with_key(&req.identity.key) {
                    tracing::info!(player = old, key = %req.identity.key, "replacing older session");
                    self.metrics.sessions_replaced.fetch_add(1, Ordering::Relaxed);
                    self.remove(old, Some(KickReason::SessionReplaced));
                }
                let spawned = self.sim.spawn_identified(req.identity);
                if req.reply.send(spawned).is_err() {
                    // Connection vanished while joining.
                    self.sim.despawn_player(spawned.player);
                    return;
                }
                self.clients
                    .insert(spawned.player, ClientSlot { outbox: req.outbox, kick: Some(req.kick), full_streak: 0 });
                self.metrics.players.store(self.sim.player_count() as u64, Ordering::Relaxed);
                tracing::info!(player = spawned.player, entity = spawned.entity, "player joined");
            }
            SimCommand::Input { player, input } => self.sim.push_input(player, input),
            SimCommand::Mission { player, cmd } => self.sim.mission_command(player, cmd),
            SimCommand::Shop { player, cmd } => self.sim.shop_command(player, cmd),
            SimCommand::Leave { player } => self.remove(player, None),
        }
    }

    /// Mission state, dialogue and notices for individual players, and
    /// finished missions for the persistence sink.
    fn deliver_player_messages(&mut self) {
        for (player, msg) in self.sim.take_player_messages() {
            let Some(slot) = self.clients.get(&player) else { continue };
            match encode_server(&msg) {
                // Small and rare; if the outbox is full the 5 s state heartbeat repairs it.
                Ok(bytes) => {
                    let _ = slot.outbox.try_send(bytes);
                }
                Err(e) => tracing::error!("encode mission message: {e}"),
            }
        }
        for write in self.sim.take_economy_writes() {
            if let Some(sink) = &self.config.economy_sink {
                let _ = sink.send(write);
            }
        }
        for (record, account) in self.sim.take_mission_records() {
            self.metrics.missions_finished.fetch_add(1, Ordering::Relaxed);
            if let (true, Some(sink)) = (account, &self.config.mission_sink) {
                let _ = sink.send(record);
            }
        }
    }

    fn remove(&mut self, player: PlayerId, kick: Option<KickReason>) {
        if let Some(mut slot) = self.clients.remove(&player) {
            if let (Some(reason), Some(k)) = (kick, slot.kick.take()) {
                let _ = k.send(reason);
            }
        }
        if self.sim.despawn_player(player) {
            self.metrics.players.store(self.sim.player_count() as u64, Ordering::Relaxed);
            tracing::info!(player, ?kick, "player left");
        }
    }

    fn broadcast(&mut self) {
        let tick = self.sim.tick();
        let entities = self.sim.entity_states();
        let removed = self.sim.take_removed();
        let grid = SpatialGrid::build(&entities, self.config.interest_radius.max(16.0) / 2.0);
        let mut to_kick = Vec::new();
        let mut to_drop = Vec::new();
        let mut sent_entities = 0u64;
        for (&player, slot) in &mut self.clients {
            // Interest management: only entities near this player (or their
            // vehicle), plus the player's own entity and vehicle.
            let visible = match self.sim.focus(player) {
                Some((own, at, seat)) => {
                    let always: Vec<u32> = std::iter::once(own).chain(seat).collect();
                    grid.visible(&entities, at, self.config.interest_radius, &always)
                }
                None => Vec::new(),
            };
            sent_entities += visible.len() as u64;
            let msg = ServerMessage::Snapshot(Snapshot {
                tick,
                ack_seq: self.sim.ack_seq(player),
                entities: visible,
                removed: removed.clone(),
            });
            let bytes = match encode_server(&msg) {
                Ok(b) => b,
                Err(e) => {
                    tracing::error!(error = %e, "snapshot encoding failed");
                    continue;
                }
            };
            self.metrics.last_snapshot_bytes.store(bytes.len() as u64, Ordering::Relaxed);
            self.metrics.snapshot_bytes_total.fetch_add(bytes.len() as u64, Ordering::Relaxed);
            match slot.outbox.try_send(bytes) {
                Ok(()) => slot.full_streak = 0,
                Err(mpsc::error::TrySendError::Full(_)) => {
                    slot.full_streak += 1;
                    if slot.full_streak >= self.config.slow_consumer_snapshots {
                        to_kick.push(player);
                    }
                }
                Err(mpsc::error::TrySendError::Closed(_)) => to_drop.push(player),
            }
        }
        self.metrics.snapshot_entities_sent.store(sent_entities, Ordering::Relaxed);
        for p in to_kick {
            tracing::warn!(player = p, "disconnecting slow consumer");
            self.metrics.slow_consumer_kicks.fetch_add(1, Ordering::Relaxed);
            self.remove(p, Some(KickReason::SlowConsumer));
        }
        for p in to_drop {
            self.remove(p, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use game_protocol::decode_server;

    fn start() -> (SimClient, SimThread) {
        spawn_simulation(&game_world::test_map(), game_player::default_movement(), SimConfig::default()).unwrap()
    }

    async fn next_snapshot(rx: &mut mpsc::Receiver<Frame>) -> Snapshot {
        loop {
            let bytes = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
            match decode_server(&bytes).unwrap() {
                ServerMessage::Snapshot(s) => return s,
                // Per-player messages (wallet, missions) are interleaved.
                ServerMessage::Wallet(_) | ServerMessage::Missions(_) | ServerMessage::Toast(_) => continue,
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn join_snapshot_leave() {
        let (client, thread) = start();
        let t0 = Instant::now();
        while !client.is_ready() {
            assert!(t0.elapsed() < Duration::from_secs(2), "simulation never became ready");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let (tx_a, mut rx_a) = mpsc::channel(8);
        let (kick_a, _kick_rx_a) = oneshot::channel();
        let a = client.join(Identity::guest(1), tx_a, kick_a).await.unwrap();
        let (tx_b, mut rx_b) = mpsc::channel(8);
        let (kick_b, _kick_rx_b) = oneshot::channel();
        let b = client.join(Identity::guest(2), tx_b, kick_b).await.unwrap();

        let snap = loop {
            let s = next_snapshot(&mut rx_a).await;
            if s.entities.iter().filter(|e| e.kind == game_protocol::EntityKind::Player).count() == 2 {
                break s;
            }
        };
        assert!(snap.entities.iter().any(|e| e.id == a.entity));
        assert!(snap.entities.iter().any(|e| e.id == b.entity));

        // Empty B's outbox so the removal snapshot is not dropped as "full".
        while rx_b.try_recv().is_ok() {}
        client.leave(a.player).await;
        let mut saw_removed = false;
        for _ in 0..10 {
            let s = next_snapshot(&mut rx_b).await;
            saw_removed |= s.removed.contains(&a.entity);
            if !s.entities.iter().any(|e| e.id == a.entity) {
                break;
            }
        }
        assert!(saw_removed);
        thread.shutdown();
        assert!(!client.is_ready());
    }

    #[tokio::test]
    async fn slow_consumer_is_kicked() {
        let config = SimConfig { slow_consumer_snapshots: 3, ..SimConfig::default() };
        let (client, thread) =
            spawn_simulation(&game_world::test_map(), game_player::default_movement(), config).unwrap();
        let (tx, _rx_never_read) = mpsc::channel(1);
        let (kick, kick_rx) = oneshot::channel();
        client.join(Identity::guest(1), tx, kick).await.unwrap();
        let reason = tokio::time::timeout(Duration::from_secs(2), kick_rx).await.unwrap().unwrap();
        assert_eq!(reason, KickReason::SlowConsumer);
        assert_eq!(client.metrics().slow_consumer_kicks.load(Ordering::Relaxed), 1);
        thread.shutdown();
    }

    #[tokio::test]
    async fn same_account_replaces_older_session() {
        let (client, thread) = start();
        let me = Identity {
            key: "user-1".into(),
            name: "rahim".into(),
            guest: false,
            missions_completed: 0,
            missions_earned: 0,
            profile: crate::Profile::guest(),
        };
        let (tx_a, _rx_a) = mpsc::channel(64);
        let (kick_a, kick_rx_a) = oneshot::channel();
        let a = client.join(me.clone(), tx_a, kick_a).await.unwrap();
        let (tx_b, mut rx_b) = mpsc::channel(64);
        let (kick_b, _kick_rx_b) = oneshot::channel();
        let b = client.join(me, tx_b, kick_b).await.unwrap();
        assert_ne!(a.player, b.player);
        let reason = tokio::time::timeout(Duration::from_secs(2), kick_rx_a).await.unwrap().unwrap();
        assert_eq!(reason, KickReason::SessionReplaced);
        let s = next_snapshot(&mut rx_b).await;
        let names: Vec<_> = s.entities.iter().filter_map(|e| e.name.clone()).collect();
        assert_eq!(names, vec!["rahim".to_string()], "only the new session remains");
        assert_eq!(client.metrics().sessions_replaced.load(Ordering::Relaxed), 1);
        thread.shutdown();
    }
}
