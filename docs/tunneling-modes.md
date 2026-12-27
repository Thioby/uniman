# Tunneling modes

uniman has two modes. The apps call them **All Traffic** and **Selected Networks**; elsewhere they are known as full tunnel and split tunnel. The mode decides which routes point into the tunnel, who answers DNS, what happens to IPv6, and which packets are accepted from the tunnel.

![Tunneling modes](diagrams/tunneling-modes.svg)

<sub>Source: [diagrams/tunneling-modes.excalidraw](diagrams/tunneling-modes.excalidraw)</sub>

## At a glance

| | All Traffic | Selected Networks |
|---|---|---|
| Command | `uniman up` | `uniman up --route <CIDR>…`, `--private-ipv4`, `--private-ipv6` |
| Routes into the tunnel | Sixteen routes that cover all of IPv4 and IPv6 | The chosen networks, plus host routes for the console's DNS servers when DNS domains are given |
| Default route | Untouched, but overruled by the more specific routes | Untouched and still used for everything else |
| DNS | The console's resolvers answer every name | The console's resolvers answer only the `--dns` domains; without `--dns`, DNS is not changed at all |
| IPv6 without an IPv6 tunnel address | Taken into the tunnel and refused there, so programs fall back to IPv4 | The IPv6 networks are left out and follow the normal routes |
| Packets from the tunnel | All are delivered | Only those from the chosen networks or the DNS servers |
| The network you are on | Stays local: its own route is more specific | Stays local: its own route is more specific |
| uniman's own traffic | Leaves through the physical interface | Leaves through the physical interface |

## How the mode is chosen

There is no mode setting in the service. The mode follows from the request:

- The command line tool builds `Routing::Full` when no network option is given, and `Routing::Split(networks)` otherwise ([`src/cli.rs`](../src/cli.rs)). `--dns` without a network is an error.
- The apps turn their controls into the same arguments: the *All Traffic* choice gives `uniman up`; *Selected Networks* gives `--private-ipv4`, `--private-ipv6`, one `--route` per network and one `--dns` per domain. An empty selection never turns into all traffic.
- On the control socket the request carries `routes` and `dns_domains`. An empty `routes` list means all traffic, and the DNS domains are then ignored ([`src/main.rs`](../src/main.rs)).

| Option | Adds |
|---|---|
| `--route <CIDR>` | One network. A bare address counts as a single host. Repeatable. |
| `--private-ipv4` | `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16` |
| `--private-ipv6` | `fd00::/8` |
| `--dns <domain>` | A domain that the console's resolvers answer. Repeatable, only together with networks. |

## From mode to plan

After the console answers, [`src/client.rs`](../src/client.rs) combines the mode with the answer into a `Plan`. The platform layer applies the plan and knows nothing about modes.

| Plan field | All Traffic | Selected Networks |
|---|---|---|
| `ipv4`, `ipv6` | The addresses the console assigned | The same |
| `echo_address` | The console's dedicated tunnel address, if it has one | The same |
| `dns` | The console's `dns_addrs` | The console's `dns_addrs` if DNS domains were given, else empty |
| `dns_domains` | Empty, which means every name | The given domains |
| `networks` | The sixteen routes below | The chosen networks; IPv6 ones only if the tunnel has an IPv6 address; plus a host route for each DNS server that no chosen network contains |

The plan is also what decides whether a renegotiation can keep the tunnel interface: with an equal plan, `attach()` returns the existing interface.

## All Traffic

### Sixteen routes instead of a default route

```
1.0.0.0/8  2.0.0.0/7  4.0.0.0/6  8.0.0.0/5  16.0.0.0/4  32.0.0.0/3  64.0.0.0/2  128.0.0.0/1
100::/8    200::/7    400::/6    800::/5    1000::/4    2000::/3    4000::/2    8000::/1
```

Together they cover every address except `0.0.0.0/8` and `::/8`. Both are reserved ranges; the only part in everyday use is the NAT64 prefix `64:ff9b::/96`. The existing default route is neither removed nor replaced, so nothing has to be restored afterwards: when the tunnel interface goes away, its routes go with it.

The usual shortcut of two halves, `0.0.0.0/1` and `128.0.0.0/1`, is not used. macOS treats `0.0.0.0/1` and `::/1` as default routes, and then sockets pinned to the physical interface can no longer reach anything ([`src/system.rs`](../src/system.rs)).

The routes of directly attached networks have longer prefixes, so the network the computer is on stays reachable: printers, the router's own page, and so on.

### Pinned sockets

