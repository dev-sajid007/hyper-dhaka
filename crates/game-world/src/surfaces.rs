//! Physical size of each tiling surface texture, shared by the texture
//! generator (`game-assets`) and the importer's UV mapping (`game-gis`) so a
//! window drawn 1.6 m wide is 1.6 m wide on every wall.

/// Storey height used for façades and floor counts (m).
pub const FLOOR_HEIGHT: f64 = 3.2;

/// A tiling texture: `width × height` metres of surface per repeat.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tile {
    pub name: &'static str,
    pub width: f64,
    pub height: f64,
}

pub const FACADE_RESIDENTIAL: Tile = Tile { name: "facade_residential", width: 6.0, height: FLOOR_HEIGHT };
pub const FACADE_SHOP: Tile = Tile { name: "facade_shop", width: 12.0, height: FLOOR_HEIGHT };
pub const FACADE_OFFICE: Tile = Tile { name: "facade_office", width: 6.0, height: FLOOR_HEIGHT };
pub const FACADE_PLAIN: Tile = Tile { name: "facade_plain", width: 6.0, height: FLOOR_HEIGHT };
pub const ROOF: Tile = Tile { name: "roof", width: 6.0, height: 6.0 };
pub const ASPHALT: Tile = Tile { name: "asphalt", width: 5.0, height: 5.0 };
pub const PAVERS: Tile = Tile { name: "pavers", width: 2.4, height: 2.4 };
pub const GROUND: Tile = Tile { name: "ground", width: 6.0, height: 6.0 };
pub const GRASS: Tile = Tile { name: "grass", width: 4.0, height: 4.0 };
pub const CONCRETE: Tile = Tile { name: "concrete", width: 4.0, height: 4.0 };

pub const ALL: [Tile; 10] =
    [FACADE_RESIDENTIAL, FACADE_SHOP, FACADE_OFFICE, FACADE_PLAIN, ROOF, ASPHALT, PAVERS, GROUND, GRASS, CONCRETE];
