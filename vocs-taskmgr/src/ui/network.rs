//! Who is listening, and who is talking to whom.

use super::list::{Item, List, Look, MenuAt};
use super::menu::{self, Target};
use super::table::{Cell, Col};
use super::theme::{Palette, glyph};
use super::widgets::{self, search_box, segmented};
use super::{Go, Shell, dialogs::entry};
use crate::model::format::{count, duration};
use crate::model::snapshot::Snapshot;
use crate::sys::TICKS_PER_SEC;
use crate::sys::actions;
use crate::sys::conns::{Conn, Proto, TcpState};
use crate::sys::process::ProcKey;
use eframe::egui::{Id, RichText, Ui};
use std::borrow::Cow;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Ports,
    Connections,
    Udp,
}

#[derive(Clone, Copy, Debug, PartialEq, Hash)]
enum NetCol {
    Process,
    Pid,
    Port,
    Reach,
    Address,
    Remote,
    RemotePort,
    State,
    Age,
}

struct NetRow {
    conn: Conn,
    name: Arc<str>,
    /// Every local address of the same port, such as IPv4 and IPv6.
    addresses: Vec<IpAddr>,
    seconds: Option<f64>,
}

/// What usually sits behind a port.
fn usual(port: u16) -> &'static str {
    match port {
        22 => "SSH",
        25 | 465 | 587 => "Mail",
        53 => "DNS",
        80 => "HTTP",
        123 => "Time",
        135 => "Windows RPC",
        137..=139 | 445 => "File sharing",
        143 | 993 => "IMAP",
        443 => "HTTPS",
        1433 => "SQL Server",
        1883 | 8883 => "MQTT",
        2375 | 2376 => "Docker",
        3306 => "MySQL",
        3389 => "Remote Desktop",
        4001 | 4002 | 7496 | 7497 => "IB API",
        5037 => "Android adb",
        5173 | 4173 => "Vite",
        5228 => "Google push",
        5353 => "mDNS",
        5432 => "PostgreSQL",
        5672 => "RabbitMQ",
        6379 => "Redis",
        6443 => "Kubernetes",
        8883..=8890 => "",
        9092 => "Kafka",
        9222 | 9229 => "Debugger",
        11434 => "Ollama",
        27017 => "MongoDB",
        _ => "",
    }
}

fn with_usual(port: u16) -> String {
    match usual(port) {
        "" => port.to_string(),
        name => format!("{port} · {name}"),
    }
}

fn reach(addresses: &[IpAddr]) -> Cow<'static, str> {
    if addresses.iter().any(|ip| ip.is_unspecified()) {
        return "Every network".into();
    }
    match addresses.iter().filter(|ip| !ip.is_loopback()).count() {
        0 => "This PC only".into(),
        1 => "One network".into(),
        n => format!("{n} networks").into(),
    }
}

impl Item<NetCol> for NetRow {
    fn key(&self) -> u64 {
        Id::unique((self.conn, "connection")).value()
    }

    fn text(&self, c: NetCol) -> Cow<'_, str> {
        let n = &self.conn;
        match c {
            NetCol::Process => (&*self.name).into(),
            NetCol::Pid => n.pid.to_string().into(),
            NetCol::Port => with_usual(n.local.port()).into(),
            NetCol::Reach => reach(&self.addresses),
            NetCol::Address => {
                let all: Vec<String> = self.addresses.iter().map(|ip| ip.to_string()).collect();
                all.join(", ").into()
            }
            NetCol::Remote => n.remote.map(|r| r.ip().to_string()).unwrap_or_default().into(),
            NetCol::RemotePort => n.remote.map(|r| with_usual(r.port())).unwrap_or_default().into(),
            NetCol::State => n.state.map_or("", |s| s.label()).into(),
            NetCol::Age => self.seconds.map(duration).unwrap_or_default().into(),
        }
    }

    fn number(&self, c: NetCol) -> Option<f64> {
        match c {
            NetCol::Pid => Some(self.conn.pid as f64),
            NetCol::Port => Some(self.conn.local.port() as f64),
            NetCol::RemotePort => Some(self.conn.remote.map_or(-1.0, |r| r.port() as f64)),
            NetCol::Age => Some(self.seconds.unwrap_or(-1.0)),
            _ => None,
        }
    }

    fn paint(&self, cell: &Cell<'_>, c: NetCol, look: &mut Look<'_>) -> bool {
        match c {
            NetCol::Process => look.process(cell, self.conn.pid, &self.name),
            NetCol::Reach => {
                let text = reach(&self.addresses);
                // Open to other computers is worth noticing.
                let (glyph, color) = match &*text {
                    "This PC only" => (glyph::LOCK, cell.p.dim),
                    _ => (glyph::NETWORK, cell.p.warning),
                };
                cell.status(glyph, color, &text);
            }
            NetCol::State if self.conn.state != Some(TcpState::Established) => {
                cell.dim(&self.text(c));
            }
            NetCol::Pid | NetCol::Address | NetCol::Age => {
                cell.dim(&self.text(c));
            }
            _ => {
                cell.text(&self.text(c));
            }
        }
        false
    }
}

