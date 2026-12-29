//! Writes a compiled resource file (.res) holding the app icon, which the
//! MSVC linker takes directly, so building needs no resource compiler.
use std::path::Path;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

pub fn write_icon_res(out: &Path) {
    let mut res = Vec::new();
    // A .res file opens with an empty entry.
    entry(&mut res, 0, 0, 0, 0, &[]);
    let mut group = Vec::new();
    group.extend(0u16.to_le_bytes());
    group.extend(1u16.to_le_bytes());
    group.extend((SIZES.len() as u16).to_le_bytes());
    for (i, &s) in SIZES.iter().enumerate() {
        let px = crate::icon::pixels(s);
        let data = if s >= 256 { png(&px, s) } else { dib(&px, s) };
        let id = (i + 1) as u16;
        entry(&mut res, RT_ICON, id, 0x1010, 0x0409, &data);
        let dim = if s >= 256 { 0 } else { s as u8 };
        group.extend([dim, dim, 0, 0]);
        group.extend(1u16.to_le_bytes());
        group.extend(32u16.to_le_bytes());
        group.extend((data.len() as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
    }
    entry(&mut res, RT_GROUP_ICON, 1, 0x1030, 0x0409, &group);
    std::fs::write(out, res).expect("write icon.res");
}

fn entry(res: &mut Vec<u8>, kind: u16, name: u16, flags: u16, lang: u16, data: &[u8]) {
    res.extend((data.len() as u32).to_le_bytes());
    res.extend(32u32.to_le_bytes()); // header size
    res.extend([0xFF, 0xFF]);
    res.extend(kind.to_le_bytes());
    res.extend([0xFF, 0xFF]);
    res.extend(name.to_le_bytes());
    res.extend(0u32.to_le_bytes()); // data version
    res.extend(flags.to_le_bytes());
    res.extend(lang.to_le_bytes());
    res.extend(0u32.to_le_bytes()); // version
    res.extend(0u32.to_le_bytes()); // characteristics
    res.extend(data);
    res.resize(res.len().next_multiple_of(4), 0);
}

/// An icon image as a bottom-up 32-bit DIB with an empty AND mask (alpha does the work).
fn dib(px: &[u32], s: u32) -> Vec<u8> {
    let mut d = Vec::new();
    for v in [40u32, s, s * 2] {
        d.extend(v.to_le_bytes());
    }
    d.extend(1u16.to_le_bytes());
    d.extend(32u16.to_le_bytes());
    d.extend([0u8; 24]);
    for y in (0..s).rev() {
        for x in 0..s {
            d.extend(px[(y * s + x) as usize].to_le_bytes()); // B, G, R, A
        }
    }
    let mask_row = s.div_ceil(32) * 4;
    d.resize(d.len() + (mask_row * s) as usize, 0);
    d
}

fn png(px: &[u32], s: u32) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, s, s);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().expect("png header");
        let rgba: Vec<u8> = px
            .iter()
            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, (p >> 24) as u8])
            .collect();
        w.write_image_data(&rgba).expect("png data");
    }
    out
}
