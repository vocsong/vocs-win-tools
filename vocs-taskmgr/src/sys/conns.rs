//! Open TCP and UDP endpoints and the process behind each one.

use super::nt::QueryBuf;
use std::ffi::c_void;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP6ROW_OWNER_MODULE, MIB_TCPROW_OWNER_MODULE,
    MIB_UDP6ROW_OWNER_MODULE, MIB_UDPROW_OWNER_MODULE, TCP_TABLE_OWNER_MODULE_ALL,
    UDP_TABLE_OWNER_MODULE,
};
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Proto {
    Tcp,
    Udp,
}

impl Proto {
    pub fn label(self) -> &'static str {
        match self {
            Self::Tcp => "TCP",
            Self::Udp => "UDP",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TcpState {
    Listening,
    Established,
    SynSent,
    SynReceived,
    FinWait1,
    FinWait2,
    CloseWait,
    Closing,
    LastAck,
    TimeWait,
    Closed,
}

impl TcpState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Listening => "Listening",
            Self::Established => "Established",
            Self::SynSent => "Connecting",
            Self::SynReceived => "Accepting",
            Self::FinWait1 | Self::FinWait2 => "Closing (waiting for peer)",
            Self::CloseWait => "Closed by peer",
            Self::Closing | Self::LastAck => "Closing",
            Self::TimeWait => "Time wait",
            Self::Closed => "Closed",
        }
    }

    fn from_mib(state: u32) -> Self {
        match state {
            2 => Self::Listening,
            3 => Self::SynSent,
            4 => Self::SynReceived,
            5 => Self::Established,
            6 => Self::FinWait1,
            7 => Self::FinWait2,
            8 => Self::CloseWait,
            9 => Self::Closing,
            10 => Self::LastAck,
            11 => Self::TimeWait,
            _ => Self::Closed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Conn {
    pub proto: Proto,
    pub local: SocketAddr,
    /// `None` for listeners and UDP.
    pub remote: Option<SocketAddr>,
    pub state: Option<TcpState>,
    pub pid: u32,
    /// FILETIME, 0 when Windows does not know.
    pub created: i64,
}

impl Conn {
    pub fn listening(&self) -> bool {
        self.state == Some(TcpState::Listening)
    }

    /// Reachable only from this PC.
    pub fn local_only(&self) -> bool {
        self.local.ip().is_loopback()
    }
}

/// Ports arrive in network byte order in the low half of a u32.
fn port(raw: u32) -> u16 {
    u16::from_be(raw as u16)
}

fn v4(raw: u32) -> IpAddr {
    Ipv4Addr::from(raw.to_ne_bytes()).into()
}

fn v6(raw: [u8; 16]) -> IpAddr {
    let ip = Ipv6Addr::from(raw);
    // Dual-stack sockets report IPv4 peers in mapped form; show the plain address.
    ip.to_ipv4_mapped().map_or(ip.into(), Into::into)
}

fn rows<T: Copy>(bytes: &[u8]) -> impl Iterator<Item = T> + '_ {
    let count = super::nt::read_at::<u32>(bytes, 0).unwrap_or(0) as usize;
    // The row array starts at the row type's alignment, after the count.
    let first = align_of::<T>().max(4);
    (0..count).map_while(move |i| super::nt::read_at::<T>(bytes, first + i * size_of::<T>()))
}

#[derive(Default)]
pub struct ConnReader {
    buf: QueryBuf,
}

impl ConnReader {
    fn table(&mut self, call: impl Fn(Option<*mut c_void>, &mut u32) -> u32) -> &[u8] {
        const INSUFFICIENT_BUFFER: u32 = 122;
        const TOO_SMALL: i32 = 0xC000_0023_u32 as i32;
        self.buf
            .fill(|ptr, len, needed| {
                *needed = len;
                match call(Some(ptr), needed) {
                    0 => 0,
                    INSUFFICIENT_BUFFER => TOO_SMALL,
                    other => -(other as i32).max(1),
                }
            })
            .unwrap_or_default()
    }

    pub fn read(&mut self) -> Vec<Conn> {
        let mut out = Vec::with_capacity(512);
        let (inet, inet6) = (AF_INET.0 as u32, AF_INET6.0 as u32);
        let tcp = |family| {
            move |ptr, len: &mut u32| unsafe {
                GetExtendedTcpTable(ptr, len, false, family, TCP_TABLE_OWNER_MODULE_ALL, 0)
            }
        };
        let udp = |family| {
            move |ptr, len: &mut u32| unsafe {
                GetExtendedUdpTable(ptr, len, false, family, UDP_TABLE_OWNER_MODULE, 0)
            }
        };
        for r in rows::<MIB_TCPROW_OWNER_MODULE>(self.table(tcp(inet))) {
            out.push(tcp_conn(
                SocketAddr::new(v4(r.dwLocalAddr), port(r.dwLocalPort)),
                SocketAddr::new(v4(r.dwRemoteAddr), port(r.dwRemotePort)),
                r.dwState,
                r.dwOwningPid,
                r.liCreateTimestamp,
            ));
        }
        for r in rows::<MIB_TCP6ROW_OWNER_MODULE>(self.table(tcp(inet6))) {
            out.push(tcp_conn(
                SocketAddr::new(v6(r.ucLocalAddr), port(r.dwLocalPort)),
                SocketAddr::new(v6(r.ucRemoteAddr), port(r.dwRemotePort)),
                r.dwState,
                r.dwOwningPid,
                r.liCreateTimestamp,
            ));
        }
        for r in rows::<MIB_UDPROW_OWNER_MODULE>(self.table(udp(inet))) {
            let local = SocketAddr::new(v4(r.dwLocalAddr), port(r.dwLocalPort));
            out.push(udp_conn(local, r.dwOwningPid, r.liCreateTimestamp));
        }
        for r in rows::<MIB_UDP6ROW_OWNER_MODULE>(self.table(udp(inet6))) {
            let local = SocketAddr::new(v6(r.ucLocalAddr), port(r.dwLocalPort));
            out.push(udp_conn(local, r.dwOwningPid, r.liCreateTimestamp));
        }
        out
    }
}

fn tcp_conn(local: SocketAddr, remote: SocketAddr, state: u32, pid: u32, created: i64) -> Conn {
    let state = TcpState::from_mib(state);
    Conn {
        proto: Proto::Tcp,
        local,
        remote: (state != TcpState::Listening).then_some(remote),
        state: Some(state),
        pid,
        created,
    }
}

fn udp_conn(local: SocketAddr, pid: u32, created: i64) -> Conn {
    Conn { proto: Proto::Udp, local, remote: None, state: None, pid, created }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream, UdpSocket};

    #[test]
    fn sees_our_own_sockets() {
        let me = std::process::id();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let listener6 = TcpListener::bind("[::1]:0").unwrap();
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let _server = listener.accept().unwrap();
        let all = ConnReader::default().read();
        let mine = |c: &&Conn| c.pid == me;

        for want in [&listener, &listener6] {
            let want = want.local_addr().unwrap();
            // The accepted end of our own connection has the same local address.
            let mut here = all.iter().filter(mine).filter(|c| c.local == want);
            let c = here.find(|c| c.listening()).expect("the listener is listed");
            assert!(c.local_only() && c.remote.is_none());
            assert!(c.created > 0);
        }
        let c = all.iter().filter(mine).find(|c| c.local == client.local_addr().unwrap()).unwrap();
        assert_eq!(c.state, Some(TcpState::Established));
        assert_eq!(c.remote, Some(listener.local_addr().unwrap()));
        assert!(
            all.iter()
                .filter(mine)
                .any(|c| c.proto == Proto::Udp && c.local == udp.local_addr().unwrap())
        );
    }

    #[test]
    fn decodes_ports_and_mapped_addresses() {
        assert_eq!(port(0x0000_BB01), 443);
        let mapped = Ipv4Addr::new(10, 0, 0, 5).to_ipv6_mapped().octets();
        assert_eq!(v6(mapped), IpAddr::from([10, 0, 0, 5]));
    }
}
