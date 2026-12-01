//! Residents with daily plans; only people outdoors are walkers (entities).
//!
//! Each step: residents whose next trip is due leave (up to the outdoor
//! cap), walkers follow their routes with crossing rules and local
//! avoidance, and arrivals go inside. Moves are proposals: the simulation
//! may [`Crowd::reject`] one that would push into a player or vehicle.

use std::collections::HashMap;
use std::sync::Arc;

use game_protocol::{NpcActivity, PoiKind, SignalLight, SignalPlan, TrafficNetwork, WalkKind, DAY_MINUTES};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use crate::net::{dist, WalkNet};
use crate::schedule::{plan_day, Places, Role, Trip};

#[derive(Debug, Clone, Copy)]
pub struct CrowdParams {
    /// Most people outdoors at once.
    pub cap: usize,
    /// People living in the district.
    pub residents: usize,
    /// Share of people who cross mid-block when traffic allows.
    pub jaywalkers: f64,
}

impl Default for CrowdParams {
    fn default() -> Self {
        Self { cap: 120, residents: 600, jaywalkers: 0.2 }
    }
}

/// A vehicle as pedestrians see it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VehicleSeen {
    pub x: f32,
    pub z: f32,
    pub vx: f32,
    pub vz: f32,
    /// Facing (radians about +Y, 0 faces −Z).
    pub yaw: f32,
    pub half_len: f32,
    pub half_width: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moved {
    pub key: u64,
    pub x: f32,
    pub z: f32,
    pub facing: f32,
    pub vx: f32,
    pub vz: f32,
    pub activity: NpcActivity,
}

#[derive(Debug, Default)]
pub struct StepOut {
    /// New walkers: key, appearance, position.
    pub spawned: Vec<(u64, u32, [f32; 2])>,
    pub moved: Vec<Moved>,
    /// Walkers that went inside (or were removed).
    pub gone: Vec<u64>,
}

struct Resident {
    look: u32,
    home: usize,
    trips: Vec<Trip>,
    /// Next trip index and the day it falls on.
    next: usize,
    day: i64,
    /// Place the person is in (while inside).
    at: usize,
    outside: Option<u64>,
    jaywalker: bool,
    speed: f32,
}

#[derive(Debug, Clone)]
struct Walker {
    key: u64,
    resident: usize,
    pos: [f32; 2],
    facing: f32,
    vel: [f32; 2],
    /// Waypoints from the door to the destination door.
    route: Vec<[f32; 2]>,
    /// Edge leading into each waypoint (`None` for door legs).
    edges: Vec<Option<usize>>,
    /// Next waypoint.
    k: usize,
    dest: usize,
    activity: NpcActivity,
    crossing: bool,
    blocked: f32,
    sidestep: f32,
    stalled: f32,
    saved: Option<([f32; 2], usize, bool)>,
}

const RADIUS: f32 = 0.3;
const ARRIVE: f32 = 0.45;

pub struct Crowd {
    pub net: Arc<WalkNet>,
    signals: HashMap<u32, SignalPlan>,
    residents: Vec<Resident>,
    walkers: Vec<Walker>,
    rng: StdRng,
    params: CrowdParams,
    next_key: u64,
}

/// Pedestrian light for a signal crossing edge.
fn light_of(signals: &HashMap<u32, SignalPlan>, net: &WalkNet, edge: usize, t_ms: u64) -> SignalLight {
    let e = &net.edges[edge];
    match (e.junction.and_then(|j| signals.get(&j)), e.phase) {
        (Some(plan), Some(phase)) => plan.light(phase, t_ms),
        _ => SignalLight::Red,
    }
}

fn norm(v: [f32; 2]) -> [f32; 2] {
    let l = v[0].hypot(v[1]);
    if l > 1e-6 {
        [v[0] / l, v[1] / l]
    } else {
        [0.0, 0.0]
    }
}

fn yaw_of(d: [f32; 2]) -> f32 {
    (-d[0]).atan2(-d[1])
}

fn wrap(a: f32) -> f32 {
    let t = std::f32::consts::TAU;
    (a + std::f32::consts::PI).rem_euclid(t) - std::f32::consts::PI
}

