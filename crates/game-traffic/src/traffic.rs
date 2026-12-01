//! AI drivers: Intelligent Driver Model car following along planned lane
//! routes, junction entry rules (signals, conflicts, give way, exit space)
//! and yielding to players.
//!
//! The step is propose / commit: [`Traffic::step`] moves every car and
//! returns the new poses; the simulation checks each pose against players
//! and player vehicles and calls [`Traffic::reject`] for any that would
//! push into one, which restores that car and stops it.

use std::collections::VecDeque;
use std::sync::Arc;

use game_protocol::{SignalLight, Turn, VehicleModel, VehicleSpec};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use crate::network::Network;

/// Driving parameters shared by all cars.
#[derive(Debug, Clone, Copy)]
pub struct Params {
    /// Comfortable deceleration (m/s²).
    pub comfort_decel: f32,
    /// Hard limit on deceleration (m/s²).
    pub max_decel: f32,
    /// Bumper-to-bumper distance kept when stopped (m).
    pub min_gap: f32,
    /// Time headway (s).
    pub headway: f32,
    /// Gap (s) a car needs before pulling out in front of priority traffic.
    pub gap_accept: f32,
    /// Lateral clearance kept from players and their vehicles (m).
    pub side_clearance: f32,
}

impl Default for Params {
    fn default() -> Self {
        Self { comfort_decel: 2.5, max_decel: 8.0, min_gap: 2.0, headway: 1.2, gap_accept: 3.0, side_clearance: 0.45 }
    }
}

/// Size and performance of an AI vehicle, derived from its [`VehicleSpec`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CarSpec {
    pub model: VehicleModel,
    pub half_len: f32,
    pub half_width: f32,
    pub wheelbase: f32,
    pub max_speed: f32,
    pub accel: f32,
}

impl CarSpec {
    pub fn from_spec(s: &VehicleSpec) -> Self {
        Self {
            model: s.model,
            half_len: s.length / 2.0,
            half_width: s.width / 2.0,
            wheelbase: s.wheelbase,
            max_speed: s.max_speed,
            // AI drivers use about half the vehicle's full-throttle acceleration.
            accel: (s.acceleration * 0.5).clamp(0.8, 2.2),
        }
    }
}

/// Something AI cars must not drive into: a player on foot (one circle) or
/// part of a player-driven vehicle (several circles along its axis).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Obstacle {
    pub x: f32,
    pub z: f32,
    pub radius: f32,
}

/// A car's pose for the physics body and the snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub x: f32,
    pub z: f32,
    /// Facing (radians about +Y, 0 faces −Z).
    pub yaw: f32,
    pub speed: f32,
    /// Front-wheel angle (rad, positive = left).
    pub steer: f32,
    pub brake: bool,
    /// −1 left, 0 off, 1 right.
    pub indicator: i8,
}

#[derive(Debug, Clone)]
struct Saved {
    lane: usize,
    s: f32,
    prev_lane: Option<usize>,
    route: VecDeque<usize>,
    committed: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct Car {
    pub key: u64,
    pub spec: CarSpec,
    /// Lane holding the car's centre and the distance of the centre along it.
    pub lane: usize,
    pub s: f32,
    pub v: f32,
    /// Lane just left (the rear may still be on it).
    pub prev_lane: Option<usize>,
    /// Planned lanes after `lane`.
    pub route: VecDeque<usize>,
    /// Connector the car has decided to enter (no more stopping for it).
    pub committed: Option<usize>,
    /// Personal speed factor (0.85–1.05 of the limit).
    pub desire: f32,
    /// Seconds spent (nearly) stationary.
    pub waiting: f32,
    pub pose: Pose,
    saved: Option<Saved>,
}

impl Car {
    pub fn len(&self) -> f32 {
        self.spec.half_len * 2.0
    }
}

/// Result of a step: moved cars and cars that drove off the map.
#[derive(Debug, Default)]
pub struct StepOut {
    pub moved: Vec<(u64, Pose)>,
    pub left_map: Vec<u64>,
}

pub struct Traffic {
    pub net: Arc<Network>,
    cars: Vec<Car>,
    rng: StdRng,
    params: Params,
    /// Per lane: indices of cars whose centre is on it.
    on_lane: Vec<Vec<usize>>,
    /// Per lane: indices of cars whose rear is still on it.
    tail_on: Vec<Vec<usize>>,
}

const LOOKAHEAD_MIN: f32 = 30.0;
const LOOKAHEAD_MAX: f32 = 90.0;
const ROUTE_AHEAD: usize = 4;
const STOPPED: f32 = 0.3;

impl Traffic {
    pub fn new(net: Arc<Network>, seed: u64) -> Self {
        let n = net.lanes.len();
        Self {
            net,
            cars: Vec::new(),
            rng: StdRng::seed_from_u64(seed),
            params: Params::default(),
            on_lane: vec![Vec::new(); n],
            tail_on: vec![Vec::new(); n],
        }
    }

