//! WGS84 ↔ UTM (Transverse Mercator) using Krüger's series to third order
//! in n (Karney 2011 notation), accurate to well under a millimetre within a
//! zone. Northern hemisphere only (false northing 0).

const A: f64 = 6_378_137.0;
const F: f64 = 1.0 / 298.257_223_563;
const K0: f64 = 0.9996;
const FALSE_EASTING: f64 = 500_000.0;

struct Series {
    a_rect: f64,
    alpha: [f64; 3],
    beta: [f64; 3],
    delta: [f64; 3],
    n: f64,
}

fn series() -> Series {
    let n = F / (2.0 - F);
    let (n2, n3) = (n * n, n * n * n);
    Series {
        a_rect: A / (1.0 + n) * (1.0 + n2 / 4.0 + n2 * n2 / 64.0),
        alpha: [n / 2.0 - 2.0 / 3.0 * n2 + 5.0 / 16.0 * n3, 13.0 / 48.0 * n2 - 3.0 / 5.0 * n3, 61.0 / 240.0 * n3],
        beta: [n / 2.0 - 2.0 / 3.0 * n2 + 37.0 / 96.0 * n3, n2 / 48.0 + n3 / 15.0, 17.0 / 480.0 * n3],
        delta: [2.0 * n - 2.0 / 3.0 * n2 - 2.0 * n3, 7.0 / 3.0 * n2 - 8.0 / 5.0 * n3, 56.0 / 15.0 * n3],
        n,
    }
}

pub fn central_meridian(zone: u8) -> f64 {
    -183.0 + 6.0 * f64::from(zone)
}

pub fn zone_for(lon: f64) -> u8 {
    (((lon + 180.0) / 6.0).floor() as i64 + 1).clamp(1, 60) as u8
}

/// (easting, northing) in metres.
pub fn to_utm(lat: f64, lon: f64, zone: u8) -> (f64, f64) {
    let s = series();
    let phi = lat.to_radians();
    let lam = (lon - central_meridian(zone)).to_radians();
    let k = 2.0 * s.n.sqrt() / (1.0 + s.n);
    let t = (phi.sin().atanh() - k * (k * phi.sin()).atanh()).sinh();
    let xi_p = t.atan2(lam.cos());
    let eta_p = (lam.sin() / (1.0 + t * t).sqrt()).atanh();
    let mut xi = xi_p;
    let mut eta = eta_p;
    for (j, a) in s.alpha.iter().enumerate() {
        let m = 2.0 * (j as f64 + 1.0);
        xi += a * (m * xi_p).sin() * (m * eta_p).cosh();
        eta += a * (m * xi_p).cos() * (m * eta_p).sinh();
    }
    (FALSE_EASTING + K0 * s.a_rect * eta, K0 * s.a_rect * xi)
}

/// (lat, lon) in degrees.
pub fn from_utm(easting: f64, northing: f64, zone: u8) -> (f64, f64) {
    let s = series();
    let xi = northing / (K0 * s.a_rect);
    let eta = (easting - FALSE_EASTING) / (K0 * s.a_rect);
    let mut xi_p = xi;
    let mut eta_p = eta;
    for (j, b) in s.beta.iter().enumerate() {
        let m = 2.0 * (j as f64 + 1.0);
        xi_p -= b * (m * xi).sin() * (m * eta).cosh();
        eta_p -= b * (m * xi).cos() * (m * eta).sinh();
    }
    let chi = (xi_p.sin() / eta_p.cosh()).asin();
    let mut phi = chi;
    for (j, d) in s.delta.iter().enumerate() {
        phi += d * (2.0 * (j as f64 + 1.0) * chi).sin();
    }
    let lam = eta_p.sinh().atan2(xi_p.cos());
    (phi.to_degrees(), central_meridian(zone) + lam.to_degrees())
}

/// Local frame anchored at an origin: +X grid east, −Z grid north (UTM grid
/// axes, ≈1° from true north at Mirpur), metres.
#[derive(Debug, Clone, Copy)]
pub struct LocalFrame {
    pub zone: u8,
    pub origin_lat: f64,
    pub origin_lon: f64,
    pub origin_e: f64,
    pub origin_n: f64,
}

