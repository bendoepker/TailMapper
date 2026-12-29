//! ICMP echo (ping) relay.
//!
//! `ipstack` hands us ICMP as one-off `IpStackUnknownTransport` packets with
//! no session state. Each echo request is answered by running a real ping to
//! the overlay address, then building the echo reply (or ICMP error)
//! ourselves. Sending it through `ipstack` swaps the addresses, so the reply
//! comes from the real address the local device pinged.
//!
//! On Windows the ping uses the IP Helper API (`IcmpSendEcho2` and
//! `Icmp6SendEcho2`). Elsewhere it uses an unprivileged datagram ICMP socket
//! (`socket(AF_INET, SOCK_DGRAM, IPPROTO_ICMP)`, gated on Linux by
//! `net.ipv4.ping_group_range`).
//!
//! The overlay target may be a different address family from the request
//! (an IPv4 ping to a 4via6 address goes out as ICMPv6), so the outgoing and
//! reply message types are picked per family.

use ipstack::{IpNumber, IpStackUnknownTransport};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::ffi::c_void;
use std::time::Duration;
use std::mem::zeroed;

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;

const V4_ECHO_REQUEST: u8 = 8;
const V4_ECHO_REPLY: u8 = 0;
const V6_ECHO_REQUEST: u8 = 128;
const V6_ECHO_REPLY: u8 = 129;

/// How long to wait for the overlay host to answer one echo request.
#[cfg(windows)]
const ECHO_TIMEOUT: Duration = Duration::from_secs(4);

/// How long to wait for the overlay host to answer one echo request.
#[cfg(not(windows))]
const ECHO_TIMEOUT: Duration = Duration::from_secs(10);

enum ICMPResponse {
    Success {
        data: Vec<u8>
    },
    DestNetUnreachable,
    DestHostUnreachable,
    DestPortUnreachable,
    DestProhibited,
    PacketTooBig,
    Timeout,
    NoMem,
    InvalidAddress,
    TTLExpired,
    GeneralFailure,
    Unknown,
}

/*
 * BUG: tracert will always succeed and show a single hop,
 *      we would need to go down to the ip packet level and
 *      ditch IpStack and IcmpSendEcho2 to make this happen
 */
pub async fn relay_echo(inbound: IpStackUnknownTransport, target: IpAddr) {
    if ![IpNumber::ICMP, IpNumber::IPV6_ICMP].contains(&inbound.ip_protocol()) {
        return; // This is confirming what is mandated by contract
    }

    let p = inbound.payload();

    // Drop any ICMP messages that aren't ping
    let want = if inbound.ip_protocol() == IpNumber::IPV6_ICMP { V6_ECHO_REQUEST } else { V4_ECHO_REQUEST };
    if p.len() < 8 || p[0] != want || p[1] != 0 { return };

    let ident = u16::from_be_bytes([p[4], p[5]]);
    let seq = u16::from_be_bytes([p[6], p[7]]);
    let data = p[8..].to_vec();
    let dst = inbound.dst_addr();

    let res = ping(target, &data).await;
    let v6 = inbound.ip_protocol() == IpNumber::IPV6_ICMP;

    let error_func = |typ, code| {
        if let Some(msg) = make_icmp_error_resp(&inbound, typ, code) {
            if let Err(e) = inbound.send(msg) {
                tracing::debug!("Failed to send ICMP error reply: {e}");
            }
        }
    };

    match res {
        ICMPResponse::Success { data } => {
            if let Some(msg) = make_icmp_success_resp(&inbound, seq, ident, &data) {
                if let Err(e) = inbound.send(msg) {
                    tracing::debug!("Failed to send successful ICMP reply: {e}");
                }
            }
        }
        ICMPResponse::DestHostUnreachable => {
            let (typ, code) = if v6 {(1,3)} else {(3, 1)};
            error_func(typ, code);
        }
        ICMPResponse::DestPortUnreachable => {
            let (typ, code) = if v6 {(1,4)} else {(3, 3)};
            error_func(typ, code);
        }
        ICMPResponse::DestProhibited => {
            let (typ, code) = if v6 {(1,1)} else {(3, 9)};
            error_func(typ, code);
        }
        ICMPResponse::DestNetUnreachable => {
            let (typ, code) = if v6 {(1,0)} else {(3, 0)};
            error_func(typ, code);
        }
        ICMPResponse::InvalidAddress => {
            tracing::debug!("Invalid address [{dst}] sent to ping(), this shouldn't be possible...")
        }
        ICMPResponse::PacketTooBig => {
            let (typ, code) = if v6 {(2, 0)} else {(3, 4)};
            error_func(typ, code);
        }
        ICMPResponse::GeneralFailure => {
            tracing::debug!("General failure sending icmp echo message to destination: {dst}")
        }
        ICMPResponse::TTLExpired => {
            let (typ, code): (u8, u8) = if v6 {(3, 0)} else {(11, 0)};
            if let Some(msg) = make_icmp_error_resp(&inbound, typ, code) {
                if let Err(e) = inbound.send(msg) {
                    tracing::debug!("TTL Expired on ICMP message for destination: {e}");
                }
            }
        }
        ICMPResponse::NoMem | ICMPResponse::Timeout | ICMPResponse::Unknown => return,
    }
}

