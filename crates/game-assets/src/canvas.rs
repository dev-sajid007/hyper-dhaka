//! Tileable canvases, noise and encoders. Every texture is authored in
//! metres: a canvas maps a `width_m × height_m` patch of surface onto its
//! pixels, and all noise wraps at the canvas edges so the texture tiles.

pub type Rgb = [f32; 3];

/// Integer hash → [0, 1).
pub fn hash2(x: i64, y: i64, seed: u32) -> f32 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ u64::from(seed).wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    (h >> 40) as f32 / (1u64 << 24) as f32
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Value noise on a lattice of `period` cells that wraps exactly.
pub fn value_noise(u: f32, v: f32, period: i64, seed: u32) -> f32 {
    let (x, y) = (u * period as f32, v * period as f32);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (smooth(x - x0), smooth(y - y0));
    let (ix, iy) = (x0 as i64, y0 as i64);
    let w = |a: i64| a.rem_euclid(period);
    let h = |a: i64, b: i64| hash2(w(a), w(b), seed);
    let a = h(ix, iy) + (h(ix + 1, iy) - h(ix, iy)) * fx;
    let b = h(ix, iy + 1) + (h(ix + 1, iy + 1) - h(ix, iy + 1)) * fx;
    a + (b - a) * fy
}

/// Anisotropic value noise: `px × py` lattice cells over the unit square.
pub fn value_noise2(u: f32, v: f32, px: i64, py: i64, seed: u32) -> f32 {
    let (x, y) = (u * px as f32, v * py as f32);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (smooth(x - x0), smooth(y - y0));
    let (ix, iy) = (x0 as i64, y0 as i64);
    let h = |a: i64, b: i64| hash2(a.rem_euclid(px), b.rem_euclid(py), seed);
    let a = h(ix, iy) + (h(ix + 1, iy) - h(ix, iy)) * fx;
    let b = h(ix, iy + 1) + (h(ix + 1, iy + 1) - h(ix, iy + 1)) * fx;
    a + (b - a) * fy
}

/// Fractal noise in [0, 1], tileable over the unit square.
pub fn fbm(u: f32, v: f32, base_period: i64, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut amp, mut norm, mut period) = (0.0, 0.5, 0.0, base_period);
    for o in 0..octaves {
        sum += value_noise(u, v, period, seed.wrapping_add(o * 101)) * amp;
        norm += amp;
        amp *= 0.5;
        period *= 2;
    }
    sum / norm
}

pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

pub fn scale(c: Rgb, k: f32) -> Rgb {
    [c[0] * k, c[1] * k, c[2] * k]
}

/// A colour + height canvas covering `width_m × height_m` metres.
/// Row 0 is the top of the patch (glTF UV v = 0).
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub width_m: f32,
    pub height_m: f32,
    pub color: Vec<Rgb>,
    pub height: Vec<f32>,
}

impl Canvas {
    pub fn new(w: usize, h: usize, width_m: f32, height_m: f32, base: Rgb) -> Self {
        Self { w, h, width_m, height_m, color: vec![base; w * h], height: vec![0.0; w * h] }
    }

    /// Visit every pixel with its centre in metres `(x, y_up)` measured from
    /// the patch's left edge and bottom edge, and its UV in [0, 1).
    pub fn each(&mut self, mut f: impl FnMut(Px) -> (Rgb, f32)) {
        for row in 0..self.h {
            for col in 0..self.w {
                let u = (col as f32 + 0.5) / self.w as f32;
                let v = (row as f32 + 0.5) / self.h as f32;
                let i = row * self.w + col;
                let px = Px {
                    x: u * self.width_m,
                    y: (1.0 - v) * self.height_m,
                    u,
                    v,
                    color: self.color[i],
                    height: self.height[i],
                };
                let (c, h) = f(px);
                self.color[i] = c;
                self.height[i] = h;
            }
        }
    }

