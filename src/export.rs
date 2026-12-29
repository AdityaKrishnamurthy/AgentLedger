//! The shareable usage card: a 1200x630 PNG (the size social sites preview),
//! also placed on the clipboard. Drawn strip by strip like the window and
//! streamed straight into the PNG encoder, so exporting stays light too.

use crate::canvas::{alpha, font, Canvas, Font, CENTER, LEFT, R, RIGHT};
use crate::fmt;
use crate::model::Provider;
use crate::theme::th;
use std::io::Write;
use std::path::Path;
#[cfg(target_os = "windows")]
use windows_sys::Win32::Foundation::{GlobalFree, HANDLE, HWND};

pub struct Card {
    pub range: String,
    pub scope: String,
    pub tokens: u64,
    pub cost: f64,
    pub sessions: usize,
    pub folders: usize,
    pub active_days: u32,
    pub agents: Vec<(Provider, u64, f64)>,
    pub models: Vec<(String, u64)>,
    pub bars: Vec<[u64; crate::model::PROVIDERS]>,
    pub show_cost: bool,
}

/// Builds the card from a derived view, keeping only the agents in `shown`.
pub fn card_from(
    d: &crate::derive::Derived,
    sessions: &[crate::model::Session],
    scope: String,
    shown: &[Provider],
    show_cost: bool,
    show_models: bool,
) -> Card {
    let keep = |p: Provider| shown.contains(&p);
    let mut per = [(0u64, 0f64); crate::model::PROVIDERS];
    let mut folders = std::collections::HashSet::new();
    let mut days = std::collections::HashSet::new();
    let mut count = 0;
    for r in &d.rows {
        let s = &sessions[r.idx];
        if !keep(s.provider) {
            continue;
        }
        count += 1;
        folders.insert(s.folder.as_str());
        per[s.provider.index()].0 += r.usage.total();
        per[s.provider.index()].1 += r.cost;
        for b in &s.buckets {
            if b.day >= d.from && b.day <= d.to && b.usage.total() > 0 {
                days.insert(b.day);
            }
        }
    }
    let mut agents: Vec<(Provider, u64, f64)> = Provider::ALL
        .iter()
        .filter(|p| keep(**p) && per[p.index()].0 > 0)
        .map(|p| (*p, per[p.index()].0, per[p.index()].1))
        .collect();
    agents.sort_by_key(|a| std::cmp::Reverse(a.1));
    let mut models: Vec<(String, u64)> = Vec::new();
    if show_models {
        for m in d.models.iter().filter(|m| keep(m.provider)) {
            let name = fmt::model(&m.model);
            match models.iter_mut().find(|x| x.0 == name) {
                Some(x) => x.1 += m.usage.total(),
                None => models.push((name, m.usage.total())),
            }
        }
        models.sort_by_key(|a| std::cmp::Reverse(a.1));
        models.truncate(3);
    }
    Card {
        range: if d.from == d.to {
            crate::time::fmt_day(d.from)
        } else {
            format!(
                "{} – {}",
                crate::time::fmt_day(d.from),
                crate::time::fmt_day(d.to)
            )
        },
        scope,
        tokens: agents.iter().map(|a| a.1).sum(),
        cost: agents.iter().map(|a| a.2).sum(),
        sessions: count,
        folders: folders.len(),
        active_days: days.len() as u32,
        agents,
        models,
        bars: d
            .bars
            .iter()
            .map(|b| {
                let mut t = b.tokens;
                for p in Provider::ALL {
                    if !keep(p) {
                        t[p.index()] = 0;
                    }
                }
                t
            })
            .collect(),
        show_cost,
    }
}

pub const W: i32 = 1200;
pub const H: i32 = 630;
/// The card is laid out in 1200x630 units and rendered at twice that, so it
/// stays sharp on high-DPI screens and when social sites downscale it.
pub const ZOOM: i32 = 2;

struct Fonts {
    hero: Font,
    unit: Font,
    lead: Font,
    lead_sb: Font,
    stat: Font,
    name: Font,
    body: Font,
    small: Font,
    cap: Font,
}

