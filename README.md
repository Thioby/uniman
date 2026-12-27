<div align="center">

# ⚡ uniman

**Allegedly the fastest UniFi Teleport client in the world.**

One 3.3 MB binary. One thread. Gigabit WireGuard. No Electron, no telemetry, no account.

![Rust](https://img.shields.io/badge/Rust-2024-orange?logo=rust)
![macOS](https://img.shields.io/badge/macOS-13%2B-black?logo=apple)
![Linux](https://img.shields.io/badge/Linux-app%20%2B%20CLI-black?logo=linux&logoColor=white)
![Windows](https://img.shields.io/badge/Windows-planned-lightgrey)
[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](LICENSE)

<img src=".github/panel.png" alt="uniman in the macOS menu bar: pairing, choosing networks, connected" width="820">

<sub>The macOS menu bar app. Both apps follow your system language: English, German or Polish. The values shown are sample data.</sub>

</div>

UniFi Teleport gets you home without opening a single port. **uniman** does the same job with a fraction of the weight: paste the invite once, click *Connect*, done. It works behind double CGNAT too.

## Why it is fast

| | |
|---|---|
| **1.2 Gbit/s in each direction at once** | encrypted with ChaCha20-Poly1305 on a single thread |
| **3.3 MB** | the whole client: tunnel, NAT traversal, service and CLI |
| **9 MB of RAM** | the background service while connected |
| **0 bypass routes** | sockets are pinned to the physical interface instead |

<sub>Measured on an Apple Silicon MacBook Air. Throughput is a loopback benchmark against a simulated console on the same machine; your real speed depends on your uplink and on whether the console is reached directly or through a relay. Run it yourself: `cargo test --release --test client -- --ignored --nocapture`.</sub>

- **A sans-IO core.** One event loop moves packets between the tunnel and UDP. No async runtime and no locks on the packet path.
- **Survives real life.** Sleep, wake, and Wi-Fi to hotspot: it tries to recover the path within 4 seconds, then renegotiates while the tunnel interface stays up.
- **Leaves nothing behind.** Routes and DNS settings belong to the process. Even after `kill -9` the system cleans them up.
- **Shows where your data went.** A speed graph of the last hour, and totals for the session, the day and the month (macOS for now). The daily totals stay on your Mac.
- **Dual stack.** Finds a path to the console over IPv4 and IPv6, and carries IPv6 through the tunnel when the console assigns an IPv6 address.
- **Split tunnel, properly.** Send only the private IPv4 or IPv6 ranges, networks you pick, or both through the tunnel, with DNS for the domains you choose. The network you are on stays local, because its own route is more specific, and so do its DNS servers, even when they sit inside a range you route.

## Get started

Download the latest version:

- **macOS** 13 or newer, Apple Silicon: [Uniman-macos-arm64.zip](https://github.com/Thioby/uniman/releases/latest/download/Uniman-macos-arm64.zip). Unzip it and move Uniman to Applications.
- **Linux** x86_64, Ubuntu 22.04 or Debian 12 and newer: [Uniman-linux-amd64.deb](https://github.com/Thioby/uniman/releases/latest/download/Uniman-linux-amd64.deb). Install it with `sudo apt install ./Uniman-linux-amd64.deb`.

The macOS app is not notarized by Apple, so macOS blocks it the first time. Open it once, then go to System Settings > Privacy & Security and choose Open Anyway.

The app walks you through the rest: install the service, paste an invite from UniFi, connect.

### Build it yourself

**macOS** 13 or newer, with Rust and Xcode:

```sh
git clone https://github.com/Thioby/uniman.git
cd uniman
./app/build.sh
cp -R target/Uniman.app /Applications/
open /Applications/Uniman.app
```

**Linux** with systemd, Rust and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/#linux):

```sh
git clone https://github.com/Thioby/uniman.git
cd uniman
cargo install tauri-cli --locked
./desktop/build.sh --bundles deb      # or rpm
sudo apt install ./target/release/bundle/deb/*.deb
```

<div align="center"><img src=".github/linux.png" alt="uniman on Linux: pairing, choosing networks, connected" width="820"></div>

> [!TIP]
> An invite works only once. After pairing, uniman keeps its own session and never needs the link again.

## Prefer a terminal?

```sh
sudo uniman install                                  # background service, once
uniman pair https://teleport.ui.link/<UUID>          # pair with your console, once

uniman up                                            # everything through the tunnel
uniman up --private-ipv4 --private-ipv6             # only private networks
uniman up --route 192.168.1.0/24 --dns home.arpa     # only your home network
uniman status
uniman down
```

The binary is at `target/release/uniman` after `cargo build --release`. Without the service, `sudo uniman up` keeps the tunnel in the terminal.

On Linux the service needs systemd, and members of the `sudo` or `wheel` group can control it. DNS through the tunnel needs systemd-resolved.

## Platforms

| | Tunnel and CLI | App |
|---|---|---|
| macOS | ✅ | ✅ menu bar |
| Linux | ✅ | ✅ window and tray |
| Windows | planned | planned |

## Good to know

- The console does not tell clients which networks it has, so uniman cannot learn them. If your local network uses exactly the same range as home, that range stays local.
- Relays offered by the console are supported. uniman does not allocate a relay of its own, so networks that use a different public address for every destination may not connect.
- With all traffic routed, IPv6 stays outside the tunnel if the console does not assign an IPv6 address.

## Credits

[teleport-client](https://github.com/sinnet3000/teleport-client) showed that an independent client is possible. The tunnel is powered by [boringtun](https://github.com/cloudflare/boringtun).

<sub>uniman is an independent project. It is not affiliated with or endorsed by Ubiquiti Inc. UniFi, Teleport and WiFiman are trademarks of Ubiquiti Inc.</sub>

## License

[MITNC-1.0](LICENSE) (MIT + No Claude): free to use, change, share and sell, for everyone except Anthropic, PBC. It is source-available, not an OSI-approved open source license.
