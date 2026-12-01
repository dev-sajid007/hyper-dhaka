//! Missions. Pure: the simulation tells [`Missions`] where each player is,
//! whether they drive and whether they pressed talk; it answers with
//! [`Event`]s (messages for that player, passenger NPCs to show or hide,
//! results to persist). Rewards and progress are decided here only.

use std::collections::HashMap;

use game_protocol::{
    ActiveMission, GiverDialogue, MissionAction, MissionCommand, MissionKind, MissionNotice, MissionOffer,
    MissionOutcome, MissionStage, MissionState, PoiKind, StageGoal, Vec3, WalkGraph,
};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

/// How close (m) a player on foot must be to talk to a giver.
pub const TALK_RADIUS: f32 = 3.0;
/// Fastest a vehicle may move (m/s) for a passenger to get in or out.
pub const STOP_SPEED: f32 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GiverRole {
    /// Shopkeeper: parcel deliveries.
    Shopkeeper,
    /// CNG stand dispatcher: passenger rides.
    Dispatcher,
    /// Neighbour at home: market errands.
    Neighbour,
}

#[derive(Debug, Clone)]
pub struct Giver {
    pub role: GiverRole,
    pub name: String,
    pub greeting: String,
    /// Where the giver stands `[x, z]` and faces.
    pub pos: [f32; 2],
    pub facing: f32,
    /// Appearance seed for the NPC.
    pub look: u32,
}

/// What a player is doing this tick.
#[derive(Debug, Clone, Copy)]
pub struct PlayerCtx {
    pub pos: [f32; 2],
    /// Driving: (vehicle entity id, |speed| m/s).
    pub driving: Option<(u32, f32)>,
    pub talk_pressed: bool,
    pub t_ms: u64,
    /// Money the player has (errands cost money at the shop).
    pub funds: u64,
}

/// A finished mission, for persistence.
#[derive(Debug, Clone, PartialEq)]
pub struct MissionRecord {
    pub id: String,
    pub player: String,
    pub kind: MissionKind,
    pub outcome: MissionOutcome,
    pub paid: u32,
    pub started_ms: u64,
    pub finished_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Send the player their mission state.
    State(MissionState),
    Dialogue(GiverDialogue),
    Notice(MissionNotice),
    Record(MissionRecord),
    /// Show a waiting passenger for mission `id` at `pos`.
    PassengerWaiting {
        id: String,
        pos: [f32; 2],
        look: u32,
    },
    /// The passenger got in (hide them).
    PassengerBoarded {
        id: String,
    },
    /// The passenger got out at `pos` (show briefly, then remove).
    PassengerAlighted {
        id: String,
        pos: [f32; 2],
        look: u32,
    },
    /// Take `amount` from the player's wallet (errand shopping); `key` is unique.
    Spend {
        amount: u64,
        key: String,
        reason: String,
    },
    /// A short message for the player.
    Info(String),
}

#[derive(Debug, Clone)]
struct Offer {
    public: MissionOffer,
    stages: Vec<MissionStage>,
    cargo_at: Vec<Option<String>>,
    reward: u32,
    limit_s: Option<u32>,
    passenger_look: u32,
    /// Money spent at each stage (errand shopping).
    cost_at: Vec<u32>,
}

#[derive(Debug, Clone)]
struct Mission {
    id: String,
    kind: MissionKind,
    title: String,
    stages: Vec<MissionStage>,
    /// Cargo carried while each stage is current.
    cargo_at: Vec<Option<String>>,
    current: usize,
    reward: u32,
    bonus: u32,
    started_ms: u64,
    deadline_ms: Option<u64>,
    limit_ms: Option<u64>,
    passenger_look: u32,
    cost_at: Vec<u32>,
    /// Vehicle carrying the passenger.
    carried_in: Option<u32>,
}

#[derive(Debug, Default)]
struct PlayerMissions {
    active: Option<Mission>,
    /// Giver being talked to and their current offers.
    talking: Option<(usize, Vec<Offer>)>,
    completed: u32,
    earned: u64,
    account: bool,
}

