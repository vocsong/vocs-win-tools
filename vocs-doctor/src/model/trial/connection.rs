//! Finds out where a connection breaks: on the way to the router, behind it, at the name server, or
//! at the website. This is the only part of the app that sends something, and only when asked to.

use super::{State, Verdict, Watch};
use crate::model::finding::{Area, Finding, Severity, join};
use crate::model::fix::{Action, Fix};
use crate::model::format::duration;
use crate::model::known::name_server;
use crate::sys::net::Net;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::NetworkManagement::IpHelper::{
    ICMP_ECHO_REPLY, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho,
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Connection {
    /// Over Wi-Fi, which loses more than a cable.
    pub wireless: bool,
    pub router: Option<Hop>,
    /// Two well-known addresses, as either may be down.
    pub internet: Vec<Hop>,
    pub servers: Vec<Server>,
    pub web: Option<Web>,
    /// Seconds that this PC's clock is ahead.
    pub clock: Option<f64>,
    pub done: f32,
    pub finished: bool,
}

/// How a place answers to being knocked on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Hop {
    pub address: String,
    /// Milliseconds until each answer, and nothing where none came.
    pub knocks: Vec<Option<f32>>,
}

impl Hop {
    fn times(&self) -> Vec<f32> {
        self.knocks.iter().flatten().copied().collect()
    }

    pub fn lost(&self) -> f32 {
        let lost = self.knocks.iter().filter(|k| k.is_none()).count();
        if lost == 0 { 0.0 } else { lost as f32 / self.knocks.len() as f32 }
    }

    pub fn answers(&self) -> bool {
        self.knocks.iter().any(Option::is_some)
    }

    pub fn typical(&self) -> f32 {
        middle(&self.times())
    }

