//! Map definitions: the hand-authored test yard, generated chunk maps
//! (see `map`), and the polygon geometry shared with the importer.

pub mod geometry;
pub mod map;
pub mod surfaces;

pub use map::{load_map, sha256_hex, validate_prism, LoadedMap, MapError};

use game_protocol::{Obstacle, Vec3, WorldConfig};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum WorldError {
    #[error("ground half extent must be finite and positive")]
    InvalidGround,
    #[error("obstacle {0} has a non-finite or non-positive extent")]
    InvalidObstacle(usize),
    #[error("at least two spawn points are required")]
    TooFewSpawns,
    #[error("prism {0} is invalid")]
    InvalidPrism(usize),
    #[error("spawn point {0} is outside the ground or inside an obstacle")]
    BlockedSpawn(usize),
    #[error("spawn points {0} and {1} coincide")]
    DuplicateSpawn(usize, usize),
}

const WALL_HEIGHT: f32 = 3.0;
const WALL_THICKNESS: f32 = 1.0;

fn boxed(cx: f32, cy: f32, cz: f32, hx: f32, hy: f32, hz: f32) -> Obstacle {
    Obstacle { center: Vec3::new(cx, cy, cz), half_extents: Vec3::new(hx, hy, hz) }
}

/// 100 × 100 m walled test yard with interior walls, pillars, a block,
/// a curb, a planter and a staircase.
pub fn test_map() -> WorldConfig {
    let g = 50.0;
    let hw = WALL_HEIGHT / 2.0;
    let ht = WALL_THICKNESS / 2.0;
    let obstacles = vec![
        // Perimeter walls, inside edge flush with the ground edge.
        boxed(0.0, hw, -(g - ht), g, hw, ht),
        boxed(0.0, hw, g - ht, g, hw, ht),
        boxed(-(g - ht), hw, 0.0, ht, hw, g),
        boxed(g - ht, hw, 0.0, ht, hw, g),
        // Long test wall north of the spawns.
        boxed(0.0, hw, -10.0, 8.0, hw, 0.5),
        // Metro-style pillars.
        boxed(-15.0, 3.0, 5.0, 1.0, 3.0, 1.0),
        boxed(15.0, 3.0, 5.0, 1.0, 3.0, 1.0),
        boxed(-15.0, 3.0, -25.0, 1.0, 3.0, 1.0),
        boxed(15.0, 3.0, -25.0, 1.0, 3.0, 1.0),
        // Building block.
        boxed(25.0, 4.0, -30.0, 6.0, 4.0, 6.0),
        // Market stall row.
        boxed(-28.0, 1.25, 20.0, 6.0, 1.25, 1.5),
        // Raised sidewalk (0.2 m curb), climbable without jumping.
        boxed(-25.0, 0.1, 35.0, 8.0, 0.1, 3.0),
        // Planter wall (0.8 m): too tall to step onto, low enough to jump onto.
        boxed(-25.0, 0.4, -40.0, 4.0, 0.4, 1.0),
        // Staircase with 0.25 m risers up to a 0.75 m platform.
        boxed(27.0, 0.125, 30.0, 1.0, 0.125, 3.0),
        boxed(29.0, 0.25, 30.0, 1.0, 0.25, 3.0),
        boxed(31.0, 0.375, 30.0, 1.0, 0.375, 3.0),
        boxed(35.0, 0.375, 30.0, 3.0, 0.375, 3.0),
    ];
    WorldConfig {
        name: "m02-test-yard".into(),
        ground_half_extent: g,
        obstacles,
        spawn_points: vec![Vec3::new(-4.0, 0.0, 12.0), Vec3::new(4.0, 0.0, 12.0)],
        map: None,
        prisms: Vec::new(),
        vehicles: vec![
            game_protocol::VehicleSpawn {
                model: game_protocol::VehicleModel::Car,
                position: Vec3::new(-8.0, 0.0, 20.0),
                yaw: 0.0,
            },
            game_protocol::VehicleSpawn {
                model: game_protocol::VehicleModel::Cng,
                position: Vec3::new(8.0, 0.0, 20.0),
                yaw: 0.0,
            },
        ],
    }
}

fn inside_xz(o: &Obstacle, p: Vec3, margin: f32) -> bool {
    (p.x - o.center.x).abs() < o.half_extents.x + margin && (p.z - o.center.z).abs() < o.half_extents.z + margin
}

/// Explicit validation so a bad map fails at startup, not mid-simulation.
pub fn validate(world: &WorldConfig, player_radius: f32) -> Result<(), WorldError> {
    let g = world.ground_half_extent;
    if !(g.is_finite() && g > 0.0) {
        return Err(WorldError::InvalidGround);
    }
    for (i, o) in world.obstacles.iter().enumerate() {
        let h = o.half_extents;
        if !o.center.is_finite() || !h.is_finite() || h.x <= 0.0 || h.y <= 0.0 || h.z <= 0.0 {
            return Err(WorldError::InvalidObstacle(i));
        }
    }
    for (i, p) in world.prisms.iter().enumerate() {
        if !p.is_valid() {
            return Err(WorldError::InvalidPrism(i));
        }
    }
    if world.spawn_points.len() < 2 {
        return Err(WorldError::TooFewSpawns);
    }
    for (i, s) in world.spawn_points.iter().enumerate() {
        let on_ground = s.is_finite() && s.x.abs() < g - player_radius && s.z.abs() < g - player_radius;
        let in_prism = world.prisms.iter().any(|p| {
            let poly: Vec<geometry::P2> = p.footprint.iter().map(|q| [f64::from(q[0]), f64::from(q[1])]).collect();
            let at = [f64::from(s.x), f64::from(s.z)];
            p.top > s.y + 0.3
                && (geometry::point_in_polygon(at, &poly)
                    || geometry::distance_to_boundary(at, &poly) < f64::from(player_radius))
        });
        if !on_ground || in_prism || world.obstacles.iter().any(|o| inside_xz(o, *s, player_radius)) {
            return Err(WorldError::BlockedSpawn(i));
        }
        for (j, t) in world.spawn_points.iter().enumerate().skip(i + 1) {
            if (s.x - t.x).hypot(s.z - t.z) < 2.0 * player_radius {
                return Err(WorldError::DuplicateSpawn(i, j));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_map_is_valid() {
        assert_eq!(validate(&test_map(), 0.35), Ok(()));
    }

    #[test]
    fn detects_blocked_and_duplicate_spawns() {
        let mut w = test_map();
        w.spawn_points[1] = Vec3::new(0.0, 0.0, -10.0);
        assert_eq!(validate(&w, 0.35), Err(WorldError::BlockedSpawn(1)));
        let mut w = test_map();
        w.spawn_points[1] = w.spawn_points[0];
        assert_eq!(validate(&w, 0.35), Err(WorldError::DuplicateSpawn(0, 1)));
    }
}