uniman's own traffic must not follow those routes, or the encrypted packets would loop back into the tunnel. Many clients solve this with a bypass route to the server's address. uniman adds none. Every socket it opens is bound to the physical interface instead: `IP_BOUND_IF` on macOS, `SO_BINDTODEVICE` on Linux ([`src/uplink.rs`](../src/uplink.rs), [`src/sockets.rs`](../src/sockets.rs)).

| Socket | Used for |
|---|---|
| TCP to the broker | Signalling, also while the tunnel is up and a renegotiation runs |
| UDP, IPv4 and IPv6 | STUN and WireGuard |
| ICMP | Pinging the default gateway |

After a network change the service asks the platform for the new uplink and pins the sockets again. Because nothing depends on a route to the console's address, the console can change its address, or the path can move to a relay, without touching the routing table.

One thing does follow the routes: resolving the broker's and the STUN server's names. In this mode the system resolver points into the tunnel, which is unreachable while a renegotiation runs. The service therefore remembers the addresses it resolved ([`src/uplink.rs`](../src/uplink.rs)).

### DNS

The console's resolvers answer every name.

- **macOS:** the service publishes them with an empty match domain, which makes them the resolvers for everything.
- **Linux:** the tunnel link gets the servers and the routing domain `~.`. In addition the service takes the default DNS route away from every other link, because systemd-resolved would otherwise still ask them. It repeats this after network changes, since a network manager may hand the route back.

### IPv6

The IPv6 routes are always installed, also when the console assigned no IPv6 address. IPv6 packets then arrive at the tunnel interface, and the service answers each with an ICMPv6 "destination unreachable, administratively prohibited" ([`src/refusal.rs`](../src/refusal.rs)). Programs give up on IPv6 at once and use IPv4. Without this, IPv6 traffic would leave past the tunnel with the computer's own address.

If the console assigns an IPv6 address, or has a dedicated IPv6 tunnel address, IPv6 is carried like IPv4.

## Selected Networks

### Routes

Only the chosen networks point into the tunnel. Everything else uses the routes that were already there, so the computer keeps its normal internet access and only reaches home through the tunnel.

- A network the computer is directly attached to stays local even when it is chosen, because its own route is more specific. If the local network and the home network use exactly the same range, home is not reachable in that range.
- IPv6 networks are dropped from the plan when the tunnel has no IPv6 address. Traffic to them follows the normal routes.
- If a route cannot be added, the service logs it and continues with the others.

### DNS

Without `--dns`, the service does not touch DNS, and home devices are reached by address.

With `--dns home.arpa`, the console's resolvers answer names under that domain and nothing else:

- **macOS:** the servers are published with the domains as match domains.
- **Linux:** the tunnel link gets the servers and the routing domains, such as `~home.arpa`. Other links keep their default DNS route.

So that the resolvers are reachable, each one that lies outside the chosen networks gets a host route into the tunnel.

After a failed attempt the service forgets the addresses it resolved for the broker and the STUN server, because the system resolver still works in this mode and may have newer answers.

### Inbound filter

In this mode the service delivers a decrypted packet to the tunnel interface only if its source address lies in one of the chosen networks or is one of the DNS servers (`Routing::allows` in [`src/system.rs`](../src/system.rs)). A console cannot push traffic from other networks through a tunnel that was opened for a few.

## What both modes share