#[cfg(windows)]
async fn ping(target: IpAddr, data: &[u8]) -> ICMPResponse {
    let data = data.to_vec();
    tokio::task::spawn_blocking(move || ping_blocking(target, &data))
        .await
        .unwrap_or(ICMPResponse::Unknown)
}

#[cfg(windows)]
fn ping_blocking(target: IpAddr, data: &[u8]) -> ICMPResponse {

    use windows::Win32::NetworkManagement::IpHelper::{
        IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho2, ICMP_ECHO_REPLY,
        Icmp6CreateFile, Icmp6SendEcho2, ICMPV6_ECHO_REPLY_LH,
        IP_SUCCESS, IP_DEST_HOST_UNREACHABLE, IP_DEST_NET_UNREACHABLE, IP_TTL_EXPIRED_TRANSIT,
        IP_DEST_PROHIBITED, IP_DEST_PORT_UNREACHABLE, IP_PACKET_TOO_BIG, IP_HOP_LIMIT_EXCEEDED,
        IP_DEST_UNREACHABLE, IP_TIME_EXCEEDED, IP_GENERAL_FAILURE,
    };
    use windows::Win32::Networking::WinSock::{AF_INET6, IN6_ADDR, IN6_ADDR_0, SOCKADDR_IN6};
    use windows::Win32::System::IO::IO_STATUS_BLOCK;

    unsafe {
        match target {
            IpAddr::V4(ip) => {
                let Ok(handle) = IcmpCreateFile() else { return ICMPResponse::Unknown };
                let reply_buf = vec![0u8; size_of::<ICMP_ECHO_REPLY>() + data.len() + 8];
                let res = IcmpSendEcho2(
                    handle,
                    None, None, None,
                    u32::from_ne_bytes(ip.octets()),
                    data.as_ptr() as *const c_void,
                    data.len() as u16,
                    None,
                    reply_buf.as_ptr() as *mut c_void,
                    reply_buf.len() as u32,
                    ECHO_TIMEOUT.as_millis() as u32,
                );
                let err = io::Error::last_os_error();
                let _ = IcmpCloseHandle(handle);

                if res == 0 {
                    let e = err.raw_os_error().unwrap_or(0);
                    match e {
                        11010 => return ICMPResponse::Timeout,
                        1214 => return ICMPResponse::InvalidAddress,
                        87 => return ICMPResponse::NoMem,
                        _ => return ICMPResponse::Unknown,
                    }
                }

                let reply = std::ptr::read_unaligned(reply_buf.as_ptr() as *const ICMP_ECHO_REPLY);
                if reply.Status != IP_SUCCESS {
                    match reply.Status {
                        IP_DEST_NET_UNREACHABLE => return ICMPResponse::DestNetUnreachable,
                        IP_DEST_HOST_UNREACHABLE => return ICMPResponse::DestHostUnreachable,
                        IP_TTL_EXPIRED_TRANSIT => return ICMPResponse::TTLExpired,
                        _ => return ICMPResponse::Unknown
                    }
                }

                return ICMPResponse::Success { data: std::slice::from_raw_parts(reply.Data as *const u8, reply.DataSize as usize).to_vec() }
            }
            IpAddr::V6(ip) => {
                let Ok(handle) = Icmp6CreateFile() else { return ICMPResponse::Unknown };
                let reply_buf = vec![0u8; size_of::<ICMPV6_ECHO_REPLY_LH>()
                                          + data.len()
                                          + 8
                                          + size_of::<IO_STATUS_BLOCK>()];
                let mut src_addr: SOCKADDR_IN6 = { zeroed() };
                let mut dst_addr: SOCKADDR_IN6 = { zeroed() };
                src_addr.sin6_family = AF_INET6;
                src_addr.sin6_port = 0;
                src_addr.sin6_flowinfo = 0;
                src_addr.sin6_addr = IN6_ADDR { u: { IN6_ADDR_0 { Byte: [0u8; 16] } } };

                dst_addr.sin6_family = AF_INET6;
                dst_addr.sin6_port = 0;
                dst_addr.sin6_flowinfo = 0;
                dst_addr.sin6_addr = IN6_ADDR { u: { IN6_ADDR_0 { Byte: ip.octets() } } };

                let res = Icmp6SendEcho2(
                    handle,
                    None, None, None,
                    &mut src_addr,
                    &dst_addr,
                    data.as_ptr() as *const c_void,
                    data.len() as u16,
                    None,
                    reply_buf.as_ptr() as *mut c_void,
                    reply_buf.len() as u32,
                    ECHO_TIMEOUT.as_millis() as u32,
                );
                let err = io::Error::last_os_error();
                let _ = IcmpCloseHandle(handle);

                if res == 0 {
                    let e = err.raw_os_error().unwrap_or(0);
                    match e {
                        11010 => return ICMPResponse::Timeout,
                        1231 => return ICMPResponse::DestNetUnreachable,
                        1214 => return ICMPResponse::InvalidAddress,
                        87 => return ICMPResponse::NoMem,
                        _ => return ICMPResponse::Unknown
                    }
                }

                let reply = std::ptr::read_unaligned(reply_buf.as_ptr() as *const ICMPV6_ECHO_REPLY_LH);
                if reply.Status != IP_SUCCESS {
                    match reply.Status {
                        IP_DEST_NET_UNREACHABLE => return ICMPResponse::DestNetUnreachable,
                        IP_DEST_HOST_UNREACHABLE => return ICMPResponse::DestHostUnreachable,
                        IP_DEST_PROHIBITED => return ICMPResponse::DestProhibited,
                        IP_DEST_PORT_UNREACHABLE => return ICMPResponse::DestPortUnreachable,
                        IP_PACKET_TOO_BIG => return ICMPResponse::PacketTooBig,
                        IP_HOP_LIMIT_EXCEEDED => return ICMPResponse::TTLExpired,
                        IP_DEST_UNREACHABLE | IP_TIME_EXCEEDED | IP_GENERAL_FAILURE => {
                            return ICMPResponse::GeneralFailure
                        }
                        _ => return ICMPResponse::Unknown
                    }
                }

                let start = size_of::<ICMPV6_ECHO_REPLY_LH>();
                return ICMPResponse::Success { data: reply_buf[start..start + data.len()].to_vec() }
            }
        }
    }
}

