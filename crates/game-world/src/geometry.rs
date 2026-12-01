//! 2D polygon helpers on the XZ plane, shared by the importer (render and
//! collision generation) and the server (collider construction).
//!
//! Orientation: a polygon is counter-clockwise when its signed area, computed
//! with x as the first axis and z as the second, is positive.

pub type P2 = [f64; 2];

pub fn signed_area(poly: &[P2]) -> f64 {
    let n = poly.len();
    let mut a = 0.0;
    for i in 0..n {
        let p = poly[i];
        let q = poly[(i + 1) % n];
        a += p[0] * q[1] - q[0] * p[1];
    }
    a * 0.5
}

pub fn centroid(poly: &[P2]) -> P2 {
    let a = signed_area(poly);
    if a.abs() < 1e-9 {
        let n = poly.len().max(1) as f64;
        let s = poly.iter().fold([0.0, 0.0], |s, p| [s[0] + p[0], s[1] + p[1]]);
        return [s[0] / n, s[1] / n];
    }
    let n = poly.len();
    let (mut cx, mut cz) = (0.0, 0.0);
    for i in 0..n {
        let p = poly[i];
        let q = poly[(i + 1) % n];
        let cross = p[0] * q[1] - q[0] * p[1];
        cx += (p[0] + q[0]) * cross;
        cz += (p[1] + q[1]) * cross;
    }
    [cx / (6.0 * a), cz / (6.0 * a)]
}

/// Remove consecutive near-duplicate and collinear points; closes nothing.
pub fn simplify(poly: &[P2], eps: f64) -> Vec<P2> {
    let mut out: Vec<P2> = Vec::with_capacity(poly.len());
    for &p in poly {
        if out.last().is_none_or(|q| dist(*q, p) > eps) {
            out.push(p);
        }
    }
    while out.len() > 1 && dist(out[0], *out.last().unwrap()) <= eps {
        out.pop();
    }
    // Drop collinear vertices.
    let mut changed = true;
    while changed && out.len() > 3 {
        changed = false;
        let n = out.len();
        for i in 0..n {
            let a = out[(i + n - 1) % n];
            let b = out[i];
            let c = out[(i + 1) % n];
            if cross(a, b, c).abs() < eps * dist(a, c).max(eps) {
                out.remove(i);
                changed = true;
                break;
            }
        }
    }
    out
}

/// Counter-clockwise copy of `poly`.
pub fn ensure_ccw(mut poly: Vec<P2>) -> Vec<P2> {
    if signed_area(&poly) < 0.0 {
        poly.reverse();
    }
    poly
}

pub fn dist(a: P2, b: P2) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// z-component of (b − a) × (c − a); positive when a→b→c turns left (CCW).
pub fn cross(a: P2, b: P2, c: P2) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

pub fn point_in_polygon(p: P2, poly: &[P2]) -> bool {
    let mut inside = false;
    let n = poly.len();
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Closest point on segment ab to p.
pub fn closest_on_segment(p: P2, a: P2, b: P2) -> P2 {
    let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dz * dz;
    if len2 < 1e-18 {
        return a;
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dz) / len2).clamp(0.0, 1.0);
    [a[0] + dx * t, a[1] + dz * t]
}

/// Distance from p to the polygon boundary (0 on the boundary; not signed).
pub fn distance_to_boundary(p: P2, poly: &[P2]) -> f64 {
    let n = poly.len();
    (0..n).map(|i| dist(p, closest_on_segment(p, poly[i], poly[(i + 1) % n]))).fold(f64::INFINITY, f64::min)
}

/// True when segments ab and cd properly cross (touching endpoints don't count).
pub fn segments_cross(a: P2, b: P2, c: P2, d: P2) -> bool {
    let (d1, d2) = (cross(c, d, a), cross(c, d, b));
    let (d3, d4) = (cross(a, b, c), cross(a, b, d));
    d1 * d2 < 0.0 && d3 * d4 < 0.0
}

/// A simple polygon: at least 3 distinct vertices and no two non-adjacent
/// edges cross.
pub fn is_simple(poly: &[P2]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if dist(a, b) < 1e-9 {
            return false;
        }
        for j in (i + 2)..n {
            if i == 0 && j == n - 1 {
                continue; // adjacent through the closing edge
            }
            if segments_cross(a, b, poly[j], poly[(j + 1) % n]) {
                return false;
            }
        }
    }
    true
}

