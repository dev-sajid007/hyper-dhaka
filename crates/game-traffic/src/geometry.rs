//! Lane geometry helpers shared by the importer and the tests.

pub type Pt = [f32; 2];

pub fn dist(a: Pt, b: Pt) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Quadratic Bézier from `a` to `b` with control point `c`, `n` segments.
pub fn bezier(a: Pt, c: Pt, b: Pt, n: usize) -> Vec<Pt> {
    (0..=n)
        .map(|k| {
            let t = k as f32 / n as f32;
            let u = 1.0 - t;
            [u * u * a[0] + 2.0 * u * t * c[0] + t * t * b[0], u * u * a[1] + 2.0 * u * t * c[1] + t * t * b[1]]
        })
        .collect()
}

/// Intersection of the lines through `p` with direction `d` and through `q`
/// with direction `e`, if they are not (nearly) parallel.
pub fn line_intersection(p: Pt, d: Pt, q: Pt, e: Pt) -> Option<Pt> {
    let den = d[0] * e[1] - d[1] * e[0];
    if den.abs() < 1e-3 {
        return None;
    }
    let t = ((q[0] - p[0]) * e[1] - (q[1] - p[1]) * e[0]) / den;
    Some([p[0] + d[0] * t, p[1] + d[1] * t])
}

fn seg_dist(a: Pt, b: Pt, p: Pt) -> f32 {
    let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dz * dz;
    let t = if l2 > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dz) / l2).clamp(0.0, 1.0) } else { 0.0 };
    dist([a[0] + dx * t, a[1] + dz * t], p)
}

fn segs_cross(a: Pt, b: Pt, c: Pt, d: Pt) -> bool {
    let o = |p: Pt, q: Pt, r: Pt| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
    let (o1, o2, o3, o4) = (o(a, b, c), o(a, b, d), o(c, d, a), o(c, d, b));
    o1 * o2 < 0.0 && o3 * o4 < 0.0
}

fn seg_seg_dist(a: Pt, b: Pt, c: Pt, d: Pt) -> f32 {
    if segs_cross(a, b, c, d) {
        return 0.0;
    }
    seg_dist(a, b, c).min(seg_dist(a, b, d)).min(seg_dist(c, d, a)).min(seg_dist(c, d, b))
}

/// Smallest distance between two polylines.
pub fn polyline_distance(a: &[Pt], b: &[Pt]) -> f32 {
    let mut best = f32::INFINITY;
    for s in a.windows(2) {
        for t in b.windows(2) {
            best = best.min(seg_seg_dist(s[0], s[1], t[0], t[1]));
        }
    }
    best
}

/// Do two connector paths conflict? They do when they come closer than
/// `clearance` anywhere except where they share a start (cars from the same
/// lane are already ordered by car following). Paths that end together
/// (merge into the same lane) conflict.
pub fn connectors_conflict(a: &[Pt], b: &[Pt], clearance: f32) -> bool {
    let same_start = dist(a[0], b[0]) < 0.5;
    if same_start {
        // Diverging from one lane: only a conflict if they also meet again.
        let same_end = dist(*a.last().unwrap(), *b.last().unwrap()) < 0.5;
        return same_end;
    }
    polyline_distance(a, b) < clearance
}

/// Offset a polyline sideways: positive `off` moves it to the left of the
/// travel direction (left = `[d.z, −d.x]` in map coordinates). Joints use
/// the averaged normal, scaled to keep the lane width on bends.
pub fn offset_polyline(pts: &[Pt], off: f32) -> Vec<Pt> {
    let n = pts.len();
    let dir = |i: usize| {
        let (a, b) = (pts[i], pts[i + 1]);
        let l = dist(a, b).max(1e-6);
        [(b[0] - a[0]) / l, (b[1] - a[1]) / l]
    };
    (0..n)
        .map(|i| {
            let normal = |d: Pt| [d[1], -d[0]];
            let nrm = if i == 0 {
                normal(dir(0))
            } else if i == n - 1 {
                normal(dir(n - 2))
            } else {
                let (a, b) = (normal(dir(i - 1)), normal(dir(i)));
                let m = [a[0] + b[0], a[1] + b[1]];
                let ml = m[0].hypot(m[1]);
                if ml < 1e-3 {
                    a
                } else {
                    let m = [m[0] / ml, m[1] / ml];
                    let cos = (m[0] * a[0] + m[1] * a[1]).max(0.5);
                    [m[0] / cos, m[1] / cos]
                }
            };
            [pts[i][0] + nrm[0] * off, pts[i][1] + nrm[1] * off]
        })
        .collect()
}

/// Polyline length.
pub fn length(pts: &[Pt]) -> f32 {
    pts.windows(2).map(|w| dist(w[0], w[1])).sum()
}

