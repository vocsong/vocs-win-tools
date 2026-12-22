//! Program icons as textures. Drawn as a neutral placeholder until they are read.

use super::theme::{Palette, glyph};
use super::widgets::glyph_at;
use crate::model::files::Files;
use crate::sys::icons::IconImage;
use eframe::egui::{
    Color32, ColorImage, Context, Painter, Rect, TextureHandle, TextureOptions,
    emath::GuiRounding as _, pos2,
};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Default)]
pub struct Icons {
    small: HashMap<Arc<str>, Option<TextureHandle>>,
    large: HashMap<Arc<str>, Option<TextureHandle>>,
}

impl Icons {
    /// Paints the icon of the program at `path` into `rect`.
    pub fn paint(
        &mut self,
        painter: &Painter,
        rect: Rect,
        files: &Files,
        path: Option<&Arc<str>>,
        p: &Palette,
        faded: bool,
    ) {
        let large = rect.width() > 24.0;
        let known = if large { &mut self.large } else { &mut self.small };
        let texture = path.and_then(|path| {
            if let Some(known) = known.get(path) {
                return known.clone();
            }
            let source = if large { &files.large_icons } else { &files.icons };
            let image = source.get(path)?;
            let texture = image.map(|i| upload(painter.ctx(), path, &i));
            known.insert(path.clone(), texture.clone());
            texture
        });
        match texture {
            Some(t) => {
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                // On whole pixels, or it turns blurry.
                let min = rect.min.round_to_pixels(painter.pixels_per_point());
                let tint = if faded { Color32::from_white_alpha(110) } else { Color32::WHITE };
                painter.image(t.id(), Rect::from_min_size(min, rect.size()), uv, tint);
            }
            None => {
                let size = rect.width() * 0.8;
                glyph_at(painter, rect.center(), glyph::PROGRAM, size, p.faint);
            }
        }
    }
}

fn upload(ctx: &Context, path: &str, image: &IconImage) -> TextureHandle {
    let pixels = ColorImage::from_rgba_unmultiplied(image.size, &image.rgba);
    ctx.load_texture(path, pixels, TextureOptions::LINEAR)
}
