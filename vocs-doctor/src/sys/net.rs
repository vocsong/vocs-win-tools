//! The network as Windows sees it. Nothing here sends anything.

use super::registry::{self, MACHINE, USER};
use super::{Got, com, from_wide, windows_folder};
use std::collections::HashMap;
use std::net::IpAddr;
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_MULTICAST,
    GetAdaptersAddresses, GetIfTable2, IP_ADAPTER_ADDRESSES_LH, MIB_IF_ROW2, MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::NetworkListManager::{
    INetwork, INetworkListManager, NLM_CONNECTIVITY_IPV4_INTERNET, NLM_CONNECTIVITY_IPV6_INTERNET,
    NLM_ENUM_NETWORK_CONNECTED, NLM_NETWORK_CATEGORY_PUBLIC, NetworkListManager,
};
use windows::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6, SOCKET_ADDRESS,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Medium {
    Cable,
    Wifi,
    #[default]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Adapter {
    pub name: String,
    pub description: String,
    pub medium: Medium,
    /// A real network card, as opposed to a VPN or virtual switch.
    pub hardware: bool,
    pub up: bool,
    pub link_bps: u64,
    pub packets: u64,
    pub errors: u64,
    pub ips: Vec<IpAddr>,
    pub gateways: Vec<IpAddr>,
    pub dns: Vec<IpAddr>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Net {
    pub adapters: Vec<Adapter>,
    /// What Windows itself found out. It asks a server of Microsoft now and then.
    pub internet: bool,
    /// Names of connected networks, and whether Windows treats them as public.
    pub networks: Vec<(String, bool)>,
    pub proxy: Proxy,
    /// Lines of the hosts file that do something: address and name.
    pub hosts: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Proxy {
    pub on: bool,
    pub server: String,
    /// A script that decides.
    pub script: String,
}

impl Net {
    pub fn read() -> Got<Self> {
        let (internet, networks) = connections().unwrap_or_default();
        Ok(Self { adapters: adapters()?, internet, networks, proxy: proxy(), hosts: hosts() })
    }

    /// The adapter that leads to the internet.
    pub fn main(&self) -> Option<&Adapter> {
        let leads = |a: &&Adapter| a.up && !a.gateways.is_empty();
        self.adapters.iter().filter(leads).max_by_key(|a| (a.hardware, a.packets))
    }
}

fn connections() -> windows::core::Result<(bool, Vec<(String, bool)>)> {
    com();
    unsafe {
        let manager: INetworkListManager = CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL)?;
        let reach = manager.GetConnectivity()?.0;
        let internet = NLM_CONNECTIVITY_IPV4_INTERNET.0 | NLM_CONNECTIVITY_IPV6_INTERNET.0;
        let list = manager.GetNetworks(NLM_ENUM_NETWORK_CONNECTED)?;
        let mut out = Vec::new();
        loop {
            let (mut one, mut count) = ([None::<INetwork>], 0);
            let _ = list.Next(&mut one, Some(&mut count));
            let Some(network) = one[0].take().filter(|_| count > 0) else { break };
            let public = network.GetCategory()? == NLM_NETWORK_CATEGORY_PUBLIC;
            out.push((network.GetName()?.to_string(), public));
        }
        Ok((reach & internet != 0, out))
    }
}

fn adapters() -> Got<Vec<Adapter>> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    unsafe { GetIfTable2(&mut table) }.ok()?;
    // SAFETY: Windows allocated the table with `NumEntries` rows; it is freed below.
    let rows = unsafe {
        std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize)
    };
    let mut addresses = addresses();
    let mut out: Vec<Adapter> = rows
        .iter()
        .filter(|r| is_interesting(r))
        .map(|r| {
            let found = addresses.remove(&unsafe { r.InterfaceLuid.Value }).unwrap_or_default();
            Adapter {
                name: from_wide(&r.Alias),
                description: from_wide(&r.Description),
                medium: match r.Type {
                    6 => Medium::Cable,
                    71 => Medium::Wifi,
                    _ => Medium::Other,
                },
                hardware: is_hardware(r),
                up: r.OperStatus == IfOperStatusUp,
                link_bps: r.ReceiveLinkSpeed.min(r.TransmitLinkSpeed),
                packets: r.InUcastPkts + r.OutUcastPkts,
                errors: r.InErrors + r.OutErrors,
                ..found
            }
        })
        .collect();
    unsafe { FreeMibTable(table.cast()) };
    out.sort_by_key(|a| (!a.up, !a.hardware, std::cmp::Reverse(a.packets)));
    Ok(out)
}

fn is_hardware(row: &MIB_IF_ROW2) -> bool {
    row.InterfaceAndOperStatusFlags._bitfield & 1 != 0
}

