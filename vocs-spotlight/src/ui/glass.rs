//! Glass: what is behind the window, blurred, bent along the rim like in a thick lens, and with
//! light on its edge.
//!
//! It shows the screen as it was when the window opened. Following it live would mean hiding this
//! window from every screenshot and shared screen.

use super::curve::{self, WINDOW};
use super::theme::{Palette, contrast};
use crate::sys::images::Image;
use eframe::egui::{
    Color32, ColorImage, Context, Mesh, Painter, Pos2, Rect, Shadow, TextureHandle, TextureOptions,
    Vec2, epaint::Vertex, vec2,
};

/// How far in from the edge the glass is curved, and how far it moves the picture at the edge.
const DEPTH: f32 = 20.0;
const BEND: f32 = 26.0;
/// One pixel of the blurred picture stands for this many on the screen.
const COARSE: usize = 8;
/// From the upper left.
const LIGHT: Vec2 = Vec2::new(-0.45, -0.893);
/// Never clearer than this, so that it still looks like one thing.
const CLEAREST: f32 = 0.42;

pub struct Glass {
    clear: TextureHandle,
    soft: TextureHandle,
    /// The part of the screen it shows, in pixels.
    area: Rect,
    /// The brightest and the darkest there is behind it.
    extremes: [Color32; 2],
}

impl Glass {
    pub fn new(ctx: &Context, image: &Image, at: Pos2) -> Self {
        let coarse = blurred(&shrunk(image, COARSE));
        let load = |name: &str, image: &Image| {
            let pixels = ColorImage::from_rgba_premultiplied(image.size, &image.rgba);
            ctx.load_texture(name, pixels, TextureOptions::LINEAR)
        };
        // The coarse picture may stand for a few pixels more than there are.
        Self {
            clear: load("behind", image),
            soft: load("behind, blurred", &coarse),
            area: Rect::from_min_size(at, vec2(image.size[0] as f32, image.size[1] as f32)),
            extremes: extremes(&coarse),
        }
    }

    /// Draws the window without anything in it. `origin` is where the upper left of the native
    /// window is on the screen, in pixels.
    pub fn window(&self, painter: &Painter, rect: Rect, origin: Pos2, p: &Palette) {
        let scale = painter.pixels_per_point();
        let on_screen = |at: Pos2| origin + at.to_vec2() * scale - self.area.min.to_vec2();
        let clear = |at: Pos2| (on_screen(at).to_vec2() / self.area.size()).to_pos2();
        let coarse = {
            let [w, h] = self.soft.resolution();
            vec2(w as f32, h as f32)
        } * COARSE as f32;
        let soft = |at: Pos2| (on_screen(at).to_vec2() / coarse).to_pos2();

        let strength = if p.dark { 120 } else { 60 };
        let color = Color32::from_black_alpha(strength);
        let shadow = Shadow { offset: [0, 10], blur: 32, spread: 0, color };
        painter.add(shadow.as_shape(rect, 24.0));

        // One pixel that fades out, as meshes are not smoothed by themselves.
        let smooth = 1.0 / scale;
        let rim: Vec<f32> = (0..=12).map(|i| DEPTH * i as f32 / 12.0).collect();
        let depths = |inner: &[f32]| [&[-smooth], inner].concat();
        let shown = |depth: f32| if depth < 0.0 { 0.0 } else { 1.0 };

        let mut behind = Sheet::new(rect, &depths(&rim));
        behind.color(|depth, _| Color32::WHITE.gamma_multiply(shown(depth)));
        behind
            .paint(painter, Some(&self.soft), true, |at, depth, out| soft(at - out * bend(depth)));

        // Where it bends most it is clear, as if polished.
        let mut lens = Sheet::new(rect, &depths(&rim));
        lens.color(|depth, _| {
            let near = (1.0 - depth.max(0.0) / DEPTH).clamp(0.0, 1.0);
            Color32::WHITE.gamma_multiply(shown(depth) * near.powf(1.3))
        });
        lens.paint(painter, Some(&self.clear), false, |at, depth, out| {
            clear(at - out * bend(depth))
        });

        let tint = self.tint(p);
        let mut colour = Sheet::new(rect, &depths(&[0.0, 3.0, 10.0]));
        colour.color(|depth, _| {
            let dense = if depth < 1.0 {
                0.35
            } else if depth < 5.0 {
                0.6
            } else {
                1.0
            };
            p.surface.gamma_multiply(shown(depth) * tint * dense)
        });
        colour.paint(painter, None, true, |_, _, _| Pos2::ZERO);

        light(painter, rect, smooth, p);
    }