impl Crowd {
    /// Build the population. `now` is the game time in minutes since day 0.
    pub fn new(net: Arc<WalkNet>, traffic: Option<&TrafficNetwork>, params: CrowdParams, seed: u64, now: f64) -> Self {
        let mut rng = StdRng::seed_from_u64(seed);
        let mut by_kind: HashMap<PoiKind, Vec<usize>> = HashMap::new();
        for (i, p) in net.pois.iter().enumerate() {
            by_kind.entry(p.kind).or_default().push(i);
        }
        let empty: Vec<usize> = Vec::new();
        let of = |k: PoiKind| -> &[usize] { by_kind.get(&k).map_or(&empty[..], |v| &v[..]) };
        let nearest = |k: PoiKind, from: usize| -> Option<usize> {
            let at = net.pois[from].door;
            of(k).iter().copied().min_by(|a, b| dist(net.pois[*a].door, at).total_cmp(&dist(net.pois[*b].door, at)))
        };
        let places = Places { of: &of, nearest: &nearest };
        let homes = of(PoiKind::Home).to_vec();
        let mut residents = Vec::new();
        if !homes.is_empty() {
            for _ in 0..params.residents {
                let home = homes[rng.gen_range(0..homes.len())];
                let role = match rng.gen_range(0..100) {
                    0..=34 => Role::Commuter,
                    35..=54 => Role::Student,
                    55..=64 => Role::Shopkeeper,
                    65..=79 => Role::Worshipper,
                    _ => Role::Wanderer,
                };
                let trips = plan_day(role, home, &places, &mut rng);
                let look = (rng.gen::<u32>() & 0x00ff_ffff) | (role.code() << 24);
                let elder = role == Role::Worshipper && rng.gen_bool(0.4);
                let speed = if elder { rng.gen_range(0.85..1.1) } else { rng.gen_range(1.15..1.5) };
                residents.push(Resident {
                    look,
                    home,
                    trips,
                    next: 0,
                    day: 0,
                    at: home,
                    outside: None,
                    jaywalker: rng.gen_bool(params.jaywalkers),
                    speed,
                });
            }
        }
        let signals = traffic
            .map(|t| t.junctions.iter().filter_map(|j| j.signal.map(|s| (j.id, s))).collect())
            .unwrap_or_default();
        let mut crowd = Self { net, signals, residents, walkers: Vec::new(), rng, params, next_key: 1 };
        crowd.place(now);
        crowd
    }

    /// Put everyone where their plan says they are at `now`; people who
    /// left recently are already on their way.
    fn place(&mut self, now: f64) {
        let day = (now / f64::from(DAY_MINUTES)).floor() as i64;
        let minute = (now - day as f64 * f64::from(DAY_MINUTES)) as f32;
        for i in 0..self.residents.len() {
            let r = &mut self.residents[i];
            let done = r.trips.iter().take_while(|t| t.depart <= minute).count();
            r.day = day;
            r.next = done;
            if done == r.trips.len() {
                r.next = 0;
                r.day = day + 1;
            }
            let from = if done >= 2 { r.trips[done - 2].to } else { r.home };
            r.at = if done >= 1 { r.trips[done - 1].to } else { r.home };
            // Left within the last quarter hour: still walking.
            let recent = done >= 1 && minute - r.trips[done - 1].depart < 15.0;
            if recent && self.walkers.len() < self.params.cap * 2 / 3 {
                let dest = self.residents[i].at;
                if let Some(mut w) = self.make_walker(i, from, dest) {
                    let n = w.route.len();
                    if n > 2 {
                        let k = self.rng.gen_range(1..n - 1);
                        w.k = k;
                        w.pos = w.route[k - 1];
                    }
                    self.residents[i].outside = Some(w.key);
                    self.walkers.push(w);
                }
            }
        }
    }

    /// Appearance of each walker.
    pub fn looks(&self) -> HashMap<u64, u32> {
        self.walkers.iter().map(|w| (w.key, self.residents[w.resident].look)).collect()
    }

    pub fn walkers(&self) -> usize {
        self.walkers.len()
    }

    pub fn residents(&self) -> usize {
        self.residents.len()
    }

    /// Position of each walker (for tests and diagnostics).
    pub fn positions(&self) -> Vec<(u64, [f32; 2], NpcActivity)> {
        self.walkers.iter().map(|w| (w.key, w.pos, w.activity)).collect()
    }

