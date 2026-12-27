# Internal architecture

How uniman is built: the shared core, the service, and the apps for macOS and Linux.

## Three parts, one binary

| Part | Path | Language | What it is |
|---|---|---|---|
| Core | [`src/`](../src) | Rust | The library crate `uniman` and the binary of the same name. The binary is the command line tool, the background service and its own installer. |
| macOS app | [`app/`](../app) | Swift, SwiftUI | A menu bar app that carries the binary as a helper. |
| Linux app | [`desktop/`](../desktop) | Rust, Tauri 2 | A window and tray app that carries the binary as a sidecar and links the crate as a library. |

The same binary plays every role, chosen by its first argument:

| Command | Runs as | Role |
|---|---|---|
| `pair <invite>` | User | Talks to the broker and writes the session file. Refuses to run as root. |
| `up`, `down`, `status` | User | Clients of the control socket. |
| `sudo uniman up` | Root | Keeps the tunnel in the terminal, without a service. It serves the control socket itself, so `status` and `down` still work. |
| `daemon` | Root | The background service: waits for requests on the control socket. |
| `install`, `uninstall` | Root | Copies the binary into place and registers it with launchd or systemd. |

## Privilege split

Only the service runs as root. The apps and the command line tool run as the user and reach the service through one Unix socket.

- **The session belongs to the user.** `~/.config/uniman/session.json` holds the token and secret, with mode 0600. The service stores no session. Every `up` request carries the session, the routes and the DNS domains.
- **The socket is the only door.** `/var/run/uniman.sock` has mode 0660 and belongs to the administrator group: `admin` on macOS, `sudo` or `wheel` on Linux. Other accounts get "forbidden" in the apps. `UNIMAN_SOCKET` overrides the path.
- **Installing needs a password once.** The apps hand the helper to an administrator prompt, and only after checking that no other program can change it.

### Control protocol

One request per connection: a single line of JSON in, one JSON document out, then the service closes. Defined in [`src/control.rs`](../src/control.rs).

| Request | Answer |
|---|---|
| `{"command":"status"}` | `version`, `build`, `state`, `endpoint`, `address`, `ipv6_address`, `mtu`, `received_bytes`, `sent_bytes`, `last_error` |
| `{"command":"traffic"}` | `today`, `month`, `seconds_per_sample`, and `received` and `sent` with 360 samples of ten seconds |
| `{"command":"up","session":{…},"routes":[…],"dns_domains":[…]}` | `{}`; an empty `routes` list means all traffic |
| `{"command":"down"}` | `{}` |
| any failure | `{"error":"…"}` |

`build` is the first 16 bytes of the SHA-256 of the service binary. The apps compare `version` and `build` with their bundled binary and offer "Update Service" when they differ.

For example, the request the helper sends for `uniman up --route 192.168.1.0/24 --dns home.arpa`, and what `uniman status` prints a little later. The values are from the [example setup](example-setup.md).

```json
{"command":"up","session":{"token":"<session token>","secret":"<session secret>"},"routes":["192.168.1.0/24"],"dns_domains":["home.arpa"]}
```

```json
{
  "address": "10.20.30.2",
  "build": "3f9a1c0e5b7d2a4868c1e0f2a9b3d5c7",
  "endpoint": "198.51.100.20:10000",
  "ipv6_address": null,
  "last_error": null,
  "mtu": 1440,
  "received_bytes": 1843200,
  "sent_bytes": 412672,
  "state": "connected",
  "version": "0.1.4"
}
```

A traffic answer, with the 360 samples shortened:

```json
{"month":{"received":1288490188,"sent":161061273},"received":[0,18432,921600,"…"],"seconds_per_sample":10,"sent":[0,4096,65536,"…"],"today":{"received":52428800,"sent":7340032}}
```

## The core

![Core components](diagrams/core-components.svg)

<sub>Source: [diagrams/core-components.excalidraw](diagrams/core-components.excalidraw)</sub>

