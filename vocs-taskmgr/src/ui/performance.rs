//! The hardware: how busy each part is, how healthy, and who kept it busy at any moment.

use super::chart::{Chart, Cursor, Part, Series, Unit, Value, composition, core_map, legend};
use super::theme::{self, Palette, glyph};
use super::widgets::{self, icon, meter, segmented};
use super::{Go, Shell};
use crate::model::format::{bits, bytes, count, duration, ghz, plural};
use crate::model::history::{History, Metric, Point};
use crate::model::machine::Machine;
use crate::model::snapshot::{DiskState, GpuState, NetState, Snapshot};
use crate::sys::memory::percent;
use crate::sys::process::ProcKey;
use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, FontId, Frame, Grid, Layout, Margin, RichText,
    ScrollArea, Sense, Ui, WidgetInfo, accesskit::Role, vec2,
};
use std::collections::HashSet;
use std::time::Duration;

const SPANS: [(u64, &str, &str); 4] =
    [(60, "1 min", ""), (300, "5 min", ""), (900, "15 min", ""), (3600, "1 hour", "")];
/// Below this a card's figures no longer fit next to each other.
const CARD: f32 = 520.0;
/// How high the one chart of a closed card is.
const CHART: f32 = 150.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Card {
    Cpu,
    Memory,
    Gpu(usize),
    Disk(usize),
    /// By adapter, as they come and go.
    Net(u64),
}

impl Card {
    fn metric(self) -> Metric {
        match self {
            Self::Cpu => Metric::Cpu,
            Self::Memory => Metric::Memory,
            Self::Gpu(_) => Metric::Gpu,
            Self::Disk(_) => Metric::Disk,
            Self::Net(_) => Metric::Network,
        }
    }
}

pub struct Performance {
    span: u64,
    by_core: bool,
    cursor: Cursor,
    /// Which column each card is in. Kept, so a card never jumps while its numbers change.
    placed: Vec<(Card, usize)>,
    columns: usize,
    /// Cards that show all they know. The others keep to what matters most.
    open: HashSet<Card>,
    /// Scroll to the first card about this.
    pub reveal: Option<Metric>,
}

impl Default for Performance {
    fn default() -> Self {
        Self {
            span: 300,
            by_core: false,
            cursor: Cursor::default(),
            placed: Vec::new(),
            columns: 0,
            open: HashSet::new(),
            reveal: None,
        }
    }
}

/// Everything a card draws from.
#[derive(Clone, Copy)]
struct Scene<'a> {
    s: &'a Snapshot,
    history: &'a History,
    machine: &'a Machine,
    span: Duration,
    p: &'static Palette,
    /// The card is closed.
    brief: bool,
}

fn cards(s: &Snapshot) -> Vec<Card> {
    let mut out = vec![Card::Cpu, Card::Memory];
    out.extend((0..s.gpus.len()).map(Card::Gpu));
    out.extend((0..s.disks.len()).map(Card::Disk));
    // Virtual adapters only when something goes through them.
    let used = |n: &&NetState| n.sample.hardware || n.sample.total_received > 0;
    out.extend(s.nets.iter().filter(used).map(|n| Card::Net(n.sample.luid)));
    out
}

