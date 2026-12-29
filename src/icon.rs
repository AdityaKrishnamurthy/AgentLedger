//! The app icon: three bars on a rounded dark tile. One drawing shared by the
//! window, the exe's icon resource (via build.rs) and the installer.

const TILE: u32 = 0x1F2430;
/// Gemini blue, Codex green, Claude orange: (left edge, top, colour) as fractions of the size.
const BARS: [(f32, f32, u32); 3] = [
    (0.22, 0.52, 0x5E92F0),
    (0.42, 0.34, 0x3FBF94),
    (0.62, 0.18, 0xE08A5E),
];

fn coverage(x: f32, y: f32, l: f32, t: f32, r: f32, b: f32, rad: f32) -> f32 {
    let dx = (l + rad - x).max(x - (r - rad)).max(0.0);
    let dy = (t + rad - y).max(y - (b - rad)).max(0.0);
    (rad - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0)
}

fn blend(c: u32, base: u32, m: u32) -> u32 {
    let rb = (((c & 0xFF00FF) * m + (base & 0xFF00FF) * (256 - m)) >> 8) & 0xFF00FF;
    let g = (((c & 0xFF00) * m + (base & 0xFF00) * (256 - m)) >> 8) & 0xFF00;
    rb | g
}

/// Top-down 0xAARRGGBB pixels with straight (not premultiplied) alpha.
pub fn pixels(size: u32) -> Vec<u32> {
    let s = size as f32;
    let mut px = vec![0u32; (size * size) as usize];
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let a = coverage(fx, fy, 0.0, 0.0, s, s, s * 0.24);
            if a <= 0.0 {
                continue;
            }
            let mut col = TILE;
            for (bx, top, c) in BARS {
                let l = s * bx;
                let cv = coverage(fx, fy, l, s * top, l + s * 0.16, s * 0.82, s * 0.05);
                if cv > 0.0 {
                    col = blend(c, col, (cv * 256.0) as u32);
                }
            }
            px[(y * size + x) as usize] = col | (((a * 255.0) as u32) << 24);
        }
    }
    px
}
