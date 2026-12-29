//! Accepts flows from the user-space stack and relays them to the overlay.

use crate::{NetError, SharedTable, device::PacketIo};
use ipstack::{
    IpStack,
    IpStackConfig,
    IpStackStream,
    IpStackTcpStream,
    IpStackUdpStream,
    IpStackUnknownTransport,
    IpNumber,
};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// EtherNet/IP and similar UDP sessions are short; idle flows are dropped.
const UDP_IDLE: Duration = Duration::from_secs(60);

pub async fn run_proxy(io: PacketIo, mtu: u16, table: SharedTable) -> Result<(), NetError> {
    let mut cfg = IpStackConfig::default();
    cfg.mtu(mtu)?;
    cfg.udp_timeout(UDP_IDLE);
    let mut stack = IpStack::new(cfg, io);

    loop {
        match stack.accept().await? {
            IpStackStream::Tcp(tcp) => {
                if let Some(target) = resolve(&table, tcp.peer_addr()) {
                    tokio::spawn(relay_tcp(tcp, target));
                }
            }
            IpStackStream::Udp(udp) => {
                if let Some(target) = resolve(&table, udp.peer_addr()) {
                    tokio::spawn(relay_udp(udp, target));
                }
            }
            IpStackStream::UnknownTransport(u) => {
                // TODO: ICMP echo -> Windows ICMP API (IcmpSendEcho2 / Icmp6SendEcho2)
                // so `ping 10.0.0.1` works through the tunnel.
                tracing::debug!("unhandled protocol {:?} to {}", u.ip_protocol(), u.dst_addr());
                if let Some(target) = resolve_ip(&table, u.dst_addr()) {
                    tokio::spawn(relay_unknown(u, target));
                }
            }
            IpStackStream::UnknownNetwork(pkt) => {
                tracing::trace!("dropped unparseable packet ({} bytes)", pkt.len());
            }
        }
    }
}

/// Real destination -> overlay destination, via the active mapping table.
fn resolve(table: &SharedTable, real: SocketAddr) -> Option<SocketAddr> {
    let IpAddr::V4(v4) = real.ip() else { return None };
    let target = table.read().ok()?.resolve(v4);
    if target.is_none() {
        tracing::debug!("no active mapping for {real}");
    }
    target.map(|ip| SocketAddr::new(ip, real.port()))
}

fn resolve_ip(table: &SharedTable, real: IpAddr) -> Option<IpAddr> {
    let IpAddr::V4(v4) = real else { return None };
    let target = table.read().ok()?.resolve(v4);
    if target.is_none() {
        tracing::debug!("no active mapping for {real}");
    }
    target
}

async fn relay_tcp(mut inbound: IpStackTcpStream, target: SocketAddr) {
    let real = inbound.peer_addr();
    let mut outbound = match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(target)).await {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => return tracing::info!("TCP {real} via {target}: {e}"),
        Err(_) => return tracing::info!("TCP {real} via {target}: connect timed out"),
    };
    let _ = outbound.set_nodelay(true); // PLC protocols are small request/response
    tracing::debug!("TCP {real} via {target}");
    let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
    let _ = outbound.shutdown().await;
    let _ = inbound.shutdown().await;
}

async fn relay_udp(mut inbound: IpStackUdpStream, target: SocketAddr) {
    let bind: SocketAddr = if target.is_ipv6() { "[::]:0".parse().unwrap() } else { "0.0.0.0:0".parse().unwrap() };
    let sock = match UdpSocket::bind(bind).await {
        Ok(s) => s,
        Err(e) => return tracing::info!("UDP bind for {target}: {e}"),
    };
    if let Err(e) = sock.connect(target).await {
        return tracing::info!("UDP {target}: {e}");
    }
    let mut a = vec![0u8; 65535];
    let mut b = vec![0u8; 65535];
    loop {
        tokio::select! {
            // ipstack ends the stream after its idle timeout.
            r = inbound.read(&mut a) => match r {
                // Request from local device going out to remote device
                Ok(0) | Err(_) => break,
                Ok(n) => { let _ = sock.send(&a[..n]).await; }
            },
            r = sock.recv(&mut b) => match r {
                // Request from remote device coming in to local device
                Ok(n) => { if inbound.write_all(&b[..n]).await.is_err() { break; } }
                Err(_) => break,
            },
        }
    }
}

async fn relay_unknown(inbound: IpStackUnknownTransport, target: IpAddr) {
    match inbound.ip_protocol() {
        IpNumber::ICMP | IpNumber::IPV6_ICMP => crate::icmp::relay_echo(inbound, target).await,
        _ => {} // Only ICMP is handled, other unknown packets are simply dropped
    }
}
