# TailMapper (Rust)

The Rust rewrite of TailMapper. The C++ version in `../src` stays as the reference until this one matches it.

## Privilege model

The app runs as a normal user. Only the service has admin rights.

```
tailmapper (app, normal user)
    │  named pipe \\.\pipe\TailMapper  (JSON, one message per line)
    ▼
tailmapper-service (Windows service, LocalSystem)
    ├── backend (Tailscale LocalAPI)   ← all configuration comes from here
    ├── TUN adapter + routes
    └── user-space proxy
```

- The service is the only process that talks to the backend or changes the network. The app gets sites and state from the service and tells it which sites to connect or disconnect.
- The pipe allows SYSTEM, Administrators and interactive (logged-on) users. Remote clients are rejected. If another process already owns the pipe name, the service refuses to start, so it can't share the name with an impostor.
- Installing the service is the only step that needs admin, and it happens once.

## Crates

| Crate | Purpose |
|---|---|
| `tailmapper-core` | Site model, 4via6 math, mapping table, `Backend` trait. No I/O. |
| `tailmapper-backend-tailscale` | Tailscale/Headscale backend over the tailscaled LocalAPI (named pipe on Windows, Unix socket on Linux). |
| `tailmapper-net` | TUN adapter (tun-rs/Wintun), OS routes, and the user-space proxy (ipstack) that relays each flow to the overlay address. |
| `tailmapper-ipc` | The app ↔ service protocol, pipe server and client. |
| `tailmapper-service` | The privileged Windows service (or a console process for development). |
| `tailmapper-ui` | The app, built as `tailmapper.exe`. Opens the window (iced + shadcn-iced), or runs a command such as `status` or `connect`. |
| `tailmapper-site` | Agent for the remote gateway (Raspberry Pi / mini PC). |

## How a connection works

1. The app sends `connect via6:7` over the pipe.
2. The service fetches sites from the backend, adds the site's real subnets (e.g. `10.0.0.0/24`) to the mapping table, opens the TUN adapter if needed, and routes those subnets to it.
3. The engineering software opens a connection to `10.0.0.1:44818`. ipstack accepts it inside the service.
4. The proxy looks up the mapping and opens a normal socket to `[fd7a:115c:a1e0:b1a:0:7:a00:1]:44818`. Windows sends that through Tailscale's own adapter.

## Try it

Build and test:

```powershell
cargo build
cargo test
```

Install the service once, from an elevated terminal. Put `wintun.dll` (from https://www.wintun.net) next to `tailmapper-service.exe` first:

```powershell
.\target\debug\tailmapper-service.exe install
```

Then, as a normal user, open the app:

```powershell
.\target\debug\tailmapper.exe
```

Or use the commands:

```powershell
.\target\debug\tailmapper.exe status
.\target\debug\tailmapper.exe sites
.\target\debug\tailmapper.exe connect via6:7
.\target\debug\tailmapper.exe disconnect via6:7
```

The service logs to `%ProgramData%\TailMapper\service.log`. Remove it with `tailmapper-service.exe uninstall`.

For development without installing, run `tailmapper-service.exe run` in a console. It must be elevated to connect sites. Set `TAILMAPPER_PIPE` to use a different pipe name.

On a site gateway, print the route to advertise:

```powershell
cargo run -p tailmapper-site -- via 7 10.0.0.0/24
```

## Not done yet

- Confirm that tailscaled answers LocalAPI calls from the service running as LocalSystem
- ICMP (ping) through the tunnel
- Live updates (`watch-ipn-bus`) pushed to the app; the window polls the service every 3 seconds
- Confirm that Tailscale still lists an offline gateway's routes. Sites are built from `PrimaryRoutes`, so without them an offline site drops out of the list
- Site agent: LAN detection, NETMAP mode, GPIO key switch, connection log