pub struct Missions {
    pub givers: Vec<Giver>,
    places: Vec<([f32; 2], PoiKind)>,
    players: HashMap<String, PlayerMissions>,
    rng: StdRng,
    next_offer: u32,
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn v3(p: [f32; 2]) -> Vec3 {
    Vec3::new(p[0], 0.0, p[1])
}

fn round5(v: f32) -> u32 {
    ((v / 5.0).round() * 5.0).max(5.0) as u32
}

const FIRST: [&str; 10] = ["Karim", "Rafiq", "Shirin", "Nasima", "Jamal", "Rokeya", "Habib", "Salma", "Tariq", "Mitu"];
const STREETS: [&str; 6] = ["Rupnagar", "Pallabi", "Senpara", "Kazipara", "Shewrapara", "Kafrul"];
const SHOPPING: [&str; 5] = [
    "rice, lentils and onions",
    "eggs and bread",
    "potatoes and green chillies",
    "fish and vegetables",
    "tea and sugar",
];

impl Missions {
    /// Place the givers near the player spawns: a shopkeeper at a shop, a
    /// dispatcher at a transit stop and a neighbour at a home.
    pub fn new(walk: &WalkGraph, spawns: &[Vec3], seed: u64) -> Self {
        let mut rng = StdRng::seed_from_u64(seed);
        let centre = spawns.first().map_or([0.0, 0.0], |s| [s.x, s.z]);
        let places: Vec<([f32; 2], PoiKind)> = walk.pois.iter().map(|p| (p.door, p.kind)).collect();
        let mut givers = Vec::new();
        let roles = [
            (GiverRole::Shopkeeper, PoiKind::Shop, "Parcels to deliver around the area. Interested?"),
            (GiverRole::Dispatcher, PoiKind::Transit, "Passengers waiting! Got a vehicle?"),
            (GiverRole::Neighbour, PoiKind::Home, "Could you run to the market for me?"),
        ];
        let mut used: Vec<[f32; 2]> = Vec::new();
        for (i, (role, kind, greeting)) in roles.into_iter().enumerate() {
            let best = walk
                .pois
                .iter()
                .filter(|p| p.kind == kind && used.iter().all(|u| dist(*u, p.door) > 3.0))
                .min_by(|a, b| dist(a.door, centre).total_cmp(&dist(b.door, centre)));
            let Some(p) = best else { continue };
            // Stand a step out from the door, towards the street, facing it.
            let node = walk.nodes[p.node as usize];
            let d = dist(node, p.door);
            let pos = if d > 1.2 {
                [p.door[0] + (node[0] - p.door[0]) * 1.0 / d, p.door[1] + (node[1] - p.door[1]) * 1.0 / d]
            } else {
                p.door
            };
            let facing = (-(node[0] - pos[0])).atan2(-(node[1] - pos[1]));
            used.push(p.door);
            let title = match role {
                GiverRole::Shopkeeper => "shopkeeper",
                GiverRole::Dispatcher => "CNG stand",
                GiverRole::Neighbour => "neighbour",
            };
            let name = format!("{} ({title})", FIRST[(i * 3 + rng.gen_range(0..3)) % FIRST.len()]);
            givers.push(Giver {
                role,
                name,
                greeting: greeting.into(),
                pos,
                facing,
                look: rng.gen::<u32>() & 0x00ff_ffff,
            });
        }
        Self { givers, places, players: HashMap::new(), rng, next_offer: 1 }
    }

    /// A player joined with their stored totals.
    pub fn join(&mut self, player: &str, account: bool, completed: u32, earned: u64) -> Vec<Event> {
        let p = self.players.entry(player.to_string()).or_default();
        p.account = account;
        p.completed = p.completed.max(completed);
        p.earned = p.earned.max(earned);
        vec![Event::State(Self::state_of(p))]
    }

    /// A player left: an active mission is abandoned.
    pub fn leave(&mut self, player: &str, t_ms: u64) -> Vec<Event> {
        let mut out = Vec::new();
        if let Some(p) = self.players.get_mut(player) {
            if let Some(m) = p.active.take() {
                out.extend(Self::finish(player, p, m, MissionOutcome::Abandoned, "You left the job.", t_ms));
            }
            p.talking = None;
        }
        // Keep totals for a reconnect within this server's lifetime.
        out.retain(|e| !matches!(e, Event::State(_) | Event::Notice(_)));
        out
    }

    fn state_of(p: &PlayerMissions) -> MissionState {
        MissionState {
            active: p.active.as_ref().map(|m| ActiveMission {
                id: m.id.clone(),
                kind: m.kind,
                title: m.title.clone(),
                stages: m.stages.clone(),
                current: m.current as u8,
                reward: m.reward,
                bonus: m.bonus,
                deadline_ms: m.deadline_ms,
                cargo: m.cargo_at.get(m.current).cloned().flatten(),
            }),
            completed: p.completed,
            earned: p.earned,
        }
    }

