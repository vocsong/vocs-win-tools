//! The network, as far as it can be judged without sending anything. The test of the connection
//! does the rest.

use super::{Check, Judged, check, fine, found, known, moment, times};
use crate::model::facts::Facts;
use crate::model::finding::{Area, Finding, Severity, join, join_some};
use crate::model::fix::{Action, Fix, Trial};
use crate::model::format::{bits, count, plural};
use crate::model::happenings::What;
use crate::model::known::name_server;
use crate::sys::net::{Adapter, Medium};
use std::collections::HashMap;
use std::net::IpAddr;

const AREA: Area = Area::Network;

pub const CHECKS: &[Check] = &[
    check("connection", AREA, "Connection to the internet", connection),
    check("link-speed", AREA, "Speed of the cable", link_speed),
    check("adapter-errors", AREA, "Errors of the network card", adapter_errors),
    check("adapter-resets", AREA, "Interruptions of the network card", adapter_resets),
    check("name-servers", AREA, "Who looks up websites", name_servers),
    check("lookups", AREA, "Websites that were not found", lookups),
    check("ports", AREA, "Too many connections", ports),
    check("address", AREA, "Same address as another device", address),
    check("reachable", AREA, "Programs that can be reached from outside", reachable),
];

/// An address that Windows makes up when the router does not answer.
fn is_made_up(ip: &IpAddr) -> bool {
    matches!(ip, IpAddr::V4(v4) if v4.is_link_local())
}

fn is_at_home(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_loopback() || v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
    }
}

fn connection(f: &Facts) -> Judged {
    let net = known(&f.net)?;
    let main = net.main();
    if net.internet
        && let Some(a) = main
    {
        let how = match a.medium {
            Medium::Cable => "by cable",
            Medium::Wifi => "over Wi-Fi",
            Medium::Other => "through a virtual connection",
        };
        return fine(format!("Connected {how}, at up to {}", bits(a.link_bps as f64)));
    }
    if net.internet {
        return fine("Connected");
    }
    let hardware: Vec<&Adapter> = net.adapters.iter().filter(|a| a.hardware).collect();
    let up = hardware.iter().any(|a| a.up);
    let made_up = net.adapters.iter().any(|a| {
        a.up && !a.ips.is_empty()
            && a.ips.iter().filter(|ip| ip.is_ipv4()).all(is_made_up)
            && a.ips.iter().any(is_made_up)
    });
    // Cards that somebody switched off.
    let off: Vec<_> =
        f.devices.iter().flatten().filter(|d| d.class == "Net" && d.problem == Some(22)).collect();
    let (title, detail) = match () {
        () if main.is_some() => (
            "The PC reaches the router, but not the internet",
            "So the PC and its cable or Wi-Fi are most likely fine. The router or the provider is \
             the place to look.",
        ),
        () if made_up => (
            "The router gave this PC no address",
            "They are connected, but do not understand each other.",
        ),
        () if up => (
            "The network leads nowhere",
            "The PC is connected to something, but nothing there offers the way to the internet.",
        ),
        () => (
            "This PC is not connected to any network",
            "No cable is plugged in, and Wi-Fi is off or not connected.",
        ),
    };
    let mut out = Finding::new("connection", AREA, Severity::Serious, title, detail);
    for a in hardware.iter().take(5) {
        out = out.evidence(&a.name, if a.up { "Connected" } else { "Not connected" });
    }
    if hardware.is_empty() {
        out = out.evidence("Network cards", "None in use");
    }
    out = match () {
        () if main.is_some() => out
            .step("Switch the router off, wait half a minute, and switch it on again.")
            .step("If that does not help, see whether your provider reports trouble."),
        () if made_up => out
            .step("Restart the router, then this PC.")
            .step("If the address was set by hand, let the router choose it again."),
        () => out
            .step("Check the cable on both ends. A light at the socket shows that it works.")
            .step("Check that Wi-Fi is on, and airplane mode off."),
    };
    for d in off.iter().take(3) {
        out = out
            .evidence(&d.name, "Switched off in Device Manager")
            .fix(Fix::Do(Action::Device { id: d.id.clone(), name: d.name.clone(), enabled: true }));
    }
    found(out.fix(Fix::Try(Trial::Connection)).fix(Fix::settings("network-status")))
}

