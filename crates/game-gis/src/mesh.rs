//! Triangle soup with flat normals and vertex colours, grouped into named
//! layers (roads, buildings, …). Every primitive is wound counter-clockwise
//! when seen from the side its normal points to (glTF front faces).

// Geometry primitives take explicit corners, heights and colours; bundling
// them into structs would only obscure the call sites.
#![allow(clippy::too_many_arguments)]

use std::collections::BTreeMap;

use game_world::geometry::{triangulate, P2};

pub type V3 = [f32; 3];
pub type Rgb = [f32; 3];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    Ground,
    Roads,
    Markings,
    Sidewalks,
    Buildings,
    Windows,
    Roofs,
    Metro,
    Props,
    Vegetation,
}

impl Layer {
    pub fn name(self) -> &'static str {
        match self {
            Layer::Ground => "ground",
            Layer::Roads => "roads",
            Layer::Markings => "markings",
            Layer::Sidewalks => "sidewalks",
            Layer::Buildings => "buildings",
            Layer::Windows => "windows",
            Layer::Roofs => "roofs",
            Layer::Metro => "metro",
            Layer::Props => "props",
            Layer::Vegetation => "vegetation",
        }
    }
}

/// One triangle with its flat normal and colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tri {
    pub p: [V3; 3],
    pub n: V3,
    pub c: [u8; 4],
    /// Point that decides which chunk the triangle belongs to: the owning
    /// feature's anchor when set (so a building never straddles chunks),
    /// otherwise the triangle's own centroid.
    pub anchor: [f32; 2],
}

impl Tri {
    pub fn centroid_xz(&self) -> [f64; 2] {
        let x = (self.p[0][0] + self.p[1][0] + self.p[2][0]) / 3.0;
        let z = (self.p[0][2] + self.p[1][2] + self.p[2][2]) / 3.0;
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

pub fn rgb8(c: Rgb) -> [u8; 4] {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [q(c[0]), q(c[1]), q(c[2]), 255]
}

pub fn shade(c: Rgb, k: f32) -> Rgb {
    [c[0] * k, c[1] * k, c[2] * k]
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
    pub fn tri(&mut self, layer: Layer, a: V3, b: V3, c: V3, outward: V3, color: Rgb) {
        let n = cross3(sub(b, a), sub(c, a));
        let area2 = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if area2 < 1e-6 {
            return;
        }
        let dot = n[0] * outward[0] + n[1] * outward[1] + n[2] * outward[2];
        let (p, n) = if dot >= 0.0 { ([a, b, c], n) } else { ([a, c, b], [-n[0], -n[1], -n[2]]) };
        let anchor = match self.anchor {
            Some(q) => [q[0] as f32, q[1] as f32],
            None => [(a[0] + b[0] + c[0]) / 3.0, (a[2] + b[2] + c[2]) / 3.0],
        };
        self.layers.entry(layer).or_default().push(Tri { p, n: normalize(n), c: rgb8(color), anchor });
    }

    pub fn quad(&mut self, layer: Layer, a: V3, b: V3, c: V3, d: V3, outward: V3, color: Rgb) {
        self.tri(layer, a, b, c, outward, color);
        self.tri(layer, a, c, d, outward, color);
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

    /// Vertical wall along a CCW footprint edge a→b, facing outwards.
    pub fn wall(&mut self, layer: Layer, a: P2, b: P2, y0: f32, y1: f32, color_bottom: Rgb, color_top: Rgb) {
        let out = [(b[1] - a[1]) as f32, 0.0, -(b[0] - a[0]) as f32];
        let (ax, az, bx, bz) = (a[0] as f32, a[1] as f32, b[0] as f32, b[1] as f32);
        // Two triangles with per-triangle colours give a cheap vertical gradient.
        self.tri(layer, [ax, y0, az], [bx, y0, bz], [bx, y1, bz], out, color_bottom);
        self.tri(layer, [ax, y0, az], [bx, y1, bz], [ax, y1, az], out, color_top);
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
            let v = |p: P2| [p[0] as f32, y0, p[1] as f32];
            for t in triangulate(&fp) {
                self.tri(layer, v(fp[t[0]]), v(fp[t[1]]), v(fp[t[2]]), [0.0, -1.0, 0.0], shade(color, 0.7));
            }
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
        m.prism(Layer::Buildings, Layer::Roofs, &sq, 0.0, 3.0, [1.0; 3], [1.0; 3]);
        for t in &m.layers[&Layer::Buildings] {
            let c = t.centroid_xz();
            let to_out = [c[0] as f32 - 1.0, c[1] as f32 - 1.0];
            assert!(t.n[0] * to_out[0] + t.n[2] * to_out[1] > 0.0, "inward wall normal {:?} at {c:?}", t.n);
        }
        assert!(m.layers[&Layer::Roofs].iter().all(|t| t.n[1] > 0.99));
        assert_eq!(m.triangle_count(), 8 + 2);
    }

    #[test]
    fn shapes_are_ccw() {
        assert!(game_world::geometry::signed_area(&circle(0.0, 0.0, 1.0, 12)) > 0.0);
        let r = oriented_rect(5.0, 5.0, 2.0, 1.0, 0.7);
        assert!((game_world::geometry::signed_area(&r) - 8.0).abs() < 1e-9);
    }
}