    fn make_walker(&mut self, resident: usize, from: usize, to: usize) -> Option<Walker> {
        let net = self.net.clone();
        let (a, b) = (&net.pois[from], &net.pois[to]);
        let nodes = net.route(a.node as usize, b.node as usize, self.residents[resident].jaywalker)?;
        let mut route = vec![a.door];
        let mut edges = vec![None];
        let mut prev: Option<usize> = None;
        for &n in &nodes {
            let p = net.nodes[n];
            if dist(*route.last().unwrap(), p) > 0.05 {
                route.push(p);
                edges.push(prev.and_then(|q| net.edge_between(q, n)));
            }
            prev = Some(n);
        }
        if dist(*route.last().unwrap(), b.door) > 0.05 {
            route.push(b.door);
            edges.push(None);
        }
        let key = self.next_key;
        self.next_key += 1;
        let first =
            if route.len() > 1 { norm([route[1][0] - route[0][0], route[1][1] - route[0][1]]) } else { [0.0, -1.0] };
        Some(Walker {
            key,
            resident,
            pos: route[0],
            facing: yaw_of(first),
            vel: [0.0, 0.0],
            k: 1.min(route.len() - 1),
            route,
            edges,
            dest: to,
            activity: NpcActivity::Walking,
            crossing: false,
            blocked: 0.0,
            sidestep: 0.0,
            stalled: 0.0,
            saved: None,
        })
    }

