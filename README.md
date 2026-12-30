# TailMapper

Open source remote access to PLC and HMI networks at machine sites. TailMapper connects your PC to a site's real subnet (e.g. `10.0.0.0/24`) over Tailscale or Headscale, even when several sites use the same addresses.

## Repository layout

| Path | Contents |
|---|---|
| `crates/` | The Rust workspace: app, Windows service, site agent and shared libraries. See [Crates](#crates). |
| `assets/` | Icons and fonts. |
| `web/` | Web API (Python, FastAPI). In progress; the app and service don't use it yet. |

## Privilege model

The app and the command line run as a normal user. Only the service has admin rights.

```
tailmapper / tmcli (app and command line, normal user)
    │  named pipe \\.\pipe\TailMapper  (JSON, one message per line)
    ▼
tailmapperd (Windows service, LocalSystem)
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
| `tailmapper-net` | TUN adapter (tun-rs/Wintun), OS routes, and the user-space proxy (ipstack) that relays TCP, UDP and ping to the overlay address. |
| `tailmapper-ipc` | The app ↔ service protocol, pipe server and client. |
| `tailmapperd` | The privileged Windows service (or a console process for development). |
| `tailmapper` | The app (iced + shadcn-iced). Release builds don't open a terminal. |
| `tailmapper-cli` | The command line, built as `tmcli.exe`: `status`, `sites`, `connect` and `disconnect`. |
| `tailmapper-site` | Agent for the remote gateway (Raspberry Pi / mini PC). Today it only prints the route to advertise. |

## How a connection works

1. The app sends `connect via6:7` over the pipe.
2. The service fetches sites from the backend, adds the site's real subnets (e.g. `10.0.0.0/24`) to the mapping table, opens the TUN adapter if needed, and routes those subnets to it.
3. The engineering software opens a connection to `10.0.0.1:44818`. ipstack accepts it inside the service.
4. The proxy looks up the mapping and opens a normal socket to `[fd7a:115c:a1e0:b1a:0:7:a00:1]:44818`. Windows sends that through Tailscale's own adapter.

Pings work the same way: the service pings the overlay address and passes the answer back.

## Try it

Build and test from the repository root:

```powershell
cargo build
cargo test
```

Install the service once, from an elevated terminal. Put `wintun.dll` (from https://www.wintun.net) next to `tailmapperd.exe` first:

```powershell
.\target\debug\tailmapperd.exe install
```

Then, as a normal user, open the app:

```powershell
.\target\debug\tailmapper.exe
```

Or use the command line:

```powershell
.\target\debug\tmcli.exe status
.\target\debug\tmcli.exe sites
.\target\debug\tmcli.exe connect via6:7
.\target\debug\tmcli.exe disconnect via6:7
```

The service logs to `%ProgramData%\TailMapper\service.log`. Remove it with `tailmapperd.exe uninstall` from an elevated terminal.

For development without installing, run `tailmapperd.exe run` in a console. It must be elevated to connect sites. Set `TAILMAPPER_PIPE` for both the service and the app to use a different pipe name, and `RUST_LOG` (e.g. `debug`) to change the log level.

Print the route a site gateway should advertise (here site ID 7):

```powershell
cargo run -p tailmapper-site -- via 7 10.0.0.0/24
```

## Not done yet

- Confirm that tailscaled answers LocalAPI calls from the service running as LocalSystem
- `tracert` through the tunnel: it always shows a single hop
- Linux build of `tailmapper-net` and `tailmapperd`: the non-Windows ping code doesn't match its caller yet
- Live updates (`watch-ipn-bus`) pushed to the app; the window polls the service every 3 seconds
- Confirm that Tailscale still lists an offline gateway's routes. Sites are built from `PrimaryRoutes`, so without them an offline site drops out of the list
- Site agent: LAN detection, NETMAP mode, GPIO key switch, connection log
