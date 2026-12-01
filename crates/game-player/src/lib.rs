//! Player movement model. The same rules are mirrored by the client's
//! prediction code in `apps/game-client/src/player/movement.ts`; keep the two
//! in sync (the shared constants travel through `GET /api/v1/config`).

use game_physics::PhysicsWorld;
use game_protocol::{Input, MovementConfig, Quat, Vec3};

/// Default movement tuning for M01.
pub fn default_movement() -> MovementConfig {
    MovementConfig {
        walk_speed: 4.0,
        sprint_speed: 7.0,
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
    pub yaw: f32,
    pub grounded: bool,
}

impl PlayerKinematics {
    pub fn spawn_at(position: Vec3) -> Self {
        Self { position, velocity: Vec3::ZERO, yaw: 0.0, grounded: false }
    }

    pub fn rotation(&self) -> Quat {
        Quat::from_yaw(self.yaw)
    }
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

/// Desired horizontal velocity for an input. Yaw 0 faces −Z; +X is right.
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

/// Advance one player by one fixed step. `input` must already be validated.
pub fn step_player(physics: &PhysicsWorld, cfg: &MovementConfig, state: &mut PlayerKinematics, input: &Input, dt: f32) {
    let (vx, vz) = horizontal_velocity(cfg, input);
    let mut vy = state.velocity.y;
    if state.grounded && input.jump {
        vy = cfg.jump_speed;
    }
    vy = (vy - cfg.gravity * dt).max(-cfg.max_fall_speed);

    let desired = Vec3::new(vx * dt, vy * dt, vz * dt);
    let result = physics.move_character(state.position, desired, dt);

    let moved = Vec3::new(result.position.x - state.position.x, 0.0, result.position.z - state.position.z);
    let rising = vy > 0.0 && !result.grounded;
    state.grounded = result.grounded && !rising;
    if state.grounded && vy < 0.0 {
        vy = 0.0;
    }
    // Hitting a ceiling: stop upward motion when the sweep was cut short.
    if vy > 0.0 && result.position.y - state.position.y < desired.y * 0.5 {
        vy = 0.0;
    }
    state.position = result.position;
    state.velocity = Vec3::new(moved.x / dt, vy, moved.z / dt);
    state.yaw = wrap_angle(input.yaw);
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
        Input { seq, move_x: 0.0, move_z: 1.0, yaw: 0.0, jump: false, sprint: false }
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
        let idle = Input { move_z: 0.0, ..forward(1) };
        for _ in 0..90 {
            step_player(&p, &cfg, &mut s, &idle, DT);
        }
        assert!(s.grounded);
        assert!(s.position.y.abs() < 0.05, "y = {}", s.position.y);
        assert_eq!(s.velocity.y, 0.0);
    }

    #[test]
    fn walk_speed_matches_config() {
        let (p, cfg) = setup();
        let mut s = PlayerKinematics::spawn_at(Vec3::new(0.0, 0.0, 30.0));
        for _ in 0..5 {
            step_player(&p, &cfg, &mut s, &Input { move_z: 0.0, ..forward(1) }, DT);
        }
        let z0 = s.position.z;
        for i in 0..30 {
            step_player(&p, &cfg, &mut s, &forward(i + 1), DT);
        }
        assert!(((z0 - s.position.z) - cfg.walk_speed).abs() < 0.05, "moved {}", z0 - s.position.z);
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
        let idle = Input { move_z: 0.0, ..forward(1) };
        let jump = Input { jump: true, ..idle };
        step_player(&p, &cfg, &mut s, &idle, DT);
        assert!(s.grounded);
        step_player(&p, &cfg, &mut s, &jump, DT);
        assert!(!s.grounded && s.velocity.y > 0.0);
        let vy = s.velocity.y;
        step_player(&p, &cfg, &mut s, &jump, DT);
        assert!(s.velocity.y < vy, "air jump re-applied jump speed");
        let mut peak = 0.0f32;
        for _ in 0..60 {
            step_player(&p, &cfg, &mut s, &idle, DT);
            peak = peak.max(s.position.y);
        }
        assert!(s.grounded && peak > 0.5 && peak < 1.2, "peak {peak}");
    }

    #[test]
    fn wrap_angle_range() {
        for a in [-10.0f32, -3.2, 0.0, 3.2, 7.0, 100.0] {
            let w = wrap_angle(a);
            assert!(w > -std::f32::consts::PI - 1e-6 && w <= std::f32::consts::PI + 1e-6);
            assert!((w.sin() - a.sin()).abs() < 1e-4 && (w.cos() - a.cos()).abs() < 1e-4);
        }
    }
}