    /// Fill an axis-aligned rectangle given in metres (x from left, y up from bottom).
    pub fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, mut f: impl FnMut(Px) -> (Rgb, f32)) {
        self.each(|p| if p.x >= x0 && p.x < x1 && p.y >= y0 && p.y < y1 { f(p) } else { (p.color, p.height) });
    }

    pub fn png_rgb(&self) -> Vec<u8> {
        let data: Vec<u8> = self.color.iter().flat_map(|c| c.map(srgb8)).collect();
        encode_png(self.w, self.h, &data)
    }

    /// Tangent-space normal map (OpenGL / glTF convention, +Y up the texture).
    pub fn png_normal(&self, strength: f32) -> Vec<u8> {
        let (w, h) = (self.w, self.h);
        let at = |c: usize, r: usize| self.height[r * w + c];
        // Height is in metres; convert slope per pixel.
        let mpp_x = self.width_m / w as f32;
        let mpp_y = self.height_m / h as f32;
        let mut data = Vec::with_capacity(w * h * 3);
        for r in 0..h {
            for c in 0..w {
                let (l, rr) = ((c + w - 1) % w, (c + 1) % w);
                let (up, dn) = ((r + h - 1) % h, (r + 1) % h);
                let dhdx = (at(rr, r) - at(l, r)) / (2.0 * mpp_x);
                // Rows grow downwards; "up the texture" is −row.
                let dhdy = (at(c, up) - at(c, dn)) / (2.0 * mpp_y);
                let n = [-dhdx * strength, -dhdy * strength, 1.0];
                let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                for c in n {
                    data.push(((c / len * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8);
                }
            }
        }
        encode_png(w, h, &data)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Px {
    /// Metres from the left edge.
    pub x: f32,
    /// Metres up from the bottom edge.
    pub y: f32,
    pub u: f32,
    pub v: f32,
    pub color: Rgb,
    pub height: f32,
}

fn srgb8(linear_authored: f32) -> u8 {
    // Colours are authored directly in sRGB space; just quantise.
    (linear_authored.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub fn encode_png(w: usize, h: usize, rgb: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w as u32, h as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Best);
        let mut writer = enc.write_header().expect("png header");
        writer.write_image_data(rgb).expect("png data");
    }
    out
}

/// Radiance RGBE (.hdr) with new-style RLE scanlines (literal runs only),
/// which is what Babylon's HDR loader expects.
pub fn encode_hdr(w: usize, h: usize, rgb: &[[f32; 3]]) -> Vec<u8> {
    assert!((8..0x8000).contains(&w), "RLE scanlines need 8 ≤ width < 32768");
    let mut out = format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\nEXPOSURE=1.0\n\n-Y {h} +X {w}\n").into_bytes();
    let mut scan = vec![[0u8; 4]; w];
    for r in 0..h {
        for (c, px) in scan.iter_mut().enumerate() {
            *px = rgbe(rgb[r * w + c]);
        }
        out.extend_from_slice(&[2, 2, (w >> 8) as u8, (w & 0xff) as u8]);
        for ch in 0..4 {
            let mut i = 0;
            while i < w {
                let n = (w - i).min(128);
                out.push(n as u8);
                out.extend(scan[i..i + n].iter().map(|p| p[ch]));
                i += n;
            }
        }
    }
    out
}

pub fn rgbe(c: [f32; 3]) -> [u8; 4] {
    let m = c[0].max(c[1]).max(c[2]);
    if m < 1e-32 {
        return [0, 0, 0, 0];
    }
    // m = f × 2^e with f ∈ [0.5, 1).
    let e = m.log2().floor() as i32 + 1;
    let k = 256.0 / 2f32.powi(e);
    [(c[0] * k) as u8, (c[1] * k) as u8, (c[2] * k) as u8, (e + 128) as u8]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_tiles_seamlessly() {
        for i in 0..20 {
            let v = i as f32 / 20.0;
            assert!((fbm(0.0, v, 4, 3, 9) - fbm(1.0, v, 4, 3, 9)).abs() < 1e-5);
            assert!((fbm(v, 0.0, 4, 3, 9) - fbm(v, 1.0, 4, 3, 9)).abs() < 1e-5);
        }
        let n = fbm(0.37, 0.61, 4, 5, 1);
        assert!((0.0..=1.0).contains(&n));
    }

    #[test]
    fn rgbe_round_trip() {
        for c in [[1.0, 0.5, 0.25], [20.0, 18.0, 15.0], [0.01, 0.02, 0.03]] {
            let p = rgbe(c);
            let f = 2f32.powi(i32::from(p[3]) - 128 - 8);
            for k in 0..3 {
                let back = (f32::from(p[k]) + 0.5) * f;
                assert!((back - c[k]).abs() / c[k].max(1e-3) < 0.02, "{c:?} → {p:?}");
            }
        }
        assert_eq!(rgbe([0.0, 0.0, 0.0]), [0, 0, 0, 0]);
    }

    #[test]
    fn hdr_header_and_scanlines() {
        let img = vec![[0.5, 0.5, 0.5]; 16 * 2];
        let hdr = encode_hdr(16, 2, &img);
        let text = String::from_utf8_lossy(&hdr[..60]);
        assert!(text.starts_with("#?RADIANCE") && text.contains("-Y 2 +X 16"));
        let body = hdr.windows(4).position(|w| w == [2, 2, 0, 16]).expect("RLE scanline marker");
        // 4 marker bytes + 4 channels × (1 count + 16 literals), twice.
        assert_eq!(hdr.len() - body, 2 * (4 + 4 * 17));
    }

    #[test]
    fn png_is_valid() {
        let c = Canvas::new(8, 4, 1.0, 1.0, [0.5, 0.25, 1.0]);
        let png = c.png_rgb();
        assert_eq!(&png[1..4], b"PNG");
        let n = c.png_normal(1.0);
        assert_eq!(&n[1..4], b"PNG");
    }
}
