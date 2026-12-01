//! Procedural hazy Dhaka sky as an equirectangular HDR, plus the matching
//! sun parameters for the directional light.
//!
//! Equirect convention (Babylon `HDRCubeTexture`, right-handed scene): the
//! image centre column looks along −Z; u grows towards +X... we parameterise
//! by azimuth φ = 2π(u − 0.5) with direction (sin φ cos θ, sin θ, −cos φ cos θ)
//! and verify the sun lands where the light points in the browser.

use serde::Serialize;

pub const WIDTH: usize = 1024;
pub const HEIGHT: usize = 512;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SkyInfo {
    /// Direction the sunlight travels (from the sun towards the ground), unit.
    pub sun_direction: [f32; 3],
    /// Linear sun colour for the directional light.
    pub sun_color: [f32; 3],
    pub sun_intensity: f32,
    /// sRGB haze colour at the horizon, for fog and clear colour.
    pub horizon_color: [f32; 3],
}

fn norm(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / l, v[1] / l, v[2] / l]
}

pub fn info() -> SkyInfo {
    // Late-morning sun from the south-east (+X east, +Z south), ~48° high.
    SkyInfo {
        sun_direction: norm([-0.45, -0.78, -0.43]),
        sun_color: [1.0, 0.93, 0.82],
        sun_intensity: 3.2,
        horizon_color: [0.78, 0.8, 0.8],
    }
}

pub fn direction(u: f32, v: f32) -> [f32; 3] {
    let phi = (u - 0.5) * std::f32::consts::TAU;
    let theta = (0.5 - v) * std::f32::consts::PI;
    [phi.sin() * theta.cos(), theta.sin(), -phi.cos() * theta.cos()]
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Linear HDR radiance for a view direction.
pub fn radiance(d: [f32; 3], sky: &SkyInfo) -> [f32; 3] {
    let to_sun = [-sky.sun_direction[0], -sky.sun_direction[1], -sky.sun_direction[2]];
    let cos_sun = (d[0] * to_sun[0] + d[1] * to_sun[1] + d[2] * to_sun[2]).clamp(-1.0, 1.0);
    let zenith = [0.24, 0.38, 0.62];
    let haze = [0.72, 0.74, 0.74];
    let ground = [0.22, 0.2, 0.18];
    let mut c = if d[1] >= 0.0 {
        // Thick haze near the horizon fading to a dusty blue zenith.
        lerp3(haze, zenith, d[1].powf(0.55))
    } else {
        lerp3(haze, ground, (-d[1] * 6.0).min(1.0))
    };
    // Forward-scattering glow around the sun (warm, wide) and halo (tight).
    let glow = cos_sun.max(0.0).powf(6.0) * 0.45 + cos_sun.max(0.0).powf(64.0) * 1.2;
    c = [c[0] + glow * 1.0, c[1] + glow * 0.88, c[2] + glow * 0.7];
    // Sun disk (~0.6°), kept moderate so IBL prefiltering stays clean.
    if cos_sun > (0.6_f32).to_radians().cos() {
        c = [24.0, 22.0, 19.0];
    }
    c
}

pub fn render() -> Vec<[f32; 3]> {
    let sky = info();
    let mut px = Vec::with_capacity(WIDTH * HEIGHT);
    for r in 0..HEIGHT {
        for col in 0..WIDTH {
            let u = (col as f32 + 0.5) / WIDTH as f32;
            let v = (r as f32 + 0.5) / HEIGHT as f32;
            px.push(radiance(direction(u, v), &sky));
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions_are_unit_and_oriented() {
        let up = direction(0.5, 0.0);
        assert!(up[1] > 0.99);
        let front = direction(0.5, 0.5);
        assert!((front[2] + 1.0).abs() < 1e-5, "centre column looks along −Z");
        let right = direction(0.75, 0.5);
        assert!((right[0] - 1.0).abs() < 1e-5, "u = 0.75 looks along +X");
    }

    #[test]
    fn sun_is_brightest_and_sky_brighter_than_ground() {
        let sky = info();
        let to_sun = sky.sun_direction.map(|c| -c);
        let at_sun = radiance(to_sun, &sky);
        assert!(at_sun[0] > 10.0);
        let up = radiance([0.0, 1.0, 0.0], &sky);
        let down = radiance([0.0, -1.0, 0.0], &sky);
        assert!(up.iter().sum::<f32>() > down.iter().sum::<f32>());
        assert!(sky.sun_direction[1] < -0.5, "sun is above the horizon");
    }
}