    pub fn cars(&self) -> &[Car] {
        &self.cars
    }

    pub fn len(&self) -> usize {
        self.cars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cars.is_empty()
    }

    pub fn car(&self, key: u64) -> Option<&Car> {
        self.cars.iter().find(|c| c.key == key)
    }

    pub fn rng(&mut self) -> &mut StdRng {
        &mut self.rng
    }

    /// Remove a car (hijacked, despawned); returns it.
    pub fn remove(&mut self, key: u64) -> Option<Car> {
        let i = self.cars.iter().position(|c| c.key == key)?;
        Some(self.cars.swap_remove(i))
    }

    /// Lanes a new car could be placed on, weighted by length (minor roads
    /// get a third of the density). Connectors are excluded.
    pub fn spawn_weights(&self, bus: bool) -> Vec<(usize, f32)> {
        self.net
            .lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.junction.is_none() && l.length > 12.0 && (!bus || l.major))
            .map(|(i, l)| (i, l.length * if l.major { 1.0 } else { 0.35 }))
            .collect()
    }

    /// True when a car of `spec` centred at `s` on `lane` keeps a safe gap
    /// to every other car on that lane.
    pub fn lane_clear(&self, lane: usize, s: f32, spec: &CarSpec) -> bool {
        self.cars.iter().all(|c| {
            let other_s = if c.lane == lane {
                Some(c.s)
            } else if c.prev_lane == Some(lane) {
                Some(self.net.lanes[lane].length + c.s)
            } else {
                None
            };
            other_s.is_none_or(|o| (o - s).abs() > spec.half_len + c.spec.half_len + 6.0)
        })
    }

    /// Place a car with its centre `s` along `lane`. The caller checks
    /// [`Self::lane_clear`] and physics clearance.
    pub fn spawn(&mut self, key: u64, spec: CarSpec, lane: usize, s: f32) -> Pose {
        let mut speed = (self.net.lanes[lane].speed * 0.6).min(spec.max_speed);
        // Too close to the end of the lane to brake comfortably: start at rest.
        let to_end = self.net.lanes[lane].length - s - spec.half_len;
        if to_end < speed * speed / (2.0 * self.params.comfort_decel) + 5.0 {
            speed = 0.0;
        }
        let desire = self.rng.gen_range(0.85..1.05);
        let mut car = Car {
            key,
            spec,
            lane,
            s: s.clamp(0.0, self.net.lanes[lane].length),
            v: speed,
            prev_lane: None,
            route: VecDeque::new(),
            committed: None,
            desire,
            waiting: 0.0,
            pose: Pose { x: 0.0, z: 0.0, yaw: 0.0, speed, steer: 0.0, brake: false, indicator: 0 },
            saved: None,
        };
        self.extend_route(&mut car);
        car.pose = self.pose_of(&car, 0.0, false);
        let pose = car.pose;
        self.cars.push(car);
        pose
    }

    fn pick_next(&mut self, from: usize, spec: &CarSpec) -> Option<usize> {
        let net = &self.net;
        let opts: Vec<(usize, f32)> = net.lanes[from]
            .next
            .iter()
            .map(|&n| {
                let l = &net.lanes[n];
                let mut w = match l.turn {
                    None | Some(Turn::Straight) => 4.0,
                    Some(Turn::Left) => 1.5,
                    Some(Turn::Right) => 1.0,
                    Some(Turn::UTurn) => 0.1,
                };
                // Buses keep to the main roads.
                let leads_major = l.major || l.next.iter().any(|&m| net.lanes[m].major);
                if spec.model == VehicleModel::Bus && !leads_major {
                    w *= 0.02;
                }
                (n, w)
            })
            .collect();
        let total: f32 = opts.iter().map(|o| o.1).sum();
        if total <= 0.0 {
            return None;
        }
        let mut pick = self.rng.gen_range(0.0..total);
        for (n, w) in &opts {
            if pick < *w {
                return Some(*n);
            }
            pick -= w;
        }
        opts.last().map(|o| o.0)
    }