impl LocalFrame {
    pub fn new(lat: f64, lon: f64) -> Self {
        let zone = zone_for(lon);
        let (e, n) = to_utm(lat, lon, zone);
        Self { zone, origin_lat: lat, origin_lon: lon, origin_e: e, origin_n: n }
    }

    /// `[x, z]` local metres.
    pub fn project(&self, lat: f64, lon: f64) -> [f64; 2] {
        let (e, n) = to_utm(lat, lon, self.zone);
        [e - self.origin_e, -(n - self.origin_n)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_and_meridian() {
        assert_eq!(zone_for(90.3686), 46);
        assert_eq!(central_meridian(46), 93.0);
    }

    #[test]
    fn central_meridian_on_equator_is_false_origin() {
        let (e, n) = to_utm(0.0, 93.0, 46);
        assert!((e - 500_000.0).abs() < 1e-6 && n.abs() < 1e-6);
    }

    #[test]
    fn round_trip_is_sub_millimetre() {
        for &(lat, lon) in &[(23.807083, 90.368625), (23.0, 90.0), (25.5, 95.9), (0.5, 93.0), (40.0, 91.0)] {
            let (e, n) = to_utm(lat, lon, 46);
            let (lat2, lon2) = from_utm(e, n, 46);
            // 1e-8 degrees ≈ 1 mm.
            assert!((lat - lat2).abs() < 1e-8 && (lon - lon2).abs() < 1e-8, "{lat},{lon} -> {lat2},{lon2}");
        }
    }

    #[test]
    fn local_scale_matches_ellipsoid_radii() {
        // Mirpur-10 is ~2.6° west of the zone's central meridian.
        let (lat, lon) = (23.807083_f64, 90.368625_f64);
        let e2 = F * (2.0 - F);
        let s2 = lat.to_radians().sin().powi(2);
        let m = A * (1.0 - e2) / (1.0 - e2 * s2).powf(1.5); // meridional radius
        let nu = A / (1.0 - e2 * s2).sqrt(); // prime vertical radius
        let d = 1e-4_f64; // degrees (~11 m)
        let (e0, n0) = to_utm(lat, lon, 46);
        let (_, n1) = to_utm(lat + d, lon, 46);
        let (e2_, _) = to_utm(lat, lon + d, 46);
        // Point scale factor off the central meridian: k ≈ k0 (1 + x² / 2R²).
        let x = e0 - FALSE_EASTING;
        let k = K0 * (1.0 + x * x / (2.0 * m * nu));
        let north = n1 - n0;
        let east = e2_ - e0;
        let expect_north = k * m * d.to_radians();
        let expect_east = k * nu * lat.to_radians().cos() * d.to_radians();
        assert!((north / expect_north - 1.0).abs() < 2e-4, "north {north} vs {expect_north}");
        assert!((east / expect_east - 1.0).abs() < 2e-4, "east {east} vs {expect_east}");
        // Sanity: Dhaka sits around E 232 km, N 2633 km in zone 46N.
        assert!((220_000.0..245_000.0).contains(&e0) && (2_620_000.0..2_645_000.0).contains(&n0), "{e0} {n0}");
    }

    #[test]
    fn local_frame_axes() {
        let f = LocalFrame::new(23.807083, 90.368625);
        assert_eq!(f.project(23.807083, 90.368625), [0.0, 0.0]);
        let north = f.project(23.808083, 90.368625);
        let east = f.project(23.807083, 90.369625);
        // Axes follow the UTM grid, which is rotated from true north by the
        // grid convergence γ ≈ Δλ·sin φ ≈ 1.06° here.
        let gamma = (2.631375_f64.to_radians() * 23.807083_f64.to_radians().sin()).tan();
        assert!(north[1] < -100.0, "north should be −Z: {north:?}");
        assert!((north[0] / -north[1] - gamma).abs() < 0.002, "north drift {north:?}");
        assert!(east[0] > 100.0, "east should be +X: {east:?}");
        assert!((east[1] / east[0] - gamma).abs() < 0.002, "east drift {east:?}");
    }
}