fn link_speed(f: &Facts) -> Judged {
    let net = known(&f.net)?;
    let cables: Vec<&Adapter> = net
        .adapters
        .iter()
        .filter(|a| a.hardware && a.up && a.medium == Medium::Cable && a.link_bps > 0)
        .collect();
    let slow: Vec<_> = cables.iter().filter(|a| a.link_bps <= 100_000_000).collect();
    if slow.is_empty() {
        let list: Vec<String> = cables.iter().map(|a| bits(a.link_bps as f64)).collect();
        return fine(if list.is_empty() { "No cable is in use".into() } else { join(&list) });
    }
    let mut out = Finding::new(
        "link-speed",
        AREA,
        Severity::Warning,
        format!("The network cable only does {}", bits(slow[0].link_bps as f64)),
        "Nearly every network card and router does ten times that. Most often one of the eight \
         wires in the cable is broken, or a plug is not pushed in all the way.",
    );
    for a in &slow {
        out = out.evidence(&a.name, bits(a.link_bps as f64));
    }
    found(
        out.step("Push both plugs in until they click.")
            .step("Try another cable. \"Cat 5e\" or higher must be printed on it.")
            .step("Try another socket of the router. Some old ones only do 100 Mbps."),
    )
}

fn adapter_errors(f: &Facts) -> Judged {
    let net = known(&f.net)?;
    let bad: Vec<&Adapter> = net
        .adapters
        .iter()
        .filter(|a| a.hardware && a.up && a.errors > 1000 && a.errors * 1000 > a.packets)
        .collect();
    if bad.is_empty() {
        return fine("None that matter");
    }
    let mut out = Finding::new(
        "adapter-errors",
        AREA,
        Severity::Warning,
        format!("{} loses data", bad[0].name),
        "Packets arrive damaged and have to be sent again. That makes everything slower and calls \
         choppy.",
    );
    for a in &bad {
        let share = a.errors as f64 * 100.0 / a.packets.max(1) as f64;
        out = out.evidence(
            &a.name,
            format!("{} of {} packets, {share:.1}%", count(a.errors), count(a.packets)),
        );
    }
    found(
        out.step("Try another cable and another socket of the router.")
            .step("Install the newest driver for the network card.")
            .fix(Fix::Try(Trial::Connection)),
    )
}

fn adapter_resets(f: &Facts) -> Judged {
    known(&f.happenings)?;
    let mut names: HashMap<&str, usize> = HashMap::new();
    for h in f.lately(14) {
        if let What::AdapterReset { adapter } = &h.what {
            *names.entry(adapter).or_default() += 1;
        }
    }
    let Some((name, count)) = names.into_iter().max_by_key(|(_, n)| *n).filter(|(_, n)| *n >= 3)
    else {
        return fine("None in the last two weeks, or hardly any");
    };
    found(
        Finding::new(
            "adapter-resets",
            AREA,
            Severity::Warning,
            format!("The network card stopped {} in two weeks", times(count)),
            "Windows had to start it again. The connection breaks off for a moment each time.",
        )
        .evidence("Network card", name)
        .step("Install the newest driver for it, best from the maker of the motherboard or laptop.")
        .step(
            "In Device Manager, open the card, and forbid Windows to switch it off to save power.",
        )
        .fix(Fix::search(format!("{name} driver"))),
    )
}

