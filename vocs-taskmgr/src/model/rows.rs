//! Turns a snapshot into the rows of the process table: filtered, grouped, sorted, flattened.

use super::query::Query;
use super::snapshot::{Proc, Snapshot, Status, Usage};
use crate::sys::process::ProcKey;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GroupBy {
    /// All processes of one program together.
    #[default]
    App,
    /// Who started whom.
    Tree,
    /// By working folder: which project each tool belongs to.
    Folder,
    User,
    None,
}

impl GroupBy {
    pub const ALL: [Self; 5] = [Self::App, Self::Tree, Self::Folder, Self::User, Self::None];

    pub fn label(self) -> &'static str {
        match self {
            Self::App => "Apps",
            Self::Tree => "Tree",
            Self::Folder => "Folders",
            Self::User => "Users",
            Self::None => "List",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::App => "Group every process of the same program",
            Self::Tree => "Show which process started which",
            Self::Folder => "Group by working folder, to see which project a tool belongs to",
            Self::User => "Group by the account it runs as",
            Self::None => "One flat list",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Column {
    Name,
    Pid,
    Cpu,
    CpuGraph,
    CpuTime,
    Memory,
    WorkingSet,
    PeakMemory,
    Commit,
    Disk,
    DiskRead,
    DiskWrite,
    DiskTotal,
    Network,
    NetworkTotal,
    Gpu,
    GpuMemory,
    GpuEngine,
    Threads,
    Handles,
    Ports,
    Connections,
    Started,
    Status,
    User,
    Priority,
    Elevated,
    Arch,
    Session,
    ParentPid,
    CommandLine,
    Folder,
    Path,
    Description,
    Company,
    Title,
    Services,
    ContextSwitches,
    PageFaults,
    HardFaults,
    PagedPool,
    NonPagedPool,
    Package,
}

impl Column {
    pub const ALL: [Self; 43] = [
        Self::Name,
        Self::Pid,
        Self::Cpu,
        Self::CpuGraph,
        Self::CpuTime,
        Self::Memory,
        Self::WorkingSet,
        Self::PeakMemory,
        Self::Commit,
        Self::Disk,
        Self::DiskRead,
        Self::DiskWrite,
        Self::DiskTotal,
        Self::Network,
        Self::NetworkTotal,
        Self::Gpu,
        Self::GpuMemory,
        Self::GpuEngine,
        Self::Threads,
        Self::Handles,
        Self::Ports,
        Self::Connections,
        Self::Started,
        Self::Status,
        Self::User,
        Self::Priority,
        Self::Elevated,
        Self::Arch,
        Self::Session,
        Self::ParentPid,
        Self::CommandLine,
        Self::Folder,
        Self::Path,
        Self::Description,
        Self::Company,
        Self::Title,
        Self::Services,
        Self::ContextSwitches,
        Self::PageFaults,
        Self::HardFaults,
        Self::PagedPool,
        Self::NonPagedPool,
        Self::Package,
    ];

    /// Few enough to take in at a glance. The others are a click away.
    pub const DEFAULT: [Self; 6] =
        [Self::Name, Self::Cpu, Self::Memory, Self::Disk, Self::Network, Self::Gpu];
    /// What was shown before the look became simpler.
    pub const FORMER_DEFAULT: [Self; 13] = [
        Self::Name,
        Self::Pid,
        Self::Cpu,
        Self::CpuGraph,
        Self::Memory,
        Self::Disk,
        Self::Network,
        Self::Gpu,
        Self::GpuMemory,
        Self::Ports,
        Self::Started,
        Self::Folder,
        Self::CommandLine,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Pid => "PID",
            Self::Cpu => "CPU",
            Self::CpuGraph => "CPU trend",
            Self::CpuTime => "CPU time",
            Self::Memory => "Memory",
            Self::WorkingSet => "Working set",
            Self::PeakMemory => "Peak memory",
            Self::Commit => "Commit",
            Self::Disk => "Disk",
            Self::DiskRead => "Read",
            Self::DiskWrite => "Write",
            Self::DiskTotal => "Disk total",
            Self::Network => "Network",
            Self::NetworkTotal => "Net total",
            Self::Gpu => "GPU",
            Self::GpuMemory => "GPU mem",
            Self::GpuEngine => "GPU engine",
            Self::Threads => "Threads",
            Self::Handles => "Handles",
            Self::Ports => "Ports",
            Self::Connections => "Conns",
            Self::Started => "Age",
            Self::Status => "Status",
            Self::User => "User",
            Self::Priority => "Priority",
            Self::Elevated => "Rights",
            Self::Arch => "Type",
            Self::Session => "Session",
            Self::ParentPid => "Parent",
            Self::CommandLine => "Command line",
            Self::Folder => "Working folder",
            Self::Path => "Program path",
            Self::Description => "Description",
            Self::Company => "Company",
            Self::Title => "Window title",
            Self::Services => "Services",
            Self::ContextSwitches => "Switches/s",
            Self::PageFaults => "Faults/s",
            Self::HardFaults => "Hard faults/s",
            Self::PagedPool => "Paged pool",
            Self::NonPagedPool => "Non-paged",
            Self::Package => "Store package",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Self::Name => "Program, with services and window titles where they help",
            Self::Pid => "Process ID",
            Self::Cpu => "Share of all processor capacity in percent, over the last few seconds",
            Self::CpuGraph => "CPU over the last minute",
            Self::CpuTime => "Total processor time used since it started",
            Self::Memory => "RAM used only by this process (private working set)",
            Self::WorkingSet => "All RAM in use, including parts shared with other processes",
            Self::PeakMemory => "The most RAM it has ever used",
            Self::Commit => "Memory it has asked for, in RAM or the page file. Leaks show up here",
            Self::Disk => "Reads plus writes per second. Includes cached files and pipes",
            Self::DiskRead => "Bytes read per second",
            Self::DiskWrite => "Bytes written per second",
            Self::DiskTotal => "Bytes read and written since it started",
            Self::Network => "Sent plus received per second",
            Self::NetworkTotal => "Sent plus received since it started",
            Self::Gpu => "Busiest graphics engine used by this process",
            Self::GpuMemory => "Dedicated graphics memory",
            Self::GpuEngine => "Which part of the GPU it is using",
            Self::Threads => "Number of threads",
            Self::Handles => "Open files, keys, events and so on. Endless growth means a leak",
            Self::Ports => "TCP ports it is listening on",
            Self::Connections => "Open network connections",
            Self::Started => "How long it has been running",
            Self::Status => "Running, suspended or not responding",
            Self::User => "Account it runs as",
            Self::Priority => "Scheduling priority",
            Self::Elevated => "Whether it runs with administrator rights",
            Self::Arch => "64-bit, 32-bit or ARM",
            Self::Session => "Windows session",
            Self::ParentPid => "PID of the process that started it",
            Self::CommandLine => "The full command it was started with",
            Self::Folder => "The folder it is working in",
            Self::Path => "Location of the program file",
            Self::Description => "Description from the program file",
            Self::Company => "Publisher named in the program file",
            Self::Title => "Title of its front window",
            Self::Services => "Windows services running inside it",
            Self::ContextSwitches => "How often its threads are scheduled. Shows busy waiting",
            Self::PageFaults => "Memory pages brought in per second, mostly from RAM",
            Self::HardFaults => "Memory pages read back from disk per second",
            Self::PagedPool => "Kernel memory that can be paged out",
            Self::NonPagedPool => "Kernel memory that always stays in RAM",
            Self::Package => "Store package it belongs to",
        }
    }

    pub fn numeric(self) -> bool {
        !matches!(
            self,
            Self::Name
                | Self::CpuGraph
                | Self::GpuEngine
                | Self::Ports
                | Self::Status
                | Self::User
                | Self::Priority
                | Self::Elevated
                | Self::Arch
                | Self::CommandLine
                | Self::Folder
                | Self::Path
                | Self::Description
                | Self::Company
                | Self::Title
                | Self::Services
                | Self::Package
        )
    }

    /// Biggest first for amounts, A to Z for text.
    pub fn starts_descending(self) -> bool {
        (self.numeric() && !matches!(self, Self::Pid | Self::ParentPid | Self::Session))
            || self == Self::CpuGraph
    }

    pub fn default_width(self) -> f32 {
        match self {
            Self::Name => 250.0,
            Self::CommandLine => 520.0,
            Self::Path | Self::Folder => 260.0,
            Self::Description | Self::Title | Self::Services | Self::Package => 220.0,
            Self::Company => 160.0,
            Self::CpuGraph => 90.0,
            Self::Ports => 104.0,
            Self::GpuEngine | Self::Status | Self::User | Self::Priority => 104.0,
            Self::Cpu | Self::Gpu => 84.0,
            Self::Pid | Self::Session | Self::ParentPid => 72.0,
            Self::Threads | Self::Handles | Self::Connections | Self::Arch => 84.0,
            _ => 104.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum RowKind {
    Process,
    /// A heading over several processes. `label` is what they share.
    Group {
        label: Arc<str>,
        id: Arc<str>,
    },
}

#[derive(Clone, Debug)]
pub struct Row {
    pub kind: RowKind,
    /// For a group, the process whose icon and name stand for it.
    pub index: usize,
    pub depth: u16,
    pub children: u32,
    pub expanded: bool,
    /// Own numbers, or the sum when this row stands for hidden ones.
    pub usage: Usage,
    /// Shown for context only; it does not match the search itself.
    pub dimmed: bool,
    /// The processes `usage` adds up, as a range of [`Rows::members`].
    span: Range<usize>,
}

/// Names a row across refreshes, wherever it moves to.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RowId {
    Process(ProcKey),
    Group(Arc<str>),
}

impl Row {
    pub fn id(&self, s: &Snapshot) -> RowId {
        match &self.kind {
            RowKind::Process => RowId::Process(s.procs[self.index].key),
            RowKind::Group { id, .. } => RowId::Group(id.clone()),
        }
    }
}

/// Where each row was before.
pub type Order = HashMap<RowId, u32>;

/// What the user has opened and closed.
#[derive(Clone, Debug, Default)]
pub struct Expansion {
    /// Groups start closed and are remembered by name.
    pub groups: HashSet<Arc<str>>,
    /// Tree nodes start open and are remembered by process.
    pub collapsed: HashSet<ProcKey>,
}

pub struct View<'a> {
    pub query: &'a Query,
    pub group: GroupBy,
    pub sort: Column,
    pub descending: bool,
    pub expansion: &'a Expansion,
    /// Keeps rows in this order while the user is aiming at one. New rows go last.
    pub hold: Option<&'a Order>,
}

impl View<'_> {
    fn rank(&self, id: &RowId) -> u32 {
        self.hold.and_then(|h| h.get(id)).copied().unwrap_or(u32::MAX)
    }

    /// A program with one process has a plain row, and a group row as soon as a second starts.
    /// Both stand in the same place.
    fn rank_of_group(&self, s: &Snapshot, id: &Arc<str>, members: &[usize]) -> u32 {
        if self.hold.is_none() {
            return u32::MAX;
        }
        members
            .iter()
            .map(|&i| self.rank(&RowId::Process(s.procs[i].key)))
            .chain([self.rank(&RowId::Group(id.clone()))])
            .min()
            .unwrap_or(u32::MAX)
    }
}

#[derive(Default)]
pub struct Rows {
    pub rows: Vec<Row>,
    members: Vec<usize>,
    /// Processes that match the search.
    pub matched: usize,
    pub total: Usage,
}

impl Rows {
    /// Indexes of the processes a row stands for: itself, a whole group, or a closed branch.
    pub fn members(&self, row: &Row) -> &[usize] {
        &self.members[row.span.clone()]
    }