    fn extend_route(&mut self, car: &mut Car) {
        while car.route.len() < ROUTE_AHEAD {
            let last = car.route.back().copied().unwrap_or(car.lane);
            if self.net.lanes[last].sink {
                break;
            }
            match self.pick_next(last, &car.spec) {
                Some(n) => car.route.push_back(n),
                None => break,
            }
        }
    }

    /// Point and direction at path offset `d` from the car's centre (negative
    /// = behind, using the previous lane), extrapolating past the route end.
    fn path_at(&self, car: &Car, d: f32) -> ([f32; 2], [f32; 2]) {
        let net = &self.net;
        let mut s = car.s + d;
        if s < 0.0 {
            if let Some(p) = car.prev_lane {
                return net.at(p, net.lanes[p].length + s);
            }
            return net.at(car.lane, 0.0);
        }
        let mut lane = car.lane;
        let mut i = 0;
        while s > net.lanes[lane].length {
            let Some(&n) = car.route.get(i) else { break };
            s -= net.lanes[lane].length;
            lane = n;
            i += 1;
        }
        net.at(lane, s)
    }

    fn pose_of(&self, car: &Car, accel: f32, stopping: bool) -> Pose {
        let (p, _) = self.path_at(car, 0.0);
        let half = car.spec.wheelbase / 2.0;
        let (back, _) = self.path_at(car, -half);
        let (front, _) = self.path_at(car, half);
        let (dx, dz) = (front[0] - back[0], front[1] - back[1]);
        let yaw = if dx.hypot(dz) > 1e-4 { (-dx).atan2(-dz) } else { car.pose.yaw };
        // Curvature from the heading change over ±2 m.
        let (_, d0) = self.path_at(car, -2.0);
        let (_, d1) = self.path_at(car, 2.0);
        let h0 = (-d0[0]).atan2(-d0[1]);
        let h1 = (-d1[0]).atan2(-d1[1]);
        let turn = wrap(h1 - h0) / 4.0;
        let steer = (car.spec.wheelbase * turn).atan().clamp(-0.6, 0.6);
        let mut indicator = 0;
        let mut off = self.net.lanes[car.lane].length - car.s;
        let check = |l: usize| match self.net.lanes[l].turn {
            Some(Turn::Left | Turn::UTurn) => -1,
            Some(Turn::Right) => 1,
            _ => 0,
        };
        if self.net.is_connector(car.lane) {
            indicator = check(car.lane);
        } else {
            for &l in &car.route {
                if off > 35.0 {
                    break;
                }
                if self.net.is_connector(l) {
                    indicator = check(l);
                    break;
                }
                off += self.net.lanes[l].length;
            }
        }
        Pose { x: p[0], z: p[1], yaw, speed: car.v, steer, brake: accel < -1.0 || (stopping && car.v < 2.0), indicator }
    }

    fn index(&mut self) {
        for v in self.on_lane.iter_mut().chain(self.tail_on.iter_mut()) {
            v.clear();
        }
        for (i, c) in self.cars.iter().enumerate() {
            self.on_lane[c.lane].push(i);
            if let Some(p) = c.prev_lane {
                if c.s < c.spec.half_len {
                    self.tail_on[p].push(i);
                }
            }
        }
    }

    /// Is anyone on `lane` (centre or rear), or committed to entering it?
    fn occupied(&self, lane: usize, except: usize, claimed: &[usize]) -> bool {
        claimed.contains(&lane)
            || self.cars.iter().enumerate().any(|(j, c)| j != except && c.committed == Some(lane))
            || self.on_lane[lane].iter().any(|&j| j != except)
            || self.tail_on[lane].iter().any(|&j| j != except)
    }