impl Performance {
    pub fn show(&mut self, ui: &mut Ui, shell: &mut Shell) {
        self.cursor.begin();
        let p = Palette::of(ui.visuals());
        let s = shell.snapshot.clone();
        let machine = shell.engine.machine.clone();
        Frame::new().inner_margin(Margin { left: 14, right: 14, top: 8, bottom: 6 }).show(
            ui,
            |ui| {
                ui.horizontal(|ui| {
                    segmented(ui, &mut self.span, &SPANS);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let text = "Point at a chart to see who was busy";
                        ui.add(egui::Label::new(RichText::new(text).color(p.dim)).truncate());
                    });
                });
            },
        );

        let mut jump = None;
        let history = shell.engine.history();
        let scene = Scene {
            s: &s,
            history: &history,
            machine: &machine,
            span: Duration::from_secs(self.span),
            p,
            brief: true,
        };
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            Frame::new().inner_margin(Margin { left: 14, right: 8, top: 4, bottom: 14 }).show(
                ui,
                |ui| {
                    let columns = ((ui.available_width() / CARD) as usize).clamp(1, 6);
                    let cards = cards(&s);
                    let known = self.placed.iter().map(|c| c.0);
                    let settled = columns == self.columns && known.eq(cards.iter().copied());
                    if !settled {
                        self.columns = columns;
                        self.placed = cards.iter().map(|c| (*c, usize::MAX)).collect();
                    }
                    ui.spacing_mut().item_spacing = vec2(16.0, 16.0);
                    ui.columns(columns, |columns| {
                        for i in 0..self.placed.len() {
                            let (card, mut column) = self.placed[i];
                            if column == usize::MAX {
                                // The emptiest column so far.
                                let bottom = |c: &Ui| c.min_rect().bottom();
                                column = (0..columns.len())
                                    .min_by(|a, b| {
                                        bottom(&columns[*a]).total_cmp(&bottom(&columns[*b]))
                                    })
                                    .unwrap_or(0);
                                self.placed[i].1 = column;
                            }
                            let ui = &mut columns[column];
                            let clicked = self.card(ui, &scene, card);
                            jump = jump.or(clicked);
                        }
                    });
                },
            );
        });
        drop(history);
        if let Some(key) = jump {
            if s.get(key).is_some() {
                shell.go = Some(Go::Process(key));
            } else {
                shell.jobs.good("That process has ended. Activity shows when.");
            }
        }
    }

    fn card(&mut self, ui: &mut Ui, x: &Scene<'_>, card: Card) -> Option<ProcKey> {
        let x = &Scene { brief: !self.open.contains(&card), ..*x };
        let r = widgets::card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
            let clicked = match card {
                Card::Cpu => self.cpu(ui, x),
                Card::Memory => self.memory(ui, x),
                Card::Gpu(i) => self.gpu(ui, x, i, x.s.gpus.get(i)?),
                Card::Disk(i) => self.disk(ui, x, i, x.s.disks.get(i)?),
                Card::Net(luid) => {
                    self.net(ui, x, x.s.nets.iter().find(|n| n.sample.luid == luid)?)
                }
            };
            if more(ui, x) && !self.open.remove(&card) {
                self.open.insert(card);
            }
            clicked
        });
        if self.reveal == Some(card.metric()) {
            self.reveal = None;
            ui.scroll_to_rect(r.response.rect, Some(Align::TOP));
        }
        r.inner
    }

    fn chart(
        &mut self,
        ui: &mut Ui,
        x: &Scene<'_>,
        height: f32,
        unit: Unit,
        metric: Option<Metric>,
        series: Vec<Series<'_>>,
    ) -> Option<ProcKey> {
        Chart { height, span: x.span, unit, series, metric }.show(ui, x.history, &mut self.cursor)
    }

    fn cpu(&mut self, ui: &mut Ui, x: &Scene<'_>) -> Option<ProcKey> {
        let (c, t, p) = (&x.s.cpu, &x.machine.cpu, x.p);
        title(ui, "Processor", &t.name, &format!("{:.0}%", c.total), p);
        let m = &x.s.memory;
        if x.brief {
            let busy = vec![line("Busy", p.cpu, |x| x.cpu)];
            let clicked = self.chart(ui, x, CHART, Unit::Percent, Some(Metric::Cpu), busy);
            let all = [
                ("Speed", ghz(c.mhz)),
                ("Processes", count(m.processes as u64)),
                ("Threads", count(m.threads as u64)),
                ("Running for", duration(x.s.uptime)),
            ];
            figures(ui, "cpu", &all);
            return clicked;
        }
        let names = core_names(x.machine);
        ui.horizontal(|ui| {
            let options =
                [(false, "All together", ""), (true, "Each core", "Load of every core over time")];
            segmented(ui, &mut self.by_core, &options);
            if !self.by_core {
                legend(ui, &[("Busy", p.cpu), ("In the Windows kernel", p.outgoing)]);
            }
        });
        let height = 170.0;
        let clicked = if self.by_core {
            core_map(ui, x.history, x.span, height, &names, &mut self.cursor);
            None
        } else {
            let series = vec![
                line("Busy", p.cpu, |x| x.cpu),
                line("In the Windows kernel", p.outgoing, |x| x.kernel),
            ];
            self.chart(ui, x, height, Unit::Percent, Some(Metric::Cpu), series)
        };
        cores(ui, x, &names);
        let cores = if t.hybrid() {
            format!("{} P + {} E", t.performance_cores, t.efficient_cores)
        } else {
            t.cores.to_string()
        };
        let limit = c.limit_percent.filter(|l| *l < 99.0).map(|l| format!("{l:.0}%"));
        figures(
            ui,
            "cpu",
            &[
                ("Speed", ghz(c.mhz)),
                ("Fastest core", ghz(c.max_core_mhz)),
                ("Base speed", ghz(t.base_mhz)),
                ("Held back to", limit.unwrap_or_default()),
                ("Cores", cores),
                ("Logical", x.machine.logical().to_string()),
                ("Interrupts", format!("{:.1}%", c.interrupt)),
                ("Switches", format!("{}/s", count(c.context_switches as u64))),
                ("System calls", format!("{}/s", count(c.system_calls as u64))),
                ("Processes", count(m.processes as u64)),
                ("Threads", count(m.threads as u64)),
                ("Handles", count(m.handles as u64)),
                ("Cache L1", bytes(t.l1)),
                ("Cache L2", bytes(t.l2)),
                ("Cache L3", bytes(t.l3)),
                ("Virtualisation", if t.virtualization { "On" } else { "Off" }.into()),
                ("Running for", duration(x.s.uptime)),
            ],
        );
        clicked
    }

    fn memory(&mut self, ui: &mut Ui, x: &Scene<'_>) -> Option<ProcKey> {
        let (m, p) = (&x.s.memory, x.p);
        let used = format!("{} of {}", bytes(m.used), bytes(m.total));
        title(ui, "Memory", &used, &format!("{:.0}%", m.used_percent()), p);
        let hw = &x.machine.hardware;
        if x.brief {
            let used = vec![line("In use", p.memory, |x| x.memory)];
            let clicked = self.chart(ui, x, CHART, Unit::Percent, Some(Metric::Memory), used);
            let kind = hw.modules.first().map(|m| format!("{} {}", m.kind, m.speed));
            let all = [
                ("Available", bytes(m.available)),
                ("Cached", bytes(m.standby)),
                ("Committed", bytes(m.commit)),
                ("Kind", kind.unwrap_or_default()),
            ];
            figures(ui, "memory", &all);
            return clicked;
        }
        legend_row(ui, &[("In use", p.memory), ("Committed", p.outgoing)]);
        let series = vec![
            line("In use", p.memory, |x| x.memory),
            line("Committed", p.outgoing, |x| x.commit),
        ];
        let clicked = self.chart(ui, x, 150.0, Unit::Percent, Some(Metric::Memory), series);
        ui.add_space(2.0);
        composition(
            ui,
            &[
                Part {
                    name: "In use",
                    size: m.used.saturating_sub(m.modified),
                    color: Some(p.parts[0]),
                    help: "Programs, drivers and Windows itself",
                },
                Part {
                    name: "Modified",
                    size: m.modified,
                    color: Some(p.parts[1]),
                    help: "Has to be written to disk before it can be used for something else",
                },
                Part {
                    name: "Cached",
                    size: m.standby,
                    color: Some(p.parts[2]),
                    help: "Files kept at hand. Given up at once when a program needs the space",
                },
                Part { name: "Free", size: m.free, color: None, help: "Not used for anything" },
            ],
            m.total,
        );
        let slots = format!("{} of {}", hw.modules.len(), hw.slots);
        let speed = hw.modules.first().map(|m| format!("{} {} MT/s", m.kind, m.speed));
        figures(
            ui,
            "memory",
            &[
                ("Available", bytes(m.available)),
                ("Committed", format!("{} of {}", bytes(m.commit), bytes(m.commit_limit))),
                ("Most committed", bytes(m.commit_peak)),
                ("Compressed", bytes(x.s.compressed)),
                ("Read back", format!("{}/s", bytes(m.page_in as u64))),
                ("Written out", format!("{}/s", bytes(m.page_out as u64))),
                ("Paged pool", bytes(m.paged_pool)),
                ("Fixed pool", bytes(m.nonpaged_pool)),
                ("For hardware", bytes(m.hardware_reserved)),
                ("Kind", speed.unwrap_or_default()),
                ("Slots used", if hw.slots > 0 { slots } else { String::new() }),
            ],
        );
        for m in &hw.modules {
            let text = format!("{}: {} {} {}", m.slot, bytes(m.bytes), m.maker, m.part);
            let text = RichText::new(text).font(theme::small()).color(p.dim);
            ui.add(egui::Label::new(text).truncate());
        }
        clicked
    }

    fn gpu(&mut self, ui: &mut Ui, x: &Scene<'_>, i: usize, g: &GpuState) -> Option<ProcKey> {
        let p = x.p;
        title(ui, "Graphics", &g.info.name, &format!("{:.0}%", g.sample.usage), p);
        let of = move |x: &Point| x.gpus.get(i).copied().unwrap_or_default();
        let known = |v: Option<String>| v.unwrap_or_default();
        let t = &g.sensors;
        let temperature = known(t.temperature.map(|v| format!("{v:.0} °C")));
        let fan = known(t.fan_rpm.map(|v| format!("{} rpm", count(v as u64))));
        if x.brief {
            let busy = vec![line("Busy", p.gpu, move |x| of(x).usage)];
            let clicked = self.chart(ui, x, CHART, Unit::Percent, Some(Metric::Gpu), busy);
            let all = [
                ("Memory", bytes(g.sample.dedicated_used)),
                ("Temperature", temperature),
                ("Power", known(t.power_percent.map(|v| format!("{v:.0}%")))),
                ("Fan", fan),
            ];
            figures(ui, &format!("gpu{i}"), &all);
            return clicked;
        }
        legend_row(ui, &[("Busy", p.gpu), ("Memory", p.memory)]);
        let series = vec![
            line("Busy", p.gpu, move |x| of(x).usage),
            line("Memory", p.memory, move |x| of(x).memory),
        ];
        let clicked = self.chart(ui, x, 130.0, Unit::Percent, Some(Metric::Gpu), series);
        let mut engines = g.sample.engines.clone();
        engines.retain(|e| e.1 >= 0.5);
        engines.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (engine, load) in engines.iter().take(5) {
            ui.horizontal(|ui| {
                ui.allocate_ui(vec2(110.0, 16.0), |ui| {
                    ui.set_width(110.0);
                    ui.label(RichText::new(engine.label()).font(theme::small()).color(p.dim));
                });
                let width = (ui.available_width() - 50.0).max(40.0);
                meter(ui, load / 100.0, p.gpu, width, engine.label());
                ui.label(RichText::new(format!("{load:.0}%")).font(theme::small()));
            });
        }
        let sample = &g.sample;
        let part = |used: u64, total: u64| match total {
            0 => String::new(),
            _ => format!("{} of {}", bytes(used), bytes(total)),
        };
        figures(
            ui,
            &format!("gpu{i}"),
            &[
                ("Own memory", part(sample.dedicated_used, g.info.dedicated_total)),
                ("Shared memory", part(sample.shared_used, g.info.shared_total)),
                ("Temperature", temperature),
                ("Power", known(t.power_percent.map(|v| format!("{v:.0}% of limit")))),
                ("Fan", fan),
                ("Core clock", known(t.core_mhz.filter(|v| *v > 0).map(|v| format!("{v} MHz")))),
                (
                    "Memory clock",
                    known(t.memory_mhz.filter(|v| *v > 0).map(|v| format!("{v} MHz"))),
                ),
                ("Driver", g.info.driver.clone()),
            ],
        );
        clicked
    }

    fn disk(&mut self, ui: &mut Ui, x: &Scene<'_>, i: usize, d: &DiskState) -> Option<ProcKey> {
        let (p, now, h) = (x.p, &d.sample, &d.health);
        let name = match &*d.info.letters {
            "" => format!("Disk {}", d.info.index),
            letters => format!("Disk {} ({letters})", d.info.index),
        };
        title(ui, &name, &d.info.model, &format!("{:.0}%", now.active), p);
        let of = move |x: &Point| x.disks.get(i).copied().unwrap_or_default();
        let known = |v: Option<String>| v.unwrap_or_default();
        let volumes = || x.s.volumes.iter().filter(|v| d.info.letters.contains(v.letter.as_str()));
        let read = format!("{}/s", bytes(now.read as u64));
        let written = format!("{}/s", bytes(now.write as u64));
        let temperature = known(h.temperature.map(|v| format!("{v} °C")));
        if x.brief {
            let busy = vec![line("Busy", p.disk, move |x| of(x).active)];
            let clicked = self.chart(ui, x, CHART, Unit::Percent, Some(Metric::Disk), busy);
            let errors = h.media_errors.filter(|v| *v > 0).map(|v| count(v as u64));
            let all = [
                ("Read", read),
                ("Write", written),
                ("Free", bytes(volumes().map(|v| v.free).sum())),
                ("Temperature", temperature),
                // Only a drive that starts to fail has any.
                ("Read errors", known(errors)),
            ];
            figures(ui, &format!("disk{i}"), &all);
            return clicked;
        }
        legend_row(ui, &[("Busy", p.disk)]);
        let busy = vec![line("Busy", p.disk, move |x| of(x).active)];
        let first = self.chart(ui, x, 84.0, Unit::Percent, Some(Metric::Disk), busy);
        legend_row(ui, &[("Read", p.incoming), ("Write", p.outgoing)]);
        let moved = vec![
            line("Read", p.incoming, move |x| of(x).read),
            line("Write", p.outgoing, move |x| of(x).write),
        ];
        let second = self.chart(ui, x, 96.0, Unit::Bytes, Some(Metric::Disk), moved);
        for v in volumes() {
            let used = percent(v.total - v.free.min(v.total), v.total);
            let full = used > 90.0;
            ui.horizontal(|ui| {
                let text = format!("{} {}", v.letter, v.label);
                ui.allocate_ui(vec2(110.0, 16.0), |ui| {
                    ui.set_width(110.0);
                    ui.add(egui::Label::new(RichText::new(text).font(theme::small())).truncate());
                });
                let width = (ui.available_width() - 170.0).max(40.0);
                let color = if full { p.serious } else { p.disk };
                meter(ui, used / 100.0, color, width, &v.letter);
                if full {
                    ui.label(icon(glyph::WARNING).size(11.0).color(p.serious));
                }
                let free = format!("{} free of {}", bytes(v.free), bytes(v.total));
                ui.label(RichText::new(free).font(theme::small()).color(p.dim));
            });
        }
        let kind = match d.info.solid_state {
            Some(true) => format!("{} SSD", d.info.bus),
            Some(false) => format!("{} hard disk", d.info.bus),
            None => d.info.bus.to_owned(),
        };
        figures(
            ui,
            &format!("disk{i}"),
            &[
                ("Read", read),
                ("Write", written),
                ("Response", format!("{:.1} ms", now.latency_ms)),
                ("Waiting", now.queue.to_string()),
                ("Operations", format!("{}/s", count((now.read_ops + now.write_ops) as u64))),
                ("Kind", kind),
                ("Size", bytes(d.info.bytes)),
                ("Temperature", temperature),
                ("Worn", known(h.wear_percent.map(|v| format!("{v}%")))),
                ("Spare", known(h.spare_percent.map(|v| format!("{v}%")))),
                ("Ever written", known(h.written.map(|v| bytes(v as u64)))),
                ("Switched on", known(h.power_on_hours.map(|v| duration(v as f64 * 3600.0)))),
                ("Read errors", known(h.media_errors.map(|v| count(v as u64)))),
            ],
        );
        first.or(second)
    }

    fn net(&mut self, ui: &mut Ui, x: &Scene<'_>, n: &NetState) -> Option<ProcKey> {
        let (p, now, a) = (x.p, &n.sample, &n.addresses);
        let total = bits((now.received + now.sent) * 8.0);
        title(ui, &now.name, &now.description, &total, p);
        let luid = now.luid;
        let of =
            move |x: &Point| x.nets.iter().find(|n| n.luid == luid).copied().unwrap_or_default();
        if x.brief {
            let both = vec![line("Both ways", p.network, move |x| of(x).received + of(x).sent)];
            let clicked = self.chart(ui, x, CHART, Unit::Bits, Some(Metric::Network), both);
            let address = a.ips.iter().find(|ip| ip.is_ipv4()).map(|ip| ip.to_string());
            let all = [
                ("Receiving", bits(now.received * 8.0)),
                ("Sending", bits(now.sent * 8.0)),
                ("Link", bits(now.link_bps as f64)),
                ("Address", address.unwrap_or_default()),
            ];
            figures(ui, &format!("net{luid}"), &all);
            return clicked;
        }
        legend_row(ui, &[("Received", p.incoming), ("Sent", p.outgoing)]);
        let series = vec![
            line("Received", p.incoming, move |x| of(x).received),
            line("Sent", p.outgoing, move |x| of(x).sent),
        ];
        let clicked = self.chart(ui, x, 120.0, Unit::Bits, Some(Metric::Network), series);
        let join = |list: &[std::net::IpAddr], v4: bool| {
            let of = |ip: &&std::net::IpAddr| ip.is_ipv4() == v4;
            list.iter().filter(of).map(|ip| ip.to_string()).collect::<Vec<_>>().join(", ")
        };
        let all = |list: &[std::net::IpAddr]| {
            list.iter().take(3).map(|ip| ip.to_string()).collect::<Vec<_>>().join(", ")
        };
        figures(
            ui,
            &format!("net{luid}"),
            &[
                ("Receiving", bits(now.received * 8.0)),
                ("Sending", bits(now.sent * 8.0)),
                ("Link", bits(now.link_bps as f64)),
                ("Received", bytes(now.total_received)),
                ("Sent", bytes(now.total_sent)),
                ("Errors", count(now.errors)),
                ("Kind", now.kind.to_owned()),
                ("IPv4", join(&a.ips, true)),
                ("Gateway", all(&a.gateways)),
                ("DNS", all(&a.dns)),
                ("MAC", a.mac.clone()),
            ],
        );
        let v6 = join(&a.ips, false);
        if !v6.is_empty() {
            let text = RichText::new(format!("IPv6 {v6}")).font(theme::small()).color(p.dim);
            ui.add(egui::Label::new(text).truncate());
        }
        clicked
    }
}

