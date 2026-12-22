//! Pictures for the results. They are read beside the window and appear when they are ready.

use super::theme::{Palette, glyph};
use super::widgets::glyph_at;
use crate::model::commands::{Command, Page};
use crate::model::engine::Wake;
use crate::model::query::Target;
use crate::sys::images::{self, Image};
use crate::sys::peek::{Peek, peek};
use crate::sys::{Com, launch};
use eframe::egui::{
    Color32, ColorImage, Context, Painter, Rect, TextureHandle, TextureOptions,
    emath::GuiRounding as _, pos2, vec2,
};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};

/// More than anybody looks at in a while. Then it starts over.
const MOST: usize = 600;

struct Job {
    key: String,
    source: String,
    size: i32,
}

pub struct Icons {
    known: HashMap<String, Option<TextureHandle>>,
    jobs: Sender<Job>,
    done: Receiver<(String, Option<Image>)>,
}

impl Icons {
    pub fn new(wake: Wake) -> Self {
        let (jobs, work) = channel::<Job>();
        let (to, done) = channel();
        let _ = std::thread::Builder::new().name("icons".into()).spawn(move || {
            let _com = Com::new();
            for job in work {
                if to.send((job.key, images::icon(&job.source, job.size))).is_err() {
                    break;
                }
                wake();
            }
        });
        Self { known: HashMap::new(), jobs, done }
    }

    /// Takes over what was read since the last frame.
    pub fn poll(&mut self, ctx: &Context) {
        while let Ok((key, image)) = self.done.try_recv() {
            let texture = image.map(|i| upload(ctx, &key, &i));
            self.known.insert(key, texture);
        }
        if self.known.len() > MOST {
            self.known.clear();
        }
    }

    pub fn paint(&mut self, painter: &Painter, rect: Rect, target: &Target, p: &Palette) {
        let picture = source(target).and_then(|(key, source)| {
            if let Some(known) = self.known.get(&key) {
                return known.clone();
            }
            self.known.insert(key.clone(), None);
            let size = (rect.width() * painter.pixels_per_point()).round() as i32;
            let _ = self.jobs.send(Job { key, source, size });
            None
        });
        match picture {
            Some(picture) => {
                // On whole pixels, or it turns blurry.
                let min = rect.min.round_to_pixels(painter.pixels_per_point());
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                let place = Rect::from_min_size(min, rect.size());
                painter.image(picture.id(), place, uv, Color32::WHITE);
            }
            None => {
                let tile = rect.shrink(rect.width() * 0.04);
                painter.rect_filled(tile, 6.0, p.raised);
                glyph_at(painter, rect.center(), sign(target), rect.width() * 0.54, p.dim);
            }
        }
    }
}

fn upload(ctx: &Context, name: &str, image: &Image) -> TextureHandle {
    let pixels = ColorImage::from_rgba_premultiplied(image.size, &image.rgba);
    ctx.load_texture(name, pixels, TextureOptions::LINEAR.with_mipmap_mode(None))
}

/// What to remember the icon by, and where to read it. All files of a kind share one.
fn source(target: &Target) -> Option<(String, String)> {
    match target {
        Target::App { id, .. } => {
            let address = launch::app_address(id);
            Some((address.clone(), address))
        }
        Target::File { path, dir: true } if path.len() > 3 => {
            Some(("folder".into(), std::env::var("SystemRoot").ok()? + r"\System32"))
        }
        Target::File { path, dir: true } => Some((path.clone(), path.clone())),
        Target::File { path, dir: false } => {
            let name = path.rsplit('\\').next()?;
            let end = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
            let own = matches!(end.as_str(), "exe" | "lnk" | "ico" | "url" | "scr" | "msc" | "cur");
            Some((if own { path.clone() } else { format!(".{end}") }, path.clone()))
        }
        Target::Window { path, .. } => path.clone().map(|p| (p.clone(), p)),
        Target::Page(tool) if Page::is_tool(tool) => {
            let root = std::env::var("SystemRoot").ok()?;
            let folder = if *tool == "regedit.exe" { root } else { root + r"\System32" };
            Some(((*tool).to_owned(), format!(r"{folder}\{tool}")))
        }
        _ => None,
    }
}

fn sign(target: &Target) -> &'static str {
    match target {
        Target::App { .. } => glyph::APP,
        Target::File { dir: true, .. } => glyph::FOLDER,
        Target::File { .. } => glyph::FILE,
        Target::Window { .. } => glyph::WINDOW,
        Target::Page(_) => glyph::SETTINGS,
        Target::Url(_) => glyph::WEB,
        Target::Web(_) => glyph::SEARCH,
        Target::Answer(_) => glyph::CALCULATOR,
        Target::Run(_) => glyph::TERMINAL,
        Target::Command(c) => match c {
            Command::Lock => glyph::LOCK,
            Command::Sleep => glyph::SLEEP,
            Command::SignOut => glyph::LEAVE,
            Command::Restart | Command::Reindex => glyph::RESTART,
            Command::ShutDown => glyph::POWER,
            Command::EmptyBin => glyph::DELETE,
            Command::DarkMode => glyph::CONTRAST,
            Command::Screenshot => glyph::CAMERA,
            Command::Settings => glyph::SETTINGS,
            Command::Quit => glyph::CLOSE,
        },
    }
}

/// Looks into one file at a time, the one that is selected.
pub struct Peeker {
    jobs: Sender<(String, i32)>,
    done: Receiver<(String, Peek)>,
    asked: String,
    shown: Option<(String, Peek, Option<TextureHandle>)>,
}

impl Peeker {
    pub fn new(wake: Wake) -> Self {
        let (jobs, work) = channel::<(String, i32)>();
        let (to, done) = channel();
        let _ = std::thread::Builder::new().name("peek".into()).spawn(move || {
            let _com = Com::new();
            while let Ok(mut job) = work.recv() {
                // Whoever holds the arrow key down only wants the last one.
                while let Ok(newer) = work.try_recv() {
                    job = newer;
                }
                let found = peek(&job.0, job.1);
                if to.send((job.0, found)).is_err() {
                    break;
                }
                wake();
            }
        });
        Self { jobs, done, asked: String::new(), shown: None }
    }

    /// What is known about this file so far.
    pub fn look(
        &mut self,
        ctx: &Context,
        path: &str,
        size: f32,
    ) -> Option<(&Peek, Option<&TextureHandle>)> {
        if self.asked != path {
            path.clone_into(&mut self.asked);
            let size = (size * ctx.pixels_per_point()).round() as i32;
            let _ = self.jobs.send((path.to_owned(), size));
        }
        while let Ok((path, mut peek)) = self.done.try_recv() {
            let picture = peek.picture.take().map(|i| upload(ctx, "peek", &i));
            self.shown = Some((path, peek, picture));
        }
        let (shown, peek, picture) = self.shown.as_ref()?;
        (shown == path).then_some((peek, picture.as_ref()))
    }

    /// Reads it again next time. It may have changed.
    pub fn forget(&mut self) {
        self.asked.clear();
        self.shown = None;
    }
}

/// The largest rectangle with this shape inside `room`, at the top.
pub fn contain(room: Rect, size: [usize; 2], scale: f32) -> Rect {
    let size = vec2(size[0] as f32, size[1] as f32) / scale;
    let factor = (room.width() / size.x).min(room.height() / size.y).min(1.0);
    let size = size * factor;
    Rect::from_min_size(pos2(room.center().x - size.x / 2.0, room.top()), size)
}