    pub fn find(&self, s: &Snapshot, id: &RowId) -> Option<&Row> {
        self.rows.iter().find(|r| r.id(s) == *id)
    }

    fn single(&mut self, s: &Snapshot, index: usize, depth: u16) {
        let start = self.members.len();
        self.members.push(index);
        self.rows.push(Row {
            kind: RowKind::Process,
            index,
            depth,
            children: 0,
            expanded: false,
            usage: s.procs[index].usage,
            dimmed: false,
            span: start..start + 1,
        });
    }
}

pub fn build(s: &Snapshot, view: &View<'_>) -> Rows {
    let matching: Vec<usize> = (0..s.procs.len())
        .filter(|&i| s.procs[i].key.pid != 0 && view.query.matches(&s.procs[i], s.at))
        .collect();
    let mut out = Rows { matched: matching.len(), ..Default::default() };
    for &i in &matching {
        out.total.add(&s.procs[i].usage);
    }
    match view.group {
        GroupBy::None => {
            let mut order = matching;
            order.sort_by(|&a, &b| compare(&s.procs[a], &s.procs[b], view));
            for i in order {
                out.single(s, i, 0);
            }
        }
        GroupBy::Tree => tree(s, view, &matching, &mut out),
        by => grouped(s, view, &matching, by, &mut out),
    }
    out
}

/// The value a column sorts by when rows can be sums.
fn usage_key(u: &Usage, column: Column) -> Option<f64> {
    Some(match column {
        // Rounded, so rows that show the same number do not swap places every second.
        Column::Cpu | Column::CpuGraph => (u.cpu_smooth as f64 * 10.0).round(),
        Column::Memory => u.memory as f64,
        Column::Commit => u.commit as f64,
        Column::Disk => u.disk(),
        Column::DiskRead => u.read,
        Column::DiskWrite => u.write,
        Column::Network => u.net.unwrap_or(-1.0),
        Column::Gpu => (u.gpu as f64 * 10.0).round(),
        Column::GpuMemory => u.gpu_memory as f64,
        Column::Threads => u.threads as f64,
        Column::Handles => u.handles as f64,
        _ => return None,
    })
}

fn number_key(p: &Proc, column: Column) -> Option<f64> {
    if let Some(v) = usage_key(&p.usage, column) {
        return Some(v);
    }
    Some(match column {
        Column::Pid => p.key.pid as f64,
        Column::CpuTime => p.cpu_time as f64,
        Column::WorkingSet => p.ws as f64,
        Column::PeakMemory => p.ws_peak as f64,
        Column::DiskTotal => (p.read_total + p.write_total) as f64,
        Column::NetworkTotal => p.net_total.map_or(-1.0, |v| v as f64),
        Column::Connections => p.connections as f64,
        // Sorting by age: oldest first means smallest start time first.
        Column::Started => -(p.key.start as f64),
        Column::Status => p.status as u8 as f64,
        Column::Priority => p.base_priority as f64,
        Column::Elevated => p.info.integrity as u8 as f64,
        Column::Arch => p.info.arch as u8 as f64,
        Column::Session => p.session as f64,
        Column::ParentPid => p.ppid as f64,
        Column::ContextSwitches => p.context_switches,
        Column::PageFaults => p.page_faults,
        Column::HardFaults => p.hard_faults,
        Column::PagedPool => p.paged_pool as f64,
        Column::NonPagedPool => p.nonpaged_pool as f64,
        Column::Ports => p.ports.first().map_or(f64::MAX, |v| *v as f64),
        _ => return None,
    })
}

fn text_key(p: &Proc, column: Column) -> &str {
    match column {
        Column::CommandLine => p.info.cmdline.as_deref().unwrap_or(""),
        Column::Folder => p.info.cwd.as_deref().unwrap_or(""),
        Column::Path => p.info.path.as_deref().unwrap_or(""),
        Column::User => p.info.user.as_deref().unwrap_or(""),
        Column::Package => p.info.package.as_deref().unwrap_or(""),
        Column::Description => p.description(),
        Column::Company => p.company(),
        Column::Title => p.titles.first().map_or("", |t| t),
        Column::Services => p.services.first().map_or("", |t| t),
        Column::GpuEngine => p.gpu_engine.map_or("", |e| e.label()),
        _ => &p.name,
    }
}

fn compare_text(a: &str, b: &str) -> Ordering {
    // Rows with nothing to show go last whichever way the column is sorted.
    a.chars().flat_map(char::to_lowercase).cmp(b.chars().flat_map(char::to_lowercase))
}

fn directed(order: Ordering, descending: bool) -> Ordering {
    if descending { order.reverse() } else { order }
}

fn compare(a: &Proc, b: &Proc, view: &View<'_>) -> Ordering {
    if view.hold.is_some() {
        let rank = |p: &Proc| view.rank(&RowId::Process(p.key));
        let held = rank(a).cmp(&rank(b));
        if held.is_ne() {
            return held;
        }
    }
    let main = match (number_key(a, view.sort), number_key(b, view.sort)) {
        (Some(x), Some(y)) => directed(x.total_cmp(&y), view.descending),
        _ => {
            let (x, y) = (text_key(a, view.sort), text_key(b, view.sort));
            x.is_empty()
                .cmp(&y.is_empty())
                .then_with(|| directed(compare_text(x, y), view.descending))
        }
    };
    main.then_with(|| compare_text(&a.name, &b.name)).then_with(|| a.key.cmp(&b.key))
}

fn group_of(p: &Proc, by: GroupBy) -> (Arc<str>, Arc<str>) {
    let known = |value: &Option<Arc<str>>, fallback: &str| -> (Arc<str>, Arc<str>) {
        match value {
            Some(v) => (v.to_lowercase().into(), v.clone()),
            None => (Arc::from(""), fallback.into()),
        }
    };
    match by {
        GroupBy::User => known(&p.info.user, "System and other users (needs admin)"),
        GroupBy::Folder => known(&p.info.cwd, "Unknown folder (needs admin)"),
        _ => {
            // The program file decides, so two tools that share a name stay apart.
            let id = p.info.path.as_ref().unwrap_or(&p.name).to_lowercase();
            (id.into(), p.name.clone())
        }
    }
}

fn grouped(s: &Snapshot, view: &View<'_>, matching: &[usize], by: GroupBy, out: &mut Rows) {
    struct Group {
        id: Arc<str>,
        label: Arc<str>,
        members: Vec<usize>,
        usage: Usage,
        rank: u32,
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut slots: HashMap<Arc<str>, usize> = HashMap::new();
    for &i in matching {
        let (id, label) = group_of(&s.procs[i], by);
        let slot = *slots.entry(id.clone()).or_insert_with(|| {
            groups.push(Group {
                id,
                label,
                members: Vec::new(),
                usage: Usage::default(),
                rank: u32::MAX,
            });
            groups.len() - 1
        });
        groups[slot].members.push(i);
        groups[slot].usage.add(&s.procs[i].usage);
    }
    for g in &mut groups {
        g.members.sort_by(|&a, &b| compare(&s.procs[a], &s.procs[b], view));
        g.rank = view.rank_of_group(s, &g.id, &g.members);
    }
    groups.sort_by(|a, b| {
        let by_sum = match (usage_key(&a.usage, view.sort), usage_key(&b.usage, view.sort)) {
            (Some(x), Some(y)) => directed(x.total_cmp(&y), view.descending),
            _ if view.sort == Column::Name => {
                directed(compare_text(&a.label, &b.label), view.descending)
            }
            _ => Ordering::Equal,
        };
        // Otherwise a group stands where its first member would.
        a.rank
            .cmp(&b.rank)
            .then(by_sum)
            .then_with(|| compare(&s.procs[a.members[0]], &s.procs[b.members[0]], view))
            .then_with(|| a.id.cmp(&b.id))
    });
    for g in groups {
        // One process under a heading of its own name is just noise.
        if g.members.len() == 1 && by == GroupBy::App {
            out.single(s, g.members[0], 0);
            continue;
        }
        let expanded = view.expansion.groups.contains(&g.id);
        let start = out.members.len();
        out.members.extend(&g.members);
        out.rows.push(Row {
            kind: RowKind::Group { label: g.label, id: g.id },
            index: representative(s, &g.members),
            depth: 0,
            children: g.members.len() as u32,
            expanded,
            usage: g.usage,
            dimmed: false,
            span: start..start + g.members.len(),
        });
        if expanded {
            for i in g.members {
                out.single(s, i, 1);
            }
        }
    }
}

/// Prefer a process with a window: its title says what the group is doing.
fn representative(s: &Snapshot, members: &[usize]) -> usize {
    *members
        .iter()
        .min_by_key(|&&i| {
            let p = &s.procs[i];
            (!p.is_app(), p.status == Status::Exited, p.key.start)
        })
        .expect("groups are never empty")
}

fn tree(s: &Snapshot, view: &View<'_>, matching: &[usize], out: &mut Rows) {
    let children = s.branches();
    let mut keep = vec![false; s.procs.len()];
    let mut matched = vec![false; s.procs.len()];
    for &i in matching {
        matched[i] = true;
        // Keep the way up to the root, so a match is never shown without its parents.
        let mut at = Some(i);
        while let Some(j) = at {
            if std::mem::replace(&mut keep[j], true) {
                break;
            }
            at = s
                .starter(&s.procs[j])
                .and_then(|k| s.procs.binary_search_by_key(&k, |p| p.key).ok());
        }
    }
    let empty = Vec::new();
    let mut totals = vec![None; s.procs.len()];
    let roots: Vec<usize> =
        (0..s.procs.len()).filter(|&i| keep[i] && s.starter(&s.procs[i]).is_none()).collect();
    let walker =
        Tree { s, view, keep: &keep, matched: &matched, children: &children, empty: &empty };
    for &r in &roots {
        walker.total(r, &mut totals, 0);
    }
    walker.emit(roots, 0, &totals, out);
}

struct Tree<'a> {
    s: &'a Snapshot,
    view: &'a View<'a>,
    keep: &'a [bool],
    matched: &'a [bool],
    children: &'a HashMap<ProcKey, Vec<usize>>,
    empty: &'a Vec<usize>,
}

/// Deeper than any real process tree, and safe for the stack.
const MAX_DEPTH: u16 = 128;

impl Tree<'_> {
    fn kids(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        self.children
            .get(&self.s.procs[i].key)
            .unwrap_or(self.empty)
            .iter()
            .copied()
            .filter(|&c| self.keep[c])
    }