fn line<'a>(name: &'a str, color: Color32, value: impl Fn(&Point) -> f32 + 'a) -> Series<'a> {
    let value: Value<'a> = Box::new(value);
    Series { name, color, value }
}

/// The switch between what matters most and everything.
fn more(ui: &mut Ui, x: &Scene<'_>) -> bool {
    let (name, arrow) = if x.brief { ("Details", glyph::DOWN) } else { ("Less", glyph::UP) };
    let text = RichText::new(name).font(theme::small()).color(x.p.dim);
    let button = Button::new((text, icon(arrow).size(8.0).color(x.p.dim)));
    let place = Layout::right_to_left(Align::Min);
    let size = vec2(ui.available_width(), 24.0);
    let add = |ui: &mut Ui| ui.add(button.frame_when_inactive(false));
    widgets::named(ui.allocate_ui_with_layout(size, place, add).inner, Role::Button, name).clicked()
}

fn legend_row(ui: &mut Ui, series: &[(&str, Color32)]) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        legend(ui, series);
    });
}

fn title(ui: &mut Ui, name: &str, detail: &str, value: &str, p: &Palette) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(name).font(FontId::new(theme::size::TITLE, theme::bold())));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(value).font(FontId::new(theme::size::HEADING, theme::bold())));
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(detail).color(p.dim)).truncate());
            });
        });
    });
}