| Layer | Modules | Responsibility |
|---|---|---|
| Entry | [`main.rs`](../src/main.rs), [`cli.rs`](../src/cli.rs) | Parses arguments, handles signals, picks the role. |
| Control plane | [`control.rs`](../src/control.rs), [`daemon.rs`](../src/daemon.rs), [`session.rs`](../src/session.rs), [`traffic.rs`](../src/traffic.rs) | The socket server, the `Switch` that holds the wanted connection and the stop flag, the loop that runs one connection after another, usage counters. |
| Lifecycle | [`client.rs`](../src/client.rs) | `run()`: wait for the gateway, negotiate, carry packets, back off, repeat. Turns the console's answer and the chosen mode into a `Plan`. Publishes `Status`. |
| Negotiation | [`negotiation.rs`](../src/negotiation.rs), [`broker.rs`](../src/broker.rs), [`stun.rs`](../src/stun.rs), [`candidates.rs`](../src/candidates.rs), [`nomination.rs`](../src/nomination.rs), [`relays.rs`](../src/relays.rs), [`invite.rs`](../src/invite.rs) | Signalling and path discovery. The result is a `Link`: open sockets, keys, the chosen endpoint and the fallbacks. See [External architecture](external-architecture.md). |
| Data plane | [`dataplane.rs`](../src/dataplane.rs), [`echo.rs`](../src/echo.rs), [`keepalive.rs`](../src/keepalive.rs), [`refusal.rs`](../src/refusal.rs), [`sockets.rs`](../src/sockets.rs), [`uplink.rs`](../src/uplink.rs), and the `boringtun` crate | Moves packets between the tunnel interface and UDP, watches the path, recovers it. |
| Platform | [`system.rs`](../src/system.rs), [`unix.rs`](../src/unix.rs), [`macos/`](../src/macos), [`linux/`](../src/linux) | Everything that touches the operating system, behind the `Host` trait. |

### The `Host` trait

The core never talks to the operating system directly. [`client.rs`](../src/client.rs) defines `Host`, and each platform provides `SystemHost`. The tests use a fake host and a simulated console, so the whole lifecycle runs without root.

| Method | Meaning |
|---|---|
| `uplink()` | The interface indexes of the physical default routes for IPv4 and IPv6. Sockets are pinned to them. |
| `gateway()` | The default gateway of that uplink: an address, unknown, or missing. |
| `link_mtu()` | The MTU of the uplink, the ceiling for MTU discovery. |
| `attach(plan)` | Creates the tunnel interface with addresses, routes and DNS, and returns its descriptor. With an equal plan it returns the existing interface, so a renegotiation keeps the tunnel up. |
| `set_mtu(mtu)` | Applies a discovered MTU. |
| `network_changed()` | True after a route or address change, or after waking from sleep. |

### Threads

| Thread | Lives | Does |
|---|---|---|
| Main | Always | The lifecycle and the data plane. All packets go through this one thread. |
| Control | Always | Accepts socket connections one at a time and answers them from shared state. |
| Traffic | Always | Samples the byte counters every second, saves the daily totals every minute where a file is configured. |
| STUN responder | While waiting for `CONNECT_RESPONSE` | Answers early connectivity checks. |
| Relay check | Shortly after a connection starts with a remembered relay list | Asks the broker whether the list is still current. |

The main thread and the control thread share only the `Status`, the wanted connection and an atomic stop flag. The packet path takes no lock and uses no async runtime.

### The data plane loop

`carry()` in [`src/dataplane.rs`](../src/dataplane.rs) is one `poll()` loop over the UDP sockets and the tunnel descriptor.

- **Tick, every 500 ms.** Checks for a network change, runs the WireGuard timers, sends probes, decides whether to search for the path again, and publishes the status.
- **From the tunnel interface.** Reads up to 128 packets per turn, encrypts each with `boringtun` and sends it to the endpoint. An IPv6 packet the tunnel cannot carry is answered with an ICMPv6 "administratively prohibited" instead.
- **From the network.** Reads up to 128 datagrams per turn. STUN messages go to the responder. Everything else is decrypted; echo and ping replies are consumed, and the rest is written to the tunnel interface if the routing mode allows its source address.
- **Buffers.** One 64 KiB buffer for input and one for output, reused for every packet.

The tunnel interface is created only after the first WireGuard handshake completes. Until then no route points into a tunnel that cannot carry anything.

