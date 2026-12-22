//! Colours, fonts and spacing for every theme.
//!
//! The chart colours were checked for contrast and colour blindness against these surfaces. If you
//! change one, check the set again. The tests below look after the contrast of the text.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak, Margin,
    Stroke, Style, TextStyle, Theme, Visuals, style::ScrollStyle, vec2,
};
use std::sync::Arc;

#[derive(Debug)]
pub struct Palette {
    pub name: &'static str,
    pub dark: bool,
    /// Behind everything.
    pub page: Color32,
    /// Panels, cards and tables.
    pub surface: Color32,
    /// Menus, inputs and buttons.
    pub raised: Color32,
    pub hover: Color32,
    pub selected: Color32,
    pub line: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub faint: Color32,
    pub grid: Color32,
    pub axis: Color32,
    pub accent: Color32,
    /// Text on top of `accent`.
    pub on_accent: Color32,

    pub cpu: Color32,
    pub memory: Color32,
    pub disk: Color32,
    pub network: Color32,
    pub gpu: Color32,
    /// Read, received.
    pub incoming: Color32,
    /// Written, sent.
    pub outgoing: Color32,
    /// Parts of the memory, in this order. The first is the colour memory has everywhere.
    pub parts: [Color32; 3],

    pub good: Color32,
    pub warning: Color32,
    pub serious: Color32,
    pub critical: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// The themes to choose from. The first dark and the first light one are the defaults.
pub static ALL: [Palette; 12] = [
    Palette {
        name: "Slate",
        dark: true,
        page: rgb(0x0f1115),
        surface: rgb(0x16181d),
        raised: rgb(0x20232a),
        hover: rgb(0x262a32),
        selected: rgb(0x1c3654),
        line: rgb(0x2a2d35),
        text: rgb(0xefefef),
        dim: rgb(0x9c9c9c),
        faint: rgb(0x6d7079),
        grid: rgb(0x26292f),
        axis: rgb(0x474747),
        accent: rgb(0x338ced),
        on_accent: rgb(0xffffff),
        cpu: rgb(0x338ced),
        memory: rgb(0x9887ef),
        disk: rgb(0x00a888),
        network: rgb(0xe76624),
        gpu: rgb(0xe24d8b),
        incoming: rgb(0x338ced),
        outgoing: rgb(0xe76624),
        good: rgb(0x0aac23),
        warning: rgb(0xfbb315),
        serious: rgb(0xf18a59),
        critical: rgb(0xeb6263),
        parts: [rgb(0x9887ef), rgb(0xd28e05), rgb(0x00a888)],
    },
    Palette {
        name: "Midnight",
        dark: true,
        page: rgb(0x000000),
        surface: rgb(0x0a0a0a),
        raised: rgb(0x1a1a1a),
        hover: rgb(0x161616),
        selected: rgb(0x2c2c2c),
        line: rgb(0x1f1f1f),
        text: rgb(0xf5f5f5),
        dim: rgb(0x8f8f8f),
        faint: rgb(0x666666),
        grid: rgb(0x1a1a1a),
        axis: rgb(0x424242),
        accent: rgb(0xededed),
        on_accent: rgb(0x0a0a0a),
        cpu: rgb(0x4c9aff),
        memory: rgb(0xa288f2),
        disk: rgb(0x1cb59d),
        network: rgb(0xeb7932),
        gpu: rgb(0xef5f9c),
        incoming: rgb(0x4c9aff),
        outgoing: rgb(0xeb7932),
        good: rgb(0x0aac23),
        warning: rgb(0xfbb315),
        serious: rgb(0xf18a59),
        critical: rgb(0xeb6263),
        parts: [rgb(0xa288f2), rgb(0xc8930c), rgb(0x1cb59d)],
    },
    Palette {
        name: "Nord",
        dark: true,
        page: rgb(0x272c36),
        surface: rgb(0x2e3440),
        raised: rgb(0x3b4252),
        hover: rgb(0x383d49),
        selected: rgb(0x40505d),
        line: rgb(0x3f4550),
        text: rgb(0xeceff4),
        dim: rgb(0xb4bdcd),
        faint: rgb(0x80848d),
        grid: rgb(0x3b414d),
        axis: rgb(0x5c616b),
        accent: rgb(0x88c0d0),
        on_accent: rgb(0x242933),
        cpu: rgb(0x5ea4db),
        memory: rgb(0xaa76b6),
        disk: rgb(0x009585),
        network: rgb(0xda8459),
        gpu: rgb(0xf16e69),
        incoming: rgb(0x5ea4db),
        outgoing: rgb(0xda8459),
        good: rgb(0x0aac23),
        warning: rgb(0xfbb315),
        serious: rgb(0xf18a59),
        critical: rgb(0xeb6263),
        parts: [rgb(0xaa76b6), rgb(0xc19448), rgb(0x009585)],
    },
    Palette {
        name: "Tokyo Night",
        dark: true,
        page: rgb(0x16161e),
        surface: rgb(0x1a1b26),
        raised: rgb(0x24283b),
        hover: rgb(0x232530),
        selected: rgb(0x2d3650),
        line: rgb(0x2b2c39),
        text: rgb(0xd5dbf5),
        dim: rgb(0x98a1c8),
        faint: rgb(0x6a6e7f),
        grid: rgb(0x272834),
        axis: rgb(0x474958),
        accent: rgb(0x7aa2f7),
        on_accent: rgb(0x16161e),
        cpu: rgb(0x739bef),
        memory: rgb(0xa988e5),
        disk: rgb(0x0db797),
        network: rgb(0xe08146),
        gpu: rgb(0xee6d85),
        incoming: rgb(0x739bef),
        outgoing: rgb(0xe08146),
        good: rgb(0x0aac23),
        warning: rgb(0xfbb315),
        serious: rgb(0xf18a59),
        critical: rgb(0xeb6263),
        parts: [rgb(0xa988e5), rgb(0xc4934a), rgb(0x0db797)],
    },
    Palette {
        name: "Catppuccin",
        dark: true,
        page: rgb(0x181825),
        surface: rgb(0x1e1e2e),
        raised: rgb(0x313244),
        hover: rgb(0x272738),
        selected: rgb(0x413956),
        line: rgb(0x2e2f40),
        text: rgb(0xcdd6f4),
        dim: rgb(0xa6adc8),
        faint: rgb(0x6b6f85),
        grid: rgb(0x2a2b3c),
        axis: rgb(0x484a5e),
        accent: rgb(0xcba6f7),
        on_accent: rgb(0x1e1e2e),
        cpu: rgb(0x729ee0),
        memory: rgb(0xad86e8),
        disk: rgb(0x3eb39e),
        network: rgb(0xd4894d),
        gpu: rgb(0xe47686),
        incoming: rgb(0x729ee0),
        outgoing: rgb(0xd4894d),
        good: rgb(0x0aac23),
        warning: rgb(0xfbb315),
        serious: rgb(0xf18a59),
        critical: rgb(0xeb6263),
        parts: [rgb(0xad86e8), rgb(0xc19548), rgb(0x3eb39e)],
    },
    Palette {
        name: "Rosé Pine",
        dark: true,
        page: rgb(0x15131f),
        surface: rgb(0x1b1928),
        raised: rgb(0x282539),
        hover: rgb(0x252332),
        selected: rgb(0x453a45),
        line: rgb(0x2d2b3a),
        text: rgb(0xe4e1f5),
        dim: rgb(0xa7a2c1),
        faint: rgb(0x6d6b7c),
        grid: rgb(0x292736),
        axis: rgb(0x4b4959),
        accent: rgb(0xebbcba),
        on_accent: rgb(0x191724),
        cpu: rgb(0x4da8d5),
        memory: rgb(0xa98dd5),
        disk: rgb(0x35b2a7),
        network: rgb(0xd78562),
        gpu: rgb(0xf06888),
        incoming: rgb(0x4da8d5),
        outgoing: rgb(0xd78562),
        good: rgb(0x0aac23),
        warning: rgb(0xfbb315),
        serious: rgb(0xf18a59),
        critical: rgb(0xeb6263),
        parts: [rgb(0xa98dd5), rgb(0xc49349), rgb(0x35b2a7)],
    },
    Palette {
        name: "Forest",
        dark: true,
        page: rgb(0x1e2326),
        surface: rgb(0x272e33),
        raised: rgb(0x343f44),
        hover: rgb(0x31373b),
        selected: rgb(0x414b42),
        line: rgb(0x393f41),
        text: rgb(0xeee7d4),
        dim: rgb(0xb9c1b0),
        faint: rgb(0x7d7e78),
        grid: rgb(0x353b3e),
        axis: rgb(0x575a5a),
        accent: rgb(0xa7c080),
        on_accent: rgb(0x1e2326),
        cpu: rgb(0x46aad1),
        memory: rgb(0x9c8ae1),
        disk: rgb(0x57b288),
        network: rgb(0xdd834a),
        gpu: rgb(0xeb6f87),
        incoming: rgb(0x46aad1),
        outgoing: rgb(0xdd834a),
        good: rgb(0x0aac23),
        warning: rgb(0xfbb315),
        serious: rgb(0xf18a59),
        critical: rgb(0xeb6263),
        parts: [rgb(0x9c8ae1), rgb(0xc79320), rgb(0x57b288)],
    },
    Palette {
        name: "Snow",
        dark: false,
        page: rgb(0xf3f4f6),
        surface: rgb(0xffffff),
        raised: rgb(0xf7f8fa),
        hover: rgb(0xeef1f5),
        selected: rgb(0xd6e8fc),
        line: rgb(0xdfe2e7),
        text: rgb(0x191919),
        dim: rgb(0x5f6368),
        faint: rgb(0x8d9299),
        grid: rgb(0xe7e7e7),
        axis: rgb(0xc2c2c2),
        accent: rgb(0x1b64be),
        on_accent: rgb(0xffffff),
        cpu: rgb(0x257de0),
        memory: rgb(0x6a4ce2),
        disk: rgb(0x00b894),
        network: rgb(0xf47230),
        gpu: rgb(0xee7fac),
        incoming: rgb(0x257de0),
        outgoing: rgb(0xf47230),
        good: rgb(0x008a17),
        warning: rgb(0xb97a00),
        serious: rgb(0xc2541d),
        critical: rgb(0xc62f30),
        parts: [rgb(0x6a4ce2), rgb(0xf2a600), rgb(0x00b894)],
    },
    Palette {
        name: "Mono",
        dark: false,
        page: rgb(0xfafafa),
        surface: rgb(0xffffff),
        raised: rgb(0xf4f4f5),
        hover: rgb(0xf3f3f4),
        selected: rgb(0xe6e6e6),
        line: rgb(0xeaeaea),
        text: rgb(0x18181b),
        dim: rgb(0x63636b),
        faint: rgb(0x8b8b8d),
        grid: rgb(0xefefef),
        axis: rgb(0xc8c8c8),
        accent: rgb(0x18181b),
        on_accent: rgb(0xffffff),
        cpu: rgb(0x2563eb),
        memory: rgb(0x7c3aed),
        disk: rgb(0x0d9488),
        network: rgb(0xea580c),
        gpu: rgb(0xdb2777),
        incoming: rgb(0x2563eb),
        outgoing: rgb(0xea580c),
        good: rgb(0x008a17),
        warning: rgb(0xb97a00),
        serious: rgb(0xc2541d),
        critical: rgb(0xc62f30),
        parts: [rgb(0x7c3aed), rgb(0xc28402), rgb(0x0d9488)],
    },
    Palette {
        name: "Paper",
        dark: false,
        page: rgb(0xf3eee3),
        surface: rgb(0xfbf8f1),
        raised: rgb(0xf1ebdd),
        hover: rgb(0xf1eee7),
        selected: rgb(0xf2e5db),
        line: rgb(0xe8e5de),
        text: rgb(0x2b2620),
        dim: rgb(0x6c6255),
        faint: rgb(0x8b8780),
        grid: rgb(0xece9e2),
        axis: rgb(0xc9c6bf),
        accent: rgb(0xa8472a),
        on_accent: rgb(0xffffff),
        cpu: rgb(0x386ea7),
        memory: rgb(0x7657a5),
        disk: rgb(0x19947b),
        network: rgb(0xcf6a2a),
        gpu: rgb(0xcb5680),
        incoming: rgb(0x386ea7),
        outgoing: rgb(0xcf6a2a),
        good: rgb(0x008a17),
        warning: rgb(0xb47808),
        serious: rgb(0xc2541d),
        critical: rgb(0xc62f30),
        parts: [rgb(0x7657a5), rgb(0xb48712), rgb(0x19947b)],
    },
    Palette {
        name: "Latte",
        dark: false,
        page: rgb(0xe6e9ef),
        surface: rgb(0xf5f6fa),
        raised: rgb(0xe9ecf2),
        hover: rgb(0xecedf2),
        selected: rgb(0xe8e1f7),
        line: rgb(0xe4e5eb),
        text: rgb(0x3b3e55),
        dim: rgb(0x5f627a),
        faint: rgb(0x848695),
        grid: rgb(0xe8e9ee),
        axis: rgb(0xc8cad2),
        accent: rgb(0x7d35dd),
        on_accent: rgb(0xffffff),
        cpu: rgb(0x2066f5),
        memory: rgb(0x8738ee),
        disk: rgb(0x0d9299),
        network: rgb(0xef5d02),
        gpu: rgb(0xd362b6),
        incoming: rgb(0x2066f5),
        outgoing: rgb(0xef5d02),
        good: rgb(0x008a17),
        warning: rgb(0xb47808),
        serious: rgb(0xc2541d),
        critical: rgb(0xc62f30),
        parts: [rgb(0x8738ee), rgb(0xcb7d00), rgb(0x0d9299)],
    },
    Palette {
        name: "Dawn",
        dark: false,
        page: rgb(0xf4ede4),
        surface: rgb(0xfffaf3),
        raised: rgb(0xf5ece6),
        hover: rgb(0xf6f1ec),
        selected: rgb(0xf5e7e3),
        line: rgb(0xeee9e6),
        text: rgb(0x433d63),
        dim: rgb(0x6a6480),
        faint: rgb(0x8c879b),
        grid: rgb(0xf2ede9),
        axis: rgb(0xd2cdd0),
        accent: rgb(0xa34a63),
        on_accent: rgb(0xffffff),
        cpu: rgb(0x04628b),
        memory: rgb(0x9a83cc),
        disk: rgb(0x039b92),
        network: rgb(0xd37456),
        gpu: rgb(0xba5562),
        incoming: rgb(0x04628b),
        outgoing: rgb(0xd37456),
        good: rgb(0x008a17),
        warning: rgb(0xb97a00),
        serious: rgb(0xc2541d),
        critical: rgb(0xc62f30),
        parts: [rgb(0x9a83cc), rgb(0xbf7f08), rgb(0x039b92)],
    },
];

pub static DARK: &Palette = &ALL[0];
pub static LIGHT: &Palette = &ALL[7];

/// The theme with this name, or the default if there is none, as after a hand-edited setting.
pub fn named(name: &str, dark: bool) -> &'static Palette {
    let default = if dark { DARK } else { LIGHT };
    ALL.iter().find(|p| p.name == name && p.dark == dark).unwrap_or(default)
}

