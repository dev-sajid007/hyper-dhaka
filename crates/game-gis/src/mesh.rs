//! Triangle soup with flat normals, per-vertex RGBA colours and UVs, grouped
//! into named layers (one material each on the client). Every primitive is
//! wound counter-clockwise when seen from the side its normal points to
//! (glTF front faces).
//!
//! UVs: textured layers get planar UVs in metres divided by the layer's tile
//! size (see `game_world::surfaces`); walls get explicit façade UVs. Row 0 of
//! a texture is the top of the tile, so vertical UVs run as `−y / tile`.

// Geometry primitives take explicit corners, heights and colours; bundling
// them into structs would only obscure the call sites.
#![allow(clippy::too_many_arguments)]

use std::collections::BTreeMap;

use game_world::geometry::{triangulate, P2};
use game_world::surfaces::{self, Tile};

pub type V3 = [f32; 3];
pub type Rgb = [f32; 3];
pub type Uv = [f32; 2];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    Ground,
    Grass,
    Water,
    Roads,
    Markings,
    Sidewalks,
    ContactShadow,
    FacadeResidential,
    FacadeShop,
    FacadeOffice,
    FacadePlain,
    Roofs,
    Metro,
    Props,
    Vegetation,
}

impl Layer {
    /// Mesh name in the GLB; the client picks materials by it.
    pub fn name(self) -> &'static str {
        match self {
            Layer::Ground => "ground",
            Layer::Grass => "grass",
            Layer::Water => "water",
            Layer::Roads => "roads",
            Layer::Markings => "markings",
            Layer::Sidewalks => "sidewalks",
            Layer::ContactShadow => "contact_shadow",
            Layer::FacadeResidential => "facade_residential",
            Layer::FacadeShop => "facade_shop",
            Layer::FacadeOffice => "facade_office",
            Layer::FacadePlain => "facade_plain",
            Layer::Roofs => "roofs",
            Layer::Metro => "metro",
            Layer::Props => "props",
            Layer::Vegetation => "vegetation",
        }
    }

    /// Tiling texture used for planar UVs, if the layer is textured.
    pub fn tile(self) -> Option<Tile> {
        Some(match self {
            Layer::Ground => surfaces::GROUND,
            Layer::Grass => surfaces::GRASS,
            Layer::Roads => surfaces::ASPHALT,
            Layer::Sidewalks => surfaces::PAVERS,
            Layer::FacadeResidential => surfaces::FACADE_RESIDENTIAL,
            Layer::FacadeShop => surfaces::FACADE_SHOP,
            Layer::FacadeOffice => surfaces::FACADE_OFFICE,
            Layer::FacadePlain => surfaces::FACADE_PLAIN,
            Layer::Roofs => surfaces::ROOF,
            Layer::Metro | Layer::Props => surfaces::CONCRETE,
            Layer::Water | Layer::Markings | Layer::ContactShadow | Layer::Vegetation => return None,
        })
    }

    /// Detail layers dropped from the distant LOD1 meshes.
    pub fn in_lod1(self) -> bool {
        !matches!(self, Layer::Markings | Layer::Sidewalks | Layer::ContactShadow | Layer::Props | Layer::Vegetation)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vert {
    pub p: V3,
    pub c: [u8; 4],
    pub uv: Uv,
}

/// One triangle with its flat normal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tri {
    pub v: [Vert; 3],
    pub n: V3,
    /// Point that decides which chunk the triangle belongs to: the owning
    /// feature's anchor when set (so a building never straddles chunks),
    /// otherwise the triangle's own centroid.
    pub anchor: [f32; 2],
}

impl Tri {
    pub fn centroid_xz(&self) -> [f64; 2] {
        let x = (self.v[0].p[0] + self.v[1].p[0] + self.v[2].p[0]) / 3.0;
        let z = (self.v[0].p[2] + self.v[1].p[2] + self.v[2].p[2]) / 3.0;
        [f64::from(x), f64::from(z)]
    }

