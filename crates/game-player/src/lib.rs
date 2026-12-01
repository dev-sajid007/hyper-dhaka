//! Player movement model. The same rules are mirrored by the client's
//! prediction code in `apps/game-client/src/player/movement.ts`; keep the two
//! in sync (the shared constants travel through `GET /api/v1/config`, and
//! `tests/parity.rs` writes a trajectory fixture the client suite replays).

use game_physics::PhysicsWorld;
use game_protocol::{Input, MovementConfig, Quat, Vec3};

/// Below this input magnitude the player is treated as idle.
const INPUT_DEADZONE: f32 = 1e-3;

/// Default movement tuning.
pub fn default_movement() -> MovementConfig {
    MovementConfig {
        walk_speed: 4.0,
        sprint_speed: 7.0,
        ground_acceleration: 30.0,
        ground_deceleration: 40.0,
        air_acceleration: 6.0,
        turn_speed: 10.0,
        step_height: 0.3,
        jump_speed: 6.0,
        gravity: 20.0,
        max_fall_speed: 30.0,
        capsule_radius: 0.35,
        capsule_half_height: 0.55,
        controller_offset: 0.02,
    }
}

/// Authoritative kinematic state of one player.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerKinematics {
    pub position: Vec3,
    /// Horizontal components are the effective (post-collision) velocity;
    /// `y` is the integrated vertical velocity.
    pub velocity: Vec3,
    /// Character facing in radians about +Y (0 faces −Z).
    pub facing: f32,
    pub grounded: bool,
}

impl PlayerKinematics {
    pub fn spawn_at(position: Vec3) -> Self {
        Self { position, velocity: Vec3::ZERO, facing: 0.0, grounded: false }
    }

    pub fn rotation(&self) -> Quat {
        Quat::from_yaw(self.facing)
    }
}

/// Why a step was rejected by [`check_step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Violation {
    NonFinite,
    InsideSolid,
    TooFast,
}

impl Violation {
    pub fn as_str(self) -> &'static str {
        match self {
            Violation::NonFinite => "non-finite state",
            Violation::InsideSolid => "inside static geometry",
            Violation::TooFast => "displacement exceeds movement rules",
        }
    }
}

/// Runtime collision invariants for one fixed step from `before` to `after`.
pub fn check_step(
    physics: &PhysicsWorld,
    cfg: &MovementConfig,
    before: &PlayerKinematics,
    after: &PlayerKinematics,
    dt: f32,
) -> Result<(), Violation> {
    let p = after.position;
    let v = after.velocity;
    if !(p.is_finite() && v.is_finite() && after.facing.is_finite()) {
        return Err(Violation::NonFinite);
    }
    if physics.inside_solid(p) {
        return Err(Violation::InsideSolid);
    }
    let horizontal = (p.x - before.position.x).hypot(p.z - before.position.z);
    let vertical = (p.y - before.position.y).abs();
    let max_h = cfg.sprint_speed.max(cfg.walk_speed) * dt * 1.25 + 0.05;
    let max_v = cfg.jump_speed.max(cfg.max_fall_speed) * dt + cfg.step_height + 0.05;
    if horizontal > max_h || vertical > max_v {
        return Err(Violation::TooFast);
    }
    Ok(())
}

/// Wrap an angle to (-π, π].
pub fn wrap_angle(a: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    let mut r = a.rem_euclid(TAU);
    if r > PI {
        r -= TAU;
    }
    r
}

/// Rotate `from` towards `to` by at most `max_step` radians along the short arc.
pub fn turn_towards(from: f32, to: f32, max_step: f32) -> f32 {
    let delta = wrap_angle(to - from);
    if delta.abs() <= max_step {
        wrap_angle(to)
    } else {
        wrap_angle(from + max_step * delta.signum())
    }
}

/// Facing that looks along the horizontal direction (x, z).
pub fn facing_of(x: f32, z: f32) -> f32 {
    (-x).atan2(-z)
}

/// Target horizontal velocity for an input, relative to the camera yaw.
/// Yaw 0 looks along −Z; +X is right.
pub fn horizontal_velocity(cfg: &MovementConfig, input: &Input) -> (f32, f32) {
    let (mut mx, mut mz) = (input.move_x, input.move_z);
    let len = mx.hypot(mz);
    if len > 1.0 {
        mx /= len;
        mz /= len;
    }
    let speed = if input.sprint { cfg.sprint_speed } else { cfg.walk_speed };
    let (s, c) = input.yaw.sin_cos();
    // forward = (-sin, 0, -cos), right = (cos, 0, -sin)
    let vx = (c * mx - s * mz) * speed;
    let vz = (-s * mx - c * mz) * speed;
    (vx, vz)
}