impl Palette {
    pub fn of(visuals: &Visuals) -> &'static Self {
        let worn =
            |p: &&Self| p.page == visuals.extreme_bg_color && p.surface == visuals.panel_fill;
        let default = if visuals.dark_mode { DARK } else { LIGHT };
        ALL.iter().find(worn).unwrap_or(default)
    }

    /// Cell background for a load of 0 to 1. Stays readable under text at full strength.
    pub fn heat(&self, share: f32) -> Color32 {
        let share = share.clamp(0.0, 1.0);
        // The square root lifts small values, where most of the interesting differences are.
        self.cpu.gamma_multiply(0.06 + 0.5 * share.sqrt())
    }
}

pub const MENU_WIDTH: f32 = 250.0;

/// Glyphs in the icon font that comes with Windows.
pub mod glyph {
    pub const PROCESSES: &str = "\u{E71D}";
    pub const PERFORMANCE: &str = "\u{E9D9}";
    pub const NETWORK: &str = "\u{E774}";
    pub const SERVICES: &str = "\u{E9F5}";
    pub const STARTUP: &str = "\u{E7B5}";
    pub const INSIGHTS: &str = "\u{EA80}";
    pub const LOCK: &str = "\u{E72E}";
    pub const ACTIVITY: &str = "\u{E81C}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const SEARCH: &str = "\u{E721}";
    pub const CLOSE: &str = "\u{E711}";
    pub const DELETE: &str = "\u{E74D}";
    pub const PAUSE: &str = "\u{E769}";
    pub const PLAY: &str = "\u{E768}";
    pub const STOP: &str = "\u{E71A}";
    pub const REFRESH: &str = "\u{E72C}";
    pub const RIGHT: &str = "\u{E76C}";
    pub const DOWN: &str = "\u{E70D}";
    pub const UP: &str = "\u{E70E}";
    pub const FOLDER: &str = "\u{E838}";
    pub const COPY: &str = "\u{E8C8}";
    pub const WARNING: &str = "\u{E7BA}";
    pub const INFO: &str = "\u{E946}";
    pub const ERROR: &str = "\u{EA39}";
    pub const CHECK: &str = "\u{E73E}";
    pub const OK: &str = "\u{E930}";
    pub const SHIELD: &str = "\u{EA18}";
    pub const LEAF: &str = "\u{E8BE}";
    pub const MORE: &str = "\u{E712}";
    pub const COLUMNS: &str = "\u{E80A}";
    pub const OPEN: &str = "\u{E8A7}";
    pub const TERMINAL: &str = "\u{E756}";
    pub const SAVE: &str = "\u{E74E}";
    pub const DETAILS: &str = "\u{E946}";
    pub const CPU: &str = "\u{EEA1}";
    pub const MEMORY: &str = "\u{EEA0}";
    pub const DISK: &str = "\u{EDA2}";
    pub const GPU: &str = "\u{E7F4}";
    pub const TREE: &str = "\u{E8FD}";
    pub const ADD: &str = "\u{E710}";
    pub const PROGRAM: &str = "\u{E737}";
    pub const FILTER: &str = "\u{E71C}";
    pub const USER: &str = "\u{E77B}";
}

pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

pub fn icons() -> FontFamily {
    FontFamily::Name("icons".into())
}

pub mod size {
    pub const SMALL: f32 = 12.0;
    pub const BODY: f32 = 13.0;
    pub const TITLE: f32 = 15.0;
    pub const HEADING: f32 = 20.0;
}

pub fn body() -> FontId {
    FontId::proportional(size::BODY)
}

pub fn small() -> FontId {
    FontId::proportional(size::SMALL)
}

pub fn strong() -> FontId {
    FontId::new(size::BODY, bold())
}

pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, icons())
}

fn font_file(names: &[&str]) -> Option<FontData> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    names
        .iter()
        .find_map(|name| std::fs::read(format!(r"{root}\Fonts\{name}")).ok())
        .map(FontData::from_owned)
}

/// Segoe UI and the icon font come with every Windows. egui's own fonts stay as a fallback.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    let mut add = |name: &str, files: &[&str], families: &[FontFamily], base: &[String]| {
        if let Some(data) = font_file(files) {
            // Consolas sits higher in its line than Segoe UI. They often share one.
            let y_offset_factor = if name == "consolas" { 0.18 } else { 0.0 };
            let data = data.tweak(FontTweak { y_offset_factor, ..FontTweak::default() });
            fonts.font_data.insert(name.to_owned(), Arc::new(data));
            for family in families {
                let list = fonts.families.entry(family.clone()).or_insert_with(|| base.to_vec());
                list.insert(0, name.to_owned());
            }
        }
    };
    add("segoe", &["segoeui.ttf"], &[FontFamily::Proportional], &fallback);
    add("consolas", &["consola.ttf"], &[FontFamily::Monospace], &fallback);
    add("segoe-bold", &["seguisb.ttf", "segoeuib.ttf"], &[bold()], &fallback);
    add("segoe-icons", &["SegoeIcons.ttf", "segmdl2.ttf"], &[icons()], &fallback);
    // A family without any font would stop the app, so make sure both exist.
    for family in [bold(), icons()] {
        fonts.families.entry(family).or_insert_with(|| fallback.clone());
    }
    fonts
}

