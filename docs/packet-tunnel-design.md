# TailMapper packet tunnel design

**Status:** Draft for review, 12/30/2026. Nothing in this document has been built or tested.

TailMapper will carry whole IP packets between an engineer's PC and a machine network, and will no longer depend on Tailscale. A PC gets its own address on the machine network, so devices see it as another local computer.

This replaces two parts of the current design: the 4via6 addressing and the user-space proxy that relays each TCP, UDP and ping flow.

Only the items under [Decided](#decided) are settled. Everything else, including the details in later sections, is proposed and open to change. Every timer and size is a starting point to be tested.

## What we need from reviewers

1. Confirm or change the [proposed decisions](#proposed).
2. Answer the [open question](#open-question): which engineering tools must work?

## Goals

- Reach any IP device on a machine network, including ones with no default gateway set.
- Let up to five engineers use the same machine network at once, each with their own address.
- Work with software that puts its own IP address inside its messages.
- Work through site firewalls that allow only outbound connections.
- Run without Tailscale, while still supporting it.

## Not in the first version

- Non-IP traffic, such as PROFINET DCP and EtherCAT. See [Later stages](#later-stages).
- Real-time control over the tunnel. The internet can't provide the timing it needs.
- IPv6 on the machine network.
- Windows gateways, and remote desktop servers with several engineers signed in at once.
- PCs that use more than one server. This is planned for later.

## Decisions

### Decided

| Topic | Decision |
|---|---|
| Traffic | Carry whole IP packets and replay them at the site |
| Transports | iroh, and Tailscale (or Headscale), using the same packet path |
| Tailscale transport | Plain TCP for control and UDP for packets, to the gateway's `100.x` address |
| Gateway | Always 64-bit Linux, running our agent, on amd64 or arm64 |
| Linux support | We require specific Linux features, not specific distributions |
| 4via6 | Retired; no existing gateway needs it |
| Addressing | Each connected PC gets a reserved address on every subnet at the site |
| Engineers per site | Five at once |
| Minimum addresses | One for the gateway plus at least one reserved for PCs, on every subnet |
| Windows adapter | One adapter per connected site, holding its reserved addresses |
| Loop prevention | Our own filter, for both transports |
| Access | Both the user and the PC must be approved |
| Manual disconnect | Frees the engineer's addresses immediately |
| Lease visibility | The app shows whether a site has free addresses |
| Shared PCs | One engineer at a time; switching Windows users disconnects sites |
| Permissions | Whole sites at first; the format must allow device and port limits later |
| Server | Every setup runs our server, including Tailscale ones |
| Hosting | Self-hosted, one organization per server |
| Several servers per PC | Later, not in the first version |
| Database | PostgreSQL |
| Sign-in | Company sign-in (Entra ID, Google and similar) and local accounts |
| Sign-in timing | 12-hour pass, 2-hour grace period, saved permissions valid for 7 days |
| Existing `web/` code | Can be scrapped |

### Proposed

| Topic | Proposal | Main reason |
|---|---|---|
| Server language | Rust | iroh and its relay are Rust libraries, and types can be shared with the service and agent |
| Lease owner | The gateway, not the server | It can see address conflicts, and works while the server is down |
| Lease key | User and PC together | Some devices remember a login by IP address |
| Default address block | Six per subnet | Five engineers, plus one spare for a held address |
| Full address range | Refuse the connection | Sharing an address could disrupt someone already working |
| Gateway isolation | Machine side in its own network namespace | Prevents loops and handles matching network ranges |
| Tailscale session security | TLS with both keys, plus a session token | Uses standard parts rather than our own encryption |
| Build order | Tailscale first, then iroh | Tests the riskiest new parts on a network that already works |

## Overview

```
 Engineer's PC                  Server                    Machine site
┌───────────────────┐    ┌──────────────────┐    ┌─────────────────────────┐
│ PLC software      │    │ API              │    │ Gateway (Linux)         │
│   ↓               │    │  users, PCs,     │    │  site agent             │
│ Site adapter      │    │  sites, grants   │    │   leases, permissions   │
│  10.0.0.200/24    │    │ PostgreSQL       │    │   ↓                     │
│   ↓               │    │ iroh relay       │    │ Machine network         │
│ tailmapperd       │    └──────────────────┘    │  PLC 10.0.0.1           │
└────────┬──────────┘      ▲              ▲      └───────────┬─────────────┘
         │  sign-in, sites │              │ settings, history│
         ├─────────────────┘              └──────────────────┤
         │                                                   │
         └──────── packets, over iroh or Tailscale ──────────┘
```

| Part | Responsible for |
|---|---|
| Server | Who may connect to what, and the history of who did. It never sees readable machine traffic. |
| Gateway | Address leases, enforcing permissions, forwarding packets |
| PC service | Adapters, routes, sign-in passes, wrapping packets |
| Transport | Moving wrapped packets between the PC and gateway |

Open sessions should survive a server outage, up to the [sign-in limits](#time-limits). The exception is a session using the server's built-in relay, which drops when the server does.

## How a packet travels

```
PC app     10.0.0.200 → 10.0.0.1     Windows sends it to the site's adapter
Service    [header | packet]         wrapped and sent by the transport
Gateway    10.0.0.200 → 10.0.0.1     unwrapped, checked and forwarded unchanged
PLC        replies to 10.0.0.200     the gateway answers ARP for that address
```

There is no address translation, so addresses inside messages are correct.

### On the PC

- Each connected site has its own Wintun adapter. It holds one leased address for each of the site's subnets, with the matching subnet size.
- The adapter has no default gateway or DNS server, so internet traffic isn't affected.
- Two connected sites can't have overlapping subnets. The service refuses the second one.
- **If the PC's local network overlaps the site,** the app warns the user, then adds two more specific routes (for example, two `/25`s in place of a `/24`). Local devices in that range are unreachable while connected. This can include the PC's DNS server.

### On the gateway

- The machine-side network port and tunnel adapter live in a separate network namespace. The transport runs outside it, on the internet side.
- On each subnet, the gateway needs one fixed address plus a reserved block for PCs, outside any DHCP range.
- Forwarding is allowed only between the tunnel and the machine network.
- Our firewall rules go in their own nftables table, so they don't disturb others.

### Gateway requirements

We support any 64-bit Linux system that provides these features, rather than a list of distributions:

| Requirement | Used for |
|---|---|
| TUN adapters | Passing packets between the agent and Linux |
| Network namespaces | Keeping the machine side separate |
| nftables with connection tracking | Firewall, and blocking connections started by devices |
| TCP segment limiting in nftables | Keeping TCP packets small enough |
| IPv4 forwarding and proxy ARP | Reaching devices from the leased addresses |
| Permission to manage networking and namespaces | Setting up all of the above |
| Two network connections | One for the internet, one for the machine |
| Tailscale using a real network adapter, not its userspace mode | The Tailscale transport only |

- The agent checks these at startup and names anything missing.
- We build and test for amd64 and arm64. Self-contained binaries would avoid depending on a distribution's libraries.
- We'll set a minimum kernel version from testing.
- The site's own network tools must leave the machine-side port alone, because the agent moves it into its namespace. How to arrange that varies by system, so the setup guide has to cover it.

### Checks on every packet

| Direction | Rule |
|---|---|
| From the PC | The destination must be in one of the site's subnets, and the source must be the PC's leased address on that same subnet |
| From the site | The destination must be one of that PC's leased addresses |
| Started by a device | Blocked unless the grant allows it |
| To the gateway itself | Ping only |
| Entering the PC's adapter | Drop packets sent from the transport's own UDP port |

## Leases

```
          manual disconnect
   ┌──────────────────────────────┐
   ▼                              │
 Free ────────────────────────► Active
   ▲                             │  ▲
   │                 dropped     ▼  │  same user and PC returns
   └──────── 10 min ──────────── Held
```

- **Disconnecting on purpose frees the address immediately.** Switching Windows users, signing out and having access revoked do the same.
- **Held** keeps the address only for a PC that dropped off unexpectedly.
- When an address is freed, the gateway clears its connection records for it, so leftover traffic doesn't reach the next engineer.
- New connections get the address that has been unused the longest. This makes it less likely that a device mistakes one engineer for the previous one.
- A user and PC get their previous address when possible. An address can be pinned to them when a device is programmed to send to it, and is then never given to anyone else.
- A new connection from the same user and PC replaces the old one.
- The gateway sends an ARP probe before giving out an address, in case something on site is using it.
- Leases are saved to disk. After a restart, active leases come back as Held.
- When the range is full, the gateway refuses the connection and shows who holds the addresses.

### What the app shows

Before connecting, anyone with access to a site can see:

- how many addresses are free, using the subnet with the fewest
- who is connected
- which addresses are held after a dropped connection, and for how much longer

This comes from the gateway through the server, so it can be slightly out of date. The gateway makes the final decision when someone connects.

### How many addresses a site needs

The proposed default is **six per subnet**, plus one for the gateway: five engineers, and one spare for an address held after a dropped connection. The gateway still allows only five active connections by default, and an admin can change both numbers.

| Subnets at the site | PC addresses | Gateway addresses | Total |
|---|---|---|---|
| 1 | 6 | 1 | 7 |
| 2 | 12 | 2 | 14 |
| 3 | 18 | 3 | 21 |

A PC gets an address on every subnet or none. If one subnet has no free address, the connection is refused, so nobody ends up with access to only part of a machine.

### Sites with few spare addresses

Every subnet needs **at least two free addresses**: one for the gateway and one reserved for a PC. TailMapper can't be used on a subnet without them.

The number of reserved addresses sets how many engineers can connect at once. A site with one works like any other, but for one engineer at a time. Someone else can connect as soon as that engineer disconnects. After a dropped connection, they wait up to 10 minutes, or an admin can release the address early.

## Protocol

Both transports use the same control messages, packet types, lease rules and checks.

| | iroh | Tailscale |
|---|---|---|
| Control channel | A stream on the iroh connection | TLS over TCP |
| Packets | iroh datagrams | UDP |
| Proof of both keys | Built into iroh | TLS, with both sides presenting their enrolled keys |
| Tying packets to a session | The connection itself | A random token in each packet, plus the sender's `100.x` address |
| Keepalive | Built in (every 5 seconds) | Ours |
| Encryption of packets | iroh | Tailscale |

**Tailscale rule:** our ports must accept traffic only from the Tailscale adapter. Packets rely on Tailscale for encryption and must never cross another network.

### Connecting

```
PC → Gateway   Hello: protocol version, features, pass
Gateway → PC   Welcome: leased addresses, subnets, timers, session token (Tailscale)
               or Refused: reason
PC             creates the adapter and routes
PC → Gateway   Ready
PC ⇄ Gateway   packets
```

Refusal reasons are specific, such as pass expired, not permitted, range full, or version not supported, so the app can say what to do next.

Later control messages renew a pass, send a notice, revoke access or end the session.

### Packet header

| Type | Contents |
|---|---|
| Whole IP packet | Type (1 byte), packet |
| Piece of a packet | Type (1 byte), packet number, piece number, total pieces, data |
| Ethernet frame | Reserved for later |

On Tailscale, an 8-byte session token comes first. The site isn't in the header, because each connection serves one site.

### Packet size

- Adapters use the normal 1,500-byte size.
- The gateway limits TCP segments to about 1,100 bytes, so most traffic fits without splitting.
- Larger packets, mainly UDP, are split and rejoined by us. Devices receive them whole, because some handle IP fragments poorly.
- iroh's limit can change during a connection, so it's checked for each packet. One iroh-based project [reported a floor of 1,162 bytes](https://github.com/n0-computer/iroh/pull/4397). On Tailscale, about 1,240 bytes are available at its default size.

### Reconnecting

| What happened | Response |
|---|---|
| The network path changes | The transport switches paths; nothing else changes |
| The connection is lost | Keep the adapter and address, retry, and check permissions again |
| Still down after 2 minutes | Remove the adapter, so software sees a clear failure |
| Access is revoked | Remove the adapter and don't retry |

**Safety rule: never save packets during an outage and send them later.** A delayed write could reach a machine after conditions have changed. TCP may still retry its own data, so this reduces the risk but doesn't remove it.

## Tunnel loops

Both iroh and Tailscale look for direct paths by offering the addresses of the computer's active network adapters to the other side. That includes ours.

1. The gateway offers its machine-side address, `10.0.0.250`.
2. The PC tests it. Windows sends the test into our adapter, because `10.0.0.x` belongs there.
3. We wrap the test and send it over the path that already works, so the gateway replies.
4. The transport believes it has a direct path and switches to it. Wrapped packets now go back into our adapter and never leave the PC.

| Defense | What it does |
|---|---|
| Gateway namespace | The transport never sees the machine-side address, so it can't offer it |
| Filter on the PC's adapter | Drops the transport's own packets, so the test in step 3 fails |

What we found in the source code:

- **iroh 1.7.0:** there is no supported way to exclude an adapter. The `addr_filter` setting covers only published addresses. A maintainer has [proposed a filter](https://github.com/n0-computer/iroh/issues/4811), which we could add later.
- **Tailscale 1.106.7:** we found no setting to exclude an adapter. On Windows it ties outgoing traffic to the adapter with the default route, which should prevent most loops on the PC. Its UDP port can vary, so our filter has to look it up.

## Identity and access

### PCs and gateways

1. The service or agent creates a key when installed. The key never leaves the computer.
2. An admin approves it, or the installer uses a one-time setup code. A gateway's code also ties it to a site.
3. Requests to the server are signed with that key. There are no shared passwords or API keys on machines.

### Users

- Accounts are by invitation only.
- Sign-in happens in the browser. The desktop app never handles a password.
- Company and local sign-in lead to one user record. Accounts are never linked just because the emails match.
- Local accounts require two-step sign-in. Resets use an emailed link, or one an admin creates.
- Local accounts can have an end date, and an admin can turn local accounts off entirely.
- A locked-out admin can recover access with a command run on the server.

For company accounts, we rely on the company's service to require two-step sign-in. The setup guide must say so.

### The pass

Signing in gives the PC a signed pass: this user is signed in on this PC until this time. It works only with that PC's key. The gateway checks that:

- the pass is genuine, current and matches the PC's key
- the PC is still approved
- the user has access to the site

The gateway does this from its saved copy of approved PCs and permissions, so someone already signed in can connect while the server is down, until their pass expires.

| Event | Result |
|---|---|
| Admin removes the user or PC | Disconnected at once, or when an offline gateway reconnects |
| Pass nearly expired | Renewed quietly if the sign-in is still valid |
| Pass expires while connected | Warning, then a 2-hour grace period, so a download isn't cut off |
| Saved permissions are over 7 days old | New connections refused; current ones continue until their pass and grace period end |

### Time limits

| Limit | Length | Applies to |
|---|---|---|
| Pass | 12 hours | Starting a connection |
| Grace period | 2 hours after the pass expires | Connections already open, including resuming after a short drop |
| Saved permissions | 7 days since the gateway last reached the server | New connections |

What this means in practice:

- **Server down:** nobody can get or renew a pass, so new connections stop within 12 hours and open ones within 14. The 7-day limit doesn't extend this.
- **Only the gateway can't reach the server:** engineers can still renew passes, so the site keeps working for up to 7 days. PCs must be able to reach the gateway another way, such as directly or over Tailscale.
- **A user is removed while the gateway is offline:** they can't renew, but could still start connections for up to 12 hours and stay connected for up to 14. A connected gateway cuts them off right away.

### Shared PCs

A sign-in belongs to the Windows account that made it, and only that account can control connections.

| Event | Sites |
|---|---|
| Screen locks | Stay connected |
| Another user signs in or switches in | Disconnect |
| Engineer signs out of Windows | Disconnect |
| Remote desktop drops, nobody else signs in | Stay connected |

Windows doesn't let us delay a user switch, so it will disconnect sites even during a PLC download. The app should warn about this.

While a site is connected, any program on that PC can reach it, including one still running under another Windows account.

### Permissions

```
Who:     user or group
Where:   site
Limits:  optional devices, ports and protocols (empty = whole site)
When:    optional start and end dates
Options: may devices start connections to the PC? (default no)
```

**A gateway must refuse any permission with a limit it doesn't understand.** Otherwise, an older gateway could ignore a new limit and allow the whole site.

## Server

### Who calls it

| Caller | Calls |
|---|---|
| PC service | Enroll, sign in, renew a pass, list permitted sites and how to reach them, wait for changes |
| Site agent | Enroll, get settings and permissions, wait for changes, report status, sessions and leases |
| Admin page | Approve PCs and gateways; manage users, groups, sites and grants; view history; revoke access |
| Relay | Check whether a device may use it |

- Settings and permissions have a version number. A gateway that's behind gets the full current copy, not a list of changes.
- Gateways save history while offline and send it later without duplicates.
- A gateway can have several ways to reach it, so a site can move from Tailscale to iroh without enrolling again.

### Main records

| Record | Purpose |
|---|---|
| User, group | People, and sets of people |
| Device | A PC and its key |
| Gateway, site | The agent's key, and the machine it serves |
| Network | One for each subnet at a site: its range, gateway address and reserved block |
| Grant | Who can reach which site |
| Session, audit log | Who connected, when and with which address; and admin changes |

### Hosting

| Need | Why |
|---|---|
| Public hostname and certificate | PCs and gateways connect from anywhere |
| Inbound TCP 443 | API and relay |
| Inbound UDP 7842 | Helps iroh make direct connections |
| Inbound TCP 80 (optional) | Automatic certificates |

A Tailscale-only setup doesn't need the relay or UDP 7842.

Install with Docker Compose, including PostgreSQL, or connect to an existing database. Database updates run when the server starts.

**Signing keys are stored and backed up separately from the database.** Losing them may mean every PC and gateway has to enroll again.

iroh uses its maker's relays and address lookup by default. We turn both off and use our own server.

### Site firewall

| Rule at the PC and site | Needed for |
|---|---|
| Outbound TCP 443 to the server, with WebSockets allowed | Everything |
| Outbound UDP 7842 to the server | Direct iroh connections |
| Outbound UDP to any port | Direct iroh connections |

Allowing only UDP 443 doesn't help. A strict site can allow just TCP 443 and use the relay. These rules come from iroh's [network guide](https://docs.iroh.computer/configuring-networks).

## Changes to the code

| Crate | Change |
|---|---|
| `tailmapper-core` | `Backend` becomes `Transport` and no longer lists sites. Remove 4via6. |
| `tailmapper-net` | One adapter per site. Remove the `ipstack` proxy and ping relay. Add wrapping, splitting and filters. |
| `tailmapper-backend-tailscale` | Becomes the TCP and UDP transport |
| `tailmapper-site` | Becomes the full site agent |
| `tailmapperd` | Sign-in, passes, reconnects, and Windows user switching |
| `tailmapper-ipc` | Sign-in messages, and identifying which Windows user is calling |
| New crates | iroh transport, shared protocol, server |
| `web/` | Removed when the new server replaces it |

## Prototype

Before building the full design, a small prototype should answer these questions. It needs one PC, one real PLC, and two gateways: a 64-bit Raspberry Pi and an amd64 mini PC. It uses fixed keys and no server.

| Question | Passes if |
|---|---|
| Does engineering software work with our adapter? | It can browse to, go online with and download to the PLC |
| Is the loop filter reliable? | Neither transport ever uses a path through our adapter, including on a PC running another VPN |
| Do sessions survive a drop? | The software stays online through a short network interruption |
| Is a second site safe to connect? | Connecting site B doesn't interrupt site A |
| Does an adapter with several addresses work? | The software uses the right source address for each subnet |
| Is it fast enough on a Pi? | Downloads take about as long as over the current version, both direct and relayed |

The second site question matters because iroh may reopen its sockets when a new adapter appears. This is [reported on Linux](https://github.com/n0-computer/iroh/issues/4488) and not yet confirmed on Windows.

## Risks

| Risk | Response |
|---|---|
| We control access to machine networks, so a flaw could affect equipment and people | Outside security review before use on a customer's machine |
| A server outage longer than 12 hours stops new connections | Back up the server and have a tested restore plan |
| A user switch or server restart interrupts a download | Warn in the app; allow a second relay |
| A reserved address is already used on site | ARP probe, and a confirmed address block for each machine |
| A bad agent update cuts off a remote site | Automatic rollback if the agent can't reconnect |
| iroh changes, or stops being maintained | Tailscale remains as a second transport |
| Firewalls force most traffic through the relay | Measure at real sites and size the server to match |
| Two engineers change the same PLC at once | Show who is connected; consider an optional lock |

## Open question

Which engineering tools must work, and which of them embed their own IP address or use broadcast discovery?

## Later stages

1. **Discovery helpers:** repeat broadcast and multicast discovery at the site.
2. **PROFINET helpers:** the agent finds and names devices for our app. Tools such as TIA Portal wouldn't see these in their own discovery screens.
3. **Ethernet-level mode:** optional for each site and off by default. It needs a different Windows driver and carries more risk to the machine network.
4. **Several servers per PC:** the PC stores its servers as a list from the start, so adding this later doesn't change saved settings.
