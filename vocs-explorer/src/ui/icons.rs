//! A sign for every kind of file, and small pictures as soon as they are loaded.

use super::theme::{self, Palette, glyph};
use super::widgets::glyph_at;
use crate::model::entry::{Entry, Kind};
use crate::sys::thumbs::{Job, Thumbs, Want};
use crate::sys::wic::Pixels;
use eframe::egui::{
    Color32, ColorImage, Context, CornerRadius, Painter, Rect, Shape, TextureHandle,
    TextureOptions, emath::GuiRounding as _, epaint::RectShape, pos2, vec2,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

pub fn glyph_of(kind: Kind) -> &'static str {
    match kind {
        Kind::Folder => glyph::FOLDER_FULL,
        Kind::Picture => glyph::PICTURES,
        Kind::Video => glyph::VIDEOS,
        Kind::Audio => glyph::MUSIC,
        Kind::Pdf | Kind::Document | Kind::Text => glyph::PAPER,
        Kind::Sheet => glyph::SHEET,
        Kind::Slides => glyph::SLIDES,
        Kind::Code => glyph::CODE,
        Kind::Data => glyph::DATA,
        Kind::Archive => glyph::ARCHIVE,
        Kind::Program => glyph::PROGRAM,
        Kind::Shortcut => glyph::LINK,
        Kind::Font => glyph::FONT,
        Kind::Model => glyph::MODEL,
        Kind::Other => glyph::FILE,
    }
}

pub fn color_of(kind: Kind, p: &Palette) -> Color32 {
    match kind {
        Kind::Folder | Kind::Document | Kind::Code => p.blue,
        Kind::Picture | Kind::Font => p.purple,
        Kind::Video => p.pink,
        Kind::Audio | Kind::Slides => p.orange,
        Kind::Pdf => p.critical,
        Kind::Sheet | Kind::Model => p.green,
        Kind::Archive => p.warning,
        _ => p.dim,
    }
}

pub fn upload(ctx: &Context, name: &str, pixels: &Pixels) -> TextureHandle {
    let image = ColorImage::from_rgba_premultiplied(pixels.size, &pixels.rgba);
    // Made smaller on the screen most of the time, which needs the average of many pixels.
    let options =
        TextureOptions::LINEAR.with_mipmap_mode(Some(eframe::egui::TextureFilter::Linear));
    ctx.load_texture(name, image, options)
}

struct Known {
    texture: Option<TextureHandle>,
    used: u64,
}

pub struct Icons {
    thumbs: Thumbs,
    known: HashMap<Job, Known>,
    asked: HashMap<Job, u64>,
}

/// Tiles that fit on a few screens, in bytes. Large ones take up much more than small ones.
const MOST: usize = 128 << 20;

impl Icons {
    pub fn new(ctx: &Context) -> Self {
        let ctx = ctx.clone();
        let wake = Arc::new(move || ctx.request_repaint());
        Self { thumbs: Thumbs::new(wake), known: HashMap::new(), asked: HashMap::new() }
    }

    /// After going somewhere else.
    pub fn forget(&mut self) {
        self.thumbs.forget();
        self.asked.clear();
    }

    pub fn poll(&mut self, ctx: &Context) {
        let now = ctx.cumulative_frame_nr();
        while let Some((job, pixels)) = self.thumbs.next() {
            self.asked.remove(&job);
            let texture = pixels.map(|p| upload(ctx, &job.path.to_string_lossy(), &p));
            self.known.insert(job, Known { texture, used: now });
        }
        // Those that have none take up a little too.
        let weight = |k: &Known| 200 + k.texture.as_ref().map_or(0, TextureHandle::byte_size);
        if self.known.values().map(weight).sum::<usize>() > MOST {
            let mut ages: Vec<(u64, usize)> =
                self.known.values().map(|k| (k.used, weight(k))).collect();
            ages.sort_unstable_by_key(|(used, _)| std::cmp::Reverse(*used));
            // Down to half, so that this is not done again for every single tile.
            let mut all = 0;
            let oldest = ages.iter().find(|(_, w)| {
                all += w;
                all > MOST / 2
            });
            let oldest = oldest.map_or(0, |(used, _)| *used);
            // Never what is on the screen, or it would be loaded again and again.
            self.known.retain(|_, k| k.used > oldest || k.used + 2 >= now);
        }
    }

    /// `None` while it is loading or if there is none.
    pub fn picture(
        &mut self,
        ctx: &Context,
        path: PathBuf,
        e: &Entry,
        size: u32,
        want: Want,
    ) -> Option<TextureHandle> {
        let want = if e.is_offline() { Want::Known } else { want };
        let job = Job { path, modified: e.modified, size, want };
        let now = ctx.cumulative_frame_nr();
        if let Some(known) = self.known.get_mut(&job) {
            known.used = now;
            return known.texture.clone();
        }
        // Asked for again now and then, as the oldest wishes are dropped when there are too many.
        let again =
            self.asked.get(&job).is_none_or(|at| now > at + 60 && !self.thumbs.is_waiting(&job));
        if again {
            self.asked.insert(job.clone(), now);
            self.thumbs.ask(job);
        }
        None
    }

    /// The sign of a file in a list. Programs and shortcuts show their own icon.
    pub fn small(
        &mut self,
        painter: &Painter,
        rect: Rect,
        e: &Entry,
        path: impl FnOnce() -> PathBuf,
        p: &Palette,
        faded: bool,
    ) {
        let strength = if faded { 0.45 } else { 1.0 };
        if matches!(e.kind, Kind::Program | Kind::Shortcut) {
            let ppp = painter.pixels_per_point();
            let size = (rect.width() * ppp).round() as u32;
            if let Some(t) = self.picture(painter.ctx(), path(), e, size, Want::Icon) {
                let min = rect.min.round_to_pixels(ppp);
                let rect = Rect::from_min_size(min, rect.size());
                painter.image(t.id(), rect, whole(), Color32::WHITE.gamma_multiply(strength));
                return;
            }
        }
        let color = color_of(e.kind, p).gamma_multiply(strength);
        glyph_at(painter, rect.center(), glyph_of(e.kind), rect.width(), color);
    }
}

pub fn whole() -> Rect {
    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))
}

/// As large as it can be inside `rect`, in its own shape, with round corners.
pub fn fitted(
    painter: &Painter,
    rect: Rect,
    t: &TextureHandle,
    radius: f32,
    tint: Color32,
) -> Rect {
    let size = t.resolution_vec2();
    let scale = (rect.width() / size.x).min(rect.height() / size.y);
    // Small icons are not blown up until they are only blocks.
    let scale = scale.min(2.0 / painter.pixels_per_point().max(0.5));
    let place = Rect::from_center_size(rect.center(), vec2(size.x * scale, size.y * scale));
    let place = place.round_to_pixels(painter.pixels_per_point());
    let shape = RectShape::filled(place, CornerRadius::same(radius as u8), tint);
    painter.add(Shape::Rect(shape.with_texture(t.id(), whole())));
    place
}

pub fn large_sign(painter: &Painter, rect: Rect, e: &Entry, p: &Palette, faded: bool) {
    let size = (rect.width().min(rect.height()) * 0.5).min(72.0);
    let color = color_of(e.kind, p).gamma_multiply(if faded { 0.45 } else { 1.0 });
    painter.text(
        rect.center(),
        eframe::egui::Align2::CENTER_CENTER,
        glyph_of(e.kind),
        theme::icon_font(size),
        color,
    );
}