fn make_icmp_success_resp(inbound: &IpStackUnknownTransport, seq: u16, ident: u16, data: &[u8]) -> Option<Vec<u8>> {
    let mut msg = vec![0u8; 8];
    match (inbound.src_addr(), inbound.dst_addr()) {
        (IpAddr::V4(_), IpAddr::V4(_)) => {
            msg[4..6].copy_from_slice(&ident.to_be_bytes());
            msg[6..8].copy_from_slice(&seq.to_be_bytes());
            msg.extend_from_slice(data);
            let ck = checksum(&msg);
            msg[2..4].copy_from_slice(&ck.to_be_bytes());
        }
        (IpAddr::V6(src), IpAddr::V6(dst)) => {
            msg[0] = 129;
            msg[4..6].copy_from_slice(&ident.to_be_bytes());
            msg[6..8].copy_from_slice(&seq.to_be_bytes());
            msg.extend_from_slice(data);

            // pseudo header for checksum
            let mut pseudo = Vec::with_capacity(40 + msg.len());
            pseudo.extend_from_slice(&dst.octets());
            pseudo.extend_from_slice(&src.octets());
            pseudo.extend_from_slice(&(msg.len() as u32).to_be_bytes());
            pseudo.extend_from_slice(&[0, 0, 0, 58]); //per specification, 24 bits 0 then 58 for icmpv6
            pseudo.extend_from_slice(&msg);
            let ck = checksum(&pseudo);
            msg[2..4].copy_from_slice(&ck.to_be_bytes());
        }
        _ => { return None }
    }
    return Some(msg)
}