fn style(p: &Palette, dark: bool) -> Style {
    let visuals = if dark { Visuals::dark() } else { Visuals::light() };
    let mut s = Style { visuals, ..Style::default() };
    s.text_styles = [
        (TextStyle::Small, small()),
        (TextStyle::Body, body()),
        (TextStyle::Button, body()),
        (TextStyle::Heading, FontId::new(size::HEADING, bold())),
        (TextStyle::Monospace, FontId::monospace(size::SMALL)),
    ]
    .into();
    s.spacing.item_spacing = vec2(8.0, 6.0);
    s.spacing.button_padding = vec2(10.0, 4.0);
    s.spacing.interact_size = vec2(32.0, 26.0);
    s.spacing.menu_margin = Margin::same(6);
    s.spacing.menu_width = 260.0;
    s.spacing.tooltip_width = 420.0;
    s.spacing.icon_width = 16.0;
    s.spacing.scroll = ScrollStyle::solid();
    s.spacing.scroll.bar_width = 9.0;
    s.spacing.scroll.bar_inner_margin = 2.0;
    s.spacing.scroll.bar_outer_margin = 1.0;
    s.interaction.tooltip_delay = 0.35;
    s.animation_time = 0.08;

    let v = &mut s.visuals;
    v.panel_fill = p.surface;
    v.window_fill = p.raised;
    v.window_stroke = Stroke::new(1.0, p.line);
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(8);
    v.extreme_bg_color = p.page;
    v.text_edit_bg_color = Some(p.page);
    v.faint_bg_color = p.hover;
    v.hyperlink_color = p.accent;
    v.selection.bg_fill = p.selected;
    v.selection.stroke = Stroke::new(1.0, p.text);
    v.warn_fg_color = p.warning;
    v.error_fg_color = p.critical;
    v.weak_text_color = Some(p.dim);
    v.indent_has_left_vline = false;
    let radius = CornerRadius::same(5);
    let edges = [
        (&mut v.widgets.noninteractive, p.surface, p.line, p.text),
        (&mut v.widgets.inactive, p.raised, p.line, p.text),
        (&mut v.widgets.hovered, p.hover, p.axis, p.text),
        (&mut v.widgets.active, p.selected, p.accent, p.text),
        (&mut v.widgets.open, p.hover, p.axis, p.text),
    ];
    for (w, fill, line, text) in edges {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1.0, line);
        w.fg_stroke = Stroke::new(1.0, text);
        w.corner_radius = radius;
        w.expansion = 0.0;
    }
    s
}

pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    wear(ctx, DARK, LIGHT);
}

/// Which theme to use when the app is dark, and which when it is light.
pub fn wear(ctx: &egui::Context, dark: &Palette, light: &Palette) {
    ctx.set_style_of(Theme::Dark, style(dark, true));
    ctx.set_style_of(Theme::Light, style(light, false));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Color32, b: Color32) -> f32 {
        let light = |c: Color32| {
            let [r, g, b, _] = egui::Rgba::from(c).to_array();
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn text_is_readable_in_every_theme() {
        for p in &ALL {
            let checks = [
                ("text", p.text, p.surface, 7.0),
                ("text on a selected row", p.text, p.selected, 7.0),
                ("quiet text", p.dim, p.surface, 4.5),
                ("quiet text on the page", p.dim, p.page, 4.5),
                ("quiet text on a button", p.dim, p.raised, 4.5),
                ("a link", p.accent, p.surface, 4.5),
                ("a warning", p.warning, p.surface, 3.0),
                ("a problem", p.serious, p.surface, 3.0),
            ];
            for (what, ink, behind, least) in checks {
                let is = contrast(ink, behind);
                assert!(is >= least, "{what} in {}: {is:.2}", p.name);
            }
        }
    }

    #[test]
    fn every_theme_is_found_again() {
        let ctx = egui::Context::default();
        for p in &ALL {
            assert!(std::ptr::eq(named(p.name, p.dark), p), "{}", p.name);
            let visuals = style(p, p.dark).visuals;
            assert_eq!(visuals.dark_mode, p.dark);
            assert!(std::ptr::eq(Palette::of(&visuals), p), "{} looks like another", p.name);
        }
        assert_eq!((named("", true).name, named("Mono", true).name), (DARK.name, DARK.name));
        assert_eq!((DARK.dark, LIGHT.dark), (true, false));
        wear(&ctx, named("Nord", true), named("Paper", false));
        assert_eq!(Palette::of(&ctx.style_of(Theme::Dark).visuals).name, "Nord");
        assert_eq!(Palette::of(&ctx.style_of(Theme::Light).visuals).name, "Paper");
    }
}