    /// Does the signal let a car `d` metres from the line at speed `v` go?
    /// On amber: only if it clears the line before red or cannot stop
    /// comfortably.
    fn signal_allows(&self, c: usize, d: f32, v: f32, t_ms: u64) -> bool {
        match self.net.light_left(c, t_ms) {
            (SignalLight::Green, _) => true,
            (SignalLight::Amber, left) => {
                d / v.max(0.1) < left as f32 / 1000.0 - 0.2 || d < v * v / (2.0 * self.params.comfort_decel)
            }
            (SignalLight::Red, _) => false,
        }
    }

    /// May car `i` enter connector `c`, whose stop line is `d` ahead of its front?
    fn may_enter(&self, i: usize, c: usize, d: f32, t_ms: u64, claimed: &[usize]) -> bool {
        let net = &self.net;
        let car = &self.cars[i];
        if !self.signal_allows(c, d, car.v, t_ms) {
            return false;
        }
        let lane = &net.lanes[c];
        // (Followers on the same connector are kept apart by car following.)
        if lane.conflicts.iter().any(|&k| self.occupied(k, i, claimed)) {
            return false;
        }
        // Drivers kept waiting accept shorter gaps.
        let gap_accept = if car.waiting > 20.0 { self.params.gap_accept * 0.65 } else { self.params.gap_accept };
        for &y in &lane.yields_to {
            if net.light(y, t_ms) == SignalLight::Red {
                continue;
            }
            for &p in &net.lanes[y].prev {
                for &j in &self.on_lane[p] {
                    let other = &self.cars[j];
                    if j == i || other.route.front() != Some(&y) {
                        continue;
                    }
                    let to_line = net.lanes[p].length - other.s - other.spec.half_len;
                    let waiting = other.v < STOPPED && to_line < 4.0;
                    if !waiting && to_line < 45.0 && to_line / other.v.max(0.5) < gap_accept {
                        return false;
                    }
                }
            }
        }
        // Do not block the junction: past the connector there must be room
        // for the whole car along its route (which may span several short
        // lanes, e.g. roundabout ring segments).
        let need = car.len() + self.params.min_gap;
        let after: Vec<usize> = car.route.iter().copied().skip_while(|&l| l != c).skip(1).collect();
        let mut acc = 0.0;
        for (k, &l) in after.iter().enumerate() {
            let mut rear_min = f32::INFINITY;
            for &j in self.on_lane[l].iter().chain(&self.tail_on[l]) {
                if j != i {
                    let other = &self.cars[j];
                    let rear = if other.lane == l { other.s - other.spec.half_len } else { 0.0 };
                    rear_min = rear_min.min(rear.max(0.0));
                }
            }
            // Cars entering the first lane from other connectors take room too.
            if k == 0 {
                for &p in &net.lanes[l].prev {
                    for &j in &self.on_lane[p] {
                        if j != i && p != c && self.cars[j].route.front() == Some(&l) {
                            acc -= self.cars[j].len() + self.params.min_gap;
                        }
                    }
                }
            }
            if rear_min.is_finite() {
                return acc + rear_min >= need;
            }
            acc += net.lanes[l].length;
            if acc >= need {
                return true;
            }
        }
        true
    }

    /// Why car `key` is where it is (debugging aid).
    pub fn explain(&mut self, key: u64, t_ms: u64) -> String {
        self.index();
        let i = self.cars.iter().position(|c| c.key == key).unwrap();
        let c = &self.cars[i];
        let Some(&conn) = c.route.front() else { return "no route".into() };
        let lane = &self.net.lanes[conn];
        let mut why = format!(
            "car {} lane {} s={:.1}/{:.1} v={:.2} committed={:?} next={} light={:?} turn={:?}\n",
            c.key,
            c.lane,
            c.s,
            self.net.lanes[c.lane].length,
            c.v,
            c.committed,
            conn,
            self.net.light(conn, t_ms),
            lane.turn
        );
        for &k in &lane.conflicts {
            let holders: Vec<String> = self
                .cars
                .iter()
                .filter(|o| {
                    o.key != c.key
                        && (o.lane == k || o.committed == Some(k) || (o.prev_lane == Some(k) && o.s < o.spec.half_len))
                })
                .map(|o| {
                    format!(
                        "{}(lane {} v={:.1} committed={:?} waiting={:.0})",
                        o.key, o.lane, o.v, o.committed, o.waiting
                    )
                })
                .collect();
            if !holders.is_empty() {
                why += &format!("  conflict {k} held by {holders:?}\n");
            }
        }
        for &y in &lane.yields_to {
            for &p in &self.net.lanes[y].prev {
                for &j in &self.on_lane[p] {
                    let o = &self.cars[j];
                    if o.route.front() == Some(&y) {
                        why += &format!(
                            "  yields to {y}: car {} on {p} s={:.1}/{:.1} v={:.1} waiting={:.0}\n",
                            o.key, o.s, self.net.lanes[p].length, o.v, o.waiting
                        );
                    }
                }
            }
        }
        why
    }