pub struct Network {
    view: View,
    pub search: String,
    ports: List<NetCol>,
    connections: List<NetCol>,
    udp: List<NetCol>,
    rows: Vec<NetRow>,
    made: Option<(u64, View)>,
    menu: MenuAt,
    chosen: Option<(Conn, Target)>,
}

impl Default for Network {
    fn default() -> Self {
        let process = || Col::new(NetCol::Process, "Process", 230.0);
        let pid = || Col::new(NetCol::Pid, "PID", 70.0).number();
        let age = || Col::new(NetCol::Age, "Open for", 100.0).number();
        let listening = || {
            vec![
                Col::new(NetCol::Port, "Port", 150.0).help("Port, and what normally uses it"),
                process(),
                pid(),
                Col::new(NetCol::Reach, "Reachable from", 150.0)
                    .help("Whether other computers can connect to it"),
                Col::new(NetCol::Address, "Address", 230.0),
                age(),
            ]
        };
        let connections = vec![
            process(),
            pid(),
            Col::new(NetCol::Remote, "Connected to", 230.0),
            Col::new(NetCol::RemotePort, "Remote port", 140.0),
            Col::new(NetCol::State, "State", 170.0),
            Col::new(NetCol::Address, "From", 170.0),
            Col::new(NetCol::Port, "Local port", 110.0),
            age(),
        ];
        Self {
            view: View::Ports,
            search: String::new(),
            ports: List::new("ports", listening(), NetCol::Port, false),
            connections: List::new("connections", connections, NetCol::Process, false),
            udp: List::new("udp", listening(), NetCol::Port, false),
            rows: Vec::new(),
            made: None,
            menu: MenuAt::default(),
            chosen: None,
        }
    }
}

fn rows(s: &Snapshot, view: View) -> Vec<NetRow> {
    let wanted = |c: &&Conn| match view {
        View::Ports => c.listening(),
        View::Connections => c.proto == Proto::Tcp && !c.listening(),
        View::Udp => c.proto == Proto::Udp,
    };
    let mut out: Vec<NetRow> = Vec::new();
    let mut seen: HashMap<(u32, u16), usize> = HashMap::new();
    for c in s.conns.iter().filter(wanted) {
        if view != View::Connections {
            // The same port on IPv4 and IPv6 is one thing to a person.
            if let Some(&i) = seen.get(&(c.pid, c.local.port())) {
                if !out[i].addresses.contains(&c.local.ip()) {
                    out[i].addresses.push(c.local.ip());
                }
                continue;
            }
            seen.insert((c.pid, c.local.port()), out.len());
        }
        let name = match (c.pid, s.by_pid(c.pid)) {
            // Windows keeps finished connections for a moment without an owner.
            (0, _) => Arc::from("Closed connection"),
            (_, Some(p)) => p.name.clone(),
            (_, None) => Arc::from("Unknown"),
        };
        let seconds = (c.created > 0).then(|| (s.at - c.created).max(0) as f64 / TICKS_PER_SEC);
        out.push(NetRow { conn: *c, name, addresses: vec![c.local.ip()], seconds });
    }
    out
}

