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
}

fn layout(text: &str, font: Font) -> Layout {
    let mut desc = FontDescription::new();
    desc.set_family("sans-serif");
    desc.set_absolute_size(f64::from(font.pixels) * f64::from(SCALE));
    desc.set_weight(match font.weight {
        600.. => Weight::Semibold,
        500.. => Weight::Medium,
        _ => Weight::Normal,
    });
    let layout = PANGO.with(Layout::new);
    layout.set_font_description(Some(&desc));
    layout.set_single_paragraph_mode(true);
    layout.set_text(text);
    layout
}

pub fn measure(text: &str, font: Font) -> i32 {
    layout(text, font).pixel_size().0
}

pub fn draw(ctx: &Context, rect: R, clip: R, text: &str, font: Font, color: u32, format: u32) {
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
}
