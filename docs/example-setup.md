# Example setup

The other pages use one made-up setup for their examples. Nothing here describes a real installation.

![Example setup](diagrams/example-setup.svg)

<sub>Source: [diagrams/example-setup.excalidraw](diagrams/example-setup.excalidraw)</sub>

## The story

A laptop is on a guest Wi-Fi somewhere. Its owner wants to reach the NAS at home, which sits behind a UniFi console. The console has a public address, the laptop is behind NAT.

## Values

| What | Example value |
|---|---|
| Client host name | `laptop` |
| Network the laptop is on | `172.16.10.0/24` |
| Laptop's address there | `172.16.10.23` on `en0` (macOS) or `wlan0` (Linux) |
| Default gateway there | `172.16.10.1` |
| Public address the gateway gives the laptop | `192.0.2.10` |
| UDP port uniman opens | `55123`, seen from outside as `61034` |
| STUN server in the ICE configuration | `stun.example.net:3478`, which resolves to `203.0.113.5` |
| Relay in the ICE configuration | `turn.example.net:3478`, relay address `203.0.113.30:49200` |
| Console's public address and port | `198.51.100.20:10000` |
| Home network | `192.168.1.0/24`, the console is `192.168.1.1` |
| A device at home | `nas.home.arpa`, `192.168.1.10` |
| Address the console assigns to the laptop | `10.20.30.2` |
| DNS server and UDP echo service inside the tunnel | `10.20.30.1`, echo on port `51821` |
| Tunnel interface | `utun4` (macOS) or `uniman0` (Linux) |
| Invite link | `https://teleport.ui.link/01234567-89ab-4cde-8f01-23456789abcd` |
| Session token and secret, keys | Written as `<session token>`, `<session secret>`, `<client public key>` and so on |

The laptop has no IPv6 address in this setup, and the console assigns none. Where IPv6 matters, the pages say what would be different.

## Why these values

| Value | Reserved by |
|---|---|
| `192.0.2.0/24`, `198.51.100.0/24`, `203.0.113.0/24` | RFC 5737, for documentation |
| `2001:db8::/32` | RFC 3849, for documentation |
| `example.net` | RFC 2606, for documentation |
| `home.arpa` | RFC 8375, for names in home networks |
| `172.16.10.0/24`, `192.168.1.0/24`, `10.20.30.0/24` | RFC 1918, private networks that exist everywhere |

The echo port and the shape of the messages follow the simulated console in [`tests/common/console.rs`](../tests/common/console.rs). The addresses, the other ports, the host names and the identifiers are invented. Use the same values when you add examples, so the pages stay consistent and no real address ends up in them.