/// Cut `cut_start` metres off the start and `cut_end` off the end.
pub fn trim(pts: &[Pt], cut_start: f32, cut_end: f32) -> Option<Vec<Pt>> {
    let total = length(pts);
    if cut_start + cut_end >= total - 0.5 {
        return None;
    }
    let point_at = |s: f32| {
        let mut acc = 0.0;
        for w in pts.windows(2) {
            let l = dist(w[0], w[1]);
            if acc + l >= s {
                let t = if l > 0.0 { (s - acc) / l } else { 0.0 };
                return ([w[0][0] + (w[1][0] - w[0][0]) * t, w[0][1] + (w[1][1] - w[0][1]) * t], acc + l);
            }
            acc += l;
        }
        (*pts.last().unwrap(), total)
    };
    let (start, _) = point_at(cut_start);
    let (end, _) = point_at(total - cut_end);
    let mut out = vec![start];
    let mut acc = 0.0;
    for w in pts.windows(2) {
        acc += dist(w[0], w[1]);
        if acc > cut_start + 1e-3 && acc < total - cut_end - 1e-3 {
            out.push(w[1]);
        }
    }
    out.push(end);
    out.dedup_by(|a, b| dist(*a, *b) < 1e-3);
    (out.len() >= 2).then_some(out)
}

/// Unit heading of the last / first segment of a polyline.
pub fn end_dir(pts: &[Pt]) -> Pt {
    let (a, b) = (pts[pts.len() - 2], pts[pts.len() - 1]);
    let l = dist(a, b).max(1e-6);
    [(b[0] - a[0]) / l, (b[1] - a[1]) / l]
}

pub fn start_dir(pts: &[Pt]) -> Pt {
    let (a, b) = (pts[0], pts[1]);
    let l = dist(a, b).max(1e-6);
    [(b[0] - a[0]) / l, (b[1] - a[1]) / l]
}

/// Classify a turn from incoming heading `a` to outgoing heading `b`
/// (left-hand traffic map coordinates: x east, z south).
pub fn turn_of(a: Pt, b: Pt) -> game_protocol::Turn {
    // Signed angle; positive = turning left (counter-clockwise seen from above,
    // which in x-east / z-south coordinates is a negative cross product).
    let cross = a[0] * b[1] - a[1] * b[0];
    let dot = a[0] * b[0] + a[1] * b[1];
    let ang = (-cross).atan2(dot);
    if ang.abs() < 0.6 {
        game_protocol::Turn::Straight
    } else if ang.abs() > 2.6 {
        game_protocol::Turn::UTurn
    } else if ang > 0.0 {
        game_protocol::Turn::Left
    } else {
        game_protocol::Turn::Right
    }
}

/// Comfortable speed through a curve: `sqrt(a_lat · R)`, with `R` from the
/// sharpest bend of the polyline over ~3 m windows.
pub fn curve_speed(pts: &[Pt], lat_accel: f32, cap: f32) -> f32 {
    let mut min_r = f32::INFINITY;
    for w in pts.windows(3) {
        let (a, b, c) = (w[0], w[1], w[2]);
        let ab = dist(a, b);
        let bc = dist(b, c);
        let ac = dist(a, c);
        let area2 = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs();
        if area2 > 1e-4 {
            min_r = min_r.min(ab * bc * ac / (2.0 * area2));
        }
    }
    (lat_accel * min_r).sqrt().clamp(2.5, cap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use game_protocol::Turn;

    #[test]
    fn turns_follow_left_hand_geometry() {
        let north = [0.0, -1.0];
        assert_eq!(turn_of(north, [-1.0, 0.0]), Turn::Left, "north then west");
        assert_eq!(turn_of(north, [1.0, 0.0]), Turn::Right, "north then east");
        assert_eq!(turn_of(north, north), Turn::Straight);
        assert_eq!(turn_of(north, [0.0, 1.0]), Turn::UTurn);
    }

    #[test]
    fn offsets_go_left_of_travel() {
        let p = offset_polyline(&[[0.0, 0.0], [0.0, -10.0]], 2.0);
        assert!((p[0][0] + 2.0).abs() < 1e-5, "heading north, left is −x: {p:?}");
    }

    #[test]
    fn trim_and_conflicts() {
        let line = [[0.0, 0.0], [10.0, 0.0], [20.0, 0.0]];
        let t = trim(&line, 3.0, 4.0).unwrap();
        assert!((length(&t) - 13.0).abs() < 1e-4);
        assert!(trim(&line, 10.0, 10.0).is_none());
        let a = [[-5.0, 0.0], [5.0, 0.0]];
        let b = [[0.0, -5.0], [0.0, 5.0]];
        assert!(connectors_conflict(&a, &b, 2.0));
        let far = [[-5.0, 4.0], [5.0, 4.0]];
        assert!(!connectors_conflict(&a, &far, 2.0));
        let diverge = [[-5.0, 0.0], [5.0, 5.0]];
        assert!(!connectors_conflict(&a, &diverge, 2.0));
        let merge = [[0.0, -5.0], [5.0, 0.0]];
        assert!(connectors_conflict(&a, &merge, 2.0), "merging into one lane");
        let curve = bezier([0.0, 0.0], [10.0, 0.0], [10.0, 10.0], 8);
        let v = curve_speed(&curve, 2.5, 20.0);
        assert!(v > 2.5 && v < 8.0, "{v}");
    }
}