    /// How dense the glass has to be for the quietest text to stay readable in front of this.
    fn tint(&self, p: &Palette) -> f32 {
        density(p, &self.extremes)
    }
}

fn density(p: &Palette, behind: &[Color32]) -> f32 {
    let readable =
        |tint: f32| behind.iter().all(|b| contrast(p.dim, b.lerp_to_gamma(p.surface, tint)) >= 4.5);
    (0..=20).map(|i| CLEAREST + i as f32 * 0.028).find(|&t| readable(t)).unwrap_or(0.98)
}

/// How far towards the middle to look, this far in from the edge.
fn bend(depth: f32) -> f32 {
    let near = (1.0 - depth.max(0.0) / DEPTH).clamp(0.0, 1.0);
    BEND * near * near
}

/// Light on the edge: bright where it faces the light, and again where it leaves the glass.
fn light(painter: &Painter, rect: Rect, smooth: f32, p: &Palette) {
    let facing = |out: Vec2| {
        let along = out.dot(LIGHT);
        if along > 0.0 { along.powi(2) } else { 0.55 * along.powi(2) }
    };
    let white = |part: f32| Color32::WHITE.gamma_multiply(part.clamp(0.0, 1.0));
    let mut glow = Sheet::new(rect, &[0.0, 5.0, 16.0]);
    glow.color(|depth, out| match depth {
        ..1.0 => white(0.16 * facing(out)),
        1.0..6.0 => white(0.06 * facing(out)),
        _ => Color32::TRANSPARENT,
    });
    glow.paint(painter, None, false, |_, _, _| Pos2::ZERO);

    if !p.dark {
        // White on white would be no edge at all.
        let mut line = Sheet::new(rect, &[-1.0 - smooth, -1.0, 0.0, smooth]);
        line.color(|depth, _| match depth {
            -1.0..=0.0 => p.text.gamma_multiply(0.16),
            _ => Color32::TRANSPARENT,
        });
        line.paint(painter, None, false, |_, _, _| Pos2::ZERO);
    }
    let mut edge = Sheet::new(rect, &[-smooth, 0.0, 0.8, 2.2]);
    edge.color(|depth, out| match depth {
        0.0..1.0 => white(0.14 + 0.62 * facing(out)),
        _ => Color32::TRANSPARENT,
    });
    edge.paint(painter, None, false, |_, _, _| Pos2::ZERO);
}

/// The window as rings, one inside the other, each with its own colour and picture.
struct Sheet {
    /// How deep, and there the points with the way out.
    rings: Vec<(f32, Vec<(Pos2, Vec2)>)>,
    colors: Vec<Vec<Color32>>,
}

impl Sheet {
    fn new(rect: Rect, depths: &[f32]) -> Self {
        let ring =
            |&depth: &f32| (depth, curve::points(rect.shrink(depth), (WINDOW - depth).max(3.0)));
        Self { rings: depths.iter().map(ring).collect(), colors: Vec::new() }
    }

    fn color(&mut self, color: impl Fn(f32, Vec2) -> Color32) {
        let all = self.rings.iter();
        self.colors = all
            .map(|(depth, ring)| ring.iter().map(|&(_, out)| color(*depth, out)).collect())
            .collect();
    }

    /// With `filled`, the last ring is not a hole.
    fn mesh(&self, filled: bool, uv: impl Fn(Pos2, f32, Vec2) -> Pos2) -> Mesh {
        let mut mesh = Mesh::default();
        for ((depth, ring), colors) in self.rings.iter().zip(&self.colors) {
            for (&(pos, out), &color) in ring.iter().zip(colors) {
                mesh.vertices.push(Vertex { pos, uv: uv(pos, *depth, out), color });
            }
        }
        let n = self.rings.first().map_or(0, |r| r.1.len()) as u32;
        for ring in 1..self.rings.len() as u32 {
            for i in 0..n {
                let next = (i + 1) % n;
                let (outer, inner) = ((ring - 1) * n, ring * n);
                mesh.add_triangle(outer + i, outer + next, inner + i);
                mesh.add_triangle(outer + next, inner + next, inner + i);
            }
        }
        if filled {
            let last = (self.rings.len() as u32 - 1) * n;
            for i in 1..n - 1 {
                mesh.add_triangle(last, last + i, last + i + 1);
            }
        }
        mesh
    }

