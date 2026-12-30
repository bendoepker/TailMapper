# TailMapper packet format

**Status:** Proposed, 12/30/2026. Nothing here has been built or tested. Every timer and buffer size is a starting point.

This describes how IP packets are wrapped between a PC and a site gateway. For the reasons behind the tunnel, see the [packet tunnel design](packet-tunnel-design.md). Control messages, such as Hello and Welcome, aren't covered here yet.

The format is the original IP packet with one byte in front. Packets too big for one message are sent as two halves.

## Message layout

Each message is one iroh datagram or one UDP packet on Tailscale. Numbers are unsigned, with the most significant byte first.

```
iroh:       [type][body]
Tailscale:  [session token][type][body]
                 8 bytes     1
```

| Type | Name | Body |
|---|---|---|
| `0x01` | Whole packet | IPv4 packet |
| `0x02` | First half | Packet number (4 bytes), first half of the IPv4 packet |
| `0x03` | Second half | Packet number (4 bytes), second half of the IPv4 packet |
| `0x04` | Path check | Check number (4 bytes) |
| `0x05` | Path check reply | The check number being answered (4 bytes) |
| `0x10` | Ethernet frame | Reserved for later; dropped in this version |

- `0x00` is never valid. All other values are unassigned.
- There is no version field, because both sides agree on a version and features in Hello and Welcome.
- There is no site field, because each connection serves one site.

### Example

A ping from the PC (`10.0.0.200`) to a PLC (`10.0.0.1`), sent over iroh. The 60-byte packet becomes a 61-byte message:

```
01                                             type: whole packet
45 00 00 3c 1c 46 00 00 80 01 09 b3            IPv4 header, length 60
0a 00 00 c8 0a 00 00 01                        10.0.0.200 → 10.0.0.1
08 00 ...                                      ping request, 40 bytes
```

On Tailscale, the 8-byte session token comes first, for a total of 69 bytes.

## Session token (Tailscale only)

iroh ties each datagram to its connection. Plain UDP doesn't, so each message starts with a token.

- Each side creates a random 8-byte token for the messages it will **receive**, and sends it over the TLS control channel. The two directions therefore use different tokens.
- A message is accepted only if the token and the sender's `100.x` address both match the session.
- Every new session gets new tokens.

The token identifies the session. It doesn't encrypt anything or prove a message is unaltered; Tailscale does that. This is why the UDP port must accept traffic only from the Tailscale adapter.

## Sizes

| | iroh | Tailscale |
|---|---|---|
| Room in one message | 1,162 bytes, a [floor reported by another project](https://github.com/n0-computer/iroh/pull/4397) | 1,252 bytes (1,280-byte adapter, less 28 for IP and UDP) |
| Our header on a whole packet | 1 | 9 |
| **Largest packet sent whole** | **1,161** | **1,243** |
| Our header on each half | 5 | 13 |
| Largest half (of a 1,500-byte packet) | 750 | 750 |

- Adapters use the normal 1,500-byte size, so no larger packet should arrive. One that does is dropped and counted.
- The gateway limits TCP segments to 1,100 bytes. That makes TCP packets at most 1,140 bytes, which fit whole on both transports.
- iroh's limit can change, so the sender checks it for every packet.

## Sending

1. If the packet fits in one message, send it as `0x01`.
2. Otherwise, take the next packet number and send two halves, one right after the other. The first half gets the extra byte when the length is odd.
3. If a half doesn't fit either, drop the packet and count it.

Packet numbers are used only for split packets. Each direction counts separately, starting at 0 in each session and returning to 0 after the highest value.

**Never hold packets for later.** Nothing is sent while the connection is down. iroh's send buffer must be lowered from its default of 1 MiB to about 64 KB. On a 1 Mbps link, the default could deliver packets about 8 seconds late; 64 KB is about half a second. When the buffer is full, the oldest packets are dropped first.

## Receiving

A message must pass each step, in this order. If it fails, it's dropped and counted, with no reply.

1. **Session:** on Tailscale, the token and sender address match.
2. **Type:** it's a known type, and the message is long enough for it.
3. **Rejoin:** a half waits for its partner. Nothing below applies until the packet is whole.
4. **Packet:** it's IPv4, its header length is valid, and its stated length exactly matches what arrived, up to 1,500 bytes.
5. **Permission:** the addresses pass the [checks on every packet](packet-tunnel-design.md#checks-on-every-packet).

The PC and the gateway both do this. Neither trusts the other to have checked.

### Rejoining halves

- Halves can arrive in either order.
- If the partner doesn't arrive within 500 ms, the half is dropped.
- Each session keeps at most 16 unmatched halves. When a 17th arrives, the oldest is dropped.
- A repeated half is ignored.
- The first half must be the same length as the second, or one byte longer.
- Unmatched halves are discarded when the session ends.

## Path checks

On Tailscale, the TCP control channel can work while UDP is blocked. Path checks detect that.

- Each side sends a check every 5 seconds. The other side replies with the same number.
- After 15 seconds with no reply, the packet path is treated as down, even if the control channel is up.
- The time to reply gives the app a delay reading, and missed replies give a rough idea of loss.

iroh has its own keepalive, so checks are optional there and used only for the delay reading.

## What the device receives

The data in the packet is unchanged. Two header details differ:

| Detail | Change | Effect |
|---|---|---|
| Hop count (TTL) | The gateway lowers it by one when forwarding | A packet sent with a TTL of 1 doesn't reach the device |
| TCP segment size | Lowered when a connection opens | Smaller TCP packets |

Checksums are updated to match. Packets already fragmented by the PC or device are carried as they are.

The tunnel doesn't resend lost packets, reorder packets or remove duplicates. TCP handles these itself, and UDP software must already allow for them.

## To test in the prototype

- Packets of 1,161, 1,162, 1,243, 1,244 and 1,500 bytes, on both transports.
- Checksums are complete in packets read from both adapters, not left for hardware to fill in.
- A lost half, halves in reverse order, and repeated halves.
- UDP blocked while TCP works on Tailscale.
- No old packets arrive after an outage or on a slow link.

## Still to decide

- **Number every packet?** This would measure loss exactly, for 4 more bytes per packet. TCP packets would still fit whole. The proposal leaves it out, because path checks give a rough figure.
- **Fragments and port limits.** Only the first fragment of a packet contains port numbers. Before we add port limits to permissions, the gateway must rejoin fragments or refuse them.

## Differences from the design document

This page is newer. Where they disagree, the design document still needs updating:

| Topic | Design document | Here |
|---|---|---|
| Split packets | Any number of pieces, each with a piece number and total | Two halves |
| Session token | One, sent by the gateway in Welcome | One for each direction |
| Path checks | Not covered | Added |
| iroh send buffer | Not covered | Limited to about 64 KB |