fn make_icmp_error_resp(inbound: &IpStackUnknownTransport, typ: u8, code: u8) -> Option<Vec<u8>> {
    let payload = inbound.payload();

    /* reserved space for the icmp header */
    let mut msg = vec![typ, code, 0, 0, 0, 0, 0, 0];

    match (inbound.src_addr(), inbound.dst_addr()) {
        (IpAddr::V4(src), IpAddr::V4(dst)) => {
            let mut ip = [0u8; 20];
            ip[0] = 0x45; //ipv4 20 byte header always starts with this
            ip[2..4].copy_from_slice(&((20 + payload.len()) as u16).to_be_bytes()); //embedded ip packet size
            ip[8] = 128; //TTL
            ip[9] = 1;   //Protocol (ICMP)
            ip[12..16].copy_from_slice(&src.octets()); //src ip
            ip[16..20].copy_from_slice(&dst.octets()); //dst ip
            let ck = checksum(&ip); //embedded ipv4 checksum
            ip[10..12].copy_from_slice(&ck.to_be_bytes());

            msg.extend_from_slice(&ip);
            msg.extend_from_slice(&payload[..payload.len().min(528)]);
            let ck = checksum(&msg);
            msg[2..4].copy_from_slice(&ck.to_be_bytes());
        }
        (IpAddr::V6(src), IpAddr::V6(dst)) => {
            // ipv6
            msg.extend_from_slice(&[0x60, 0, 0, 0]); //version, priority, flow
            msg.extend_from_slice(&(payload.len() as u16).to_be_bytes()); //embedded payload len
            msg.extend_from_slice(&[58, 128]); //icmp=58 ttl=128
            msg.extend_from_slice(&src.octets());
            msg.extend_from_slice(&dst.octets());
            msg.extend_from_slice(&payload[..payload.len().min(1192)]);

            // ipv6 pseudo header
            let mut pseudo = Vec::with_capacity(40 + msg.len());
            pseudo.extend_from_slice(&dst.octets());
            pseudo.extend_from_slice(&src.octets());
            pseudo.extend_from_slice(&(msg.len() as u32).to_be_bytes());
            pseudo.extend_from_slice(&[0, 0, 0, 58]); //per specification, 24 bits 0 then 58 for icmpv6
            pseudo.extend_from_slice(&msg);
            let ck = checksum(&pseudo);
            msg[2..4].copy_from_slice(&ck.to_be_bytes());
        }
        _ => return None
    }
    return Some(msg)
}

/// RFC 1071 internet checksum.
fn checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = data
        .chunks(2)
        .map(|c| u32::from(u16::from_be_bytes([c[0], c.get(1).copied().unwrap_or(0)])))
        .sum();
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// Sends one echo request to `target` and returns the echoed data.
#[cfg(not(windows))]
async fn ping(target: IpAddr, seq: u16, data: &[u8]) -> io::Result<Vec<u8>> {
    let (domain, proto, req_type, reply_type) = match target {
        IpAddr::V4(_) => (Domain::IPV4, Protocol::ICMPV4, V4_ECHO_REQUEST, V4_ECHO_REPLY),
        IpAddr::V6(_) => (Domain::IPV6, Protocol::ICMPV6, V6_ECHO_REQUEST, V6_ECHO_REPLY),
    };
    let sock = Socket::new(domain, Type::DGRAM, Some(proto))?;
    sock.set_nonblocking(true)?;
    // A datagram ICMP socket behaves like a UDP socket for send/recv, so
    // tokio's UdpSocket drives it fine.
    let sock = UdpSocket::from_std(std::net::UdpSocket::from(sock))?;
    sock.connect(SocketAddr::new(target, 0)).await?;

    // Identifier is left 0: Linux replaces it with the socket's own id and
    // fills in the checksum.
    let mut req = Vec::with_capacity(8 + data.len());
    req.extend_from_slice(&[req_type, 0, 0, 0, 0, 0]);
    req.extend_from_slice(&seq.to_be_bytes());
    req.extend_from_slice(data);
    if target.is_ipv4() {
        // macOS does not fill in the ICMPv4 checksum for us.
        let ck = checksum(&req);
        req[2..4].copy_from_slice(&ck.to_be_bytes());
    }
    sock.send(&req).await?;

    let mut buf = vec![0u8; 65535];
    loop {
        let n = sock.recv(&mut buf).await?;
        let mut msg = &buf[..n];
        // macOS includes the IPv4 header on receive; Linux does not. An
        // ICMP echo reply starts with 0x00, so this check is unambiguous.
        if target.is_ipv4() && msg.first().is_some_and(|b| b >> 4 == 4) {
            let ihl = usize::from(msg[0] & 0x0f) * 4;
            msg = msg.get(ihl..).unwrap_or_default();
        }
        if msg.len() >= 8 && msg[0] == reply_type && u16::from_be_bytes([msg[6], msg[7]]) == seq {
            return Ok(msg[8..].to_vec());
        }
    }
}

