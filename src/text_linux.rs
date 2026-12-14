//! Pango text for the shared software canvas.

use crate::canvas::{CENTER, PATH, R, RIGHT};
use gtk::cairo::Context;
use gtk::pango::{self, Alignment, EllipsizeMode, FontDescription, Layout, Weight, SCALE};
use gtk::prelude::FontMapExt;

#[derive(Clone, Copy)]
pub struct Font {
    pixels: f32,
    weight: i32,
}

impl Font {
    pub fn id(self) -> u32 {
        self.pixels.to_bits() ^ self.weight as u32
    }
}

pub fn font(pixels: f32, weight: i32, _family: &str) -> Font {
    Font { pixels, weight }
}

thread_local! {
    static PANGO: pango::Context = pangocairo::FontMap::default().create_context();
    /// One reused layout and a handful of cached font descriptions: creating
    /// both per label per frame churns the allocator and fragments the heap.
    static LAYOUT: std::cell::RefCell<Layout> =
        std::cell::RefCell::new(PANGO.with(Layout::new));
    static DESCS: std::cell::RefCell<std::collections::HashMap<(u32, i32), FontDescription>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

fn description(font: Font) -> FontDescription {
    DESCS.with(|cache| {
        cache
            .borrow_mut()
            .entry((font.pixels.to_bits(), font.weight))
            .or_insert_with(|| {
                let mut desc = FontDescription::new();
                desc.set_family("sans-serif");
                desc.set_absolute_size(f64::from(font.pixels) * f64::from(SCALE));
                desc.set_weight(match font.weight {
                    600.. => Weight::Semibold,
                    500.. => Weight::Medium,
                    _ => Weight::Normal,
                });
                desc
            })
            .clone()
    })
}

fn layout(text: &str, font: Font) -> Layout {
    let desc = description(font);
    LAYOUT.with(|slot| {
        let layout = slot.borrow();
        layout.set_font_description(Some(&desc));
        // Reset everything `draw` may have set on a previous use.
        layout.set_width(-1);
        layout.set_ellipsize(EllipsizeMode::None);
        layout.set_alignment(Alignment::Left);
        layout.set_single_paragraph_mode(true);
        layout.set_text(text);
        layout.clone()
    })
}

pub fn measure(text: &str, font: Font) -> i32 {
    layout(text, font).pixel_size().0
}

pub fn draw(ctx: &Context, rect: R, clip: R, text: &str, font: Font, color: u32, format: u32) {
    // The clip below must not leak into the caller's (cached) context.
    if ctx.save().is_err() {
        return;
    }
    let layout = layout(text, font);
    layout.set_width(rect.w.saturating_mul(SCALE));
    layout.set_ellipsize(if format == PATH {
        EllipsizeMode::Middle
    } else {
        EllipsizeMode::End
    });
    layout.set_alignment(match format {
        CENTER => Alignment::Center,
        RIGHT => Alignment::Right,
        _ => Alignment::Left,
    });
    let (_, text_height) = layout.pixel_size();
    ctx.rectangle(clip.x.into(), clip.y.into(), clip.w.into(), clip.h.into());
    ctx.clip();
    let channel = |shift| f64::from((color >> shift) & 255u32) / 255.0;
    ctx.set_source_rgba(channel(16), channel(8), channel(0), channel(24));
    ctx.move_to(
        rect.x.into(),
        f64::from(rect.y) + f64::from(rect.h - text_height) / 2.0,
    );
    pangocairo::functions::show_layout(ctx, &layout);
    if let Err(error) = ctx.restore() {
        eprintln!("Couldn't restore Cairo state after text: {error}");
    }
}