fn name_servers(f: &Facts) -> Judged {
    let net = known(&f.net)?;
    let Some(main) = net.main() else { return fine("Nobody, as there is no connection") };
    let mut names: Vec<String> = Vec::new();
    for ip in &main.dns {
        let name = match name_server(&ip.to_string()) {
            Some(name) => name.to_owned(),
            None if main.gateways.contains(ip) => "your router".into(),
            None if is_at_home(ip) => "a device in your network".into(),
            None => format!("{ip}, most likely your provider"),
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    if names.is_empty() {
        return found(
            Finding::new(
                "name-servers",
                AREA,
                Severity::Serious,
                "Nobody looks up websites for this PC",
                "It knows no name server, so it finds no website, even if the connection works.",
            )
            .evidence(&main.name, "Has no DNS server")
            .step("Let the router set the DNS server, or enter one yourself, such as 1.1.1.1.")
            .fix(Fix::settings("network-status")),
        );
    }
    let mut text = join(&names);
    text[..1].make_ascii_uppercase();
    fine(text)
}

fn lookups(f: &Facts) -> Judged {
    known(&f.happenings)?;
    let count = f.count(7, |w| *w == What::NameNotFound);
    if count < 10 {
        return fine(match count {
            0 => "None in the last week".to_owned(),
            n => format!("Only {} in the last week", times(n)),
        });
    }
    found(
        Finding::new(
            "lookups",
            AREA,
            Severity::Tip,
            format!("The name server did not answer {} in a week", times(count)),
            "Websites then open late or not at all, though the connection is there.",
        )
        .evidence("Last time", last_time(f, &What::NameNotFound))
        .step("Test the connection. It shows how fast each name server answers.")
        .step("If yours is slow, use another one, such as 1.1.1.1 or 9.9.9.9.")
        .fix(Fix::Try(Trial::Connection))
        .fix(Fix::Do(Action::ForgetNames)),
    )
}

fn ports(f: &Facts) -> Judged {
    known(&f.happenings)?;
    let events: Vec<i64> =
        f.lately(7).filter(|h| h.what == What::PortsUsedUp).map(|h| h.at).collect();
    if events.is_empty() {
        return fine(format!("{} right now, which is fine", count(f.conns.len() as u64)));
    }
    let mut by_program: HashMap<&str, usize> = HashMap::new();
    let processes: HashMap<u32, &str> =
        f.load.iter().flat_map(|l| &l.processes).map(|p| (p.pid, p.name.as_str())).collect();
    for c in f.conns.iter().filter(|c| c.remote.is_some()) {
        *by_program
            .entry(processes.get(&c.pid).copied().unwrap_or("Closed programs"))
            .or_default() += 1;
    }
    let mut top: Vec<_> = by_program.into_iter().collect();
    top.sort_by_key(|(name, n)| (std::cmp::Reverse(*n), *name));
    let mut out = Finding::new(
        "ports",
        AREA,
        Severity::Warning,
        format!("This PC ran out of connections {} in a week", times(events.len())),
        "Some 16,000 can be open at the same time. A program that opens too many keeps all others \
         from getting one, so websites and tools fail for a while.",
    )
    .evidence("Last time", moment(*events.last().expect("there is one")));
    for (name, n) in top.iter().take(5) {
        out = out.evidence(*name, format!("{} right now", plural(*n, "connection", "connections")));
    }
    found(
        out.step("When it happens again, see which program has the most. The Network page of vocs-taskmgr lists them.")
            .step("Restart that program, and look for an update of it."),
    )
}

fn last_time(f: &Facts, wanted: &What) -> String {
    f.lately(30).rev().find(|h| h.what == *wanted).map(|h| moment(h.at)).unwrap_or_default()
}

fn address(f: &Facts) -> Judged {
    known(&f.happenings)?;
    let count = f.count(14, |w| *w == What::AddressTaken);
    if count == 0 {
        return fine("Not in the last two weeks");
    }
    found(
        Finding::new(
            "address",
            AREA,
            Severity::Warning,
            format!("Another device had the same address as this PC {}", times(count)),
            "Both lose the connection now and then, as nobody knows who is meant.",
        )
        .evidence("Last time", last_time(f, &What::AddressTaken))
        .step("Let the router choose the address of this PC, and of the other device.")
        .step("Restart the router.")
        .fix(Fix::settings("network-status")),
    )
}

fn reachable(f: &Facts) -> Judged {
    known(&f.net)?;
    let processes: HashMap<u32, &crate::sys::load::Process> =
        f.load.iter().flat_map(|l| &l.processes).map(|p| (p.pid, p)).collect();
    let mut names: Vec<&str> = Vec::new();
    for c in f.conns.iter().filter(|c| c.listening() && !c.local_only()) {
        let Some(p) = processes.get(&c.pid) else { continue };
        let own = p.path.as_deref().is_none_or(crate::model::happenings::of_windows);
        if !own && !names.contains(&p.name.as_str()) {
            names.push(&p.name);
        }
    }
    names.sort_unstable();
    fine(match names.is_empty() {
        true => "Only Windows itself".to_owned(),
        false => format!("{}, as far as the firewall lets others through", join_some(&names, 5)),
    })
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;
    use crate::model::facts::testing::*;
    use crate::sys::conns::{Conn, Proto, TcpState};
    use crate::sys::devices::Device;

    fn cut(edit: impl FnOnce(&mut Adapter)) -> Facts {
        let mut f = healthy();
        let net = f.net.as_mut().unwrap();
        net.internet = false;
        edit(&mut net.adapters[0]);
        f
    }

    #[test]
    fn where_the_connection_breaks() {
        assert_eq!(nothing(&healthy(), "connection"), "Connected by cable, at up to 1.0 Gbps");
        assert!(one(&cut(|_| {}), "connection").title.starts_with("The PC reaches the router"));
        let no_address = cut(|a| {
            a.gateways.clear();
            a.ips = vec!["169.254.7.7".parse().unwrap(), "fe80::1".parse().unwrap()];
        });
        assert!(one(&no_address, "connection").title.contains("no address"));
        let unplugged = cut(|a| {
            a.up = false;
            a.gateways.clear();
        });
        assert!(one(&unplugged, "connection").title.contains("not connected to any network"));
    }

    #[test]
    fn a_card_that_is_switched_off_can_be_switched_on() {
        let mut f = cut(|a| a.up = false);
        f.devices.as_mut().unwrap().push(Device {
            id: r"PCI\WIFI".into(),
            name: "Wi-Fi card".into(),
            class: "Net".into(),
            problem: Some(22),
            ..Device::default()
        });
        let found = one(&f, "connection");
        assert!(
            matches!(&found.fixes[0], Fix::Do(Action::Device { enabled: true, name, .. }) if name == "Wi-Fi card")
        );
    }

    #[test]
    fn a_cable_with_a_broken_wire() {
        let mut f = healthy();
        f.net.as_mut().unwrap().adapters[0].link_bps = 100_000_000;
        assert_eq!(one(&f, "link-speed").title, "The network cable only does 100 Mbps");
        f.net.as_mut().unwrap().adapters[0].medium = Medium::Wifi;
        nothing(&f, "link-speed");
    }

    #[test]
    fn errors_count_only_in_numbers() {
        let mut f = healthy();
        f.net.as_mut().unwrap().adapters[0].errors = 900;
        nothing(&f, "adapter-errors");
        f.net.as_mut().unwrap().adapters[0].errors = 90_000;
        assert!(one(&f, "adapter-errors").evidence[0].value.ends_with("1.8%"));
    }

    #[test]
    fn who_is_asked_for_names() {
        let mut f = healthy();
        assert_eq!(nothing(&f, "name-servers"), "Your router");
        let dns = |f: &mut Facts, list: &[&str]| {
            f.net.as_mut().unwrap().adapters[0].dns =
                list.iter().map(|a| a.parse().unwrap()).collect();
        };
        dns(&mut f, &["1.1.1.1", "8.8.8.8", "8.8.4.4"]);
        assert_eq!(nothing(&f, "name-servers"), "Cloudflare and Google");
        dns(&mut f, &["203.0.113.5"]);
        assert_eq!(nothing(&f, "name-servers"), "203.0.113.5, most likely your provider");
        dns(&mut f, &[]);
        assert_eq!(one(&f, "name-servers").severity, Severity::Serious);
    }

    #[test]
    fn running_out_of_connections_names_the_greedy() {
        let conn = |pid| Conn {
            proto: Proto::Tcp,
            local: ([192, 168, 0, 20], 50_000).into(),
            remote: Some(([10, 0, 0, 1], 443).into()),
            state: Some(TcpState::TimeWait),
            pid,
            created: 0,
        };
        let mut f = healthy().happened(1, What::PortsUsedUp);
        f.conns = vec![conn(100), conn(0), conn(0)];
        let found = one(&f, "ports");
        assert_eq!(found.evidence[1].label, "Closed programs");
        assert_eq!(found.evidence[2].value, "1 connection right now");
    }

    #[test]
    fn things_that_happen_now_and_then() {
        let mut f = healthy().happened(1, What::AdapterReset { adapter: "Card".into() });
        nothing(&f, "adapter-resets");
        f = f
            .happened(2, What::AdapterReset { adapter: "Card".into() })
            .happened(3, What::AdapterReset { adapter: "Card".into() });
        assert_eq!(one(&f, "adapter-resets").evidence[0].value, "Card");
        assert_eq!(
            one(&healthy().happened(1, What::AddressTaken), "address").severity,
            Severity::Warning
        );
        let mut f = healthy();
        for _ in 0..10 {
            nothing(&f, "lookups");
            f = f.happened(1, What::NameNotFound);
        }
        assert_eq!(one(&f, "lookups").severity, Severity::Tip);
    }
}
