//! The shape of the window. Its corners bend more and more towards their middle, where a rounded
//! rectangle starts to bend all at once. Windows cannot draw that, so the window is transparent and
//! this draws its outline and its shadow.

use super::theme::Palette;
use eframe::egui::{Color32, Painter, Pos2, Rect, Shadow, Shape, Stroke, Vec2, lerp, pos2, vec2};
use std::f32::consts::FRAC_PI_2;

/// How far from the corner the bend of the window starts. The bar alone is just high enough.
pub const WINDOW: f32 = 29.0;
pub const ROW: f32 = 15.0;
/// Room around the window for its shadow.
pub const MARGIN: f32 = 44.0;

/// 2 would be a quarter of a circle. More is squarer.
const POWER: f32 = 2.5;
const STEPS: usize = 20;

/// Clockwise from the left end of the top edge.
pub fn outline(rect: Rect, reach: f32) -> Vec<Pos2> {
    let mut out: Vec<Pos2> = points(rect, reach).into_iter().map(|(at, _)| at).collect();
    out.dedup_by(|a, b| a.distance(*b) < 0.01);
    out
}

/// The same, always as many points, each with the way straight out of the shape.
pub fn points(rect: Rect, reach: f32) -> Vec<(Pos2, Vec2)> {
    let reach = reach.min(rect.width() / 2.0).min(rect.height() / 2.0);
    let inner = rect.shrink(reach);
    let corners = [
        (inner.left_top(), vec2(-1.0, -1.0), false),
        (inner.right_top(), vec2(1.0, -1.0), true),
        (inner.right_bottom(), vec2(1.0, 1.0), false),
        (inner.left_bottom(), vec2(-1.0, 1.0), true),
    ];
    let mut out = Vec::with_capacity(4 * (STEPS + 1));
    for (middle, way, from_above) in corners {
        for i in 0..=STEPS {
            let i = if from_above { STEPS - i } else { i };
            let angle = FRAC_PI_2 * i as f32 / STEPS as f32;
            let bend = |part: f32| part.clamp(0.0, 1.0).powf(2.0 / POWER) * reach;
            let steep = |part: f32| part.clamp(0.0, 1.0).powf(2.0 - 2.0 / POWER);
            let outwards = way * vec2(steep(angle.cos()), steep(angle.sin()));
            let at = middle + way * vec2(bend(angle.cos()), bend(angle.sin()));
            out.push((at, outwards.normalized()));
        }
    }
    out
}

/// The part of a shape that is below this height.
fn below(shape: &[Pos2], y: f32) -> Vec<Pos2> {
    let mut out = Vec::with_capacity(shape.len() + 2);
    for (i, &a) in shape.iter().enumerate() {
        let b = shape[(i + 1) % shape.len()];
        if a.y >= y {
            out.push(a);
        }
        if (a.y >= y) != (b.y >= y) {
            out.push(pos2(lerp(a.x..=b.x, (y - a.y) / (b.y - a.y)), y));
        }
    }
    out
}

pub fn fill(painter: &Painter, rect: Rect, reach: f32, color: Color32) {
    painter.add(Shape::convex_polygon(outline(rect, reach), color, Stroke::NONE));
}

/// The lower end of the window, from this height on.
pub fn fill_below(painter: &Painter, window: Rect, y: f32, color: Color32) {
    painter.add(Shape::convex_polygon(below(&outline(window, WINDOW), y), color, Stroke::NONE));
}

/// The window without anything in it.
pub fn window(painter: &Painter, rect: Rect, p: &Palette) {
    let dark = if p.dark { 130 } else { 70 };
    let shadow =
        Shadow { offset: [0, 10], blur: 32, spread: 0, color: Color32::from_black_alpha(dark) };
    painter.add(shadow.as_shape(rect, 24.0));
    fill(painter, rect, WINDOW, p.surface);
}

/// Goes on top of everything, so that nothing covers it.
pub fn edge(painter: &Painter, rect: Rect, p: &Palette) {
    let line = Stroke::new(1.0, p.axis.lerp_to_gamma(p.surface, 0.4));
    painter.add(Shape::closed_line(outline(rect.shrink(0.5), WINDOW - 0.5), line));
}

#[cfg(test)]
mod tests {
    use super::*;

    const BAR: Rect = Rect { min: pos2(10.0, 20.0), max: pos2(710.0, 78.0) };

    fn turn(a: Pos2, b: Pos2, c: Pos2) -> f32 {
        let (u, v) = (b - a, c - b);
        u.x * v.y - u.y * v.x
    }

    #[test]
    fn the_outline_fills_its_room_and_never_bends_inwards() {
        for rect in [BAR, BAR.with_max_y(500.0), Rect::from_min_size(BAR.min, vec2(20.0, 8.0))] {
            let shape = outline(rect, WINDOW);
            let bounds = Rect::from_points(&shape);
            assert!((bounds.min - rect.min).length() < 0.01, "{bounds:?}");
            assert!((bounds.max - rect.max).length() < 0.01, "{bounds:?}");
            let n = shape.len();
            for i in 0..n {
                let turn = turn(shape[i], shape[(i + 1) % n], shape[(i + 2) % n]);
                assert!(turn > -0.01, "{turn} at {i}");
            }
        }
    }

    #[test]
    fn the_bend_starts_gently() {
        let shape = outline(BAR.with_max_y(500.0), WINDOW);
        let corner = pos2(BAR.left(), BAR.top());
        // Along the edge, a circle that cuts the corner as much would leave it far more.
        let cut = shape.iter().map(|p| p.distance(corner)).fold(f32::MAX, f32::min);
        let radius = cut / (2f32.sqrt() - 1.0);
        assert!(radius > 18.0 && radius < WINDOW - 3.0, "starts {radius} away if it were a circle");
    }

    #[test]
    fn the_lower_end_keeps_the_corners_of_the_window() {
        let shape = outline(BAR.with_max_y(500.0), WINDOW);
        let part = below(&shape, 466.0);
        assert!(part.iter().all(|p| p.y >= 466.0));
        let bounds = Rect::from_points(&part);
        assert_eq!((bounds.top(), bounds.left(), bounds.right()), (466.0, 10.0, 710.0));
        assert!(!part.contains(&pos2(10.0, 500.0)), "not a square corner");
    }
}
