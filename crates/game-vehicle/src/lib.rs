//! Vehicles: handling specs and a kinematic bicycle model. The model is pure
//! (no collision): [`drive`] proposes a new pose, the physics layer sweeps
//! the body and [`settle`] derives the speed from the motion that actually
//! happened. `apps/game-client/src/vehicle/drive.ts` mirrors this file.

use game_protocol::{Input, Quat, Vec3, VehicleModel, VehicleSpec};

pub fn spec(model: VehicleModel) -> VehicleSpec {
    match model {
        VehicleModel::Car => VehicleSpec {
            model,
            length: 4.2,
            width: 1.75,
            height: 1.45,
            wheelbase: 2.6,
            max_speed: 16.7, // 60 km/h: brisk for Dhaka streets
            max_reverse: 4.0,
            acceleration: 4.5,
            brake: 9.0,
            drag: 1.2,
            handbrake: 12.0,
            steer_max: 0.6,
            steer_rate: 2.5,
        },
        VehicleModel::Cng => VehicleSpec {
            model,
            length: 2.7,
            width: 1.35,
            height: 1.75,
            wheelbase: 1.9,
            max_speed: 11.1, // 40 km/h
            max_reverse: 3.0,
            acceleration: 3.0,
            brake: 7.0,
            drag: 1.5,
            handbrake: 9.0,
            steer_max: 0.7,
            steer_rate: 3.0,
        },
        VehicleModel::Bus => VehicleSpec {
            model,
            length: 10.5,
            width: 2.5,
            height: 3.1,
            wheelbase: 5.6,
            max_speed: 12.5, // 45 km/h
            max_reverse: 2.5,
            acceleration: 1.6,
            brake: 6.0,
            drag: 0.9,
            handbrake: 7.0,
            steer_max: 0.55,
            steer_rate: 1.8,
        },
    }
}

pub fn all_specs() -> Vec<VehicleSpec> {
    vec![spec(VehicleModel::Car), spec(VehicleModel::Cng), spec(VehicleModel::Bus)]
}

/// Collision capsule: radius (half the width) and half-length of the
/// straight part along the facing axis.
pub fn capsule(spec: &VehicleSpec) -> (f32, f32) {
    let r = spec.width / 2.0;
    (r, (spec.length / 2.0 - r).max(0.0))
}

/// Authoritative vehicle state. `position` is the footprint centre on the ground.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VehicleKinematics {
    pub position: Vec3,
    /// Facing (radians about +Y, 0 faces −Z).
    pub yaw: f32,
    /// Signed speed along the facing (m/s).
    pub speed: f32,
    /// Front-wheel angle (rad, positive = left).
    pub steer: f32,
}

impl VehicleKinematics {
    pub fn parked(position: Vec3, yaw: f32) -> Self {
        Self { position, yaw, speed: 0.0, steer: 0.0 }
    }

    pub fn forward(&self) -> (f32, f32) {
        forward(self.yaw)
    }

    pub fn velocity(&self) -> Vec3 {
        let (fx, fz) = self.forward();
        Vec3::new(fx * self.speed, 0.0, fz * self.speed)
    }

    pub fn rotation(&self) -> Quat {
        Quat::from_yaw(self.yaw)
    }
}

pub fn forward(yaw: f32) -> (f32, f32) {
    (-yaw.sin(), -yaw.cos())
}

fn toward(v: f32, target: f32, max_step: f32) -> f32 {
    if (target - v).abs() <= max_step {
        target
    } else {
        v + max_step * (target - v).signum()
    }
}

/// Driver controls from a player input: `moveZ` throttle (+) / brake-reverse
/// (−), `moveX` steering (+ right), `jump` handbrake.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Controls {
    pub throttle: f32,
    pub steer: f32,
    pub handbrake: bool,
}

impl From<&Input> for Controls {
    fn from(i: &Input) -> Self {
        Self { throttle: i.move_z.clamp(-1.0, 1.0), steer: i.move_x.clamp(-1.0, 1.0), handbrake: i.jump }
    }
}

/// Proposed motion for one step before collision.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Proposal {
    pub speed: f32,
    pub steer: f32,
    pub yaw: f32,
    /// Horizontal translation (x, z).
    pub delta: (f32, f32),
}

/// One fixed step of the bicycle model.
pub fn drive(spec: &VehicleSpec, k: &VehicleKinematics, c: Controls, dt: f32) -> Proposal {
    let mut s = k.speed;
    let t = c.throttle;
    if t > 0.0 {
        s = if s < -0.05 { (s + spec.brake * t * dt).min(0.0) } else { s + spec.acceleration * t * dt };
    } else if t < 0.0 {
        s = if s > 0.05 { (s + spec.brake * t * dt).max(0.0) } else { s + spec.acceleration * 0.6 * t * dt };
    } else {
        s = toward(s, 0.0, spec.drag * dt);
    }
    if c.handbrake {
        s = toward(s, 0.0, spec.handbrake * dt);
    }
    s = s.clamp(-spec.max_reverse, spec.max_speed);

    // Less lock at speed keeps high-speed steering stable.
    let lock = spec.steer_max * (1.0 - 0.55 * (s.abs() / spec.max_speed).min(1.0));
    let target = -c.steer * lock; // +steer input = right = negative (clockwise) angle
    let steer = toward(k.steer, target, spec.steer_rate * dt);

    let yaw_rate = s / spec.wheelbase * steer.tan();
    let yaw = k.yaw + yaw_rate * dt;
    // Advance along the mid-step heading.
    let (fx, fz) = forward(k.yaw + yaw_rate * dt * 0.5);
    Proposal { speed: s, steer, yaw, delta: (fx * s * dt, fz * s * dt) }
}

