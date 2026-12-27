# External architecture

How uniman, the UniFi console at home and Ubiquiti's cloud work together.

Ubiquiti does not publish the Teleport protocol. This page describes what uniman sends and what it expects back, as the code in [`src/`](../src) implements it. What happens between the console and the cloud is outside uniman's view and is marked as such.

## The parties

![System context](diagrams/system-context.svg)

<sub>Source: [diagrams/system-context.excalidraw](diagrams/system-context.excalidraw)</sub>

| Party | Where | Role |
|---|---|---|
| **uniman** | The client device, on any network | Pairs once, then negotiates a path and runs the WireGuard tunnel. |
| **Teleport broker** | Ubiquiti cloud, `https://cloudaccess.svc.ui.com/teleport` | A mailbox. The client posts a request, the console answers it, the client polls for the answer. It never carries tunnel traffic. |
| **STUN server** | Ubiquiti cloud, named in the ICE configuration | Tells the client its public address and port. |
| **Relay (TURN)** | Ubiquiti cloud, named in the ICE configuration | Forwards encrypted datagrams when no direct path exists. The console allocates it and offers it as a candidate. uniman never allocates a relay of its own. |
| **UniFi console** | The home network | Grants access, answers connect requests, ends the WireGuard tunnel, and offers a UDP echo service and DNS inside the tunnel. |
| **Invite link** | `https://teleport.ui.link/<UUID>`, created in UniFi | Carries the one-time UUID. uniman only reads the UUID from the link, it never opens it. |

Everything uniman does is outbound. Home needs no open port, and the client works behind NAT and carrier-grade NAT as long as a direct or relayed path can be found.

## Channels

| # | Channel | Transport | Protection | Used for |
|---|---|---|---|---|
| 1 | Signalling | HTTPS to the broker, JSON, polled | TLS (rustls), no redirects, no proxy | Pairing, relay configuration, connect offer and answer |
| 2 | Console to cloud | Not visible to uniman | – | How requests reach the console and answers come back |
| 3 | Address discovery | STUN Binding over UDP, port 3478 unless the URL names one | None, the answer is only a hint | Server-reflexive candidates |
| 4 | Connectivity checks | STUN Binding over UDP, client and console in both directions | HMAC-SHA1 `MESSAGE-INTEGRITY`, keyed with a per-connection secret | Opening NAT mappings and choosing the path |
| 5 | Tunnel | WireGuard over UDP, direct or through the relay | WireGuard (Noise IK, ChaCha20-Poly1305) | All user traffic, UDP echo, DNS |