impl Fonts {
    fn new(z: f32) -> Fonts {
        let f = crate::canvas::faces();
        Fonts {
            hero: font(104.0 * z, 600, f.display),
            unit: font(32.0 * z, 400, f.display),
            lead: font(28.0 * z, 400, f.display),
            lead_sb: font(28.0 * z, 600, f.display),
            stat: font(30.0 * z, 600, f.display),
            name: font(20.0 * z, 600, f.text),
            body: font(18.0 * z, 400, f.text),
            small: font(15.0 * z, 400, f.text),
            cap: font(13.0 * z, 600, f.small),
        }
    }
}

fn draw(c: &mut Canvas, f: &Fonts, card: &Card) {
    c.fill(R::new(0, 0, W, H), th().bg);
    // Soft glows in the leading agent's colour and the accent.
    let lead = card
        .agents
        .iter()
        .max_by_key(|a| a.1)
        .map_or(th().accent, |a| a.0.color());
    c.glow(W - 120, 0, 560, lead, 0.26);
    c.glow(40, H + 40, 440, th().accent, 0.16);

    // Brand row.
    let m = R::new(56, 44, 38, 38);
    c.rrect(m, 10.0, th().mark);
    for (i, (hh, col)) in [(11, 0xFF5E92F0), (19, 0xFF3FBF94), (26, 0xFFE08A5E)]
        .iter()
        .enumerate()
    {
        let x = m.x + 8 + i as i32 * 8;
        c.rrect(R::new(x, m.bottom() - 6 - hh, 6, *hh), 2.0, *col);
    }
    c.text(
        "Agent Ledger",
        R::new(106, 44, 300, 38),
        f.name,
        th().text,
        LEFT,
    );
    c.text(
        &format!("{} · {}", card.scope, card.range),
        R::new(560, 44, W - 616, 38),
        f.body,
        th().dim,
        RIGHT,
    );

    // Headline.
    let hero = fmt::tokens(card.tokens);
    let hw = c.measure(&hero, f.hero);
    c.text(
        &hero,
        R::new(50, 108, hw + 10, 130),
        f.hero,
        th().text,
        LEFT,
    );
    c.text(
        "tokens",
        R::new(50 + hw + 18, 172, 200, 46),
        f.unit,
        th().dim,
        LEFT,
    );
    if card.show_cost {
        let lw = c.measure("≈ ", f.lead);
        let cost = fmt::cost(card.cost);
        let cw = c.measure(&cost, f.lead_sb);
        c.text("≈ ", R::new(56, 238, lw + 2, 40), f.lead, th().dim, LEFT);
        c.text(
            &cost,
            R::new(56 + lw, 238, cw + 4, 40),
            f.lead_sb,
            th().good,
            LEFT,
        );
        c.text(
            "at API list prices",
            R::new(56 + lw + cw + 10, 238, 400, 40),
            f.lead,
            th().dim,
            LEFT,
        );
    } else {
        let n = card.agents.len();
        let line = format!(
            "across {}",
            if n == 1 {
                "1 agent".to_string()
            } else {
                format!("{n} agents")
            }
        );
        c.text(&line, R::new(56, 238, 600, 40), f.lead, th().dim, LEFT);
    }

    // Stats.
    let avg = if card.active_days > 0 {
        card.tokens / card.active_days as u64
    } else {
        0
    };
    let stats = [
        (fmt::group(card.sessions as u64), "sessions"),
        (fmt::group(card.folders as u64), "folders"),
        (card.active_days.to_string(), "active days"),
        (fmt::tokens(avg), "per active day"),
    ];
    for (i, (v, l)) in stats.iter().enumerate() {
        let x = 56 + i as i32 * 148;
        c.text(v, R::new(x, 306, 140, 40), f.stat, th().text, LEFT);
        c.text(l, R::new(x, 346, 140, 22), f.small, th().faint, LEFT);
    }

    // By agent.
    let rx = 700;
    let rw = W - 56 - rx;
    c.text("BY AGENT", R::new(rx, 112, rw, 18), f.cap, th().faint, LEFT);
    let total: u64 = card.agents.iter().map(|a| a.1).sum::<u64>().max(1);
    let mut y = 136;
    for (p, t, cost) in card.agents.iter().take(4) {
        c.circle(rx + 6, y + 14, 6, p.color());
        c.text(
            p.label(),
            R::new(rx + 22, y, 220, 28),
            f.body,
            th().text,
            LEFT,
        );
        let v = if card.show_cost {
            format!("{} · {}", fmt::tokens(*t), fmt::cost(*cost))
        } else {
            fmt::tokens(*t)
        };
        c.text(
            &v,
            R::new(rx + 200, y, rw - 200, 28),
            f.body,
            th().dim,
            RIGHT,
        );
        c.rrect(R::new(rx, y + 34, rw, 6), 3.0, alpha(th().line, 255));
        let fw = ((*t as f64 / total as f64) * rw as f64).round().max(6.0) as i32;
        c.rrect(R::new(rx, y + 34, fw, 6), 3.0, p.color());
        y += 58;
    }
    if card.agents.is_empty() {
        c.text(
            "No token activity in this range",
            R::new(rx, y, rw, 28),
            f.body,
            th().faint,
            LEFT,
        );
        y += 40;
    }
    if !card.models.is_empty() && y < 350 {
        c.text(
            "TOP MODELS",
            R::new(rx, y + 6, rw, 18),
            f.cap,
            th().faint,
            LEFT,
        );
        y += 30;
        for (m, t) in card.models.iter().take(((396 - y) / 24).max(0) as usize) {
            c.text(m, R::new(rx, y, rw - 110, 24), f.small, th().dim, LEFT);
            c.text(
                &fmt::tokens(*t),
                R::new(rx + rw - 110, y, 110, 24),
                f.small,
                th().faint,
                RIGHT,
            );
            y += 24;
        }
    }

    // Activity.
    let plot = R::new(56, 410, W - 112, 140);
    c.fill(R::new(plot.x, plot.bottom(), plot.w, 1), th().line);
    let max = card
        .bars
        .iter()
        .map(|b| b.iter().sum::<u64>())
        .max()
        .unwrap_or(0);
    if max > 0 {
        let n = card.bars.len() as f32;
        let slot = plot.w as f32 / n;
        let bw = ((slot * 0.66).round() as i32).clamp(2, 26);
        for (i, b) in card.bars.iter().enumerate() {
            let t: u64 = b.iter().sum();
            if t == 0 {
                continue;
            }
            let x = plot.x + (i as f32 * slot + (slot - bw as f32) / 2.0) as i32;
            let full = ((t as f64 / max as f64) * plot.h as f64).round().max(3.0) as i32;
            let segs: Vec<(u32, u64)> = Provider::ALL
                .iter()
                .filter(|p| b[p.index()] > 0)
                .map(|p| (p.color(), b[p.index()]))
                .collect();
            if let Some((col, _)) = segs.last() {
                c.rrect(
                    R::new(x, plot.bottom() - full, bw, full),
                    (bw as f32 / 2.0).min(4.0),
                    *col,
                );
            }
            let mut yb = plot.bottom();
            for (col, v) in segs.iter().take(segs.len().saturating_sub(1)) {
                let hseg = ((*v as f64 / t as f64) * full as f64).round().max(1.0) as i32;
                c.fill(R::new(x, yb - hseg, bw, hseg), *col);
                yb -= hseg;
            }
        }
    } else {
        c.text("No activity", plot, f.body, th().faint, CENTER);
    }
    let today = crate::time::fmt_day(crate::time::today());
    c.text(
        &format!("Estimated from local session logs · {today}"),
        R::new(56, 570, 700, 24),
        f.small,
        th().faint,
        LEFT,
    );
    let names: Vec<&str> = card.agents.iter().map(|a| a.0.label()).collect();
    c.text(
        &names.join(" · "),
        R::new(560, 570, W - 616, 24),
        f.small,
        th().faint,
        RIGHT,
    );
}