    fn paint(
        &self,
        painter: &Painter,
        texture: Option<&TextureHandle>,
        filled: bool,
        uv: impl Fn(Pos2, f32, Vec2) -> Pos2,
    ) {
        let mut mesh = self.mesh(filled, uv);
        match texture {
            Some(texture) => mesh.texture_id = texture.id(),
            // The one white pixel of the picture with all letters.
            None => mesh.vertices.iter_mut().for_each(|v| v.uv = eframe::egui::epaint::WHITE_UV),
        }
        painter.add(mesh);
    }
}

/// The colours for what is on the glass. Lines and tiles let it through.
pub fn on_glass(p: &Palette) -> Palette {
    Palette {
        dim: p.dim.lerp_to_gamma(p.text, 0.5),
        faint: p.faint.lerp_to_gamma(p.text, 0.6),
        line: p.text.gamma_multiply(0.12),
        page: p.page.gamma_multiply(0.22),
        raised: p.text.gamma_multiply(0.10),
        selected: p.selected.lerp_to_gamma(p.accent, 0.15).gamma_multiply(0.78),
        ..*p
    }
}

/// How large the picture of the screen has to be, before the display scale.
pub fn largest() -> Vec2 {
    use super::size;
    let list = size::BAR + size::ROWS as f32 * size::ROW + 2.0 * size::PAD + size::FOOT;
    vec2(size::WIDTH + size::PREVIEW, list.max(size::SETTINGS))
}

/// Averages of squares.
fn shrunk(image: &Image, by: usize) -> Image {
    let [width, height] = image.size;
    let size = [width.div_ceil(by), height.div_ceil(by)];
    let pixels = image.rgba.as_chunks::<4>().0;
    let mut rgba = Vec::with_capacity(size[0] * size[1] * 4);
    for y in 0..size[1] {
        for x in 0..size[0] {
            let mut sum = [0u32; 3];
            let mut count = 0;
            for row in y * by..((y + 1) * by).min(height) {
                for p in &pixels[row * width + x * by..row * width + ((x + 1) * by).min(width)] {
                    (0..3).for_each(|c| sum[c] += p[c] as u32);
                    count += 1;
                }
            }
            rgba.extend(sum.map(|s| (s / count.max(1)) as u8));
            rgba.push(255);
        }
    }
    Image { size, rgba }
}

/// Soft, and a little more colourful, as glass is.
fn blurred(image: &Image) -> Image {
    const RADIUS: isize = 2;
    const COLOURFUL: f32 = 1.35;
    let [width, height] = image.size.map(|s| s as isize);
    let mut now: Vec<[f32; 3]> =
        image.rgba.as_chunks::<4>().0.iter().map(|p| [p[0], p[1], p[2]].map(f32::from)).collect();
    // Three times an average is close to a real blur.
    for (dx, dy) in [(1, 0), (0, 1)].repeat(3) {
        let old = now.clone();
        for y in 0..height {
            for x in 0..width {
                let mut sum = [0.0; 3];
                for i in -RADIUS..=RADIUS {
                    let at = (y + i * dy).clamp(0, height - 1) * width
                        + (x + i * dx).clamp(0, width - 1);
                    (0..3).for_each(|c| sum[c] += old[at as usize][c]);
                }
                now[(y * width + x) as usize] = sum.map(|s| s / (2 * RADIUS + 1) as f32);
            }
        }
    }
    let rgba = now.into_iter().flat_map(|[r, g, b]| {
        let grey = 0.3 * r + 0.59 * g + 0.11 * b;
        let [r, g, b] = [r, g, b].map(|c| (grey + (c - grey) * COLOURFUL).clamp(0.0, 255.0) as u8);
        [r, g, b, 255]
    });
    Image { size: image.size, rgba: rgba.collect() }
}