    /// Advance every car by `dt` at server time `t_ms`.
    pub fn step(&mut self, dt: f32, t_ms: u64, obstacles: &[Obstacle]) -> StepOut {
        self.index();
        let mut out = StepOut::default();
        let mut claimed: Vec<usize> = Vec::new();
        for i in 0..self.cars.len() {
            let (accel, stopping, gap_limit) = self.plan(i, t_ms, obstacles, &mut claimed);
            let net = self.net.clone();
            let car = &mut self.cars[i];
            car.saved = Some(Saved {
                lane: car.lane,
                s: car.s,
                prev_lane: car.prev_lane,
                route: car.route.clone(),
                committed: car.committed,
            });
            let v_new = (car.v + accel * dt).max(0.0);
            let ds = ((car.v + v_new) / 2.0 * dt).min(gap_limit.max(0.0));
            car.v = if ds <= 0.0 && gap_limit <= 0.0 { 0.0 } else { v_new };
            car.s += ds;
            car.waiting = if car.v < STOPPED { car.waiting + dt } else { 0.0 };
            let mut left = false;
            while car.s > net.lanes[car.lane].length {
                match car.route.pop_front() {
                    Some(n) => {
                        car.s -= net.lanes[car.lane].length;
                        car.prev_lane = Some(car.lane);
                        if car.committed == Some(car.lane) {
                            car.committed = None;
                        }
                        car.lane = n;
                    }
                    None if net.lanes[car.lane].sink => {
                        left = true;
                        break;
                    }
                    None => {
                        car.s = net.lanes[car.lane].length;
                        car.v = 0.0;
                        break;
                    }
                }
            }
            if left {
                out.left_map.push(car.key);
                continue;
            }
            let mut c = self.cars[i].clone();
            self.extend_route(&mut c);
            c.pose = self.pose_of(&c, accel, stopping);
            out.moved.push((c.key, c.pose));
            self.cars[i] = c;
        }
        let gone = out.left_map.clone();
        self.cars.retain(|c| !gone.contains(&c.key));
        out
    }

    /// Undo this step's move for `key` (its new pose was blocked) and stop it.
    pub fn reject(&mut self, key: u64) -> Option<Pose> {
        let car = self.cars.iter_mut().find(|c| c.key == key)?;
        let saved = car.saved.take()?;
        car.lane = saved.lane;
        car.s = saved.s;
        car.v = 0.0;
        car.prev_lane = saved.prev_lane;
        car.route = saved.route;
        car.committed = saved.committed;
        let snapshot = car.clone();
        let pose = self.pose_of(&snapshot, -10.0, true);
        let car = self.cars.iter_mut().find(|c| c.key == key)?;
        car.pose = pose;
        Some(pose)
    }

