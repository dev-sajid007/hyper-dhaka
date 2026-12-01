//! Procedural surface textures. Colours are authored in sRGB. Plaster and
//! sign areas are near-white so per-building vertex colours tint them.

use game_world::surfaces::{self, Tile};

use crate::canvas::{fbm, hash2, mix, scale, value_noise, value_noise2, Canvas, Px, Rgb};

pub struct Texture {
    pub tile: Tile,
    pub canvas: Canvas,
    /// Normal-map strength, or `None` for colour only.
    pub normal: Option<f32>,
}

fn canvas(tile: Tile, w: usize, h: usize, base: Rgb) -> Canvas {
    Canvas::new(w, h, tile.width as f32, tile.height as f32, base)
}

/// Downward rain streaks: anisotropic noise, long in Y.
fn streaks(p: &Px, seed: u32) -> f32 {
    value_noise2(p.u, p.v, 96, 3, seed) * 0.6 + value_noise2(p.u, p.v, 24, 2, seed + 1) * 0.4
}

fn plaster(p: &Px, seed: u32) -> (Rgb, f32) {
    let n = fbm(p.u, p.v, 8, 5, seed);
    let grime = 1.0 - 0.16 * streaks(p, seed + 7) - 0.08 * n;
    // Plaster grain as height.
    let grain = value_noise(p.u, p.v, 128, seed + 3) * 0.0015;
    (scale([0.93, 0.92, 0.89], grime), grain)
}

/// Window with frame, glass, steel grille and sill, inside bay [bx, bx+3).
fn window(c: &mut Canvas, bx: f32, seed: u32) {
    let (x0, x1, y0, y1) = (bx + 0.7, bx + 2.3, 0.9, 2.25);
    // Sill.
    c.rect(x0 - 0.08, y0 - 0.06, x1 + 0.08, y0, |p| {
        (scale([0.86, 0.85, 0.82], 0.95 + 0.05 * fbm(p.u, p.v, 32, 2, seed)), 0.04)
    });
    // Frame.
    c.rect(x0, y0, x1, y1, |_| ([0.8, 0.8, 0.78], 0.01));
    // Glass: darker at the bottom, sky reflection at the top.
    let (gx0, gx1, gy0, gy1) = (x0 + 0.06, x1 - 0.06, y0 + 0.06, y1 - 0.06);
    c.rect(gx0, gy0, gx1, gy1, |p| {
        let t = (p.y - gy0) / (gy1 - gy0);
        let refl = 0.08 * fbm(p.u, p.v, 16, 3, seed + 11);
        (mix([0.13, 0.16, 0.2], [0.36, 0.42, 0.48], t * 0.8 + refl), -0.06)
    });
    // Mullion splitting the window in two.
    let mx = (x0 + x1) / 2.0;
    c.rect(mx - 0.03, gy0, mx + 0.03, gy1, |_| ([0.78, 0.78, 0.76], 0.0));
    // Steel security grille: verticals every 12 cm, two horizontals.
    c.each(|p| {
        let inside = p.x >= x0 && p.x < x1 && p.y >= y0 && p.y < y1;
        if !inside {
            return (p.color, p.height);
        }
        let vx = ((p.x - x0) / 0.12).fract() < 0.16;
        let hy = (p.y - 1.35).abs() < 0.012 || (p.y - 1.85).abs() < 0.012;
        if vx || hy {
            ([0.13, 0.13, 0.14], 0.025)
        } else {
            (p.color, p.height)
        }
    });
}

fn slab_band(c: &mut Canvas, seed: u32) {
    // Floor slab edge at the bottom of each storey.
    c.rect(0.0, 0.0, c.width_m, 0.14, |p| (scale([0.84, 0.83, 0.8], 0.93 + 0.07 * fbm(p.u, p.v, 32, 2, seed)), 0.03));
}

pub fn facade_residential() -> Texture {
    let tile = surfaces::FACADE_RESIDENTIAL;
    let mut c = canvas(tile, 512, 256, [1.0; 3]);
    c.each(|p| plaster(&p, 1));
    slab_band(&mut c, 2);
    window(&mut c, 0.0, 3);
    window(&mut c, 3.0, 4);
    // Split AC unit under the second window.
    c.rect(4.75, 0.42, 5.6, 0.86, |p| {
        let fins = ((p.y - 0.42) / 0.035).fract() < 0.35 && p.x > 5.05;
        (if fins { [0.62, 0.62, 0.6] } else { [0.85, 0.85, 0.82] }, 0.2)
    });
    // Rust drip under the AC.
    c.rect(5.1, 0.14, 5.25, 0.42, |p| (mix(p.color, [0.55, 0.42, 0.3], 0.35 * (1.0 - (0.42 - p.y) / 0.28)), p.height));
    Texture { tile, canvas: c, normal: Some(3.0) }
}

