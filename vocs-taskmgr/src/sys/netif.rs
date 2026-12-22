//! Network adapters: throughput, link speed and addresses.

use super::{from_pwstr, from_wide};
use std::collections::HashMap;
use std::net::IpAddr;
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_MULTICAST,
    GetAdaptersAddresses, GetIfTable2, IP_ADAPTER_ADDRESSES_LH, MIB_IF_ROW2, MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6, SOCKET_ADDRESS,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AdapterSample {
    pub luid: u64,
    pub name: String,
    pub description: String,
    pub kind: &'static str,
    /// A real network card, as opposed to a VPN or virtual switch.
    pub hardware: bool,
    pub received: f64,
    pub sent: f64,
    pub total_received: u64,
    pub total_sent: u64,
    pub link_bps: u64,
    pub errors: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AdapterAddresses {
    pub ips: Vec<IpAddr>,
    pub gateways: Vec<IpAddr>,
    pub dns: Vec<IpAddr>,
    pub mac: String,
}

#[derive(Default)]
pub struct NetSampler {
    last: HashMap<u64, (u64, u64)>,
}

impl NetSampler {
    /// Adapters that are up, busiest hardware first.
    pub fn sample(&mut self, seconds: f64) -> Vec<AdapterSample> {
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if unsafe { GetIfTable2(&mut table) }.is_err() || table.is_null() {
            return Vec::new();
        }
        // SAFETY: Windows allocated the table with `NumEntries` rows; it is freed below.
        let rows = unsafe {
            std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize)
        };
        let mut seen = HashMap::with_capacity(self.last.len());
        let mut out: Vec<_> = rows
            .iter()
            .filter(|r| is_interesting(r))
            .map(|r| {
                let luid = unsafe { r.InterfaceLuid.Value };
                seen.insert(luid, (r.InOctets, r.OutOctets));
                let (received, sent) = match self.last.get(&luid) {
                    Some((i, o)) => (
                        r.InOctets.saturating_sub(*i) as f64 / seconds,
                        r.OutOctets.saturating_sub(*o) as f64 / seconds,
                    ),
                    None => (0.0, 0.0),
                };
                AdapterSample {
                    luid,
                    name: from_wide(&r.Alias),
                    description: from_wide(&r.Description),
                    kind: kind_of(r.Type),
                    hardware: is_hardware(r),
                    received,
                    sent,
                    total_received: r.InOctets,
                    total_sent: r.OutOctets,
                    link_bps: r.ReceiveLinkSpeed.min(r.TransmitLinkSpeed),
                    errors: r.InErrors + r.OutErrors,
                }
            })
            .collect();
        unsafe { FreeMibTable(table.cast()) };
        self.last = seen;
        out.sort_by_key(|a| (!a.hardware, std::cmp::Reverse(a.total_received + a.total_sent)));
        out
    }
}

/// Sum over real cards only. Virtual adapters carry the same bytes a second time.
pub fn totals(adapters: &[AdapterSample]) -> (f64, f64) {
    let any_hardware = adapters.iter().any(|a| a.hardware);
    adapters
        .iter()
        .filter(|a| a.hardware || !any_hardware)
        .fold((0.0, 0.0), |(r, s), a| (r + a.received, s + a.sent))
}

fn is_hardware(row: &MIB_IF_ROW2) -> bool {
    row.InterfaceAndOperStatusFlags._bitfield & 1 != 0
}

fn is_interesting(row: &MIB_IF_ROW2) -> bool {
    const LOOPBACK: u32 = 24;
    const FILTER: u8 = 1 << 1;
    row.OperStatus == IfOperStatusUp
        && row.Type != LOOPBACK
        && row.InterfaceAndOperStatusFlags._bitfield & FILTER == 0
        && (is_hardware(row) || row.InOctets + row.OutOctets > 0)
}

fn kind_of(kind: u32) -> &'static str {
    match kind {
        6 => "Ethernet",
        71 => "Wi-Fi",
        53 | 131 => "Virtual / VPN",
        23 => "PPP",
        243 | 244 => "Mobile",
        _ => "Network",
    }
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

/// Addresses by adapter LUID. Slower than a sample, so callers refresh it rarely.
pub fn addresses() -> HashMap<u64, AdapterAddresses> {
    let mut out = HashMap::new();
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    let mut buf = vec![0u64; 4096];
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
            let mut entry = AdapterAddresses::default();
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
                debug_assert!(from_pwstr(a.FriendlyName.0).len() < 1024);
            }
            // IPv4 first: it is what people look for.
            entry.ips.sort_by_key(|ip| (ip.is_ipv6(), *ip));
            entry.mac = a.PhysicalAddress[..(a.PhysicalAddressLength as usize).min(8)]
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join("-");
            out.insert(unsafe { a.Luid.Value }, entry);
            next = a.Next;
        }
        break;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapter(hardware: bool, received: f64) -> AdapterSample {
        AdapterSample { hardware, received, ..Default::default() }
    }

    #[test]
    fn virtual_adapters_are_not_counted_twice() {
        let both = [adapter(true, 10.0), adapter(false, 10.0)];
        assert_eq!(totals(&both).0, 10.0);
        // A machine whose only link is virtual still shows traffic.
        assert_eq!(totals(&both[1..]).0, 10.0);
    }

    #[test]
    fn adapters_have_names_and_addresses() {
        let mut net = NetSampler::default();
        let list = net.sample(1.0);
        let known = addresses();
        for a in &list {
            assert!(!a.name.is_empty());
        }
        if list.iter().any(|a| a.hardware && a.total_received > 0) {
            assert!(known.values().any(|a| !a.ips.is_empty()));
        }
    }
}