    /// Usage and size of a whole subtree.
    fn total(&self, i: usize, totals: &mut [Option<(Usage, u32)>], depth: u16) -> (Usage, u32) {
        let mut sum = self.s.procs[i].usage;
        let mut count = 0;
        if depth < MAX_DEPTH {
            for c in self.kids(i) {
                let (usage, below) = self.total(c, totals, depth + 1);
                sum.add(&usage);
                count += below + 1;
            }
        }
        totals[i] = Some((sum, count));
        (sum, count)
    }

    fn emit(
        &self,
        mut level: Vec<usize>,
        depth: u16,
        totals: &[Option<(Usage, u32)>],
        out: &mut Rows,
    ) {
        let of = |i: usize| totals[i].unwrap_or_default();
        let rank = |i: usize| self.view.rank(&RowId::Process(self.s.procs[i].key));
        level.sort_by(|&a, &b| {
            let (x, y) = (of(a).0, of(b).0);
            let by_sum = match (usage_key(&x, self.view.sort), usage_key(&y, self.view.sort)) {
                (Some(x), Some(y)) => directed(x.total_cmp(&y), self.view.descending),
                _ => Ordering::Equal,
            };
            rank(a)
                .cmp(&rank(b))
                .then(by_sum)
                .then_with(|| compare(&self.s.procs[a], &self.s.procs[b], self.view))
        });
        for i in level {
            let p = &self.s.procs[i];
            let (sum, below) = of(i);
            let expanded = below > 0 && !self.view.expansion.collapsed.contains(&p.key);
            let start = out.members.len();
            out.members.push(i);
            if !expanded {
                let mut at = start;
                while at < out.members.len() && out.members.len() - start <= below as usize {
                    let kids: Vec<usize> = self.kids(out.members[at]).collect();
                    out.members.extend(kids);
                    at += 1;
                }
            }
            out.rows.push(Row {
                kind: RowKind::Process,
                index: i,
                depth,
                children: below,
                expanded,
                // A closed node speaks for everything inside it.
                usage: if expanded { p.usage } else { sum },
                dimmed: !self.matched[i],
                span: start..out.members.len(),
            });
            if expanded && depth < MAX_DEPTH {
                self.emit(self.kids(i).collect(), depth + 1, totals, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::snapshot::testing::*;
    use super::*;
    use crate::sys::procinfo::ProcInfo;

    fn with(mut p: Proc, cpu: f32, memory: u64) -> Proc {
        p.usage.cpu = cpu;
        p.usage.cpu_smooth = cpu;
        p.usage.memory = memory;
        p
    }

    /// shell(1) -> node(2) -> node(3), plus editor(4) and an orphan node(5).
    fn sample() -> Snapshot {
        snapshot(vec![
            with(proc(1, 0, "shell.exe"), 0.0, 10),
            with(proc(2, 1, "node.exe"), 5.0, 100),
            with(proc(3, 2, "node.exe"), 30.0, 50),
            with(proc(4, 0, "editor.exe"), 20.0, 500),
            with(proc(5, 99, "node.exe"), 1.0, 7),
        ])
    }

    fn show(s: &Snapshot, r: &Rows) -> Vec<String> {
        r.rows
            .iter()
            .map(|row| {
                let p = &s.procs[row.index];
                let name = match &row.kind {
                    RowKind::Group { label, .. } => format!("[{label} {}]", row.children),
                    RowKind::Process => format!("{}", p.key.pid),
                };
                format!("{}{name}", ">".repeat(row.depth as usize))
            })
            .collect()
    }

    fn view<'a>(q: &'a Query, group: GroupBy, sort: Column, e: &'a Expansion) -> View<'a> {
        let descending = sort.starts_descending();
        View { query: q, group, sort, descending, expansion: e, hold: None }
    }

    fn order(s: &Snapshot, r: &Rows) -> Order {
        r.rows.iter().enumerate().map(|(i, row)| (row.id(s), i as u32)).collect()
    }

    #[test]
    fn held_rows_stay_where_they_were() {
        for group in GroupBy::ALL {
            let mut s = sample();
            let (q, mut e) = (Query::default(), Expansion::default());
            // The program group, and the one for unknown folders and users.
            e.groups.extend(["node.exe".into(), "".into()]);
            let mut v = view(&q, group, Column::Cpu, &e);
            let before = build(&s, &v);
            let held = order(&s, &before);
            // The order by CPU is now the other way round.
            for p in &mut s.procs {
                p.usage.cpu_smooth = 100.0 - p.usage.cpu_smooth;
            }
            assert_ne!(show(&s, &build(&s, &v)), show(&s, &before), "{group:?}");
            v.hold = Some(&held);
            assert_eq!(show(&s, &build(&s, &v)), show(&s, &before), "{group:?}");
        }
    }

    #[test]
    fn a_second_process_does_not_move_a_held_program() {
        let mut s = sample();
        let (q, e) = (Query::default(), Expansion::default());
        let mut v = view(&q, GroupBy::App, Column::Cpu, &e);
        let held = order(&s, &build(&s, &v));
        s.procs.push(with(proc(6, 0, "editor.exe"), 90.0, 1));
        s.procs.push(with(proc(7, 0, "new.exe"), 99.0, 1));
        v.hold = Some(&held);
        let r = build(&s, &v);
        assert_eq!(show(&s, &r), ["[node.exe 3]", "[editor.exe 2]", "1", "7"]);
    }

    #[test]
    fn rows_know_which_processes_they_stand_for() {
        let s = sample();
        let pids = |r: &Rows, row: usize| -> Vec<u32> {
            r.members(&r.rows[row]).iter().map(|&i| s.procs[i].key.pid).collect()
        };
        let (q, mut e) = (Query::parse("cpu>3"), Expansion::default());
        let r = build(&s, &view(&q, GroupBy::App, Column::Cpu, &e));
        assert_eq!(show(&s, &r), ["[node.exe 2]", "4"]);
        assert_eq!((pids(&r, 0), pids(&r, 1)), (vec![3, 2], vec![4]), "only what matches");

        let q = Query::default();
        let r = build(&s, &view(&q, GroupBy::Tree, Column::Cpu, &e));
        assert_eq!(pids(&r, 0), [1], "an open branch stands for itself");
        e.collapsed.insert(s.procs[0].key);
        let r = build(&s, &view(&q, GroupBy::Tree, Column::Cpu, &e));
        assert_eq!(pids(&r, 0), [1, 2, 3], "a closed one for all below");
        let id = r.rows[1].id(&s);
        assert_eq!(r.find(&s, &id).unwrap().index, 3);
    }

    #[test]
    fn groups_sum_their_members_and_sort_by_the_sum() {
        let s = sample();
        let (q, mut e) = (Query::default(), Expansion::default());
        let r = build(&s, &view(&q, GroupBy::App, Column::Cpu, &e));
        assert_eq!(show(&s, &r), ["[node.exe 3]", "4", "1"]);
        assert_eq!(r.rows[0].usage.cpu, 36.0);
        assert_eq!(r.rows[0].usage.memory, 157);
        assert_eq!(r.matched, 5);
        assert_eq!(r.total.memory, 667);
        e.groups.insert("node.exe".into());
        let r = build(&s, &view(&q, GroupBy::App, Column::Cpu, &e));
        assert_eq!(show(&s, &r), ["[node.exe 3]", ">3", ">2", ">5", "4", "1"]);
        let r = build(&s, &view(&q, GroupBy::App, Column::Memory, &e));
        assert_eq!(show(&s, &r)[0], "4");
    }

    #[test]
    fn same_name_different_program_stays_apart() {
        let mut s = sample();
        for (i, path) in [(1, r"C:\a\node.exe"), (2, r"C:\A\NODE.exe"), (4, r"C:\b\node.exe")] {
            s.procs[i].info = Arc::new(ProcInfo { path: Some(path.into()), ..Default::default() });
        }
        let (q, e) = (Query::default(), Expansion::default());
        let r = build(&s, &view(&q, GroupBy::App, Column::Cpu, &e));
        assert_eq!(show(&s, &r), ["[node.exe 2]", "4", "5", "1"]);
    }

    #[test]
    fn tree_nests_and_closed_nodes_speak_for_their_children() {
        let s = sample();
        let (q, mut e) = (Query::default(), Expansion::default());
        let r = build(&s, &view(&q, GroupBy::Tree, Column::Cpu, &e));
        // shell's subtree uses 35%, more than editor's 20%.
        assert_eq!(show(&s, &r), ["1", ">2", ">>3", "4", "5"]);
        assert_eq!(r.rows[0].usage.cpu, 0.0, "open: its own usage");
        e.collapsed.insert(s.procs[0].key);
        let r = build(&s, &view(&q, GroupBy::Tree, Column::Cpu, &e));
        assert_eq!(show(&s, &r), ["1", "4", "5"]);
        assert_eq!((r.rows[0].usage.cpu, r.rows[0].children), (35.0, 2));
    }

    #[test]
    fn programs_opened_from_the_desktop_stand_on_their_own() {
        let s = snapshot(vec![
            proc(1, 0, "explorer.exe"),
            proc(2, 1, "terminal.exe"),
            proc(3, 2, "node.exe"),
        ]);
        let (q, e) = (Query::default(), Expansion::default());
        let r = build(&s, &view(&q, GroupBy::Tree, Column::Pid, &e));
        assert_eq!(show(&s, &r), ["1", "2", ">3"]);
    }

    #[test]
    fn a_match_in_the_tree_brings_its_parents() {
        let s = sample();
        let (q, e) = (Query::parse("pid:3"), Expansion::default());
        let r = build(&s, &view(&q, GroupBy::Tree, Column::Name, &e));
        assert_eq!(show(&s, &r), ["1", ">2", ">>3"]);
        assert_eq!(r.rows.iter().map(|r| r.dimmed).collect::<Vec<_>>(), [true, true, false]);
        assert_eq!(r.matched, 1);
    }

    #[test]
    fn cycles_from_reused_pids_terminate() {
        let mut s = sample();
        let (a, b) = (s.procs[1].key, s.procs[2].key);
        s.procs[1].parent = Some(b);
        s.procs[2].parent = Some(a);
        let (q, e) = (Query::default(), Expansion::default());
        // Neither is reachable from a root, but nothing may hang or crash.
        build(&s, &view(&q, GroupBy::Tree, Column::Cpu, &e));
    }

    #[test]
    fn text_sort_puts_blanks_last_both_ways() {
        let mut s = sample();
        for (i, cwd) in [(0, "b"), (1, "A")] {
            s.procs[i].info = Arc::new(ProcInfo { cwd: Some(cwd.into()), ..Default::default() });
        }
        let (q, e) = (Query::default(), Expansion::default());
        let mut v = view(&q, GroupBy::None, Column::Folder, &e);
        assert_eq!(show(&s, &build(&s, &v))[..2], ["2", "1"]);
        v.descending = true;
        assert_eq!(show(&s, &build(&s, &v))[..2], ["1", "2"]);
    }

    #[test]
    fn folder_groups_keep_unknown_together() {
        let mut s = sample();
        s.procs[1].info = Arc::new(ProcInfo { cwd: Some(r"C:\Shop".into()), ..Default::default() });
        s.procs[2].info = Arc::new(ProcInfo { cwd: Some(r"c:\shop".into()), ..Default::default() });
        let (q, e) = (Query::default(), Expansion::default());
        let r = build(&s, &view(&q, GroupBy::Folder, Column::Cpu, &e));
        assert_eq!(show(&s, &r), [r"[C:\Shop 2]", "[Unknown folder (needs admin) 3]"]);
    }

    #[test]
    fn every_column_is_listed_once_and_sorts() {
        let unique: HashSet<_> = Column::ALL.iter().collect();
        assert_eq!(unique.len(), Column::ALL.len());
        let s = sample();
        let (q, e) = (Query::default(), Expansion::default());
        for c in Column::ALL {
            for g in GroupBy::ALL {
                build(&s, &view(&q, g, c, &e));
            }
        }
    }
}
