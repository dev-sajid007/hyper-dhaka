//! Interest management: which entities each client receives. A uniform grid
//! over entity positions is built once per snapshot; each client then
//! collects the cells overlapping its interest circle.

use std::collections::HashMap;

use game_protocol::{EntityId, EntityState, Vec3};

pub struct SpatialGrid {
    cell: f32,
    cells: HashMap<(i32, i32), Vec<usize>>,
}

impl SpatialGrid {
    pub fn build(entities: &[EntityState], cell: f32) -> Self {
        let cell = cell.max(1.0);
        let mut cells: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (i, e) in entities.iter().enumerate() {
            cells.entry(Self::key(cell, e.position)).or_default().push(i);
        }
        Self { cell, cells }
    }

    fn key(cell: f32, p: Vec3) -> (i32, i32) {
        ((p.x / cell).floor() as i32, (p.z / cell).floor() as i32)
    }

    /// Entities within `radius` (XZ) of `center`, plus every id in `always`,
    /// ordered by id.
    pub fn visible(
        &self,
        entities: &[EntityState],
        center: Vec3,
        radius: f32,
        always: &[EntityId],
    ) -> Vec<EntityState> {
        let r2 = radius * radius;
        let (lo, hi) = (
            Self::key(self.cell, Vec3::new(center.x - radius, 0.0, center.z - radius)),
            Self::key(self.cell, Vec3::new(center.x + radius, 0.0, center.z + radius)),
        );
        let mut picked: Vec<usize> = Vec::new();
        for x in lo.0..=hi.0 {
            for z in lo.1..=hi.1 {
                for &i in self.cells.get(&(x, z)).into_iter().flatten() {
                    let p = entities[i].position;
                    let (dx, dz) = (p.x - center.x, p.z - center.z);
                    if dx * dx + dz * dz <= r2 {
                        picked.push(i);
                    }
                }
            }
        }
        for (i, e) in entities.iter().enumerate() {
            if always.contains(&e.id) {
                picked.push(i);
            }
        }
        picked.sort_unstable();
        picked.dedup();
        picked.into_iter().map(|i| entities[i].clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use game_protocol::{EntityKind, Quat};

    fn e(id: u32, x: f32, z: f32) -> EntityState {
        EntityState {
            id,
            kind: EntityKind::Player,
            position: Vec3::new(x, 0.0, z),
            rotation: Quat::IDENTITY,
            velocity: Vec3::ZERO,
            vehicle: None,
            seat: None,
            name: None,
            npc: None,
            outfit: None,
        }
    }

    #[test]
    fn selects_by_radius_across_cells() {
        let ents = vec![e(1, 0.0, 0.0), e(2, 150.0, 0.0), e(3, 0.0, -159.0), e(4, 200.0, 200.0), e(5, -161.0, 0.0)];
        let grid = SpatialGrid::build(&ents, 64.0);
        let ids: Vec<u32> = grid.visible(&ents, Vec3::ZERO, 160.0, &[]).iter().map(|e| e.id).collect();
        assert_eq!(ids, vec![1, 2, 3]);
    }

    #[test]
    fn always_includes_own_entities_without_duplicates() {
        let ents = vec![e(1, 0.0, 0.0), e(9, 500.0, 500.0)];
        let grid = SpatialGrid::build(&ents, 64.0);
        let ids: Vec<u32> = grid.visible(&ents, Vec3::ZERO, 50.0, &[9, 1]).iter().map(|e| e.id).collect();
        assert_eq!(ids, vec![1, 9]);
    }

    #[test]
    fn matches_brute_force_on_random_layout() {
        let mut s: u64 = 7;
        let mut rnd = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s % 1000) as f32 - 500.0
        };
        let ents: Vec<EntityState> = (0..400).map(|i| e(i, rnd(), rnd())).collect();
        let grid = SpatialGrid::build(&ents, 64.0);
        for _ in 0..20 {
            let c = Vec3::new(rnd(), 0.0, rnd());
            let got: Vec<u32> = grid.visible(&ents, c, 160.0, &[]).iter().map(|e| e.id).collect();
            let mut want: Vec<u32> =
                ents.iter().filter(|e| (e.position.x - c.x).hypot(e.position.z - c.z) <= 160.0).map(|e| e.id).collect();
            want.sort_unstable();
            assert_eq!(got, want);
        }
    }
}
