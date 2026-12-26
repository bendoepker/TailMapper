//! Opens the TUN adapter and adapts it to the packet-per-read
//! `AsyncRead`/`AsyncWrite` interface that `ipstack` expects.

use crate::NetError;
use std::io;
use std::net::Ipv4Addr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::mpsc;
use tokio_util::sync::PollSender;
use tun_rs::{AsyncDevice, DeviceBuilder};

#[derive(Debug, Clone)]
pub struct TunConfig {
    pub name: String,
    /// The adapter's own address. Pick something that won't collide with
    /// site networks or the overlay (198.18.0.0/15 is reserved for testing).
    pub addr: Ipv4Addr,
    pub prefix: u8,
    pub mtu: u16,
}

impl Default for TunConfig {
    fn default() -> Self {
        /* NOTE: mtu may need set to 1260 to account for ipv4/ipv6 header size overhead */
        Self { name: "TailMapper".into(), addr: Ipv4Addr::new(198, 18, 0, 1), prefix: 30, mtu: 1280 }
    }
}

/// An open TUN device split into its OS interface index and the packet I/O
/// handed to the proxy.
pub struct TunHandle {
    pub if_index: u32,
    pub mtu: u16,
    pub io: PacketIo,
}

/// Requires admin/root. On Windows `wintun.dll` must sit next to the exe.
pub fn open_tun(cfg: &TunConfig) -> Result<TunHandle, NetError> {
    let dev = DeviceBuilder::new()
        .name(&cfg.name)
        .description("TailMapper site access")
        .ipv4(cfg.addr, cfg.prefix, None)
        .mtu(cfg.mtu)
        .build_async()
        .map_err(NetError::Tun)?;
    let if_index = dev.if_index().map_err(NetError::Tun)?;
    Ok(TunHandle { if_index, mtu: cfg.mtu, io: PacketIo::spawn(Arc::new(dev), cfg.mtu) })
}

/// One read = one IP packet; one write = one IP packet.
pub struct PacketIo {
    rx: mpsc::Receiver<io::Result<Vec<u8>>>,
    tx: PollSender<Vec<u8>>,
}

impl PacketIo {
    fn spawn(dev: Arc<AsyncDevice>, mtu: u16) -> Self {
        let (in_tx, rx) = mpsc::channel::<io::Result<Vec<u8>>>(256);
        let (tx, mut out_rx) = mpsc::channel::<Vec<u8>>(256);

        let reader = dev.clone();
        tokio::spawn(async move {
            loop {
                let mut buf = vec![0u8; mtu as usize + 64];
                let res = reader.recv(&mut buf).await.map(|n| {
                    buf.truncate(n);
                    buf
                });
                let failed = res.is_err();
                if in_tx.send(res).await.is_err() || failed {
                    break;
                }
            }
        });
        tokio::spawn(async move {
            while let Some(pkt) = out_rx.recv().await {
                if let Err(e) = dev.send(&pkt).await {
                    tracing::warn!("TUN write failed: {e}");
                }
            }
        });

        Self { rx, tx: PollSender::new(tx) }
    }
}

impl AsyncRead for PacketIo {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        match ready!(self.rx.poll_recv(cx)) {
            Some(Ok(pkt)) => {
                let n = pkt.len().min(buf.remaining());
                buf.put_slice(&pkt[..n]);
                Poll::Ready(Ok(()))
            }
            Some(Err(e)) => Poll::Ready(Err(e)),
            None => Poll::Ready(Ok(())), // EOF
        }
    }
}

impl AsyncWrite for PacketIo {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let closed = || io::Error::new(io::ErrorKind::BrokenPipe, "TUN writer stopped");
        ready!(self.tx.poll_reserve(cx)).map_err(|_| closed())?;
        self.tx.send_item(buf.to_vec()).map_err(|_| closed())?;
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.tx.close();
        Poll::Ready(Ok(()))
    }
}