/// Names above values, as many side by side as fit. Unknown ones are left out.
fn figures(ui: &mut Ui, id: &str, all: &[(&str, String)]) {
    let p = Palette::of(ui.visuals());
    let known: Vec<_> = all.iter().filter(|(_, v)| !v.is_empty()).collect();
    let across = ((ui.available_width() / 118.0) as usize).max(2);
    let width = ui.available_width() / across as f32 - 10.0;
    ui.add_space(4.0);
    Grid::new(id).num_columns(across).spacing(vec2(10.0, 8.0)).show(ui, |ui| {
        for row in known.chunks(across) {
            for (name, value) in row {
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new(*name).font(theme::small()).color(p.dim));
                    // Long addresses are cut, with the rest on hover.
                    ui.add(egui::Label::new(value.as_str()).truncate());
                });
            }
            ui.end_row();
        }
    });
}

/// Numbered the way Windows does, such as `P0` and `E16` if there are two kinds of cores.
pub fn core_names(machine: &Machine) -> Vec<String> {
    let hybrid = machine.cpu.hybrid();
    let name = |(i, c): (usize, &crate::sys::cpu::LogicalCpu)| {
        let kind = match (hybrid, c.efficient) {
            (false, _) => "",
            (true, true) => "E",
            (true, false) => "P",
        };
        format!("{kind}{i}")
    };
    machine.cpu.logical.iter().enumerate().map(name).collect()
}