/// Final state after physics moved the body to `position` with `yaw`.
/// Speed becomes the motion actually achieved along the facing, so a wall
/// stops the vehicle and sliding along it bleeds speed.
pub fn settle(prev: &VehicleKinematics, p: &Proposal, position: Vec3, yaw: f32, dt: f32) -> VehicleKinematics {
    let (fx, fz) = forward(yaw);
    let moved = ((position.x - prev.position.x) * fx + (position.z - prev.position.z) * fz) / dt;
    // Never gain speed from a collision response.
    let speed = if p.speed >= 0.0 { moved.clamp(0.0, p.speed) } else { moved.clamp(p.speed, 0.0) };
    VehicleKinematics { position, yaw: wrap(yaw), speed, steer: p.steer }
}

pub fn wrap(a: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    let mut r = a.rem_euclid(TAU);
    if r > PI {
        r -= TAU;
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 30.0;

    fn run(spec: &VehicleSpec, k: &mut VehicleKinematics, c: Controls, ticks: u32) {
        for _ in 0..ticks {
            let p = drive(spec, k, c, DT);
            let pos = Vec3::new(k.position.x + p.delta.0, 0.0, k.position.z + p.delta.1);
            *k = settle(k, &p, pos, p.yaw, DT);
        }
    }

    #[test]
    fn accelerates_to_top_speed_and_coasts_to_a_stop() {
        let s = spec(VehicleModel::Car);
        let mut k = VehicleKinematics::parked(Vec3::ZERO, 0.0);
        run(&s, &mut k, Controls { throttle: 1.0, ..Default::default() }, 30);
        assert!((k.speed - s.acceleration).abs() < 0.05, "1 s of throttle: {}", k.speed);
        run(&s, &mut k, Controls { throttle: 1.0, ..Default::default() }, 300);
        assert!((k.speed - s.max_speed).abs() < 1e-4);
        assert!(k.position.z < -50.0, "drives along −Z at yaw 0");
        run(&s, &mut k, Controls::default(), 600);
        assert_eq!(k.speed, 0.0);
    }

    #[test]
    fn brakes_then_reverses() {
        let s = spec(VehicleModel::Cng);
        let mut k = VehicleKinematics { speed: 5.0, ..VehicleKinematics::parked(Vec3::ZERO, 0.0) };
        let back = Controls { throttle: -1.0, ..Default::default() };
        run(&s, &mut k, back, 15); // 0.5 s at 7 m/s² brakes from 5 to 1.5
        assert!(k.speed > 0.0 && k.speed < 2.0, "{}", k.speed);
        run(&s, &mut k, back, 120);
        assert!((k.speed + s.max_reverse).abs() < 1e-4, "reverse capped: {}", k.speed);
    }

    #[test]
    fn steering_right_turns_clockwise_and_lock_shrinks_with_speed() {
        let s = spec(VehicleModel::Car);
        let mut k = VehicleKinematics { speed: 5.0, ..VehicleKinematics::parked(Vec3::ZERO, 0.0) };
        run(&s, &mut k, Controls { throttle: 0.3, steer: 1.0, handbrake: false }, 30);
        assert!(k.yaw < -0.3, "right turn decreases yaw: {}", k.yaw);
        assert!(k.position.x > 0.5, "moves towards +X when turning right from −Z: {:?}", k.position);
        let slow = drive(
            &s,
            &VehicleKinematics { steer: -10.0, speed: 1.0, ..k },
            Controls { steer: 1.0, ..Default::default() },
            10.0,
        );
        let fast = drive(
            &s,
            &VehicleKinematics { steer: -10.0, speed: 16.0, ..k },
            Controls { steer: 1.0, ..Default::default() },
            10.0,
        );
        assert!(slow.steer.abs() > fast.steer.abs());
        assert!(slow.steer.abs() <= s.steer_max + 1e-6);
    }

    #[test]
    fn stationary_vehicle_does_not_turn() {
        let s = spec(VehicleModel::Car);
        let mut k = VehicleKinematics::parked(Vec3::ZERO, 1.0);
        run(&s, &mut k, Controls { steer: -1.0, ..Default::default() }, 30);
        assert_eq!(k.yaw, 1.0);
        assert!(k.steer > 0.5, "wheels still turn in place");
    }

    #[test]
    fn collision_never_adds_speed() {
        let k = VehicleKinematics { speed: 10.0, ..VehicleKinematics::parked(Vec3::ZERO, 0.0) };
        let p = drive(&spec(VehicleModel::Car), &k, Controls { throttle: 1.0, ..Default::default() }, DT);
        // Blocked by a wall: no motion at all.
        assert_eq!(settle(&k, &p, k.position, p.yaw, DT).speed, 0.0);
        // Half the motion: half the speed.
        let half = Vec3::new(p.delta.0 / 2.0, 0.0, p.delta.1 / 2.0);
        let s = settle(&k, &p, half, p.yaw, DT).speed;
        assert!((s - p.speed / 2.0).abs() < 0.05, "{s}");
    }

    #[test]
    fn capsule_fits_footprint() {
        for s in all_specs() {
            let (r, h) = capsule(&s);
            assert!((2.0 * (r + h) - s.length).abs() < 1e-6 && (2.0 * r - s.width).abs() < 1e-6);
        }
    }
}