    fn finish(
        player: &str,
        p: &mut PlayerMissions,
        m: Mission,
        outcome: MissionOutcome,
        text: &str,
        t_ms: u64,
    ) -> Vec<Event> {
        let mut out = Vec::new();
        let mut paid = 0;
        if outcome == MissionOutcome::Completed {
            let fast = m
                .limit_ms
                .zip(m.deadline_ms)
                .is_some_and(|(limit, deadline)| deadline.saturating_sub(t_ms) * 4 >= limit);
            paid = m.reward + if fast { m.bonus } else { 0 };
            p.completed += 1;
            p.earned += u64::from(paid);
        }
        if m.kind == MissionKind::Passenger && m.carried_in.is_some() && outcome != MissionOutcome::Completed {
            out.push(Event::PassengerBoarded { id: m.id.clone() });
        }
        if m.kind == MissionKind::Passenger && m.current == 0 {
            // Still waiting at the kerb: they give up and leave.
            out.push(Event::PassengerBoarded { id: m.id.clone() });
        }
        out.push(Event::Notice(MissionNotice { outcome, title: m.title.clone(), text: text.into(), paid }));
        out.push(Event::Record(MissionRecord {
            id: m.id,
            player: player.to_string(),
            kind: m.kind,
            outcome,
            paid,
            started_ms: m.started_ms,
            finished_ms: t_ms,
        }));
        out.push(Event::State(Self::state_of(p)));
        out
    }

    fn pick_place(&mut self, kind: &[PoiKind], from: [f32; 2], min: f32, max: f32) -> Option<[f32; 2]> {
        let cands: Vec<[f32; 2]> = self
            .places
            .iter()
            .filter(|(p, k)| kind.contains(k) && (min..=max).contains(&dist(*p, from)))
            .map(|(p, _)| *p)
            .collect();
        (!cands.is_empty()).then(|| cands[self.rng.gen_range(0..cands.len())])
    }

    fn offers_for(&mut self, giver: usize) -> Vec<Offer> {
        let g = self.givers[giver].clone();
        let mut out = Vec::new();
        for _ in 0..2 {
            let id = self.next_offer;
            self.next_offer += 1;
            let street = STREETS[self.rng.gen_range(0..STREETS.len())];
            let offer = match g.role {
                GiverRole::Shopkeeper => {
                    let Some(to) = self.pick_place(&[PoiKind::Home], g.pos, 60.0, 320.0) else { continue };
                    let d = dist(g.pos, to);
                    let limit = (d / 1.7 + 45.0).round() as u32;
                    let reward = round5(30.0 + d * 0.18);
                    Offer {
                        public: MissionOffer {
                            id,
                            kind: MissionKind::Delivery,
                            title: format!("Parcel for a house in {street}"),
                            summary: format!(
                                "Carry a parcel {:.0} m and hand it over at the door within {limit} s.",
                                d
                            ),
                            reward,
                            distance_m: d as u32,
                            time_limit_s: Some(limit),
                        },
                        stages: vec![MissionStage {
                            text: "Deliver the parcel at the door (F)".into(),
                            goal: StageGoal::Interact,
                            target: v3(to),
                            radius: 3.0,
                        }],
                        cargo_at: vec![Some("Parcel".into())],
                        reward,
                        limit_s: Some(limit),
                        passenger_look: 0,
                        cost_at: vec![0],
                    }
                }
                GiverRole::Dispatcher => {
                    let kinds = [
                        PoiKind::Home,
                        PoiKind::Shop,
                        PoiKind::Work,
                        PoiKind::School,
                        PoiKind::Hospital,
                        PoiKind::Worship,
                    ];
                    let Some(from) = self.pick_place(&kinds, g.pos, 40.0, 220.0) else { continue };
                    let Some(to) = self.pick_place(&kinds, from, 150.0, 420.0) else { continue };
                    let (d1, d2) = (dist(g.pos, from), dist(from, to));
                    let limit = ((d1 + d2) / 5.0 + 60.0).round() as u32;
                    let reward = round5(50.0 + (d1 + d2) * 0.22);
                    Offer {
                        public: MissionOffer {
                            id,
                            kind: MissionKind::Passenger,
                            title: format!("Passenger to {street}"),
                            summary: format!(
                                "Drive to the passenger {:.0} m away, then take them {:.0} m. You need a vehicle.",
                                d1, d2
                            ),
                            reward,
                            distance_m: (d1 + d2) as u32,
                            time_limit_s: Some(limit),
                        },
                        stages: vec![
                            MissionStage {
                                text: "Stop next to the passenger".into(),
                                goal: StageGoal::PickUp,
                                target: v3(from),
                                radius: 7.0,
                            },
                            MissionStage {
                                text: "Drop the passenger off".into(),
                                goal: StageGoal::DropOff,
                                target: v3(to),
                                radius: 8.0,
                            },
                        ],
                        cargo_at: vec![None, Some("Passenger".into())],
                        reward,
                        limit_s: Some(limit),
                        passenger_look: self.rng.gen::<u32>() & 0x00ff_ffff,
                        cost_at: vec![0, 0],
                    }
                }
                GiverRole::Neighbour => {
                    let Some(shop) = self.pick_place(&[PoiKind::Shop], g.pos, 50.0, 400.0) else { continue };
                    let d = dist(g.pos, shop);
                    let list = SHOPPING[self.rng.gen_range(0..SHOPPING.len())];
                    // The shopping costs money up front; the neighbour pays it back with the reward.
                    let cost = round5(self.rng.gen_range(80.0..220.0));
                    let reward = round5(40.0 + d * 0.3) + cost;
                    Offer {
                        public: MissionOffer {
                            id,
                            kind: MissionKind::Errand,
                            title: format!("Shopping: {list}"),
                            summary: format!(
                                "Buy {list} (about ৳{cost}) at a shop {:.0} m away and bring it back. Paid back with the reward.",
                                d
                            ),
                            reward,
                            distance_m: (2.0 * d) as u32,
                            time_limit_s: None,
                        },
                        stages: vec![
                            MissionStage {
                                text: format!("Buy {list} for ৳{cost} at the shop (F)"),
                                goal: StageGoal::Interact,
                                target: v3(shop),
                                radius: 3.5,
                            },
                            MissionStage {
                                text: format!("Bring the shopping back to {}", g.name),
                                goal: StageGoal::Interact,
                                target: v3(g.pos),
                                radius: TALK_RADIUS,
                            },
                        ],
                        cargo_at: vec![None, Some("Shopping".into())],
                        reward,
                        limit_s: None,
                        passenger_look: 0,
                        cost_at: vec![cost, 0],
                    }
                }
            };
            out.push(offer);
        }
        out
    }