### Connection states

![Connection states](diagrams/connection-states.svg)

<sub>Source: [diagrams/connection-states.excalidraw](diagrams/connection-states.excalidraw)</sub>

| State | Meaning | Tunnel interface |
|---|---|---|
| `stopped` | Nothing is wanted. | Absent |
| `negotiating` | Talking to the broker, the STUN server and the console. | Absent, or kept from before |
| `handshaking` | A path is chosen, the first WireGuard handshake is under way. | Absent, or kept from before |
| `connected` | Packets flow. | Present |
| `recovering` | The path went quiet, new handshakes are going out to every known address. | Present |
| `offline` | The default gateway does not answer, or there is no default route. | Kept if present |
| `waiting` | An attempt failed for a temporary reason. Next attempt after 2 s, doubling up to 30 s, or at once after a network change. | Kept if present |
| `failed` | A permanent error: access refused, request rejected, TLS failure, or the interface could not be configured. | Absent |

The apps poll the status every second while a connection is active and every three seconds otherwise.

One connection in the example setup, as the service logs it. The times are invented.

```
2026-01-15 09:30:01 uniman: relay configuration received after 640.2ms
2026-01-15 09:30:02 uniman: public address checked after 702.9ms
2026-01-15 09:30:03 uniman: console answered after 2.1s
2026-01-15 09:30:05 uniman: path 198.51.100.20:10000 (Some(Iface), nominated) ready after 4.3s
2026-01-15 09:30:05 uniman: handshaking
2026-01-15 09:30:05 uniman: tunnel interface utun4
2026-01-15 09:30:05 uniman: connected
```

## macOS

![macOS architecture](diagrams/macos-architecture.svg)

<sub>Source: [diagrams/macos-architecture.excalidraw](diagrams/macos-architecture.excalidraw)</sub>

### The app

A Swift package with three targets ([`app/Package.swift`](../app/Package.swift)), for macOS 13 or newer.

| Piece | File | Role |
|---|---|---|
| `UnimanApp` | [`UnimanApp.swift`](../app/Sources/UnimanApp/UnimanApp.swift) | The entry point: a `MenuBarExtra` in window style. `LSUIElement` keeps it out of the Dock. |
| `TunnelModel` | [`TunnelModel.swift`](../app/Sources/UnimanKit/TunnelModel.swift) | The observable state: service state, tunnel status, traffic, pairing. Polls the service. |
| `Daemon` | [`Daemon.swift`](../app/Sources/UnimanKit/Daemon.swift) | A plain socket client for `status`, `traffic` and `down`. |
| `CommandLineTool` | [`CommandLineTool.swift`](../app/Sources/UnimanKit/CommandLineTool.swift) | Runs the bundled helper for `pair` and `up`, and through the administrator prompt for `install`. |
| `TrustedHelper` | [`TrustedHelper.swift`](../app/Sources/UnimanKit/TrustedHelper.swift) | Decides whether the helper may be run as root. |
| `PanelView`, `TrafficView` | [`PanelView.swift`](../app/Sources/UnimanKit/PanelView.swift), [`TrafficView.swift`](../app/Sources/UnimanKit/TrafficView.swift) | The panel: install, pair, choose networks, connection details, and the speed graph with Swift Charts. |
| `ConnectionPreferences` | [`ConnectionPreferences.swift`](../app/Sources/UnimanKit/ConnectionPreferences.swift) | Turns the chosen mode, networks and domains into `uniman up` arguments. The choices are kept in `UserDefaults`. |

The app never reads the session and never talks to the broker. It only checks whether the session file exists, and deletes it for "Forget Pairing". For `pair` and `up` it starts the helper as the user, and the helper sends the `up` request to the service.

[`app/build.sh`](../app/build.sh) assembles the bundle:

```
Uniman.app/Contents/
  MacOS/UnimanApp                       the SwiftUI app
  Helpers/uniman                        the core binary
  Resources/UnimanApp_UnimanKit.bundle  strings: en, de, pl
  Resources/AppIcon.icns
  Info.plist
```

### Installing the service

