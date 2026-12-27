# uniman documentation

Architecture notes for people who want to understand or change uniman. They describe the code as of version 0.1.4.

| Page | Covers |
|---|---|
| [External architecture](external-architecture.md) | uniman, the UniFi console and Ubiquiti's cloud: who talks to whom, the broker protocol, pairing, connecting, path selection, keeping the path alive. |
| [Internal architecture](internal-architecture.md) | The core crate, the service and its control socket, the data plane, connection states, and the macOS and Linux apps with what each touches in the system. |
| [Tunneling modes](tunneling-modes.md) | *All Traffic* and *Selected Networks*: routes, DNS, IPv6, pinned sockets, and how each platform applies them. |
| [Example setup](example-setup.md) | The made-up network, names and addresses that all examples on these pages use. |

New here? Read them in that order.

## Diagrams

Every diagram in [`diagrams/`](diagrams) exists twice:

- `name.excalidraw` is the source. Open it at [excalidraw.com](https://excalidraw.com) (*Open*) or with an Excalidraw editor extension.
- `name.svg` is the picture the pages show.

After changing a diagram, export it again as SVG under the same name (*Export image*, SVG, with background), so the two stay in step.

| Diagram | Used in |
|---|---|
| [system-context](diagrams/system-context.svg) | External architecture |
| [connection-sequence](diagrams/connection-sequence.svg) | External architecture |
| [core-components](diagrams/core-components.svg) | Internal architecture |
| [connection-states](diagrams/connection-states.svg) | Internal architecture |
| [macos-architecture](diagrams/macos-architecture.svg) | Internal architecture |
| [linux-architecture](diagrams/linux-architecture.svg) | Internal architecture |
| [tunneling-modes](diagrams/tunneling-modes.svg) | Tunneling modes |
| [example-setup](diagrams/example-setup.svg) | Example setup |

## Examples

These pages describe uniman, not anybody's installation. Every address, name, port and identifier in an example comes from the [example setup](example-setup.md), which uses only values reserved for documentation. Tokens, secrets and keys are written as placeholders. Keep it that way when you add to the pages: never paste output from a real system.

## A note on sources

Ubiquiti does not document the Teleport protocol. Everything about the cloud and the console on these pages is what uniman sends and expects, read from the code and its tests. Where a page describes something uniman cannot see, such as how the console reaches the cloud, it says so.