    /// Is it safe to start across `a → b` given the traffic, with `gap` seconds?
    fn traffic_clear(a: [f32; 2], b: [f32; 2], gap: f32, vehicles: &[VehicleSeen]) -> bool {
        let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
        for v in vehicles {
            let speed = v.vx.hypot(v.vz);
            for p in [a, mid, b] {
                let rel = [p[0] - v.x, p[1] - v.z];
                if speed < 0.5 {
                    // A stopped vehicle on the crossing: wait for it to clear.
                    if rel[0].hypot(rel[1]) < v.half_len + 0.8 {
                        return false;
                    }
                    continue;
                }
                let t = (rel[0] * v.vx + rel[1] * v.vz) / (speed * speed);
                if t > -0.3 && t < gap {
                    let miss = (rel[0] - v.vx * t).hypot(rel[1] - v.vz * t);
                    if miss < v.half_width + 1.5 {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Advance everyone by `dt` seconds. `now` is game minutes since day 0,
    /// `t_ms` the server time (for signals).
    pub fn step(&mut self, dt: f32, now: f64, t_ms: u64, players: &[[f32; 2]], vehicles: &[VehicleSeen]) -> StepOut {
        let mut out = StepOut::default();
        self.depart(now, &mut out);

        // Neighbour grid for separation.
        let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        let cell = |p: [f32; 2]| ((p[0] / 1.5).floor() as i32, (p[1] / 1.5).floor() as i32);
        for (i, w) in self.walkers.iter().enumerate() {
            grid.entry(cell(w.pos)).or_default().push(i);
        }
        let positions: Vec<[f32; 2]> = self.walkers.iter().map(|w| w.pos).collect();

        let mut arrived = Vec::new();
        let net = self.net.clone();
        for i in 0..self.walkers.len() {
            let speed_pref = self.residents[self.walkers[i].resident].speed;
            let jay = self.residents[self.walkers[i].resident].jaywalker;
            let w = &mut self.walkers[i];
            w.saved = Some((w.pos, w.k, w.crossing));
            // Reached the current waypoint?
            while w.k < w.route.len() && dist(w.pos, w.route[w.k]) < ARRIVE {
                w.k += 1;
                w.crossing = false;
            }
            if w.k >= w.route.len() {
                arrived.push(i);
                continue;
            }
            let target = w.route[w.k];
            let mut dir = norm([target[0] - w.pos[0], target[1] - w.pos[1]]);
            let mut speed = speed_pref;
            let mut activity = NpcActivity::Walking;

            // Crossing rules at the kerb.
            let leg = w.edges[w.k];
            let kind = leg.map(|e| net.edges[e].kind);
            if let (Some(e), Some(kind)) = (leg, kind) {
                if kind.is_crossing() && !w.crossing {
                    let from = w.route[w.k - 1];
                    let ok = match kind {
                        WalkKind::Signal => {
                            light_of(&self.signals, &net, e, t_ms) == SignalLight::Green
                                && Self::traffic_clear(from, target, 1.0, vehicles)
                        }
                        WalkKind::Marked => Self::traffic_clear(from, target, 2.0, vehicles),
                        _ => Self::traffic_clear(from, target, if jay { 3.5 } else { 4.5 }, vehicles),
                    };
                    if ok {
                        w.crossing = true;
                    } else {
                        speed = 0.0;
                        activity = NpcActivity::Waiting;
                    }
                }
                if w.crossing {
                    speed *= 1.25;
                    activity = NpcActivity::Crossing;
                }
            }

            // Vehicles: step out of the way of anything coming at us.
            let mut evade: Option<[f32; 2]> = None;
            for v in vehicles {
                let vs = v.vx.hypot(v.vz);
                let fwd = if vs > 0.3 { [v.vx / vs, v.vz / vs] } else { [-v.yaw.sin(), -v.yaw.cos()] };
                let rel = [w.pos[0] - v.x, w.pos[1] - v.z];
                let along = rel[0] * fwd[0] + rel[1] * fwd[1];
                let side = rel[0] * fwd[1] - rel[1] * fwd[0];
                let reach = v.half_len + (vs * 2.5).max(1.5);
                if vs > 1.0 && along > -v.half_len && along < reach && side.abs() < v.half_width + 0.9 {
                    // Leave the vehicle's corridor on the side we are already on.
                    let s = if side >= 0.0 { 1.0 } else { -1.0 };
                    evade = Some([fwd[1] * s, -fwd[0] * s]);
                    if vs > 4.0 {
                        activity = NpcActivity::Fleeing;
                    }
                }
            }
            if let Some(e) = evade {
                dir = e;
                speed = if activity == NpcActivity::Fleeing { 3.0 } else { 1.6 };
                w.crossing = w.crossing && kind.is_some_and(|k| k.is_crossing());
            } else if speed > 0.0 {
                // Players in the way: step around them.
                for p in players {
                    let rel = [p[0] - w.pos[0], p[1] - w.pos[1]];
                    let d = rel[0].hypot(rel[1]);
                    if d < 1.5 && rel[0] * dir[0] + rel[1] * dir[1] > 0.4 * d {
                        w.sidestep = 0.8;
                    }
                }
                if w.blocked > 1.0 {
                    w.sidestep = 0.8;
                    w.blocked = 0.0;
                }
                if w.sidestep > 0.0 {
                    w.sidestep -= dt;
                    // Veer right of the obstacle.
                    let r = [dir[0] * 0.5 - dir[1] * 0.866, dir[1] * 0.5 + dir[0] * 0.866];
                    dir = r;
                    speed *= 0.8;
                }
            }

            // Separation from other pedestrians.
            let mut push = [0.0f32, 0.0f32];
            let (cx, cz) = cell(w.pos);
            for dx in -1..=1 {
                for dz in -1..=1 {
                    for &j in grid.get(&(cx + dx, cz + dz)).into_iter().flatten() {
                        if j == i {
                            continue;
                        }
                        let rel = [w.pos[0] - positions[j][0], w.pos[1] - positions[j][1]];
                        let d = rel[0].hypot(rel[1]);
                        if d < 0.8 && d > 1e-4 {
                            let k = (0.8 - d) * 1.5 / d;
                            push[0] += rel[0] * k;
                            push[1] += rel[1] * k;
                        }
                    }
                }
            }
            let vel = [dir[0] * speed + push[0], dir[1] * speed + push[1]];
            w.pos = [w.pos[0] + vel[0] * dt, w.pos[1] + vel[1] * dt];
            w.vel = vel;
            if vel[0].hypot(vel[1]) > 0.15 {
                let want = yaw_of(vel);
                w.facing = wrap(w.facing + wrap(want - w.facing) * (1.0 - (-8.0 * dt).exp()));
            }
            w.stalled =
                if vel[0].hypot(vel[1]) < 0.2 && activity != NpcActivity::Waiting { w.stalled + dt } else { 0.0 };
            w.activity = activity;
            out.moved.push(Moved {
                key: w.key,
                x: w.pos[0],
                z: w.pos[1],
                facing: w.facing,
                vx: vel[0],
                vz: vel[1],
                activity,
            });
        }

        // Arrivals go inside; anyone stuck for a minute gets there anyway.
        let mut leave: Vec<usize> = arrived;
        for (i, w) in self.walkers.iter().enumerate() {
            if w.stalled > 60.0 && !leave.contains(&i) {
                leave.push(i);
            }
        }
        leave.sort_unstable_by(|a, b| b.cmp(a));
        for i in leave {
            let w = self.walkers.swap_remove(i);
            let r = &mut self.residents[w.resident];
            r.at = w.dest;
            r.outside = None;
            out.gone.push(w.key);
            out.moved.retain(|m| m.key != w.key);
        }
        out
    }

    /// Start trips that are due.
    fn depart(&mut self, now: f64, out: &mut StepOut) {
        let mut started = 0;
        for i in 0..self.residents.len() {
            if started >= 4 {
                break;
            }
            let r = &self.residents[i];
            if r.outside.is_some() || r.trips.is_empty() {
                continue;
            }
            let trip = r.trips[r.next];
            let due = r.day as f64 * f64::from(DAY_MINUTES) + f64::from(trip.depart);
            if now < due {
                continue;
            }
            let (from, to) = (r.at, trip.to);
            // Advance the plan whatever happens.
            let r = &mut self.residents[i];
            r.next += 1;
            if r.next == r.trips.len() {
                r.next = 0;
                r.day += 1;
            }
            // Far too late (the street was full): they got there some other way.
            if now > due + 120.0 || self.walkers.len() >= self.params.cap {
                if now > due + 120.0 {
                    self.residents[i].at = to;
                } else {
                    // Try again shortly: undo the advance.
                    let r = &mut self.residents[i];
                    if r.next == 0 {
                        r.next = r.trips.len() - 1;
                        r.day -= 1;
                    } else {
                        r.next -= 1;
                    }
                }
                continue;
            }
            if from == to {
                continue;
            }
            match self.make_walker(i, from, to) {
                Some(w) => {
                    out.spawned.push((w.key, self.residents[i].look, w.pos));
                    self.residents[i].outside = Some(w.key);
                    self.walkers.push(w);
                    started += 1;
                }
                None => self.residents[i].at = to,
            }
        }
    }

    /// Undo this step's move for `key` (it would push into a player or
    /// vehicle) and count the blockage.
    pub fn reject(&mut self, key: u64, dt: f32) -> Option<[f32; 2]> {
        let w = self.walkers.iter_mut().find(|w| w.key == key)?;
        let (pos, k, crossing) = w.saved.take()?;
        w.pos = pos;
        w.k = k;
        w.crossing = crossing;
        w.vel = [0.0, 0.0];
        w.blocked += dt;
        Some(pos)
    }

    /// Walker positions newly spawned this step that the simulation could
    /// not place (blocked door): send them back inside.
    pub fn cancel(&mut self, key: u64) {
        if let Some(i) = self.walkers.iter().position(|w| w.key == key) {
            let w = self.walkers.swap_remove(i);
            let r = &mut self.residents[w.resident];
            r.outside = None;
            // They try again on the next trip.
        }
    }

    /// Body radius used for physics.
    pub fn radius() -> f32 {
        RADIUS
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    fn resident(c: &mut Crowd, home: usize) -> usize {
        c.residents.push(Resident {
            look: 0,
            home,
            trips: Vec::new(),
            next: 0,
            day: 0,
            at: home,
            outside: None,
            jaywalker: false,
            speed: 1.3,
        });
        c.residents.len() - 1
    }

    /// A walker going from place `from` to place `to` right now.
    pub fn add_walker(c: &mut Crowd, from: usize, to: usize) -> u64 {
        let r = resident(c, from);
        let w = c.make_walker(r, from, to).expect("route");
        let key = w.key;
        c.residents[r].outside = Some(key);
        c.walkers.push(w);
        key
    }

    /// A walker standing at the south kerb at `x`, about to take the crossing there.
    pub fn add_walker_nodes(c: &mut Crowd, net: &WalkNet, x: f32) -> u64 {
        let find = |z: f32| net.nodes.iter().position(|p| (p[0] - x).abs() < 0.1 && (p[1] - z).abs() < 0.1).unwrap();
        let (s, n) = (find(-5.2), find(5.2));
        let r = resident(c, 0);
        let key = c.next_key;
        c.next_key += 1;
        c.walkers.push(Walker {
            key,
            resident: r,
            pos: net.nodes[s],
            facing: 0.0,
            vel: [0.0, 0.0],
            route: vec![net.nodes[s], net.nodes[n]],
            edges: vec![None, net.edge_between(s, n)],
            k: 1,
            dest: 1,
            activity: NpcActivity::Walking,
            crossing: false,
            blocked: 0.0,
            sidestep: 0.0,
            stalled: 0.0,
            saved: None,
        });
        key
    }
}