/// Convex hull (Andrew's monotone chain), counter-clockwise.
pub fn convex_hull(points: &[P2]) -> Vec<P2> {
    let mut pts: Vec<P2> = points.to_vec();
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    pts.dedup_by(|a, b| dist(*a, *b) < 1e-12);
    if pts.len() < 3 {
        return pts;
    }
    let mut lower: Vec<P2> = Vec::new();
    for &p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<P2> = Vec::new();
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

fn point_in_triangle(p: P2, a: P2, b: P2, c: P2) -> bool {
    cross(a, b, p) >= 0.0 && cross(b, c, p) >= 0.0 && cross(c, a, p) >= 0.0
}

/// Ear-clipping triangulation of a simple CCW polygon. Returns index
/// triples into `poly`, each CCW. Falls back to a fan if the polygon is
/// degenerate (self-intersecting input from mapping errors).
pub fn triangulate(poly: &[P2]) -> Vec<[usize; 3]> {
    let n = poly.len();
    if n < 3 {
        return Vec::new();
    }
    let mut idx: Vec<usize> = (0..n).collect();
    if signed_area(poly) < 0.0 {
        idx.reverse();
    }
    let mut out = Vec::with_capacity(n - 2);
    let mut guard = 0;
    while idx.len() > 3 && guard < n * n {
        guard += 1;
        let m = idx.len();
        let mut clipped = false;
        for i in 0..m {
            let (ia, ib, ic) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            let (a, b, c) = (poly[ia], poly[ib], poly[ic]);
            if cross(a, b, c) <= 1e-12 {
                continue; // reflex or degenerate
            }
            let contains = idx.iter().any(|&j| j != ia && j != ib && j != ic && point_in_triangle(poly[j], a, b, c));
            if contains {
                continue;
            }
            out.push([ia, ib, ic]);
            idx.remove(i);
            clipped = true;
            break;
        }
        if !clipped {
            // Degenerate input: fan the remainder.
            for k in 1..idx.len() - 1 {
                out.push([idx[0], idx[k], idx[k + 1]]);
            }
            return out;
        }
    }
    if idx.len() == 3 {
        out.push([idx[0], idx[1], idx[2]]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tri_area(poly: &[P2], t: &[usize; 3]) -> f64 {
        cross(poly[t[0]], poly[t[1]], poly[t[2]]) * 0.5
    }

    #[test]
    fn area_and_orientation() {
        let sq = vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]];
        assert_eq!(signed_area(&sq), 4.0);
        let cw: Vec<P2> = sq.iter().rev().copied().collect();
        assert_eq!(signed_area(&cw), -4.0);
        assert_eq!(signed_area(&ensure_ccw(cw)), 4.0);
        assert_eq!(centroid(&sq), [1.0, 1.0]);
    }

    #[test]
    fn triangulates_concave_polygon_preserving_area() {
        // L-shape.
        let l = vec![[0.0, 0.0], [4.0, 0.0], [4.0, 1.0], [1.0, 1.0], [1.0, 3.0], [0.0, 3.0]];
        let tris = triangulate(&l);
        assert_eq!(tris.len(), 4);
        let sum: f64 = tris.iter().map(|t| tri_area(&l, t)).sum();
        assert!((sum - signed_area(&l)).abs() < 1e-9);
        assert!(tris.iter().all(|t| tri_area(&l, t) > 0.0));
        // Clockwise input yields CCW triangles too.
        let cw: Vec<P2> = l.iter().rev().copied().collect();
        assert!(triangulate(&cw).iter().all(|t| tri_area(&cw, t) > 0.0));
    }

    #[test]
    fn simplify_drops_duplicates_and_collinear() {
        let p = vec![[0.0, 0.0], [1.0, 0.0], [2.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0], [0.0, 0.0]];
        assert_eq!(simplify(&p, 1e-6), vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]]);
    }

    #[test]
    fn simple_polygons_and_hulls() {
        let sq = vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]];
        assert!(is_simple(&sq));
        let bowtie = vec![[0.0, 0.0], [2.0, 2.0], [2.0, 0.0], [0.0, 2.0]];
        assert!(!is_simple(&bowtie));
        let hull = convex_hull(&bowtie);
        assert!(is_simple(&hull) && signed_area(&hull) > 0.0);
        assert!((signed_area(&hull) - 4.0).abs() < 1e-12);
        let l = vec![[0.0, 0.0], [4.0, 0.0], [4.0, 1.0], [1.0, 1.0], [1.0, 3.0], [0.0, 3.0]];
        assert!(is_simple(&l));
        assert_eq!(convex_hull(&l).len(), 5);
        assert!(!is_simple(&[[0.0, 0.0], [1.0, 0.0]]));
    }

    #[test]
    fn containment_and_distance() {
        let sq = vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]];
        assert!(point_in_polygon([1.0, 1.0], &sq));
        assert!(!point_in_polygon([3.0, 1.0], &sq));
        assert!((distance_to_boundary([3.0, 1.0], &sq) - 1.0).abs() < 1e-12);
        assert!((distance_to_boundary([1.0, 0.5], &sq) - 0.5).abs() < 1e-12);
    }
}