/// Move `(vx, vz)` towards `(tx, tz)` by at most `max_delta`.
fn approach(vx: f32, vz: f32, tx: f32, tz: f32, max_delta: f32) -> (f32, f32) {
    let (dx, dz) = (tx - vx, tz - vz);
    let len = dx.hypot(dz);
    if len <= max_delta || len <= f32::EPSILON {
        (tx, tz)
    } else {
        let k = max_delta / len;
        (vx + dx * k, vz + dz * k)
    }
}

/// Advance one player by one fixed step. `input` must already be validated.
pub fn step_player(physics: &PhysicsWorld, cfg: &MovementConfig, state: &mut PlayerKinematics, input: &Input, dt: f32) {
    step_player_body(physics, None, cfg, state, input, dt);
}

/// [`step_player`] for the player whose physics body is `body`, so it
/// collides with other players but not with itself.
pub fn step_player_body(
    physics: &PhysicsWorld,
    body: Option<u32>,
    cfg: &MovementConfig,
    state: &mut PlayerKinematics,
    input: &Input,
    dt: f32,
) {
    let (tx, tz) = horizontal_velocity(cfg, input);
    let has_input = input.move_x.hypot(input.move_z) > INPUT_DEADZONE;
    let accel = match (state.grounded, has_input) {
        (true, true) => cfg.ground_acceleration,
        (true, false) => cfg.ground_deceleration,
        (false, _) => cfg.air_acceleration,
    };
    let (vx, vz) = approach(state.velocity.x, state.velocity.z, tx, tz, accel * dt);

    let mut vy = state.velocity.y;
    if state.grounded && input.jump {
        vy = cfg.jump_speed;
    }
    vy = (vy - cfg.gravity * dt).max(-cfg.max_fall_speed);

    let desired = Vec3::new(vx * dt, vy * dt, vz * dt);
    let result = physics.move_body(body, state.position, desired, dt, state.grounded && vy <= 0.0);

    let rising = vy > 0.0 && !result.grounded;
    state.grounded = result.grounded && !rising;
    if state.grounded && vy < 0.0 {
        vy = 0.0;
    }
    // Hitting a ceiling: stop upward motion when the sweep was cut short.
    if vy > 0.0 && result.position.y - state.position.y < desired.y * 0.5 {
        vy = 0.0;
    }
    let moved_x = result.position.x - state.position.x;
    let moved_z = result.position.z - state.position.z;
    state.position = result.position;
    state.velocity = Vec3::new(moved_x / dt, vy, moved_z / dt);
    if has_input {
        state.facing = turn_towards(state.facing, facing_of(tx, tz), cfg.turn_speed * dt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 30.0;

    fn setup() -> (PhysicsWorld, MovementConfig) {
        let cfg = default_movement();
        (PhysicsWorld::new(&game_world::test_map(), &cfg), cfg)
    }

    fn forward(seq: u32) -> Input {
        Input { seq, move_x: 0.0, move_z: 1.0, yaw: 0.0, jump: false, sprint: false, interact: false, talk: false }
    }

    fn idle() -> Input {
        Input { move_z: 0.0, ..forward(1) }
    }

    fn settle(p: &PhysicsWorld, cfg: &MovementConfig, s: &mut PlayerKinematics) {
        for _ in 0..30 {
            step_player(p, cfg, s, &idle(), DT);
        }
    }

    fn speed(s: &PlayerKinematics) -> f32 {
        s.velocity.x.hypot(s.velocity.z)
    }

    #[test]
    fn yaw_zero_forward_is_negative_z() {
        let cfg = default_movement();
        let (vx, vz) = horizontal_velocity(&cfg, &forward(1));
        assert!(vx.abs() < 1e-6 && (vz + cfg.walk_speed).abs() < 1e-5);
        let right = Input { move_x: 1.0, move_z: 0.0, ..forward(1) };
        let (vx, vz) = horizontal_velocity(&cfg, &right);
        assert!((vx - cfg.walk_speed).abs() < 1e-5 && vz.abs() < 1e-6);
    }

    #[test]
    fn diagonal_input_is_normalised() {
        let cfg = default_movement();
        let diag = Input { move_x: 1.0, move_z: 1.0, sprint: true, ..forward(1) };
        let (vx, vz) = horizontal_velocity(&cfg, &diag);
        assert!((vx.hypot(vz) - cfg.sprint_speed).abs() < 1e-4);
    }

    #[test]
    fn falls_to_ground_and_stays() {
        let (p, cfg) = setup();
        let mut s = PlayerKinematics::spawn_at(Vec3::new(0.0, 3.0, 12.0));
        for _ in 0..90 {
            step_player(&p, &cfg, &mut s, &idle(), DT);
        }
        assert!(s.grounded);
        assert!(s.position.y.abs() < 0.05, "y = {}", s.position.y);
        assert_eq!(s.velocity.y, 0.0);
    }

    #[test]
    fn accelerates_to_walk_speed_then_decelerates() {
        let (p, cfg) = setup();
        let mut s = PlayerKinematics::spawn_at(Vec3::new(0.0, 0.0, 30.0));
        settle(&p, &cfg, &mut s);
        step_player(&p, &cfg, &mut s, &forward(1), DT);
        let first = speed(&s);
        assert!(first > 0.5 && first < cfg.walk_speed, "first-step speed {first}");
        for i in 0..10 {
            step_player(&p, &cfg, &mut s, &forward(i + 2), DT);
        }
        assert!((speed(&s) - cfg.walk_speed).abs() < 0.05, "speed {}", speed(&s));
        step_player(&p, &cfg, &mut s, &idle(), DT);
        assert!(speed(&s) < cfg.walk_speed && speed(&s) > 0.0, "decelerating {}", speed(&s));
        for _ in 0..10 {
            step_player(&p, &cfg, &mut s, &idle(), DT);
        }
        assert!(speed(&s) < 1e-3, "stopped {}", speed(&s));
    }

    #[test]
    fn walk_distance_matches_config() {
        let (p, cfg) = setup();
        let mut s = PlayerKinematics::spawn_at(Vec3::new(0.0, 0.0, 30.0));
        settle(&p, &cfg, &mut s);
        for i in 0..10 {
            step_player(&p, &cfg, &mut s, &forward(i + 1), DT);
        }
        let z0 = s.position.z;
        for i in 0..30 {
            step_player(&p, &cfg, &mut s, &forward(i + 11), DT);
        }
        assert!(((z0 - s.position.z) - cfg.walk_speed).abs() < 0.05, "moved {}", z0 - s.position.z);
    }

    #[test]
    fn facing_turns_towards_movement_at_capped_rate() {
        let (p, cfg) = setup();
        let mut s = PlayerKinematics::spawn_at(Vec3::new(0.0, 0.0, 30.0));
        settle(&p, &cfg, &mut s);
        assert_eq!(s.facing, 0.0);
        // Camera yaw 0, press D: move +X, i.e. facing −π/2.
        let right = Input { move_x: 1.0, move_z: 0.0, ..forward(1) };
        step_player(&p, &cfg, &mut s, &right, DT);
        assert!((s.facing + cfg.turn_speed * DT).abs() < 1e-4, "facing {}", s.facing);
        for _ in 0..10 {
            step_player(&p, &cfg, &mut s, &right, DT);
        }
        assert!((s.facing + std::f32::consts::FRAC_PI_2).abs() < 1e-4, "facing {}", s.facing);
        // Releasing input keeps the facing.
        step_player(&p, &cfg, &mut s, &idle(), DT);
        assert!((s.facing + std::f32::consts::FRAC_PI_2).abs() < 1e-4);
        // Camera yaw changes alone do not turn the character.
        step_player(&p, &cfg, &mut s, &Input { yaw: 2.0, ..idle() }, DT);
        assert!((s.facing + std::f32::consts::FRAC_PI_2).abs() < 1e-4);
    }

    #[test]
    fn movement_is_relative_to_camera_yaw() {
        let (p, cfg) = setup();
        let mut s = PlayerKinematics::spawn_at(Vec3::new(0.0, 0.0, 30.0));
        settle(&p, &cfg, &mut s);
        let x0 = s.position.x;
        // Camera turned +90° (looking along −X); W walks towards −X.
        let w = Input { yaw: std::f32::consts::FRAC_PI_2, ..forward(1) };
        for _ in 0..30 {
            step_player(&p, &cfg, &mut s, &w, DT);
        }
        assert!(x0 - s.position.x > 3.0, "dx {}", x0 - s.position.x);
        assert!((s.facing - std::f32::consts::FRAC_PI_2).abs() < 1e-3);
    }

    #[test]
    fn air_control_is_limited() {
        let (p, cfg) = setup();
        let mut s = PlayerKinematics::spawn_at(Vec3::new(0.0, 0.0, 30.0));
        settle(&p, &cfg, &mut s);
        step_player(&p, &cfg, &mut s, &Input { jump: true, ..idle() }, DT);
        assert!(!s.grounded);
        for i in 0..5 {
            step_player(&p, &cfg, &mut s, &forward(i + 2), DT);
        }
        let expected = cfg.air_acceleration * DT * 5.0;
        assert!((speed(&s) - expected).abs() < 0.05, "air speed {} vs {expected}", speed(&s));
    }

    #[test]
    fn cannot_walk_through_wall() {
        let (p, cfg) = setup();
        // Start south of the wall at z = -10 and sprint north for 5 s.
        let mut s = PlayerKinematics::spawn_at(Vec3::new(0.0, 0.0, -5.0));
        for i in 0..150 {
            step_player(&p, &cfg, &mut s, &Input { sprint: true, ..forward(i + 1) }, DT);
            assert!(s.position.z > -9.5, "tick {i}: passed wall at {:?}", s.position);
            assert!(s.position.y > -0.05, "tick {i}: sank into ground {:?}", s.position);
        }
        assert!(!p.overlaps_static(s.position));
    }

    #[test]
    fn stays_inside_perimeter() {
        let (p, cfg) = setup();
        let mut s = PlayerKinematics::spawn_at(Vec3::new(40.0, 0.0, 40.0));
        let diag = Input { move_x: 1.0, move_z: -1.0, sprint: true, ..forward(1) };
        for _ in 0..300 {
            step_player(&p, &cfg, &mut s, &diag, DT);
        }
        assert!(s.position.x < 49.0 && s.position.z < 49.0, "escaped: {:?}", s.position);
    }

    #[test]
    fn jump_only_when_grounded() {
        let (p, cfg) = setup();
        let mut s = PlayerKinematics::spawn_at(Vec3::new(0.0, 0.0, 30.0));
        step_player(&p, &cfg, &mut s, &idle(), DT);
        assert!(s.grounded);
        let jump = Input { jump: true, ..idle() };
        step_player(&p, &cfg, &mut s, &jump, DT);
        assert!(!s.grounded && s.velocity.y > 0.0);
        let vy = s.velocity.y;
        step_player(&p, &cfg, &mut s, &jump, DT);
        assert!(s.velocity.y < vy, "air jump re-applied jump speed");
        let mut peak = 0.0f32;
        for _ in 0..60 {
            step_player(&p, &cfg, &mut s, &idle(), DT);
            peak = peak.max(s.position.y);
        }
        assert!(s.grounded && peak > 0.5 && peak < 1.2, "peak {peak}");
    }

    /// Walk east from x = `start_x` along z = `z` for 2 s; return the final state.
    fn walk_east(p: &PhysicsWorld, cfg: &MovementConfig, start_x: f32, z: f32) -> PlayerKinematics {
        let mut s = PlayerKinematics::spawn_at(Vec3::new(start_x, 0.0, z));
        settle(p, cfg, &mut s);
        let east = Input { move_x: 1.0, move_z: 0.0, ..forward(1) };
        for _ in 0..60 {
            step_player(p, cfg, &mut s, &east, DT);
        }
        s
    }

    #[test]
    fn steps_up_curb_and_stairs() {
        let (p, cfg) = setup();
        let map = game_world::test_map();
        let curb = map.obstacles.iter().find(|o| o.half_extents.y * 2.0 <= cfg.step_height).expect("map has a curb");
        let top = curb.center.y + curb.half_extents.y;
        let s = walk_east(&p, &cfg, curb.center.x - curb.half_extents.x - 3.0, curb.center.z);
        assert!(s.position.x > curb.center.x - curb.half_extents.x + 0.5, "blocked by curb at {:?}", s.position);
        assert!((s.position.y - top).abs() < 0.05, "not standing on curb: {:?}", s.position);
        assert!(s.grounded);
    }

    #[test]
    fn climbs_staircase_to_platform() {
        let (p, cfg) = setup();
        // 0.25 m risers start at x = 26; the top step (x ∈ [30, 32]) and platform are 0.75 m high.
        let s = walk_east(&p, &cfg, 23.0, 30.0);
        assert!(s.position.x > 30.5, "stuck on stairs at {:?}", s.position);
        assert!((s.position.y - 0.75).abs() < 0.05, "not on platform: {:?}", s.position);
    }

    #[test]
    fn cannot_step_onto_tall_ledge() {
        let (p, cfg) = setup();
        let map = game_world::test_map();
        let ledge = map
            .obstacles
            .iter()
            .find(|o| {
                let h = o.half_extents.y * 2.0;
                h > cfg.step_height * 1.5 && h < 1.5
            })
            .expect("map has a waist-high ledge");
        let s = walk_east(&p, &cfg, ledge.center.x - ledge.half_extents.x - 3.0, ledge.center.z);
        assert!(s.position.x < ledge.center.x - ledge.half_extents.x, "climbed ledge: {:?}", s.position);
        assert!(s.position.y < 0.05);
    }

    #[test]
    fn can_jump_onto_planter() {
        let (p, cfg) = setup();
        // Planter: 0.8 m high, x ∈ [-29, -21] at z = -40.
        let mut s = walk_east(&p, &cfg, -32.0, -40.0);
        assert!(s.position.x < -29.0 && s.position.y < 0.05);
        let east = Input { move_x: 1.0, move_z: 0.0, ..forward(1) };
        step_player(&p, &cfg, &mut s, &Input { jump: true, ..east }, DT);
        for _ in 0..40 {
            step_player(&p, &cfg, &mut s, &east, DT);
        }
        assert!(s.position.x > -29.0, "did not get onto planter: {:?}", s.position);
        assert!((s.position.y - 0.8).abs() < 0.02 && s.grounded, "not standing on planter: {:?}", s.position);
    }

    #[test]
    fn walks_down_steps_staying_grounded() {
        let (p, cfg) = setup();
        let map = game_world::test_map();
        let curb = map.obstacles.iter().find(|o| o.half_extents.y * 2.0 <= cfg.step_height).unwrap();
        let top = curb.center.y + curb.half_extents.y;
        let mut s = PlayerKinematics::spawn_at(Vec3::new(curb.center.x, top + 0.5, curb.center.z));
        settle(&p, &cfg, &mut s);
        let west = Input { move_x: -1.0, move_z: 0.0, ..forward(1) };
        let mut airborne_ticks = 0;
        for _ in 0..90 {
            step_player(&p, &cfg, &mut s, &west, DT);
            if !s.grounded {
                airborne_ticks += 1;
            }
        }
        assert!(s.position.y.abs() < 0.05, "did not reach street level: {:?}", s.position);
        assert!(airborne_ticks <= 2, "lost ground contact for {airborne_ticks} ticks");
    }

    #[test]
    fn step_invariants() {
        let (p, cfg) = setup();
        let ok = PlayerKinematics::spawn_at(Vec3::new(0.0, 0.0, 30.0));
        let mut next = ok;
        step_player(&p, &cfg, &mut next, &Input { sprint: true, ..forward(1) }, DT);
        assert_eq!(check_step(&p, &cfg, &ok, &next, DT), Ok(()));
        let teleport = PlayerKinematics { position: Vec3::new(0.0, 0.0, 20.0), ..next };
        assert_eq!(check_step(&p, &cfg, &ok, &teleport, DT), Err(Violation::TooFast));
        let wall = PlayerKinematics { position: Vec3::new(0.0, 0.0, -10.0), ..ok };
        let near_wall = PlayerKinematics { position: Vec3::new(0.0, 0.0, -10.1), ..ok };
        assert_eq!(check_step(&p, &cfg, &near_wall, &wall, DT), Err(Violation::InsideSolid));
        let nan = PlayerKinematics { velocity: Vec3::new(f32::NAN, 0.0, 0.0), ..ok };
        assert_eq!(check_step(&p, &cfg, &ok, &nan, DT), Err(Violation::NonFinite));
    }

    #[test]
    fn angle_helpers() {
        for a in [-10.0f32, -3.2, 0.0, 3.2, 7.0, 100.0] {
            let w = wrap_angle(a);
            assert!(w > -std::f32::consts::PI - 1e-6 && w <= std::f32::consts::PI + 1e-6);
            assert!((w.sin() - a.sin()).abs() < 1e-4 && (w.cos() - a.cos()).abs() < 1e-4);
        }
        // Short arc across ±π.
        let t = turn_towards(3.0, -3.0, 0.1);
        assert!((t - 3.1).abs() < 1e-5, "{t}");
        assert!((facing_of(0.0, -1.0)).abs() < 1e-6);
        assert!((facing_of(-1.0, 0.0) - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
    }
}