    pub fn anchor_xz(&self) -> [f64; 2] {
        [f64::from(self.anchor[0]), f64::from(self.anchor[1])]
    }
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross3(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn normalize(v: V3) -> V3 {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l < 1e-12 {
        [0.0, 1.0, 0.0]
    } else {
        [v[0] / l, v[1] / l, v[2] / l]
    }
}

pub fn rgba8(c: Rgb, alpha: f32) -> [u8; 4] {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [q(c[0]), q(c[1]), q(c[2]), q(alpha)]
}

pub fn rgb8(c: Rgb) -> [u8; 4] {
    rgba8(c, 1.0)
}

pub fn shade(c: Rgb, k: f32) -> Rgb {
    [c[0] * k, c[1] * k, c[2] * k]
}

/// Planar UV for a point on a surface facing `n`, in tiles of `tile`.
pub fn planar_uv(p: V3, n: V3, tile: Option<Tile>) -> Uv {
    let Some(t) = tile else { return [0.0, 0.0] };
    let (w, h) = (t.width as f32, t.height as f32);
    let (ax, ay, az) = (n[0].abs(), n[1].abs(), n[2].abs());
    if ay >= ax && ay >= az {
        [p[0] / w, p[2] / h]
    } else if ax >= az {
        [p[2] / w, -p[1] / h]
    } else {
        [p[0] / w, -p[1] / h]
    }
}

#[derive(Debug, Default, Clone)]
pub struct MeshSet {
    pub layers: BTreeMap<Layer, Vec<Tri>>,
    /// Anchor applied to triangles added while set (see [`Tri::anchor`]).
    pub anchor: Option<P2>,
}

impl MeshSet {
    pub fn triangle_count(&self) -> usize {
        self.layers.values().map(Vec::len).sum()
    }

    /// Add a triangle facing `outward` (flips winding if needed). Degenerate
    /// triangles are dropped.
    pub fn tri_verts(&mut self, layer: Layer, v: [Vert; 3], outward: V3) {
        let n = cross3(sub(v[1].p, v[0].p), sub(v[2].p, v[0].p));
        if (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt() < 1e-6 {
            return;
        }
        let dot = n[0] * outward[0] + n[1] * outward[1] + n[2] * outward[2];
        let (v, n) = if dot >= 0.0 { (v, n) } else { ([v[0], v[2], v[1]], [-n[0], -n[1], -n[2]]) };
        let anchor = match self.anchor {
            Some(q) => [q[0] as f32, q[1] as f32],
            None => [(v[0].p[0] + v[1].p[0] + v[2].p[0]) / 3.0, (v[0].p[2] + v[1].p[2] + v[2].p[2]) / 3.0],
        };
        self.layers.entry(layer).or_default().push(Tri { v, n: normalize(n), anchor });
    }

    /// Uniform-colour triangle with planar UVs.
    pub fn tri(&mut self, layer: Layer, a: V3, b: V3, c: V3, outward: V3, color: Rgb) {
        let col = rgb8(color);
        let t = layer.tile();
        let mk = |p: V3| Vert { p, c: col, uv: planar_uv(p, outward, t) };
        self.tri_verts(layer, [mk(a), mk(b), mk(c)], outward);
    }

    pub fn quad(&mut self, layer: Layer, a: V3, b: V3, c: V3, d: V3, outward: V3, color: Rgb) {
        self.tri(layer, a, b, c, outward, color);
        self.tri(layer, a, c, d, outward, color);
    }

    /// Quad with explicit per-vertex colours and UVs (corners in order).
    pub fn quad_verts(&mut self, layer: Layer, v: [Vert; 4], outward: V3) {
        self.tri_verts(layer, [v[0], v[1], v[2]], outward);
        self.tri_verts(layer, [v[0], v[2], v[3]], outward);
    }

    /// Flat horizontal polygon at height `y`, facing up.
    pub fn flat_polygon(&mut self, layer: Layer, poly: &[P2], y: f32, color: Rgb) {
        let v = |p: P2| [p[0] as f32, y, p[1] as f32];
        for t in triangulate(poly) {
            self.tri(layer, v(poly[t[0]]), v(poly[t[1]]), v(poly[t[2]]), [0.0, 1.0, 0.0], color);
        }
    }

    /// Flat horizontal polygon at height `y`, facing down (undersides).
    pub fn ceiling_polygon(&mut self, layer: Layer, poly: &[P2], y: f32, color: Rgb) {
        let v = |p: P2| [p[0] as f32, y, p[1] as f32];
        for t in triangulate(poly) {
            self.tri(layer, v(poly[t[0]]), v(poly[t[1]]), v(poly[t[2]]), [0.0, -1.0, 0.0], color);
        }
    }

    /// Vertical wall along a CCW footprint edge a→b, facing outwards, with
    /// planar UVs and a bottom-to-top colour gradient.
    pub fn wall(&mut self, layer: Layer, a: P2, b: P2, y0: f32, y1: f32, color_bottom: Rgb, color_top: Rgb) {
        let out = [(b[1] - a[1]) as f32, 0.0, -(b[0] - a[0]) as f32];
        let len = ((b[0] - a[0]).hypot(b[1] - a[1])) as f32;
        let t = layer.tile();
        let (tw, th) = t.map_or((1.0, 1.0), |t| (t.width as f32, t.height as f32));
        let along = if t.is_some() { len / tw } else { 0.0 };
        let vy = |y: f32| if t.is_some() { -y / th } else { 0.0 };
        self.wall_uv(layer, a, b, y0, y1, [0.0, along], [vy(y0), vy(y1)], rgb8(color_bottom), rgb8(color_top), out);
    }

    /// Façade wall with explicit UV ranges: `u` along the edge, `v` bottom→top.
    pub fn wall_uv(
        &mut self,
        layer: Layer,
        a: P2,
        b: P2,
        y0: f32,
        y1: f32,
        u: [f32; 2],
        v: [f32; 2],
        c_bottom: [u8; 4],
        c_top: [u8; 4],
        out: V3,
    ) {
        let (ax, az, bx, bz) = (a[0] as f32, a[1] as f32, b[0] as f32, b[1] as f32);
        let vert = |p: V3, c: [u8; 4], uv: Uv| Vert { p, c, uv };
        self.quad_verts(
            layer,
            [
                vert([ax, y0, az], c_bottom, [u[0], v[0]]),
                vert([bx, y0, bz], c_bottom, [u[1], v[0]]),
                vert([bx, y1, bz], c_top, [u[1], v[1]]),
                vert([ax, y1, az], c_top, [u[0], v[1]]),
            ],
            out,
        );
    }

    /// Closed extrusion of a CCW footprint between `y0` and `y1` with a top cap.
    pub fn prism(&mut self, wall_layer: Layer, top_layer: Layer, poly: &[P2], y0: f32, y1: f32, side: Rgb, top: Rgb) {
        let n = poly.len();
        for i in 0..n {
            self.wall(wall_layer, poly[i], poly[(i + 1) % n], y0, y1, side, side);
        }
        self.flat_polygon(top_layer, poly, y1, top);
    }

    /// Oriented box: centre (x, z), half sizes, yaw about +Y, from y0 to y1.
    pub fn oriented_box(
        &mut self,
        layer: Layer,
        x: f64,
        z: f64,
        hx: f64,
        hz: f64,
        yaw: f64,
        y0: f32,
        y1: f32,
        color: Rgb,
    ) {
        let fp = oriented_rect(x, z, hx, hz, yaw);
        self.prism(layer, layer, &fp, y0, y1, color, shade(color, 1.08));
        // Underside, visible on elevated boxes.
        if y0 > 0.5 {
            self.ceiling_polygon(layer, &fp, y0, shade(color, 0.7));
        }
    }
}

/// CCW rectangle footprint rotated by `yaw` (radians, about +Y).
pub fn oriented_rect(x: f64, z: f64, hx: f64, hz: f64, yaw: f64) -> Vec<P2> {
    let (s, c) = yaw.sin_cos();
    let corner = |dx: f64, dz: f64| [x + dx * c + dz * s, z - dx * s + dz * c];
    game_world::geometry::ensure_ccw(vec![corner(-hx, -hz), corner(hx, -hz), corner(hx, hz), corner(-hx, hz)])
}

/// Regular polygon approximating a circle, CCW.
pub fn circle(x: f64, z: f64, r: f64, sides: usize) -> Vec<P2> {
    let pts = (0..sides)
        .map(|i| {
            let a = std::f64::consts::TAU * i as f64 / sides as f64;
            [x + r * a.cos(), z + r * a.sin()]
        })
        .collect();
    game_world::geometry::ensure_ccw(pts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triangles_face_requested_side() {
        let mut m = MeshSet::default();
        m.tri(Layer::Roads, [0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 1.0]);
        m.tri(Layer::Roads, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [1.0, 1.0, 1.0]);
        for t in &m.layers[&Layer::Roads] {
            assert!(t.n[1] > 0.99, "normal {:?}", t.n);
        }
    }

    #[test]
    fn walls_face_outwards_of_ccw_footprint() {
        let mut m = MeshSet::default();
        let sq = vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]];
        m.prism(Layer::FacadePlain, Layer::Roofs, &sq, 0.0, 3.0, [1.0; 3], [1.0; 3]);
        for t in &m.layers[&Layer::FacadePlain] {
            let c = t.centroid_xz();
            let to_out = [c[0] as f32 - 1.0, c[1] as f32 - 1.0];
            assert!(t.n[0] * to_out[0] + t.n[2] * to_out[1] > 0.0, "inward wall normal {:?} at {c:?}", t.n);
        }
        assert!(m.layers[&Layer::Roofs].iter().all(|t| t.n[1] > 0.99));
        assert_eq!(m.triangle_count(), 8 + 2);
    }

    #[test]
    fn planar_uvs_use_tile_metres() {
        let roads = Layer::Roads.tile();
        assert_eq!(planar_uv([10.0, 0.02, -5.0], [0.0, 1.0, 0.0], roads), [2.0, -1.0]);
        let wall = planar_uv([3.0, 6.4, 0.0], [0.0, 0.0, 1.0], Layer::FacadePlain.tile());
        assert_eq!(wall, [0.5, -2.0]);
        assert_eq!(planar_uv([1.0, 1.0, 1.0], [0.0, 1.0, 0.0], None), [0.0, 0.0]);
    }

    #[test]
    fn wall_uv_runs_along_edge_and_up() {
        let mut m = MeshSet::default();
        m.wall(Layer::FacadePlain, [0.0, 0.0], [12.0, 0.0], 0.0, 3.2, [1.0; 3], [1.0; 3]);
        let uvs: Vec<Uv> = m.layers[&Layer::FacadePlain].iter().flat_map(|t| t.v.map(|v| v.uv)).collect();
        assert!(uvs.contains(&[2.0, 0.0]) && uvs.contains(&[0.0, -1.0]));
    }

    #[test]
    fn shapes_are_ccw() {
        assert!(game_world::geometry::signed_area(&circle(0.0, 0.0, 1.0, 12)) > 0.0);
        let r = oriented_rect(5.0, 5.0, 2.0, 1.0, 0.7);
        assert!((game_world::geometry::signed_area(&r) - 8.0).abs() < 1e-9);
        assert!(Layer::Roads.in_lod1() && !Layer::Props.in_lod1());
    }
}