    /// How much the answers differ, which is what makes calls choppy.
    pub fn unrest(&self) -> f32 {
        let steps: Vec<f32> = self.times().windows(2).map(|w| (w[0] - w[1]).abs()).collect();
        if steps.is_empty() { 0.0 } else { steps.iter().sum::<f32>() / steps.len() as f32 }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Server {
    pub address: String,
    pub name: String,
    pub asked: u32,
    pub times: Vec<f32>,
    /// This PC uses it. The others are for comparing.
    pub own: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Web {
    /// The website answered as it should, after so many milliseconds.
    Fine(f32),
    /// Somebody else answered in its place.
    Changed,
    /// It does not open, and what Windows says about that.
    Failed(String),
}

impl Server {
    pub fn typical(&self) -> f32 {
        middle(&self.times)
    }
}

fn middle(times: &[f32]) -> f32 {
    let mut sorted = times.to_vec();
    sorted.sort_by(f32::total_cmp);
    sorted.get(sorted.len() / 2).copied().unwrap_or(0.0)
}

const KNOCKS: u32 = 20;
const QUESTIONS: u32 = 5;
const OUTSIDE: [Ipv4Addr; 2] = [Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)];

pub fn run(watch: Watch<'_, Connection>) {
    let net = Net::read().unwrap_or_default();
    let main = net.main().cloned().unwrap_or_default();
    let v4 = |ip: &IpAddr| match ip {
        IpAddr::V4(v4) => Some(*v4),
        IpAddr::V6(_) => None,
    };
    let hop = |ip: Ipv4Addr| Hop { address: ip.to_string(), ..Hop::default() };
    let router = main.gateways.iter().find_map(v4);
    let mut servers: Vec<Server> = Vec::new();
    for ip in main.dns.iter().take(4) {
        let known = name_server(&ip.to_string()).map(str::to_owned);
        let name = known.unwrap_or_else(|| {
            if main.gateways.contains(ip) {
                "Your router".into()
            } else {
                "Your name server".into()
            }
        });
        servers.push(Server { address: ip.to_string(), name, own: true, ..Server::default() });
    }
    for (address, name) in [("1.1.1.1", "Cloudflare"), ("9.9.9.9", "Quad9")] {
        if !servers.iter().any(|s| s.address == address) {
            servers.push(Server {
                address: address.into(),
                name: name.into(),
                ..Server::default()
            });
        }
    }
    let state = Mutex::new(Connection {
        wireless: main.medium == crate::sys::net::Medium::Wifi,
        router: router.map(hop),
        internet: OUTSIDE.map(hop).into(),
        servers,
        ..Connection::default()
    });
    let count = state.lock().unwrap().servers.len();
    let all = (KNOCKS * 3 + QUESTIONS * count as u32 + 2) as f32;
    let step = |edit: &dyn Fn(&mut Connection)| {
        let mut s = state.lock().unwrap();
        edit(&mut s);
        s.done += 1.0 / all;
    };
    std::thread::scope(|scope| {
        let step = &step;
        let mut work = Vec::new();
        if let Some(ip) = router {
            work.push(scope.spawn(move || {
                knock(ip, &|time| {
                    step(&|s| s.router.as_mut().expect("there is one").knocks.push(time));
                });
            }));
        }
        for (i, ip) in OUTSIDE.into_iter().enumerate() {
            work.push(scope.spawn(move || {
                knock(ip, &|time| step(&|s| s.internet[i].knocks.push(time)));
            }));
        }
        for i in 0..count {
            let address = state.lock().unwrap().servers[i].address.clone();
            work.push(scope.spawn(move || {
                let Ok(ip) = address.parse::<IpAddr>() else { return };
                for n in 0..QUESTIONS {
                    let time = ask(ip, n);
                    step(&|s| {
                        s.servers[i].asked += 1;
                        s.servers[i].times.extend(time);
                    });
                }
            }));
        }
        work.push(scope.spawn(move || {
            let web = visit();
            step(&|s| s.web = Some(web.clone()));
        }));
        work.push(scope.spawn(move || {
            let clock = clock();
            step(&|s| s.clock = clock);
        }));
        while work.iter().any(|w| !w.is_finished()) {
            std::thread::sleep(Duration::from_millis(100));
            let now = state.lock().unwrap().clone();
            if !watch(&now) {
                // The rest is short and does not matter to anybody.
                break;
            }
        }
    });
    let mut state = state.into_inner().unwrap();
    (state.done, state.finished) = (1.0, true);
    watch(&state);
}

/// Asks an address for an echo again and again.
fn knock(ip: Ipv4Addr, tell: &dyn Fn(Option<f32>)) {
    let Ok(handle) = (unsafe { IcmpCreateFile() }) else { return };
    let data = [0x61u8; 32];
    // Room for the answer, the data and an error, as its description asks for.
    let mut reply = [0u64; 32];
    for _ in 0..KNOCKS {
        let begin = Instant::now();
        let answers = unsafe {
            IcmpSendEcho(
                handle,
                u32::from_ne_bytes(ip.octets()),
                data.as_ptr().cast(),
                data.len() as u16,
                None,
                reply.as_mut_ptr().cast(),
                size_of_val(&reply) as u32,
                1000,
            )
        };
        let took = begin.elapsed().as_secs_f32() * 1000.0;
        // SAFETY: the buffer is larger than the structure and aligned for it.
        let status = unsafe { (*reply.as_ptr().cast::<ICMP_ECHO_REPLY>()).Status };
        // Windows counts in whole milliseconds. This is finer.
        tell((answers > 0 && status == 0).then_some(took));
        std::thread::sleep(Duration::from_millis(150));
    }
    unsafe {
        let _ = IcmpCloseHandle(handle);
    }
}

/// A question for the address of a website, as every program sends it.
fn question(id: u16, name: &str) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(id.to_be_bytes());
    // One question, and the server may ask others.
    out.extend([0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
    for part in name.split('.') {
        out.push(part.len() as u8);
        out.extend(part.as_bytes());
    }
    out.extend([0, 0, 1, 0, 1]);
    out
}

/// Whether this is a proper answer with at least one address.
fn is_answer(id: u16, reply: &[u8]) -> bool {
    let [a, b, flags, code, _, _, x, y, ..] = reply else { return false };
    [*a, *b] == id.to_be_bytes() && flags & 0x80 != 0 && code & 0x0F == 0 && [*x, *y] != [0, 0]
}

fn ask(server: IpAddr, n: u32) -> Option<f32> {
    // Known everywhere, so that this measures the server and not the way to somebody else.
    const NAMES: [&str; 5] =
        ["www.microsoft.com", "www.google.com", "www.wikipedia.org", "github.com", "example.com"];
    let any: SocketAddr = match server {
        IpAddr::V4(_) => ([0, 0, 0, 0], 0).into(),
        IpAddr::V6(_) => ([0u16; 8], 0).into(),
    };
    let socket = UdpSocket::bind(any).ok()?;
    socket.set_read_timeout(Some(Duration::from_millis(1500))).ok()?;
    socket.connect((server, 53)).ok()?;
    let id = 0x5D00 | n as u16;
    let begin = Instant::now();
    socket.send(&question(id, NAMES[n as usize % NAMES.len()])).ok()?;
    let mut reply = [0u8; 1500];
    let size = socket.recv(&mut reply).ok()?;
    is_answer(id, &reply[..size]).then(|| begin.elapsed().as_secs_f32() * 1000.0)
}

/// Opens the page that Windows itself uses to find out whether there is internet.
fn visit() -> Web {
    let mut why = String::new();
    for attempt in 0..3 {
        // Once can be chance.
        std::thread::sleep(Duration::from_millis(400) * attempt);
        let begin = Instant::now();
        match open_page("www.msftconnecttest.com", "/connecttest.txt") {
            Ok(page) if page.contains("Microsoft Connect Test") => {
                return Web::Fine(begin.elapsed().as_secs_f32() * 1000.0);
            }
            Ok(_) => return Web::Changed,
            Err(e) => why = e.to_string(),
        }
    }
    Web::Failed(why)
}

fn open_page(host: &str, path: &str) -> std::io::Result<String> {
    const WAIT: Duration = Duration::from_secs(3);
    let mut last = std::io::Error::other("It has no address.");
    // A browser tries all of them too.
    for address in (host, 80).to_socket_addrs()?.take(3) {
        let mut stream = match TcpStream::connect_timeout(&address, WAIT) {
            Ok(stream) => stream,
            Err(e) => {
                last = e;
                continue;
            }
        };
        stream.set_read_timeout(Some(WAIT))?;
        let ask = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
        stream.write_all(ask.as_bytes())?;
        let mut page = Vec::new();
        stream.take(20_000).read_to_end(&mut page)?;
        return Ok(String::from_utf8_lossy(&page).into_owned());
    }
    Err(last)
}

/// How many seconds the clock of this PC is ahead of a time server.
fn clock() -> Option<f64> {
    let address = ("time.windows.com", 123).to_socket_addrs().ok()?.find(SocketAddr::is_ipv4)?;
    let socket = UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    socket.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let now = || SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    let mut packet = [0u8; 48];
    // Version 4, and "I am a client".
    packet[0] = 0x23;
    let sent = now();
    socket.send_to(&packet, address).ok()?;
    let (size, _) = socket.recv_from(&mut packet).ok()?;
    let received = now();
    ahead(packet.get(..size)?, sent, received)
}

/// Compares the middle of the journey with what the server says.
fn ahead(reply: &[u8], sent: f64, received: f64) -> Option<f64> {
    const FROM_1900: f64 = 2_208_988_800.0;
    let time = |at: usize| {
        let whole = u32::from_be_bytes(reply.get(at..at + 4)?.try_into().ok()?);
        let part = u32::from_be_bytes(reply.get(at + 4..at + 8)?.try_into().ok()?);
        (whole > 0).then(|| whole as f64 - FROM_1900 + part as f64 / 4_294_967_296.0)
    };
    // When it arrived there, and when the answer left.
    let there = (time(32)? + time(40)?) / 2.0;
    Some((sent + received) / 2.0 - there)
}

impl Connection {
    /// The better of the two places outside. Some networks block one of them.
    pub fn outside(&self) -> Option<&Hop> {
        self.internet.iter().filter(|h| !h.knocks.is_empty()).min_by(|a, b| {
            a.lost().total_cmp(&b.lost()).then_with(|| a.typical().total_cmp(&b.typical()))
        })
    }
}

impl State for Connection {
    fn progress(&self) -> f32 {
        self.done.min(1.0)
    }

    fn judge(&self, _complete: bool) -> Verdict {
        if !self.finished {
            return super::too_early();
        }
        let web = matches!(self.web, Some(Web::Fine(_)));
        let finding = |id: &str, severity, title: String, detail: &str| {
            Finding::new(id, Area::Network, severity, title, detail)
        };
        let mut out = Vec::new();
        // Echoes only probe IPv4. A website can still answer over IPv6.
        let outside = self.outside();
        let page_answered = matches!(self.web, Some(Web::Fine(_) | Web::Changed));
        if self.router.is_none() && !page_answered && !outside.is_some_and(Hop::answers) {
            return Verdict::Bad(vec![
                finding(
                    "test-router",
                    Severity::Serious,
                    "This PC could not reach the internet".into(),
                    "The website did not answer and Windows reported no IPv4 router.",
                )
                .evidence("IPv4 router", "None known")
                .step("Check the cable, or that Wi-Fi is on and connected.")
                .fix(Fix::settings("network-status")),
            ]);
        }
        // Many routers do not answer to this at all. If something behind them does, all is well.
        let near = self.router.as_ref().filter(|router| {
            router.answers()
                && (router.lost() >= 0.05
                    || router.typical() > if self.wireless { 40.0 } else { 10.0 })
        });
        if let Some(router) = near {
            let mut f = finding(
                "test-router",
                Severity::Warning,
                "The trouble is between this PC and the router".into(),
                "The way through your home should take a millisecond or two and lose nothing.",
            )
            .evidence("Lost", format!("{:.0}%", router.lost() * 100.0))
            .evidence("Answers in", format!("{:.0} ms", router.typical()));
            f = if self.wireless {
                f.step("Go closer to the router, or put it higher and away from walls and other devices.")
                    .step("Choose the 5 GHz or 6 GHz network if there is one.")
                    .step("Best of all, use a cable for a PC that does not move.")
            } else {
                f.step("Try another network cable and another socket of the router.")
                    .step("Restart the router.")
            };
            out.push(f);
        }
        match outside {
            Some(h) if h.answers() && h.lost() >= 0.05 && near.is_none() => out.push(
                finding(
                    "test-internet",
                    Severity::Warning,
                    "The trouble is behind your router".into(),
                    "Everything in your home is fine. Parts of what you send get lost on the way \
                     through the provider.",
                )
                .evidence("Lost", format!("{:.0}%", h.lost() * 100.0))
                .evidence("Answers in", format!("{:.0} ms", h.typical()))
                .step("Restart the router.")
                .step("If it stays, call your provider and tell them these numbers."),
            ),
            Some(h) if !h.answers() && !page_answered => {
                let mut f = finding(
                    "test-internet",
                    Severity::Serious,
                    "Nothing behind your router answers".into(),
                    "This PC and your home network work. The connection of the router does not.",
                );
                for h in &self.internet {
                    f = f.evidence(&h.address, "Does not answer");
                }
                out.push(
                    f.step("Restart the router and wait until its lights are steady.")
                        .step("If that does not help, see whether your provider reports trouble."),
                );
            }
            _ => {}
        }
        let own: Vec<&Server> = self.servers.iter().filter(|s| s.own && s.asked > 0).collect();
        let silent: Vec<&&Server> = own.iter().filter(|s| s.times.is_empty()).collect();
        let others = self.servers.iter().any(|s| !s.own && !s.times.is_empty());
        let slow = own.iter().filter(|s| middle(&s.times) > 150.0).count();
        if !own.is_empty() && silent.len() == own.len() && (web || others) {
            let names: Vec<&str> = silent.iter().map(|s| s.address.as_str()).collect();
            out.push(
                finding(
                    "test-names",
                    Severity::Serious,
                    "Your name server does not answer".into(),
                    "The connection works, but this PC cannot look up where websites are.",
                )
                .evidence("Silent", join(&names))
                .step("Restart the router.")
                .step("Or use another name server, such as 1.1.1.1 or 9.9.9.9.")
                .fix(Fix::settings("network-status")),
            );
        } else if slow > 0 && slow == own.len() - silent.len() {
            let best = self.servers.iter().filter(|s| !s.own && !s.times.is_empty());
            let best = best.min_by(|a, b| middle(&a.times).total_cmp(&middle(&b.times)));
            let mut f = finding(
                "test-names",
                Severity::Tip,
                "Your name server is slow".into(),
                "Every website opens that much later the first time.",
            );
            for s in own.iter().chain(best.iter()) {
                f = f.evidence(&s.name, format!("{:.0} ms", middle(&s.times)));
            }
            out.push(
                f.step(
                    "Use a faster one. The router is the best place to change it for all devices.",
                )
                .fix(Fix::settings("network-status"))
                .fix(Fix::Do(Action::ForgetNames)),
            );
        }
        if self.web == Some(Web::Changed) {
            out.push(
                finding(
                    "test-web",
                    Severity::Warning,
                    "Somebody else answers in place of a website".into(),
                    "In hotels and trains that is the page to sign in on. Anywhere else it is a \
                     filter, a proxy, or something that should not be there.",
                )
                .evidence("Asked for", "http://www.msftconnecttest.com/connecttest.txt")
                .evidence("Should say", "Microsoft Connect Test")
                .step("Open any website in the browser, and see whether a page to sign in appears.")
                .step("If not, look at the findings about security, the proxy above all."),
            );
        }
        // Only if nothing else explains it.
        if let (Some(Web::Failed(why)), true) = (&self.web, out.is_empty()) {
            out.push(
                finding(
                    "test-web",
                    Severity::Warning,
                    "The internet answers, but a website did not open".into(),
                    "The way there is fine, so something on this PC or in the router is in \
                     between: another firewall, a VPN, a proxy, or an antivirus that looks into \
                     connections.",
                )
                .evidence("Tried", "www.msftconnecttest.com, three times")
                .evidence("Windows says", why)
                .step("Open any other website. If that works, only this page of Microsoft is blocked. Windows may then say that there is no internet although there is.")
                .step("Switch off a VPN or another firewall for a moment, and test again.")
                .step("Restart the PC if it has been running for weeks. It can run out of connections."),
            );
        }
        if let Some(ahead) = self.clock.filter(|s| s.abs() > 60.0) {
            out.push(
                finding(
                    "test-clock",
                    Severity::Warning,
                    format!(
                        "The clock of this PC is {} {}",
                        duration(ahead.abs()),
                        if ahead > 0.0 { "ahead" } else { "behind" }
                    ),
                    "Websites and programs then say that certificates are not valid, and signing in \
                     fails.",
                )
                .evidence("Compared with", "time.windows.com")
                .step("Switch on \"Set time automatically\", and choose Sync now.")
                .step("If it happens again, the battery on the motherboard is empty. It is a cheap CR2032.")
                .fix(Fix::settings("dateandtime")),
            );
        }
        if !out.is_empty() {
            return Verdict::Bad(out);
        }
        let calm = outside.filter(|h| h.answers());
        Verdict::Good(match calm {
            Some(h) => format!(
                "All good. The internet answers in {:.0} ms{}, and nothing got lost.",
                h.typical(),
                if h.unrest() > 15.0 { ", though not evenly" } else { "" }
            ),
            None if self.router.is_none() => "Websites open. IPv4 timing is unavailable.".into(),
            None => "Websites open. This network does not let echoes through, so it cannot be \
                     measured any closer."
                .into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hop(answers: u32, ms: f32) -> Hop {
        let knocks = (0..20).map(|n| (n < answers).then_some(ms)).collect();
        Hop { address: "x".into(), knocks }
    }

    fn server(own: bool, times: &[f32]) -> Server {
        Server {
            address: "192.168.0.1".into(),
            name: "S".into(),
            asked: 5,
            times: times.into(),
            own,
        }
    }

    fn good() -> Connection {
        Connection {
            router: Some(hop(20, 0.6)),
            internet: vec![hop(20, 9.0), hop(20, 12.0)],
            servers: vec![server(true, &[8.0; 5]), server(false, &[10.0; 5])],
            web: Some(Web::Fine(40.0)),
            clock: Some(0.2),
            finished: true,
            ..Connection::default()
        }
    }

    fn found(c: &Connection) -> Vec<(String, Severity)> {
        match c.judge(true) {
            Verdict::Bad(list) => {
                list.iter().for_each(Finding::assert_complete);
                list.into_iter().map(|f| (f.id, f.severity)).collect()
            }
            _ => Vec::new(),
        }
    }

    #[test]
    fn a_good_connection() {
        let Verdict::Good(text) = good().judge(true) else { panic!() };
        assert_eq!(text, "All good. The internet answers in 9 ms, and nothing got lost.");
        // Routers and networks that keep quiet are common, and no problem.
        let quiet = Connection { router: Some(hop(0, 0.0)), ..good() };
        assert!(found(&quiet).is_empty());
        let closed = Connection { internet: vec![hop(0, 0.0), hop(0, 0.0)], ..quiet };
        assert!(matches!(closed.judge(true), Verdict::Good(t) if t.starts_with("Websites open.")));
    }

    #[test]
    fn it_says_on_which_side_of_the_router_things_get_lost() {
        let home = Connection {
            router: Some(hop(17, 4.0)),
            internet: vec![hop(16, 20.0), hop(17, 20.0)],
            ..good()
        };
        assert_eq!(
            found(&home),
            [("test-router".into(), Severity::Warning)],
            "only the first place it goes wrong"
        );
        let provider = Connection { internet: vec![hop(15, 20.0), hop(17, 20.0)], ..good() };
        assert_eq!(found(&provider), [("test-internet".into(), Severity::Warning)]);
        let one_is_down = Connection { internet: vec![hop(0, 0.0), hop(20, 20.0)], ..good() };
        assert!(found(&one_is_down).is_empty());
        let dead = Connection {
            internet: vec![hop(0, 0.0), hop(0, 0.0)],
            web: Some(Web::Failed(String::new())),
            servers: vec![server(true, &[]), server(false, &[])],
            ..good()
        };
        assert_eq!(
            found(&dead),
            [("test-internet".into(), Severity::Serious)],
            "the name server is not to blame"
        );
        // Everything answers, but nothing opens. That must not be called good.
        let blocked = Connection { web: Some(Web::Failed("timed out".into())), ..good() };
        assert_eq!(found(&blocked), [("test-web".into(), Severity::Warning)]);
        let offline = Connection { router: None, ..dead };
        assert_eq!(found(&offline), [("test-router".into(), Severity::Serious)]);
    }

    #[test]
    fn a_missing_ipv4_gateway_does_not_disprove_internet_access() {
        let direct = Connection { router: None, ..good() };
        assert!(matches!(direct.judge(true), Verdict::Good(_)));
        let ipv6 = Connection { internet: vec![hop(0, 0.0), hop(0, 0.0)], ..direct };
        assert!(matches!(ipv6.judge(true), Verdict::Good(_)));
        let late = Connection { clock: Some(100.0), ..ipv6 };
        assert_eq!(found(&late), [("test-clock".into(), Severity::Warning)]);
    }

    #[test]
    fn wifi_may_take_a_little_longer() {
        let slow = Connection { router: Some(hop(20, 25.0)), ..good() };
        assert_eq!(found(&slow).len(), 1);
        assert!(found(&Connection { wireless: true, ..slow }).is_empty());
    }

    #[test]
    fn name_servers_websites_and_clocks() {
        let silent =
            Connection { servers: vec![server(true, &[]), server(false, &[9.0; 5])], ..good() };
        assert_eq!(found(&silent), [("test-names".into(), Severity::Serious)]);
        let slow = Connection {
            servers: vec![server(true, &[300.0; 5]), server(false, &[9.0; 5])],
            ..good()
        };
        assert_eq!(found(&slow), [("test-names".into(), Severity::Tip)]);
        // A second one that is quick makes up for it.
        let mixed = Connection {
            servers: vec![server(true, &[300.0; 5]), server(true, &[9.0; 5])],
            ..good()
        };
        assert!(found(&mixed).is_empty());
        assert_eq!(found(&Connection { web: Some(Web::Changed), ..good() })[0].0, "test-web");
        let Verdict::Bad(late) = (Connection { clock: Some(-3600.0), ..good() }).judge(true) else {
            panic!()
        };
        assert_eq!(late[0].title, "The clock of this PC is 1 h behind");
    }

    #[test]
    fn questions_and_answers_of_a_name_server() {
        let q = question(0x5D01, "a.bc");
        assert_eq!(
            q,
            [0x5D, 1, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, b'a', 2, b'b', b'c', 0, 0, 1, 0, 1]
        );
        let answer = |flags, code, count| [0x5D, 1, flags, code, 0, 1, 0, count, 0, 0];
        assert!(is_answer(0x5D01, &answer(0x81, 0x80, 1)));
        assert!(!is_answer(0x5D01, &answer(0x81, 0x83, 0)), "there is no such name");
        assert!(!is_answer(0x5D02, &answer(0x81, 0x80, 1)), "an answer to somebody else");
        assert!(!is_answer(0x5D01, &q) && !is_answer(1, &[]));
    }

    #[test]
    fn a_name_server_on_this_pc() {
        // Stands in for a real one, so the test needs no network.
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let answering = std::thread::spawn(move || {
            let mut packet = [0u8; 100];
            let (size, from) = server.recv_from(&mut packet).unwrap();
            (packet[2], packet[7]) = (0x81, 1);
            server.send_to(&packet[..size], from).unwrap();
        });
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.connect(("127.0.0.1", port)).unwrap();
        socket.send(&question(7, "example.com")).unwrap();
        let mut reply = [0u8; 100];
        let size = socket.recv(&mut reply).unwrap();
        assert!(is_answer(7, &reply[..size]));
        answering.join().unwrap();
    }

    #[test]
    fn echoes_from_this_pc() {
        let times = Mutex::new(Vec::new());
        // Every PC answers to itself, without a network.
        std::thread::scope(|scope| {
            scope.spawn(|| knock(Ipv4Addr::LOCALHOST, &|time| times.lock().unwrap().push(time)));
        });
        let times = times.into_inner().unwrap();
        assert_eq!(times.len(), KNOCKS as usize);
        assert!(times.iter().all(Option::is_some), "{times:?}");
    }

    #[test]
    fn the_clock_is_compared_in_the_middle_of_the_way() {
        // The server says 1970 plus 100 seconds, and answers right away.
        let mut reply = [0u8; 48];
        let then = 2_208_988_800u32 + 100;
        reply[32..36].copy_from_slice(&then.to_be_bytes());
        reply[40..44].copy_from_slice(&then.to_be_bytes());
        assert_eq!(ahead(&reply, 104.0, 106.0), Some(5.0));
        assert_eq!(ahead(&reply[..40], 1.0, 2.0), None);
        assert_eq!(ahead(&[0; 48], 1.0, 2.0), None, "it does not know the time either");
    }

    #[test]
    fn unrest_is_the_step_from_one_answer_to_the_next() {
        let knocks = vec![Some(10.0), Some(30.0), None, Some(10.0)];
        let h = Hop { address: String::new(), knocks };
        assert_eq!((h.unrest(), h.typical(), h.lost()), (20.0, 10.0, 0.25));
        assert_eq!(Hop::default().unrest(), 0.0);
    }
}