    /// IDM acceleration for car `i`, whether it is stopping for something,
    /// and the farthest it may move this step (m).
    fn plan(&mut self, i: usize, t_ms: u64, obstacles: &[Obstacle], claimed: &mut Vec<usize>) -> (f32, bool, f32) {
        let net = self.net.clone();
        let p = self.params;
        let car = self.cars[i].clone();
        let look = (car.v * 4.0 + 20.0).clamp(LOOKAHEAD_MIN, LOOKAHEAD_MAX);
        let half = car.spec.half_len;
        let mut commit: Option<usize> = None;

        // Free-road target speed, looking ahead for slower lanes (curves).
        let mut v0 = (net.lanes[car.lane].speed * car.desire).min(car.spec.max_speed);
        // Nearest thing to stop behind: (bumper gap, its speed).
        let mut leader: Option<(f32, f32)> = None;
        let mut consider = |gap: f32, speed: f32| {
            if leader.is_none_or(|(g, _)| gap < g) {
                leader = Some((gap, speed));
            }
        };
        let mut stopping = false;

        let mut path: Vec<(usize, f32)> = vec![(car.lane, -car.s)];
        let mut off = net.lanes[car.lane].length - car.s;
        for &l in &car.route {
            if off > look {
                break;
            }
            path.push((l, off));
            off += net.lanes[l].length;
        }
        let mut junction_checked = false;
        for &(l, start) in &path {
            if start > 0.0 {
                let lim = (net.lanes[l].speed * car.desire).min(car.spec.max_speed);
                let allowed = (lim * lim + 2.0 * p.comfort_decel * (start - half).max(0.0)).sqrt();
                v0 = v0.min(allowed);
            }
            // Cars ahead on this lane (their rear).
            for &j in &self.on_lane[l] {
                if j == i {
                    continue;
                }
                let o = &self.cars[j];
                let rear = start + o.s - o.spec.half_len;
                if rear > 0.0 {
                    consider(rear - half, o.v);
                }
            }
            for &j in &self.tail_on[l] {
                if j == i {
                    continue;
                }
                let o = &self.cars[j];
                let rear = start + net.lanes[l].length - (o.spec.half_len - o.s);
                if rear > 0.0 {
                    consider(rear - half, o.v);
                }
            }
            // The first junction ahead decides whether we stop at its line.
            if !junction_checked && start > 0.0 && net.is_connector(l) {
                junction_checked = true;
                let d = start - half;
                let forced = d < car.v * car.v / (2.0 * p.max_decel) + 0.5;
                if car.committed == Some(l) && !forced && !self.signal_allows(l, d, car.v, t_ms) {
                    // The light changed before we reached it: stop after all.
                    self.cars[i].committed = None;
                    consider(d - 0.3, 0.0);
                    stopping = true;
                } else if car.committed != Some(l) {
                    if forced || self.may_enter(i, l, d, t_ms, claimed) {
                        if d < car.v * car.v / (2.0 * p.comfort_decel) + 3.0 {
                            claimed.push(l);
                            commit = Some(l);
                        }
                    } else {
                        consider(d - 0.3, 0.0);
                        stopping = true;
                    }
                }
            }
        }
        if commit.is_some() {
            self.cars[i].committed = commit;
        }

        // Players and player vehicles near the path.
        let near: Vec<&Obstacle> =
            obstacles.iter().filter(|o| (o.x - car.pose.x).hypot(o.z - car.pose.z) < look + o.radius + 5.0).collect();
        if !near.is_empty() {
            let mut d = 0.0;
            'outer: while d <= look {
                let (pt, _) = self.path_at(&car, d);
                for o in &near {
                    let lateral = (o.x - pt[0]).hypot(o.z - pt[1]);
                    if lateral < car.spec.half_width + o.radius + p.side_clearance {
                        consider(d - half - o.radius, 0.0);
                        stopping = true;
                        break 'outer;
                    }
                }
                d += 1.0;
            }
        }

        // IDM.
        let v = car.v;
        let a = car.spec.accel;
        let free = if v0 > 0.01 { 1.0 - (v / v0).powi(4) } else { -1.0 };
        let mut acc = a * free;
        let mut gap_limit = f32::INFINITY;
        if let Some((gap, vl)) = leader {
            let s_star = p.min_gap + (v * p.headway + v * (v - vl) / (2.0 * (a * p.comfort_decel).sqrt())).max(0.0);
            let g = gap.max(0.05);
            acc -= a * (s_star / g).powi(2);
            gap_limit = (gap - 0.1).max(0.0);
            if gap < p.min_gap * 0.5 && vl < STOPPED {
                stopping = true;
            }
        }
        (acc.clamp(-p.max_decel, a), stopping, gap_limit)
    }
}

pub(crate) fn wrap(a: f32) -> f32 {
    let t = std::f32::consts::TAU;
    let r = (a + std::f32::consts::PI).rem_euclid(t) - std::f32::consts::PI;
    if r.is_finite() {
        r
    } else {
        0.0
    }
}