All of these leave through sockets that are pinned to the physical interface, so they keep working while a full tunnel owns the routing table. See [Tunneling modes](tunneling-modes.md#pinned-sockets).

## The broker protocol

Every exchange follows the same three steps, implemented in [`src/broker.rs`](../src/broker.rs):

1. `POST {base}/` with `{"token": …, "payload": {…}}`. The broker answers with a `teleportRequestId`.
2. `GET {base}/{id}?token=…`, repeated until the answer has the wanted `response_type`.
3. `DELETE {base}/{id}?token=…` to remove the request, whatever the outcome.

| Request type | Token | Payload | Wanted answer | Polling |
|---|---|---|---|---|
| `REQUEST_ACCESS` | Derived from the invite UUID | `secret` (the invite UUID), `client_id` (random UUID), `client_name` (host name) | `ACCESS_GRANTED` with `token` and `secret` | every 2 s, 60 times |
| `GET_ICE_CONFIGURATION` | Session token | `secret` | `ICE_CONFIGURATION` with `ice_configuration` | every 0.6 s, 100 times |
| `CONNECT` | Session token | `secret`, `client_name`, `client_info` | `CONNECT_RESPONSE` | every 0.6 s, 200 times |

The device token for pairing is `base64url(SHA-512(scrypt(UUID, fixed salt, N=2^14, r=8, p=1, 64 bytes)))`, see [`src/invite.rs`](../src/invite.rs).

Errors fall into two groups, and the group decides what the client does next:

| Outcome | Examples | Effect |
|---|---|---|
| Permanent | `TOKEN_NOT_FOUND`, `TOKEN_EXPIRED`, `TELEPORT_DISABLED`, `TELEPORT_CLIENT_NOT_FOUND` and the other refusals; any HTTP status other than 2xx, 429 and 5xx; a TLS failure | The connection ends in state `failed`. The user has to pair again or check the console. |
| Temporary | HTTP 429 and 5xx, timeouts, an unknown `response_type`, no answer from the console | State `waiting`, then another attempt after 2 s, doubling up to 30 s. While polling, five temporary errors in a row are tolerated. |

Requests time out after 15 s, connecting after 5 s, and an answer may be at most 1 MiB.

## Pairing and connecting

![Connection sequence](diagrams/connection-sequence.svg)

<sub>Source: [diagrams/connection-sequence.excalidraw](diagrams/connection-sequence.excalidraw)</sub>

### Pairing, once

`uniman pair` runs as the user, not in the service. It sends `REQUEST_ACCESS`, waits up to two minutes for the console to grant it, and saves the answer as the session: `~/.config/uniman/session.json` with `token` and `secret`, readable by the owner only. The invite is used up. From then on only the session is needed.

### Connecting, every time

Implemented in [`src/negotiation.rs`](../src/negotiation.rs).

1. **Relay configuration.** `GET_ICE_CONFIGURATION` returns the list of ICE servers. The service remembers the answer per session in memory. On later connections it starts with the remembered list at once and asks the broker for a fresh one in the background. If the list changed before the attempt succeeded, the attempt is dropped and repeated with the new list.
2. **Own candidates.** The client opens one IPv4 and, if possible, one IPv6 UDP socket on the same random port from 49152 upward. It lists every usable local address as an `iface` candidate and asks the STUN server over each address family for its public address, the `reflex` candidate. Loopback, link-local, unique local IPv6 and tunnel interfaces are left out.
3. **Offer.** `CONNECT` carries `client_info`: a fresh WireGuard public key, a random `stun_session_secret`, and `peer_desc` with the candidates, the ICE configuration and `is_master: false`. A new key pair is made for every connection. While the client polls for the answer, it already answers STUN requests, so probes that arrive early are not lost.
4. **Answer.** `CONNECT_RESPONSE` carries the console's WireGuard public key, the tunnel addresses for the client (`client_ip`, one per family), the DNS servers (`dns_addrs`), the console's candidates (`iface`, `reflex`, `turn`), and optionally a dedicated tunnel address and a UDP echo service.
5. **Path selection.** Both sides send signed STUN Binding requests to each other's candidates. The client probes every 0.4 s for 5 s, then every 5 s. The console is the controlling side: it nominates a path by sending requests whose `DATA` attribute carries `{"wait": n}` with the values 2000, 1000, 500, 250 and 125, one after the other, from one address. The address that completes the sequence becomes the endpoint ([`src/nomination.rs`](../src/nomination.rs)). After 40 s without a nomination the client falls back to the first address that sent it a valid request, or to the best-ranked candidate that answered.
6. **Tunnel.** The client sends a WireGuard handshake initiation to the endpoint and to all other console candidates, every 2 s for up to 10 s. Once the handshake completes, the tunnel interface is configured and the state becomes `connected`.

Console candidates are ranked `iface`, then `reflex`, then `turn`, and IPv6 before IPv4 within a kind ([`src/candidates.rs`](../src/candidates.rs)).

## Worked example

The values come from the [example setup](example-setup.md): a laptop on a guest Wi-Fi, a console at home with a public address. Tokens and keys are placeholders.

### Pairing

```
POST https://cloudaccess.svc.ui.com/teleport/
{
  "token": "<device token>",
  "payload": {
    "request_type": "REQUEST_ACCESS",
    "secret": "01234567-89ab-4cde-8f01-23456789abcd",
    "client_id": "6f1c2d3e-4a5b-4c6d-8e7f-0a1b2c3d4e5f",
    "client_name": "laptop"
  }
}
→ {"teleportRequestId": "req-1"}

GET https://cloudaccess.svc.ui.com/teleport/req-1?token=<device token>
→ (no response_type yet: ask again in 2 s)
→ {"response_type": "ACCESS_GRANTED", "token": "<session token>", "secret": "<session secret>"}

DELETE https://cloudaccess.svc.ui.com/teleport/req-1?token=<device token>
```

The session file then holds `{"token":"<session token>","secret":"<session secret>"}`.

### Relay configuration

```json
[
  {"urls": ["stun:stun.example.net:3478"]},
  {"urls": ["turn:turn.example.net:3478?transport=udp"], "username": "<user>", "credential": "<password>"}
]
```

uniman uses the first `stun:` URL for its own address discovery and hands the whole list back to the console in the offer.

### Offer and answer

The laptop opened UDP port 55123. The STUN server saw it as `192.0.2.10:61034`.

```json
{
  "request_type": "CONNECT",
  "secret": "<session secret>",
  "client_name": "laptop",
  "client_info": {
    "wg_pub_key": "<client public key>",
    "stun_session_secret": "<STUN session secret>",
    "peer_desc": {
      "candidates": [
        {"type": "iface", "addr": "172.16.10.23:55123"},
        {"type": "reflex", "addr": "192.0.2.10:61034"}
      ],
      "ice_config": ["…the list above…"],
      "is_master": false
    }
  }
}
```

```json
{
  "response_type": "CONNECT_RESPONSE",
  "client_ip": "10.20.30.2",
  "dns_addrs": ["10.20.30.1"],
  "server_info": {
    "wg_pub_key": "<console public key>",
    "udp_echo_addr": "10.20.30.1",
    "udp_echo_port": 51821,
    "peer_desc": {
      "candidates": [
        {"type": "iface", "addr": "198.51.100.20:10000"},
        {"type": "turn", "addr": "203.0.113.30:49200"}
      ]
    }
  }
}
```

### Outcome

| Step | In the example |
|---|---|
| Ranking | `198.51.100.20:10000` (`iface`) before `203.0.113.30:49200` (`turn`) |
| Probes | The laptop sends signed Binding requests from port 55123 to both addresses |
| Nomination | The console completes the wait sequence from `198.51.100.20:10000`, so that becomes the endpoint |
| Handshake | Sent to the endpoint, and to the relay address as a fallback |
| Tunnel | The laptop gets `10.20.30.2`, the resolver is `10.20.30.1` |
| Echo | From `10.20.30.2:51821` to `10.20.30.1:51821` inside the tunnel: `{"session_secret_hash":"<hash>","req_id":"7","timeout":3000}` |
| If the guest Wi-Fi blocked the direct path | The console would nominate `203.0.113.30:49200`, and the status would show the relay as the endpoint |

## Keeping the path alive

All of this is in [`src/dataplane.rs`](../src/dataplane.rs), [`src/echo.rs`](../src/echo.rs) and [`src/keepalive.rs`](../src/keepalive.rs).

| Mechanism | Runs where | Interval | Purpose |
|---|---|---|---|
| WireGuard persistent keepalive | Outside, to the console | 25 s | Keeps NAT mappings open |
| UDP echo | Inside the tunnel, to the console's echo service | 2 s, timeout 3 s | Liveness, and MTU discovery: padded requests raise the tunnel MTU from 1280 through 1360, 1400 and 1420 up to 1440, limited by the uplink |
| ICMP ping to the console's DNS address | Inside the tunnel, only when the console has no echo service | 5 s, timeout 3 s | Liveness |
| ICMP ping to the default gateway | Outside, through the physical interface | 10 s, 1 s while a reconnect waits | Tells "the path broke" from "there is no network" |

The echo request is a small JSON document with a hash of the STUN session secret, a request id and optional padding, sent from UDP port 51821.

What happens when something breaks:

- **The network changes or the computer wakes.** The sockets are pinned to the new uplink and the client sends new handshakes for 4 s. If the console answers, the tunnel continues without a new negotiation.
- **Twelve echoes or six pings stay unanswered while no other packet arrived for 15 s, or nothing authentic arrives for 180 s.** The client tries to recover the same path for 30 s.
- **Recovery fails.** The client negotiates again from step 1. The tunnel interface, its routes and DNS stay in place meanwhile, so nothing leaks past a full tunnel.
- **The gateway stops answering.** The state becomes `offline`. The client stops asking the broker and resumes as soon as the gateway answers. A gateway that never answered a ping is not held against the network.
- **The console moves.** The endpoint follows the source address of the last authentic packet.

## What each party learns

| Party | Learns | Does not learn |
|---|---|---|
| Broker | Session token and secret, client name, the client's local and public addresses, both WireGuard public keys, the STUN session secret | WireGuard private keys, tunnel traffic |
| STUN server | The client's public address and port | Anything about the session |
| Relay | Addresses of both ends, size and timing of encrypted datagrams | Tunnel contents |
| Console | Everything inside the tunnel | – |

The WireGuard keys are exchanged through the broker, so the client relies on the TLS connection to the broker for the console's key. The client's private key is created in memory for each connection and never stored.

uniman itself sends nothing else: no telemetry, no account, no update check.

## Limits

- The console does not tell clients which networks it has. With selected networks, the user names them.
- uniman uses relays the console offers but allocates none itself. A network that shows a different public address for every destination may therefore not connect.
- A local network with exactly the same range as the home network stays local, because its own route is more specific.
