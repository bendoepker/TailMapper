//! ICMP echo (ping) relay.
//!
//! `ipstack` hands us ICMP as one-off `IpStackUnknownTransport` packets with
//! no session state. Each echo request is answered by running a real ping to
//! the overlay address over an unprivileged datagram ICMP socket
//! (`socket(AF_INET, SOCK_DGRAM, IPPROTO_ICMP)`, gated on Linux by
//! `net.ipv4.ping_group_range`), then building the echo reply ourselves.
//! `ipstack::send` swaps the addresses, so the reply comes from the real
//! address the local device pinged.
//!
//! The overlay target may be a different address family from the request
//! (an IPv4 ping to a 4via6 address goes out as ICMPv6), so the outgoing and
//! reply message types are picked per family.

use ipstack::{IpNumber, IpStackUnknownTransport};
use socket2::{Domain, Protocol, Socket, Type};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use std::ffi::c_void;
use std::mem::zeroed;
use tokio::net::UdpSocket;

/// How long to wait for the overlay host to answer one echo request.
const ECHO_TIMEOUT: Duration = Duration::from_secs(3);

const V4_ECHO_REQUEST: u8 = 8;
const V4_ECHO_REPLY: u8 = 0;
const V6_ECHO_REQUEST: u8 = 128;
const V6_ECHO_REPLY: u8 = 129;