fn is_interesting(row: &MIB_IF_ROW2) -> bool {
    const LOOPBACK: u32 = 24;
    const FILTER: u8 = 1 << 1;
    row.Type != LOOPBACK
        && row.InterfaceAndOperStatusFlags._bitfield & FILTER == 0
        && (is_hardware(row) || row.OperStatus == IfOperStatusUp)
}

unsafe fn to_ip(address: &SOCKET_ADDRESS) -> Option<IpAddr> {
    let base = address.lpSockaddr;
    if base.is_null() {
        return None;
    }
    unsafe {
        match (*base).sa_family {
            AF_INET => {
                let v4 = &*base.cast::<SOCKADDR_IN>();
                Some(IpAddr::from(v4.sin_addr.S_un.S_addr.to_ne_bytes()))
            }
            AF_INET6 => {
                let v6 = &*base.cast::<SOCKADDR_IN6>();
                Some(IpAddr::from(v6.sin6_addr.u.Byte))
            }
            _ => None,
        }
    }
}

/// Addresses by adapter LUID, in an otherwise empty adapter.
fn addresses() -> HashMap<u64, Adapter> {
    let mut out = HashMap::new();
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    let mut buf = vec![0u64; 8192];
    for _ in 0..4 {
        let mut len = (buf.len() * 8) as u32;
        let first = buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        let status =
            unsafe { GetAdaptersAddresses(AF_UNSPEC.0 as u32, flags, None, Some(first), &mut len) };
        const BUFFER_OVERFLOW: u32 = 111;
        if status == BUFFER_OVERFLOW {
            buf.resize(len as usize / 8 + 512, 0);
            continue;
        }
        if status != 0 {
            break;
        }
        let mut next = first.cast_const();
        // SAFETY: the list and everything it points to live in `buf`.
        while let Some(a) = unsafe { next.as_ref() } {
            let mut entry = Adapter::default();
            unsafe {
                let mut p = a.FirstUnicastAddress;
                while let Some(u) = p.as_ref() {
                    entry.ips.extend(to_ip(&u.Address));
                    p = u.Next;
                }
                let mut p = a.FirstGatewayAddress;
                while let Some(g) = p.as_ref() {
                    entry.gateways.extend(to_ip(&g.Address));
                    p = g.Next;
                }
                let mut p = a.FirstDnsServerAddress;
                while let Some(d) = p.as_ref() {
                    entry.dns.extend(to_ip(&d.Address));
                    p = d.Next;
                }
            }
            // IPv4 first: it is what people look for.
            entry.ips.sort_by_key(|ip| (ip.is_ipv6(), *ip));
            entry.gateways.sort_by_key(|ip| (ip.is_ipv6(), *ip));
            out.insert(unsafe { a.Luid.Value }, entry);
            next = a.Next;
        }
        break;
    }
    out
}

fn proxy() -> Proxy {
    let path = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    Proxy {
        on: registry::read_u32(USER, path, "ProxyEnable") == Some(1),
        server: registry::read_string(USER, path, "ProxyServer").unwrap_or_default(),
        script: registry::read_string(USER, path, "AutoConfigURL").unwrap_or_default(),
    }
}

fn hosts() -> Vec<(String, String)> {
    // Windows can be told to use a file somewhere else, which is a trick in itself.
    let folder = registry::read_string(
        MACHINE,
        r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters",
        "DataBasePath",
    )
    .unwrap_or_else(|| format!(r"{}\System32\drivers\etc", windows_folder()));
    let text = std::fs::read(format!(r"{folder}\hosts")).unwrap_or_default();
    parse_hosts(&String::from_utf8_lossy(&text))
}

fn parse_hosts(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        let mut words = line.split_whitespace();
        let Some(address) = words.next().filter(|a| a.parse::<IpAddr>().is_ok()) else { continue };
        for name in words {
            // Comes with some versions of Windows and changes nothing.
            if name.eq_ignore_ascii_case("localhost") {
                continue;
            }
            out.push((address.to_owned(), name.to_lowercase()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_files() {
        let text = "# 1.2.3.4 comment\r\n127.0.0.1 localhost\n0.0.0.0  Ads.Example.com  x.org # y\nnonsense here\n::1 localhost\n";
        assert_eq!(
            parse_hosts(text),
            [("0.0.0.0".into(), "ads.example.com".into()), ("0.0.0.0".into(), "x.org".into())]
        );
    }

    #[test]
    fn this_pc_has_adapters() {
        let net = Net::read().unwrap();
        for a in &net.adapters {
            assert!(!a.name.is_empty(), "{a:?}");
        }
        if let Some(main) = net.main() {
            assert!(main.up && !main.gateways.is_empty() && !main.ips.is_empty());
        }
    }
}