/// Close to the brightest and the darkest, but not a single odd spot.
fn extremes(image: &Image) -> [Color32; 2] {
    let mut all: Vec<Color32> =
        image.rgba.as_chunks::<4>().0.iter().map(|p| Color32::from_rgb(p[0], p[1], p[2])).collect();
    all.sort_by_key(|c| 3 * c.r() as u32 + 6 * c.g() as u32 + c.b() as u32);
    let at = |share: usize| all.get(all.len() * share / 100).copied().unwrap_or(Color32::GRAY);
    [at(98), at(2)]
}

#[cfg(test)]
mod tests {
    use super::super::curve::MARGIN;
    use super::super::theme::ALL;
    use super::*;
    use eframe::egui::pos2;

    fn plain(size: [usize; 2], color: [u8; 3]) -> Image {
        let [r, g, b] = color;
        Image { size, rgba: [r, g, b, 255].repeat(size[0] * size[1]) }
    }

    fn over(top: Color32, below: Color32) -> Color32 {
        let left = 1.0 - top.a() as f32 / 255.0;
        let mix = |t: u8, b: u8| (t as f32 + b as f32 * left).round().min(255.0) as u8;
        Color32::from_rgb(mix(top.r(), below.r()), mix(top.g(), below.g()), mix(top.b(), below.b()))
    }

    #[test]
    fn text_stays_readable_whatever_is_behind_it() {
        let behind = [0x000000, 0xffffff, 0x808080, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00];
        for theme in &ALL {
            let p = on_glass(theme);
            for hex in behind {
                let [_, r, g, b] = u32::to_be_bytes(hex);
                let color = Color32::from_rgb(r, g, b);
                let tint = density(&p, &[color]);
                let glass = color.lerp_to_gamma(p.surface, tint);
                let foot = over(p.page, glass);
                let row = over(p.selected, glass);
                for (what, ink, on, least) in [
                    ("text", p.text, glass, 4.5),
                    ("quiet text", p.dim, glass, 4.5),
                    ("quiet text at the foot", p.dim, foot, 4.0),
                    ("a selected row", p.text, row, 4.5),
                    ("quiet text in a selected row", p.dim, row, 4.0),
                ] {
                    let is = contrast(ink, on);
                    assert!(is >= least, "{what} in {} over {hex:06x}: {is:.2}", p.name);
                }
            }
        }
    }

    #[test]
    fn it_is_only_as_dense_as_it_has_to_be() {
        let slate = on_glass(&ALL[0]);
        let over = |c: Color32| density(&slate, &[c]);
        assert!(over(Color32::BLACK) < 0.5, "clear over something dark");
        assert!(over(Color32::WHITE) > 0.6 && over(Color32::WHITE) < 0.9);
    }

    #[test]
    fn blurring_keeps_plain_areas_and_softens_edges() {
        let grey = blurred(&shrunk(&plain([50, 35], [90, 90, 90]), COARSE));
        assert_eq!(grey.size, [7, 5]);
        assert!(grey.rgba.as_chunks::<4>().0.iter().all(|p| p[0].abs_diff(90) <= 1 && p[3] == 255));

        let mut half = plain([40, 10], [0, 0, 0]);
        for (i, p) in half.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            if i % 40 >= 20 {
                *p = [255; 4];
            }
        }
        let soft = blurred(&half);
        let row: Vec<u8> = soft.rgba.as_chunks::<4>().0[..40].iter().map(|p| p[0]).collect();
        assert!(row.is_sorted() && row[0] == 0 && row[39] >= 254);
        assert!((100..155).contains(&row[20]) || (100..155).contains(&row[19]), "{row:?}");
    }

    #[test]
    fn the_rim_bends_inwards_and_the_middle_does_not() {
        assert_eq!((bend(0.0), bend(DEPTH), bend(500.0)), (BEND, 0.0, 0.0));
        let rect = Rect::from_min_size(pos2(MARGIN, MARGIN), vec2(700.0, 58.0));
        let mut sheet = Sheet::new(rect, &[0.0, 5.0, DEPTH]);
        sheet.color(|_, _| Color32::WHITE);
        let mesh = sheet.mesh(true, |at, depth, out| at - out * bend(depth));
        assert!(mesh.is_valid());
        let inside = rect.expand(0.01);
        assert!(mesh.vertices.iter().all(|v| inside.contains(v.pos) && inside.contains(v.uv)));
    }
}