    /// Advance `player` by one tick.
    pub fn update(&mut self, player: &str, ctx: PlayerCtx) -> Vec<Event> {
        let mut out = Vec::new();
        let Some(p) = self.players.get(player) else { return out };
        let has_active = p.active.is_some();
        // Talking to a giver (only on foot, and not when the press completes a stage).
        let mut talk_used = false;
        if has_active {
            out.extend(self.advance(player, ctx, &mut talk_used));
        }
        if ctx.talk_pressed && !talk_used && ctx.driving.is_none() {
            let near = self
                .givers
                .iter()
                .enumerate()
                .filter(|(_, g)| dist(g.pos, ctx.pos) <= TALK_RADIUS)
                .min_by(|a, b| dist(a.1.pos, ctx.pos).total_cmp(&dist(b.1.pos, ctx.pos)))
                .map(|(i, _)| i);
            if let Some(gi) = near {
                let busy = self.players.get(player).is_some_and(|p| p.active.is_some());
                let offers = if busy { Vec::new() } else { self.offers_for(gi) };
                let g = &self.givers[gi];
                let greeting = if busy { "Finish your current job first.".to_string() } else { g.greeting.clone() };
                out.push(Event::Dialogue(GiverDialogue {
                    giver: gi as u32,
                    name: g.name.clone(),
                    greeting,
                    offers: offers.iter().map(|o| o.public.clone()).collect(),
                }));
                if let Some(p) = self.players.get_mut(player) {
                    p.talking = Some((gi, offers));
                }
            }
        }
        // Walking away ends the conversation.
        if let Some(p) = self.players.get_mut(player) {
            if let Some((gi, _)) = &p.talking {
                if dist(self.givers[*gi].pos, ctx.pos) > TALK_RADIUS + 3.0 {
                    p.talking = None;
                }
            }
        }
        out
    }