pub fn facade_shop() -> Texture {
    let tile = surfaces::FACADE_SHOP;
    let mut c = canvas(tile, 1024, 256, [1.0; 3]);
    c.each(|p| plaster(&p, 21));
    let signs: [Rgb; 4] = [[0.82, 0.16, 0.14], [0.1, 0.48, 0.28], [0.14, 0.32, 0.66], [0.92, 0.72, 0.1]];
    for bay in 0..4 {
        let bx = bay as f32 * 3.0;
        // Rolling shutter with corrugation.
        c.rect(bx + 0.25, 0.0, bx + 2.75, 2.45, |p| {
            let rib = ((p.y / 0.07) * std::f32::consts::TAU).sin();
            let dirt = 0.85 + 0.15 * fbm(p.u, p.v, 32, 3, 31 + bay);
            (scale([0.58, 0.6, 0.61], dirt * (0.93 + 0.07 * rib)), 0.004 * rib - 0.03)
        });
        // Bottom rail and lock.
        c.rect(bx + 0.25, 0.0, bx + 2.75, 0.08, |_| ([0.3, 0.31, 0.32], -0.01));
        c.rect(bx + 1.42, 0.1, bx + 1.58, 0.22, |_| ([0.2, 0.2, 0.2], 0.0));
        // Sign board with pseudo-lettering.
        let sign = signs[bay as usize];
        c.rect(bx + 0.15, 2.55, bx + 2.85, 3.08, |p| {
            let cell_x = ((p.x - bx - 0.35) / 0.16).floor() as i64;
            let in_text = p.x > bx + 0.35 && p.x < bx + 2.65 && p.y > 2.66 && p.y < 2.97;
            let glyph = hash2(cell_x, i64::from(bay), 77) > 0.25 && ((p.x - bx - 0.35) / 0.16).fract() < 0.72;
            let stroke = value_noise2(p.u, p.v, 512, 8, 5 + bay) > 0.45;
            if in_text && glyph && stroke {
                ([0.97, 0.96, 0.92], 0.06)
            } else {
                (scale(sign, 0.9 + 0.1 * fbm(p.u, p.v, 16, 2, 9)), 0.05)
            }
        });
    }
    slab_band(&mut c, 22);
    Texture { tile, canvas: c, normal: Some(3.0) }
}

pub fn facade_office() -> Texture {
    let tile = surfaces::FACADE_OFFICE;
    let mut c = canvas(tile, 512, 256, [1.0; 3]);
    c.each(|p| {
        if p.y < 0.9 {
            (scale([0.62, 0.64, 0.67], 0.92 + 0.08 * fbm(p.u, p.v, 16, 3, 41)), 0.0)
        } else {
            let t = (p.y - 0.9) / 2.2;
            let refl = fbm(p.u, p.v, 6, 4, 42);
            (mix([0.12, 0.2, 0.24], [0.42, 0.52, 0.58], t * 0.6 + refl * 0.4), -0.02)
        }
    });
    c.each(|p| {
        let mull = (p.x / 1.5).fract() < 0.04 || (p.x / 1.5).fract() > 0.96;
        let transom = (p.y - 0.9).abs() < 0.04 || p.y > 3.1;
        if mull || transom {
            ([0.7, 0.72, 0.74], 0.03)
        } else {
            (p.color, p.height)
        }
    });
    Texture { tile, canvas: c, normal: Some(2.0) }
}

pub fn facade_plain() -> Texture {
    let tile = surfaces::FACADE_PLAIN;
    let mut c = canvas(tile, 512, 256, [1.0; 3]);
    c.each(|p| {
        let n = fbm(p.u, p.v, 6, 5, 51);
        let joint = (p.y - 1.2).abs() < 0.01 || (p.y - 2.4).abs() < 0.01 || (p.x / 2.4).fract() < 0.004;
        let tie = ((p.x / 0.6).fract() - 0.5).abs() < 0.02 && ((p.y / 0.6).fract() - 0.5).abs() < 0.03;
        let base = scale([0.72, 0.71, 0.68], 0.82 + 0.18 * n - 0.1 * streaks(&p, 52));
        if joint || tie {
            (scale(base, 0.7), -0.01)
        } else {
            (base, 0.002 * n)
        }
    });
    Texture { tile, canvas: c, normal: Some(2.0) }
}

/// Dark crack lines from the zero crossings of a noise field.
fn crack(p: &Px, period: i64, seed: u32, width: f32) -> f32 {
    let n = fbm(p.u, p.v, period, 4, seed) - 0.5;
    (1.0 - (n.abs() / width)).clamp(0.0, 1.0)
}

pub fn roof() -> Texture {
    let tile = surfaces::ROOF;
    let mut c = canvas(tile, 512, 512, [1.0; 3]);
    c.each(|p| {
        let n = fbm(p.u, p.v, 6, 5, 61);
        let moss = (fbm(p.u, p.v, 4, 4, 62) - 0.62).max(0.0) * 3.0;
        let k = crack(&p, 5, 63, 0.012);
        let base = mix(scale([0.74, 0.73, 0.7], 0.8 + 0.25 * n), [0.36, 0.38, 0.3], moss);
        (scale(base, 1.0 - 0.45 * k), 0.003 * n - 0.004 * k)
    });
    Texture { tile, canvas: c, normal: Some(2.0) }
}