impl Network {
    pub const SEARCH: &str = "network search";

    pub fn show(&mut self, ui: &mut Ui, shell: &mut Shell) {
        let p = Palette::of(ui.visuals());
        let s = shell.snapshot.clone();
        widgets::toolbar(ui, |ui| {
            let options = [
                (View::Ports, "Listening ports", "Programs that wait for connections"),
                (View::Connections, "Connections", "Open TCP connections"),
                (View::Udp, "UDP", "Programs that receive UDP"),
            ];
            segmented(ui, &mut self.view, &options);
            let hint = "Search: 3000, node, 192.168…";
            search_box(ui, Id::unique(Self::SEARCH), &mut self.search, hint, 280.0);
            let text = format!("{} shown", count(self.list().matches() as u64));
            ui.label(RichText::new(text).color(p.dim));
        });
        if self.made != Some((s.seq, self.view)) {
            self.rows = rows(&s, self.view);
            self.made = Some((s.seq, self.view));
        }
        let search = self.search.clone();
        let mut look = shell.look();
        let (list, rows) = match self.view {
            View::Ports => (&mut self.ports, &self.rows),
            View::Connections => (&mut self.connections, &self.rows),
            View::Udp => (&mut self.udp, &self.rows),
        };
        list.search = search;
        let out = list.show(ui, rows, s.seq, &mut look);
        let key = |i: usize| s.by_pid(self.rows[i].conn.pid).map(|p| p.key);
        if let Some(key) = out.opened.and_then(key) {
            shell.go = Some(Go::Process(key));
        }
        if let Some((i, at)) = out.menu {
            let keys: Vec<ProcKey> = key(i).into_iter().collect();
            self.chosen = Some((self.rows[i].conn, Target::new(keys)));
            self.menu.open(at);
        }
        let Some((conn, target)) = &self.chosen else { return };
        self.menu.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if let Some(key) = target.keys.first()
                && entry(ui, glyph::PROCESSES, "Show in Processes").clicked()
            {
                shell.go = Some(Go::Process(*key));
            }
            if conn.listening() && entry(ui, glyph::OPEN, "Open in browser").clicked() {
                actions::open(&format!("http://localhost:{}", conn.local.port()));
            }
            if entry(ui, glyph::COPY, "Copy address").clicked() {
                ui.ctx().copy_text(conn.remote.unwrap_or(conn.local).to_string());
            }
            if !target.keys.is_empty() {
                ui.separator();
                menu::process(ui, shell, target);
            }
        });
    }

    fn list(&self) -> &List<NetCol> {
        match self.view {
            View::Ports => &self.ports,
            View::Connections => &self.connections,
            View::Udp => &self.udp,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::snapshot::testing::{proc, snapshot};

    fn conn(local: &str, remote: Option<&str>, state: TcpState, pid: u32) -> Conn {
        Conn {
            proto: Proto::Tcp,
            local: local.parse().unwrap(),
            remote: remote.map(|r| r.parse().unwrap()),
            state: Some(state),
            pid,
            created: 0,
        }
    }

    #[test]
    fn one_row_per_port_whatever_the_ip_version() {
        let mut s = snapshot(vec![proc(7, 0, "node.exe")]);
        s.conns = Arc::new(vec![
            conn("0.0.0.0:3000", None, TcpState::Listening, 7),
            conn("[::]:3000", None, TcpState::Listening, 7),
            conn("127.0.0.1:9229", None, TcpState::Listening, 7),
            conn("127.0.0.1:3000", Some("127.0.0.1:5000"), TcpState::Established, 7),
        ]);
        let ports = rows(&s, View::Ports);
        assert_eq!(ports.len(), 2);
        assert_eq!(ports[0].text(NetCol::Address), "0.0.0.0, ::");
        assert_eq!(ports[0].text(NetCol::Reach), "Every network");
        assert_eq!(ports[1].text(NetCol::Reach), "This PC only");
        assert_eq!(ports[1].text(NetCol::Port), "9229 · Debugger");
        assert_eq!(&*ports[0].name, "node.exe");
        assert_eq!(rows(&s, View::Connections).len(), 1);
    }
}