/// Answers one ICMP/ICMPv6 echo request by pinging `target`. Anything that
/// is not an echo request (unreachables, NDP, MLD, ...) is dropped.
pub async fn relay_echo(inbound: IpStackUnknownTransport, target: IpAddr) {
    let v6_in = match inbound.ip_protocol() {
        IpNumber::ICMP => false,
        IpNumber::IPV6_ICMP => true,
        _ => return,
    };
    let p = inbound.payload();
    let request_type = if v6_in { V6_ECHO_REQUEST } else { V4_ECHO_REQUEST };
    if p.len() < 8 || p[0] != request_type || p[1] != 0 {
        return;
    }
    let (ident, seq, data) = ([p[4], p[5]], u16::from_be_bytes([p[6], p[7]]), &p[8..]);

    let reply_data = match tokio::time::timeout(ECHO_TIMEOUT, ping(target, seq, data)).await {
        Ok(Ok(d)) => d,
        Ok(Err(e)) => return tracing::debug!("ICMP echo to {target}: {e}"),
        Err(_) => return tracing::trace!("ICMP echo to {target} seq {seq}: timed out"),
    };

    let mut reply = Vec::with_capacity(8 + reply_data.len());
    reply.push(if v6_in { V6_ECHO_REPLY } else { V4_ECHO_REPLY });
    reply.extend_from_slice(&[0, 0, 0]); // code 0, checksum placeholder
    reply.extend_from_slice(&ident); // the kernel rewrote ours; restore the sender's
    reply.extend_from_slice(&seq.to_be_bytes());
    reply.extend_from_slice(&reply_data);
    let ck = match (inbound.dst_addr(), inbound.src_addr()) {
        // The reply goes from the pinged address back to the sender.
        (IpAddr::V6(src), IpAddr::V6(dst)) => {
            let mut pseudo = Vec::with_capacity(40 + reply.len());
            pseudo.extend_from_slice(&src.octets());
            pseudo.extend_from_slice(&dst.octets());
            pseudo.extend_from_slice(&(reply.len() as u32).to_be_bytes());
            pseudo.extend_from_slice(&[0, 0, 0, 58]);
            pseudo.extend_from_slice(&reply);
            checksum(&pseudo)
        }
        _ => checksum(&reply),
    };
    reply[2..4].copy_from_slice(&ck.to_be_bytes());
    if let Err(e) = inbound.send(reply) {
        tracing::debug!("ICMP reply to {}: {e}", inbound.src_addr());
    }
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

#[cfg(windows)]
async fn ping(target: IpAddr, seq: u16, data: &[u8]) -> io::Result<Vec<u8>> {

    use windows::Win32::NetworkManagement::IpHelper::{
        IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho2, IcmpParseReplies, ICMP_ECHO_REPLY,
        Icmp6CreateFile, Icmp6SendEcho2, Icmp6ParseReplies, ICMPV6_ECHO_REPLY_LH
    };
    use windows::Win32::Networking::WinSock::{AF_INET6, IN6_ADDR, IN6_ADDR_0, SOCKADDR_IN6};

    let _ = match target {
        IpAddr::V4(ip) => {
            let payload = data.to_vec();
            tokio::task::spawn_blocking(move || { unsafe {
                let Ok(handle) = IcmpCreateFile() else { return; };
                let dest_ip = ip.to_bits();
                let reply_size = (size_of::<ICMP_ECHO_REPLY>() + payload.len() + 8) as u32;
                let mut reply_buf = vec![0u8; reply_size as usize];
                let ret = IcmpSendEcho2(
                    handle,
                    None, None, None,
                    dest_ip,
                    payload.as_ptr() as *const c_void,
                    payload.len() as u16,
                    None,
                    reply_buf.as_mut_ptr() as *mut c_void,
                    reply_size,
                    1000,
                );

                if ret > 0 {
                    let reply = &*(reply_buf.as_ptr() as *const ICMP_ECHO_REPLY);
                    use windows::Win32::NetworkManagement::IpHelper::{
                        IP_SUCCESS, IP_DEST_HOST_UNREACHABLE, IP_DEST_NET_UNREACHABLE
                    };
                    match reply.Status {
                        IP_SUCCESS => {
                            return Ok(
                                std::slice::from_raw_parts(reply.Data.as_ptr() as *const u8)
                                .to_vec()
                            )
                        }
                        IP_DEST_HOST_UNREACHABLE | IP_DEST_NET_UNREACHABLE => {
                            //TODO: Specific error case
                            return Ok(
                                //TODO: 
                            )
                        }
                        _ => {
                            //TODO: General error case
                        }
                    }
                } else {
                    eprintln!("ICMP failed to send");
                    return;
                }

                let _ = IcmpCloseHandle(handle);

            }}).await
        }
        IpAddr::V6(ip) => {
            let payload = data.to_vec();
            tokio::task::spawn_blocking(move || { unsafe {
                let Ok(handle) = Icmp6CreateFile() else { return; };
                let mut src_addr: SOCKADDR_IN6 = zeroed();
                src_addr.sin6_family = AF_INET6;

                let mut dst_addr: SOCKADDR_IN6 = zeroed();
                dst_addr.sin6_family = AF_INET6;
                dst_addr.sin6_addr = IN6_ADDR {
                    u: IN6_ADDR_0 {
                        Byte: ip.octets()
                    },
                };

                let reply_size = (size_of::<ICMPV6_ECHO_REPLY_LH>() + payload.len() + 8) as u32;
                let mut reply_buf = vec![0u8; reply_size as usize];
                let ret = Icmp6SendEcho2(
                    handle,
                    None, None, None,
                    &src_addr,
                    &dst_addr,
                    payload.as_ptr() as *const c_void,
                    payload.len() as u16,
                    None,
                    reply_buf.as_mut_ptr() as *mut c_void,
                    reply_size,
                    1000,
                );

                let _ =  IcmpCloseHandle(handle);

            }}).await
        }
    };

    Ok(target.to_string().into_bytes())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum_of_message_with_its_checksum_is_zero() {
        let mut msg = vec![8, 0, 0, 0, 0x12, 0x34, 0, 1, b'h', b'i', b'!'];
        let ck = checksum(&msg);
        msg[2..4].copy_from_slice(&ck.to_be_bytes());
        assert_eq!(checksum(&msg), 0);
    }

    #[tokio::test]
    async fn pings_loopback_v4() {
        match ping("127.0.0.1".parse().unwrap(), 7, b"tailmapper").await {
            Ok(d) => assert_eq!(d, b"tailmapper"),
            // Unprivileged ICMP sockets disabled (ping_group_range).
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {}
            Err(e) => panic!("{e}"),
        }
    }

    #[tokio::test]
    async fn pings_loopback_v6() {
        match ping("::1".parse().unwrap(), 9, b"via6").await {
            Ok(d) => assert_eq!(d, b"via6"),
            Err(e) if matches!(e.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::AddrNotAvailable) => {}
            Err(e) => panic!("{e}"),
        }
    }
}