/// What every processor is doing right now.
fn cores(ui: &mut Ui, x: &Scene<'_>, names: &[String]) {
    let p = x.p;
    let gap = 3.0;
    let across = ((ui.available_width() + gap) / (38.0 + gap)) as usize;
    let across = across.min(x.s.cpu.cores.len()).max(1);
    let width = (ui.available_width() + gap) / across as f32 - gap;
    ui.add_space(2.0);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        for (row, cores) in x.s.cpu.cores.chunks(across).enumerate() {
            ui.horizontal(|ui| {
                for (i, core) in cores.iter().enumerate() {
                    let index = row * across + i;
                    let name = names.get(index).map_or("", |n| n);
                    let (rect, r) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
                    let text = format!("{name}: {:.0}% at {}", core.total, ghz(core.mhz));
                    r.widget_info(|| WidgetInfo::labeled(Role::Meter, true, &text));
                    let fill = p.page.lerp_to_gamma(p.cpu, core.total / 100.0 * 0.75);
                    ui.painter().rect_filled(rect, CornerRadius::same(4), fill);
                    let center = rect.center();
                    let small = FontId::proportional(10.0);
                    let strong = core.total > 45.0;
                    let ink = if strong && ui.visuals().dark_mode { p.text } else { p.dim };
                    let ink = if strong && !ui.visuals().dark_mode { p.text } else { ink };
                    ui.painter().text(
                        center - vec2(0.0, 8.0),
                        egui::Align2::CENTER_CENTER,
                        name,
                        small,
                        ink,
                    );
                    ui.painter().text(
                        center + vec2(0.0, 6.0),
                        egui::Align2::CENTER_CENTER,
                        format!("{:.0}", core.total),
                        theme::body(),
                        p.text,
                    );
                    r.on_hover_ui(|ui| {
                        ui.label(&text);
                        ui.label(
                            RichText::new(format!("{:.0}% in the Windows kernel", core.kernel))
                                .color(p.dim),
                        );
                    });
                }
            });
        }
    });
}

/// How long the recording goes back, for the settings page.
pub fn recorded(history: &History) -> String {
    let first = history.points.front().map(|p| p.when.elapsed().as_secs_f64());
    let n = history.points.len();
    format!("{} ({})", duration(first.unwrap_or(0.0)), plural(n, "sample", "samples"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::netif::AdapterSample;

    #[test]
    fn idle_virtual_adapters_get_no_card() {
        let adapter = |luid, hardware, total_received| NetState {
            sample: AdapterSample { luid, hardware, total_received, ..Default::default() },
            ..Default::default()
        };
        let s = Snapshot {
            nets: vec![adapter(1, true, 0), adapter(2, false, 0), adapter(3, false, 9)],
            ..Default::default()
        };
        assert_eq!(cards(&s), [Card::Cpu, Card::Memory, Card::Net(1), Card::Net(3)]);
    }
}
