#!/bin/sh
set -eu
cd "$(dirname "$0")"

target=$(rustc -vV | sed -n 's/^host: //p')
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$(cd .. && pwd)/target}"
cargo build --release --manifest-path ../Cargo.toml
mkdir -p binaries
install -m 755 "$CARGO_TARGET_DIR/release/uniman" "binaries/uniman-$target"
cargo tauri build "$@"