1. The app checks the helper through one file descriptor: a regular file, owned by root, not writable by group or others. It hashes exactly the bytes it checked. That is why the app must be copied to `/Applications` with `sudo`.
2. `osascript` asks for an administrator password and runs a short shell script as root. The script copies the helper to a folder only root can write, compares the SHA-256 with the checked one, and runs the copy with `install`.
3. `uniman install` copies itself to `/Library/PrivilegedHelperTools/com.uniman.daemon`, writes `/Library/LaunchDaemons/com.uniman.daemon.plist` and loads it with `launchctl bootstrap system`.

launchd starts the service at boot and restarts it when it exits (`RunAtLoad`, `KeepAlive`).

### What the service touches

| Concern | macOS mechanism | Code |
|---|---|---|
| Tunnel interface | A `utun` device from a `PF_SYSTEM` control socket. Every packet carries a 4-byte address family header. | `open_utun()` in [`macos/mod.rs`](../src/macos/mod.rs) |
| Addresses, MTU, routes | `/sbin/ifconfig` and `/sbin/route` | `interface_commands()`, `route_commands()` in [`system.rs`](../src/system.rs) |
| DNS | A `SCDynamicStore` entry at `State:/Network/Service/uniman/DNS` with `ServerAddresses` and `SupplementalMatchDomains`, written as session keys | `publish_dns()` |
| Pinning sockets | `IP_BOUND_IF` and `IPV6_BOUND_IF` | `pin()` |
| No fragmentation | `IP_DONTFRAG`, `IPV6_DONTFRAG` | `forbid_fragmentation()` |
| Default route and gateway | `netstat -rn` | `default_route()` |
| Network changes | A `PF_ROUTE` socket, plus a comparison of the local addresses | `NetworkWatch` in [`unix.rs`](../src/unix.rs) |
| Sleep | The gap between `CLOCK_MONOTONIC_RAW` and `CLOCK_UPTIME_RAW` | `time_asleep()` |
| Files | `/var/run/uniman.sock`, `/var/log/uniman.log`, `/var/db/uniman-traffic.json` | [`macos/service.rs`](../src/macos/service.rs) |

The traffic file holds one entry per day, for example `{"2026-01-14":{"received":734003200,"sent":83886080},"2026-01-15":{"received":52428800,"sent":7340032}}`.

Everything belongs to the process. When it ends, even by `kill -9`, the `utun` device goes away with its addresses and routes, and the DNS session keys vanish with it.

## Linux

![Linux architecture](diagrams/linux-architecture.svg)

<sub>Source: [diagrams/linux-architecture.excalidraw](diagrams/linux-architecture.excalidraw)</sub>

### The app

A Tauri 2 application in its own Cargo workspace, [`desktop/`](../desktop). It depends on the core crate by path.

| Piece | File | Role |
|---|---|---|
| Page | [`ui/index.html`](../desktop/ui/index.html), [`ui/main.js`](../desktop/ui/main.js), [`ui/style.css`](../desktop/ui/style.css) | Plain HTML, CSS and JavaScript in the system WebView, under a strict content security policy. Keeps the chosen mode, networks and domains in `localStorage` and polls `snapshot`. |
| Commands | [`src/main.rs`](../desktop/src/main.rs) | `snapshot`, `pair`, `connect`, `disconnect`, `install_service`, `forget_pairing`, `translation`, `fit`, `quit`. Also the tray icon, which follows the state, and the single-instance guard. Closing the window hides it. |
| Model | [`src/model.rs`](../desktop/src/model.rs) | Service state from the socket answer, preferences to `uniman up` arguments, the check before `pkexec`. |
| Text | [`src/text.rs`](../desktop/src/text.rs), [`src/strings.json`](../desktop/src/strings.json) | English, German and Polish, chosen from the locale environment. |

For `status` and `down` the app calls `uniman::control::request` directly. For `pair` and `up` it starts the sidecar `uniman`, which sits beside the app binary, as the user. The package, `deb` or `rpm`, depends on `iproute2` and polkit.

### Installing the service

1. The app checks that the sidecar and its folder are owned by root and not writable by group or others, and that the path is not a symbolic link.
2. `pkexec` asks for the password and runs `uniman install` as root.
3. `uniman install` copies itself to `/usr/local/bin/uniman`, writes `/etc/systemd/system/uniman.service`, then enables and restarts the unit.