- **One interface.** `utunN` on macOS, `unimanN` on Linux, with the assigned IPv4 address as a `/32` and the IPv6 address as a `/128`, plus the console's dedicated tunnel address if it has one.
- **MTU.** The interface starts at 1280 and is raised when padded echo requests come back, up to 1440 on a 1500-byte uplink with an IPv4 path, 1420 with an IPv6 path. See [External architecture](external-architecture.md#keeping-the-path-alive).
- **Health checks do not depend on routes.** Echo requests and pings to the console are built by the service and put straight into the tunnel, so they work whatever was chosen.
- **The tunnel survives a renegotiation.** Routes and DNS stay in place while a new path is negotiated. With all traffic selected this means nothing leaves past the tunnel in between.
- **Nothing is left behind.** Routes and DNS settings belong to the tunnel interface or to the process. See the platform sections of [Internal architecture](internal-architecture.md#macos).

## Worked example

Both examples use the [example setup](example-setup.md). The laptop is on `172.16.10.0/24`, home is `192.168.1.0/24`, and the console answered with the address `10.20.30.2` and the resolver `10.20.30.1`. Neither side has IPv6.

### Selected Networks

```sh
uniman up --route 192.168.1.0/24 --dns home.arpa
```

| Plan field | Value |
|---|---|
| `ipv4` | `10.20.30.2` |
| `dns` | `10.20.30.1` |
| `dns_domains` | `home.arpa` |
| `networks` | `192.168.1.0/24`, and `10.20.30.1/32` because the resolver lies outside the chosen network |

macOS runs:

```
ifconfig utun4 mtu 1280 up
ifconfig utun4 inet 10.20.30.2 10.20.30.2 netmask 255.255.255.255
route -n add -inet -net 192.168.1.0/24 -interface utun4
route -n add -inet -net 10.20.30.1/32 -interface utun4
```

and publishes `ServerAddresses = [10.20.30.1]` with `SupplementalMatchDomains = [home.arpa]`. Linux runs:

```
ip link set dev uniman0 mtu 1280 up
ip -4 address add 10.20.30.2/32 dev uniman0
ip -4 route add 192.168.1.0/24 dev uniman0
ip -4 route add 10.20.30.1/32 dev uniman0
resolvectl dns uniman0 10.20.30.1
resolvectl domain uniman0 ~home.arpa
```

| Traffic | Goes | Why |
|---|---|---|
| Lookup of `nas.home.arpa` | To `10.20.30.1`, through the tunnel | `home.arpa` is a match domain, and the resolver has a host route |
| `192.168.1.10`, the NAS | Through the tunnel | Inside a chosen network |
| Lookup of `www.example.net` | To the guest Wi-Fi's resolver | Not a match domain |
| `203.0.113.80`, some web server | Directly, through `en0` | The default route |
| `172.16.10.50`, a printer on the guest Wi-Fi | Directly, through `en0` | The attached network |
| A packet from the tunnel with source `192.168.30.7` | Dropped | Not a chosen network and not the resolver |

With `--private-ipv4` instead of `--route`, the networks are `10.0.0.0/8`, `172.16.0.0/12` and `192.168.0.0/16`. The resolver lies inside the first one, so no host route is added. The guest Wi-Fi `172.16.10.0/24` lies inside the second one and still stays local, because its own route is more specific.

### All Traffic

```sh
uniman up
```

| Plan field | Value |
|---|---|
| `ipv4` | `10.20.30.2` |
| `dns` | `10.20.30.1` |
| `dns_domains` | empty |
| `networks` | the sixteen routes |

macOS runs the same two `ifconfig` lines, then sixteen `route` lines from `route -n add -inet -net 1.0.0.0/8 -interface utun4` to `route -n add -inet6 -net 8000::/1 -interface utun4`, and publishes the resolver with an empty match domain. Linux runs the same `ip link` and `ip address` lines, sixteen `ip route add` lines, and then:

```
resolvectl dns uniman0 10.20.30.1
resolvectl domain uniman0 ~.
resolvectl default-route wlan0 false
```

| Traffic | Goes | Why |
|---|---|---|
| Any name lookup | To `10.20.30.1`, through the tunnel | The console's resolver answers everything |
| `192.168.1.10`, the NAS | Through the tunnel | `128.0.0.0/1` |
| `203.0.113.80`, some web server | Through the tunnel, and on to the internet from home | `128.0.0.0/1` |
| `172.16.10.50`, a printer on the guest Wi-Fi | Directly, through `en0` | The attached `/24` is more specific than `128.0.0.0/1` |
| `2001:db8::80` | Into the tunnel interface, refused with ICMPv6 | The tunnel has no IPv6 address; the program retries over IPv4 |
| uniman's WireGuard datagrams to `198.51.100.20:10000` | Directly, through `en0` | Pinned socket, although the address lies in `128.0.0.0/1` |
| uniman's HTTPS to the broker, its ping to `172.16.10.1` | Directly, through `en0` | Pinned sockets |

## Where each platform applies the plan

| Step | macOS | Linux |
|---|---|---|
| Interface up, MTU | `ifconfig utunN mtu 1280 up` | `ip link set dev unimanN mtu 1280 up` |
| IPv4 address | `ifconfig utunN inet <ip> <ip> netmask 255.255.255.255` | `ip -4 address add <ip>/32 dev unimanN` |
| IPv6 address | `ifconfig utunN inet6 <ip> prefixlen 128 alias` | `ip -6 address add <ip>/128 dev unimanN nodad` |
| Route | `route -n add -inet -net <cidr> -interface utunN` | `ip -4 route add <cidr> dev unimanN` |
| DNS, every name | `SupplementalMatchDomains = [""]` | `resolvectl domain unimanN ~.` and `default-route false` on other links |
| DNS, some domains | `SupplementalMatchDomains = [domains]` | `resolvectl domain unimanN ~domain…` |

The command builders are in [`src/system.rs`](../src/system.rs); they are plain functions from a plan to strings and are tested without root in [`tests/system.rs`](../tests/system.rs).