    fn advance(&mut self, player: &str, ctx: PlayerCtx, talk_used: &mut bool) -> Vec<Event> {
        let p = self.players.get_mut(player).expect("player");
        let Some(m) = p.active.as_mut() else { return Vec::new() };
        let mut out = Vec::new();
        if m.deadline_ms.is_some_and(|d| ctx.t_ms > d) {
            let m = p.active.take().unwrap();
            return Self::finish(player, p, m, MissionOutcome::Failed, "Too late — the customer gave up.", ctx.t_ms);
        }
        // A passenger left alone in a vehicle gets out and walks away.
        if let Some(v) = m.carried_in {
            if ctx.driving.map(|d| d.0) != Some(v) {
                let m = p.active.take().unwrap();
                return Self::finish(player, p, m, MissionOutcome::Failed, "Your passenger left.", ctx.t_ms);
            }
        }
        let stage = m.stages[m.current].clone();
        let at = [stage.target.x, stage.target.z];
        let near = dist(at, ctx.pos) <= stage.radius;
        let stopped = ctx.driving.is_some_and(|(_, s)| s <= STOP_SPEED);
        let cost = m.cost_at.get(m.current).copied().unwrap_or(0);
        let done = match stage.goal {
            StageGoal::Reach => near,
            StageGoal::Interact => {
                let pressed = near && ctx.talk_pressed && ctx.driving.is_none();
                *talk_used |= pressed;
                if pressed && u64::from(cost) > ctx.funds {
                    return vec![Event::Info(format!("You need ৳{cost} for the shopping."))];
                }
                pressed
            }
            StageGoal::PickUp => near && stopped,
            StageGoal::DropOff => near && stopped && m.carried_in.is_some(),
        };
        if !done {
            return out;
        }
        if cost > 0 {
            out.push(Event::Spend {
                amount: u64::from(cost),
                key: format!("errand:{}:{}", m.id, m.current),
                reason: format!("Shopping for {}", m.title),
            });
        }
        match stage.goal {
            StageGoal::PickUp => {
                m.carried_in = ctx.driving.map(|d| d.0);
                out.push(Event::PassengerBoarded { id: m.id.clone() });
            }
            StageGoal::DropOff => {
                m.carried_in = None;
                out.push(Event::PassengerAlighted { id: m.id.clone(), pos: ctx.pos, look: m.passenger_look });
            }
            _ => {}
        }
        m.current += 1;
        if m.current >= m.stages.len() {
            let m = p.active.take().unwrap();
            let text = match m.kind {
                MissionKind::Delivery => "Parcel delivered.",
                MissionKind::Passenger => "Passenger dropped off.",
                MissionKind::Errand => "Shopping delivered. Thank you!",
            };
            out.extend(Self::finish(player, p, m, MissionOutcome::Completed, text, ctx.t_ms));
        } else {
            out.push(Event::State(Self::state_of(p)));
        }
        out
    }

    /// Handle a command from `player`.
    pub fn command(&mut self, player: &str, cmd: MissionCommand, ctx: PlayerCtx) -> Vec<Event> {
        let mut out = Vec::new();
        let Some(p) = self.players.get_mut(player) else { return out };
        match cmd.action {
            MissionAction::Decline => p.talking = None,
            MissionAction::Abandon => {
                if let Some(m) = p.active.take() {
                    out.extend(Self::finish(player, p, m, MissionOutcome::Abandoned, "Job abandoned.", ctx.t_ms));
                }
            }
            MissionAction::Accept => {
                let Some((gi, offers)) = p.talking.take() else { return out };
                let giver_pos = self.givers[gi].pos;
                if p.active.is_some() || dist(giver_pos, ctx.pos) > TALK_RADIUS + 3.0 {
                    return out;
                }
                let Some(offer) = offers.into_iter().find(|o| Some(o.public.id) == cmd.offer) else { return out };
                // Ids must be unique across server restarts (they are idempotency keys in
                // the database), so they come from the OS, not the seeded generator.
                let mut os = rand::thread_rng();
                let id = format!("{:016x}{:016x}", os.gen::<u64>(), os.gen::<u64>());
                let limit_ms = offer.limit_s.map(|s| u64::from(s) * 1000);
                let m = Mission {
                    id: id.clone(),
                    kind: offer.public.kind,
                    title: offer.public.title.clone(),
                    stages: offer.stages,
                    cargo_at: offer.cargo_at,
                    current: 0,
                    reward: offer.reward,
                    bonus: offer.reward / 4 * u32::from(limit_ms.is_some()),
                    started_ms: ctx.t_ms,
                    deadline_ms: limit_ms.map(|l| ctx.t_ms + l),
                    limit_ms,
                    passenger_look: offer.passenger_look,
                    cost_at: offer.cost_at,
                    carried_in: None,
                };
                if m.kind == MissionKind::Passenger {
                    let t = m.stages[0].target;
                    out.push(Event::PassengerWaiting { id, pos: [t.x, t.z], look: m.passenger_look });
                }
                let p = self.players.get_mut(player).expect("player");
                p.active = Some(m);
                out.push(Event::State(Self::state_of(p)));
            }
        }
        out
    }

    /// Current state (e.g. to resend periodically).
    pub fn state(&self, player: &str) -> Option<MissionState> {
        self.players.get(player).map(Self::state_of)
    }

    pub fn is_account(&self, player: &str) -> bool {
        self.players.get(player).is_some_and(|p| p.account)
    }
}

#[cfg(test)]
mod tests;