systemd restarts the service two seconds after it exits (`Restart=always`). Log lines go to the journal.

### What the service touches

| Concern | Linux mechanism | Code |
|---|---|---|
| Tunnel interface | `/dev/net/tun` with `IFF_TUN | IFF_NO_PI`, named `unimanN`. Packets carry no header. | `open_tun()` in [`linux/mod.rs`](../src/linux/mod.rs) |
| Addresses, MTU, routes | `ip` from iproute2 | `ip_commands()` in [`system.rs`](../src/system.rs) |
| DNS | `resolvectl dns` and `resolvectl domain` on the tunnel link. Needs systemd-resolved; without it the tunnel works but DNS is unchanged. | `publish_dns()` |
| DNS, all traffic | `resolvectl default-route <link> false` on every other link, so no name lookup leaves past the tunnel. The links are noted in `/run/uniman-dns-links`. | `ExclusiveDns` |
| Reverse path filter | Sets `rp_filter` of the uplink to loose while the tunnel is up, if it was strict. Otherwise the kernel drops the console's packets, because the best route back leads into the tunnel. | `LooseReversePath` |
| Pinning sockets | `SO_BINDTODEVICE` | `pin()` |
| No fragmentation | `IP_PMTUDISC_PROBE`, `IPV6_PMTUDISC_PROBE` | `forbid_fragmentation()` |
| Default route and gateway | `/proc/net/route`, `/proc/net/ipv6_route`, lowest metric first | `linux_default_route_v4()`, `linux_default_route_v6()` |
| Network changes | An rtnetlink socket for link, address and route groups, plus a comparison of the local addresses | `NetworkWatch` in [`unix.rs`](../src/unix.rs) |
| Sleep | The gap between `CLOCK_BOOTTIME` and `CLOCK_MONOTONIC` | `time_asleep()` |
| Files | `/var/run/uniman.sock`, `/run/uniman-dns-links` | [`linux/service.rs`](../src/linux/service.rs) |

The tunnel device, its routes and the DNS settings of its link vanish with the process. Two changes are made to other parts of the system and are undone when the tunnel is taken down: the default DNS route of the other links and the reverse path filter. If the process is killed, the next start reads `/run/uniman-dns-links` and gives the default DNS route back (`recover()`). The reverse path filter is not noted anywhere, so after a kill it stays loose until it is set again or the computer restarts.

## Differences at a glance

| | macOS | Linux |
|---|---|---|
| App | SwiftUI menu bar panel | Tauri window and tray |
| App talks to the service | Own socket client in Swift | The core crate as a library |
| Elevation for install | `osascript`, helper checked by owner and SHA-256 | `pkexec`, sidecar and folder checked by owner and mode |
| Service manager | launchd | systemd |
| Service binary | `/Library/PrivilegedHelperTools/com.uniman.daemon` | `/usr/local/bin/uniman` |
| Socket group | `admin` | `sudo` or `wheel` |
| Log | `/var/log/uniman.log` | journal |
| Traffic totals | Saved in `/var/db/uniman-traffic.json`, 62 days, shown as a graph | Counted in memory, not shown yet |
| Tunnel device | `utunN`, 4-byte header | `unimanN`, no header |
| Cleanup after `kill -9` | Nothing to do | Default DNS route given back at the next start; the reverse path filter stays loose |

## Build and tests

| What | Command | Covers |
|---|---|---|
| Core | `cargo test`, `cargo clippy --all-targets` | Unit tests per module in [`tests/`](../tests). [`tests/client.rs`](../tests/client.rs) runs the whole lifecycle against a fake broker and a simulated console from [`tests/common/`](../tests/common). Tests that need root or a real network are ignored by default. |
| macOS app | `swift test --package-path app`, `./app/build.sh` | Model and view logic, panel snapshots, the bundle. |
| Linux app | `cd desktop && cargo test`, `./desktop/build.sh --bundles deb` | Model logic, the package. |

CI runs all three on every pull request, see [`.github/workflows/tests.yml`](../.github/workflows/tests.yml).