pub fn asphalt() -> Texture {
    let tile = surfaces::ASPHALT;
    let mut c = canvas(tile, 512, 512, [1.0; 3]);
    c.each(|p| {
        let n = fbm(p.u, p.v, 8, 5, 71);
        let patch = (fbm(p.u, p.v, 3, 3, 72) - 0.6).max(0.0) * 2.0;
        let speck = hash2((p.u * 512.0) as i64, (p.v * 512.0) as i64, 73);
        let k = crack(&p, 4, 74, 0.01);
        let mut col = scale([0.27, 0.27, 0.28], 0.78 + 0.35 * n);
        col = mix(col, [0.17, 0.17, 0.18], patch);
        let mut h = 0.0;
        if speck > 0.93 {
            col = mix(col, [0.5, 0.49, 0.46], (speck - 0.93) * 10.0);
            h += 0.002;
        }
        (scale(col, 1.0 - 0.5 * k), h - 0.004 * k)
    });
    Texture { tile, canvas: c, normal: Some(1.5) }
}

pub fn pavers() -> Texture {
    let tile = surfaces::PAVERS;
    let mut c = canvas(tile, 512, 512, [1.0; 3]);
    c.each(|p| {
        let (cx, cy) = ((p.x / 0.3).floor(), (p.y / 0.3).floor());
        let (fx, fy) = ((p.x / 0.3).fract(), (p.y / 0.3).fract());
        let edge = fx.min(1.0 - fx).min(fy).min(1.0 - fy) * 0.3;
        let grout = edge < 0.008;
        let tone = hash2(cx as i64, cy as i64, 81);
        let dirt = fbm(p.u, p.v, 8, 4, 82);
        let tile_col = mix([0.7, 0.66, 0.6], [0.6, 0.57, 0.53], tone);
        if grout {
            ([0.32, 0.31, 0.29], -0.008)
        } else {
            let bevel = (edge / 0.02).min(1.0);
            (scale(tile_col, 0.82 + 0.2 * dirt), -0.004 * (1.0 - bevel))
        }
    });
    Texture { tile, canvas: c, normal: Some(2.5) }
}

pub fn ground() -> Texture {
    let tile = surfaces::GROUND;
    let mut c = canvas(tile, 512, 512, [1.0; 3]);
    c.each(|p| {
        let n = fbm(p.u, p.v, 6, 5, 91);
        let dark = (fbm(p.u, p.v, 3, 3, 92) - 0.5).max(0.0);
        let tuft = (fbm(p.u, p.v, 12, 3, 93) - 0.68).max(0.0) * 4.0;
        let pebble = hash2((p.u * 512.0) as i64, (p.v * 512.0) as i64, 94) > 0.985;
        let mut col = mix(scale([0.6, 0.55, 0.46], 0.82 + 0.25 * n), [0.42, 0.38, 0.32], dark * 1.5);
        col = mix(col, [0.38, 0.46, 0.26], tuft);
        let mut h = 0.004 * n;
        if pebble {
            col = [0.72, 0.7, 0.66];
            h += 0.004;
        }
        (col, h)
    });
    Texture { tile, canvas: c, normal: Some(2.0) }
}

pub fn grass() -> Texture {
    let tile = surfaces::GRASS;
    let mut c = canvas(tile, 512, 512, [1.0; 3]);
    c.each(|p| {
        let n = fbm(p.u, p.v, 6, 4, 101);
        let blades = value_noise2(p.u, p.v, 256, 64, 102);
        let dry = (fbm(p.u, p.v, 3, 3, 103) - 0.6).max(0.0) * 2.0;
        let col = mix(scale([0.34, 0.5, 0.22], 0.75 + 0.3 * n + 0.15 * blades), [0.58, 0.55, 0.32], dry);
        (col, 0.004 * blades)
    });
    Texture { tile, canvas: c, normal: Some(1.5) }
}

pub fn concrete() -> Texture {
    let tile = surfaces::CONCRETE;
    let mut c = canvas(tile, 512, 512, [1.0; 3]);
    c.each(|p| {
        let n = fbm(p.u, p.v, 6, 5, 111);
        let pores = hash2((p.u * 512.0) as i64, (p.v * 512.0) as i64, 112) > 0.97;
        let col = scale([0.74, 0.73, 0.7], 0.8 + 0.22 * n - 0.08 * streaks(&p, 113));
        if pores {
            (scale(col, 0.75), -0.002)
        } else {
            (col, 0.002 * n)
        }
    });
    Texture { tile, canvas: c, normal: Some(1.5) }
}

pub fn all() -> Vec<Texture> {
    vec![
        facade_residential(),
        facade_shop(),
        facade_office(),
        facade_plain(),
        roof(),
        asphalt(),
        pavers(),
        ground(),
        grass(),
        concrete(),
    ]
}