#[cfg(target_os = "windows")]
type Clipboard = HWND;
#[cfg(target_os = "linux")]
type Clipboard<'a> = &'a gtk::gdk::Display;

/// Writes the PNG; with a window handle, also copies the image to the clipboard.
pub fn save(path: &Path, card: &Card, clipboard: Option<Clipboard>) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    use windows_sys::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_RGB};
    #[cfg(target_os = "windows")]
    use windows_sys::Win32::System::DataExchange::*;
    #[cfg(target_os = "windows")]
    use windows_sys::Win32::System::Memory::*;

    let fonts = Fonts::new(ZOOM as f32);
    let mut c = Canvas::new();
    c.zoom = ZOOM;
    let (pw, ph) = (W * ZOOM, H * ZOOM);
    let strip = 64;
    c.ensure(pw, strip);

    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), pw as u32, ph as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    let mut stream = writer.stream_writer().map_err(|e| e.to_string())?;

    // A bottom-up 24-bit DIB for the clipboard, filled as rows are drawn.
    #[cfg(target_os = "windows")]
    let stride = (pw * 3 + 3) & !3;
    #[cfg(target_os = "windows")]
    let hdr = std::mem::size_of::<BITMAPINFOHEADER>();
    #[cfg(target_os = "windows")]
    let dib_len = hdr + (stride * ph) as usize;
    #[cfg(target_os = "windows")]
    let hmem = if clipboard.is_some() {
        unsafe { GlobalAlloc(GMEM_MOVEABLE, dib_len) }
    } else {
        std::ptr::null_mut()
    };
    #[cfg(target_os = "windows")]
    let dib = if hmem.is_null() {
        std::ptr::null_mut()
    } else {
        unsafe { GlobalLock(hmem) as *mut u8 }
    };
    #[cfg(target_os = "windows")]
    if !dib.is_null() {
        let mut bih: BITMAPINFOHEADER = unsafe { std::mem::zeroed() };
        bih.biSize = hdr as u32;
        bih.biWidth = pw;
        bih.biHeight = ph;
        bih.biPlanes = 1;
        bih.biBitCount = 24;
        bih.biCompression = BI_RGB;
        bih.biSizeImage = (stride * ph) as u32;
        unsafe { std::ptr::copy_nonoverlapping(&bih as *const _ as *const u8, dib, hdr) };
    }

    let mut rgb = vec![0u8; (pw * 3) as usize];
    let mut y0 = 0;
    while y0 < ph {
        let sh = strip.min(ph - y0);
        c.begin(y0, sh);
        draw(&mut c, &fonts, card);
        for row in 0..sh {
            let px = c.row(row);
            for (i, p) in px.iter().enumerate() {
                rgb[i * 3] = (p >> 16) as u8;
                rgb[i * 3 + 1] = (p >> 8) as u8;
                rgb[i * 3 + 2] = *p as u8;
            }
            stream.write_all(&rgb).map_err(|e| e.to_string())?;
            #[cfg(target_os = "windows")]
            if !dib.is_null() {
                let dst_row = (ph - 1 - (y0 + row)) as usize;
                unsafe {
                    let dst = dib.add(hdr + dst_row * stride as usize);
                    for (i, p) in px.iter().enumerate() {
                        *dst.add(i * 3) = *p as u8;
                        *dst.add(i * 3 + 1) = (p >> 8) as u8;
                        *dst.add(i * 3 + 2) = (p >> 16) as u8;
                    }
                }
            }
        }
        y0 += sh;
    }
    stream.finish().map_err(|e| e.to_string())?;
    writer.finish().map_err(|error| error.to_string())?;

    #[cfg(target_os = "windows")]
    if !dib.is_null() {
        unsafe {
            GlobalUnlock(hmem);
            if OpenClipboard(clipboard.unwrap_or(std::ptr::null_mut())) != 0 {
                EmptyClipboard();
                if SetClipboardData(8, hmem as HANDLE).is_null() {
                    GlobalFree(hmem);
                }
                CloseClipboard();
            } else {
                GlobalFree(hmem);
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(display) = clipboard {
            let image =
                gtk::gdk_pixbuf::Pixbuf::from_file(path).map_err(|error| error.to_string())?;
            gtk::Clipboard::for_display(display, &gtk::gdk::SELECTION_CLIPBOARD).set_image(&image);
        }
    }
    Ok(())
}
