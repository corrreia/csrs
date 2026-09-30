#!/usr/bin/env bash
# Compile-checks a folder plugin locally, the same way the server builds it:
#   tools/check-plugin.sh plugins/match
set -euo pipefail
dir=$(cd "$1" && pwd)
name=$(basename "$dir")
root=$(cd "$(dirname "$0")/.." && pwd)
work="$root/target/plugin-check/$name"
mkdir -p "$work"
entry=""
for f in src/lib.rs plugin.rs lib.rs; do [ -f "$dir/$f" ] && entry="$dir/$f" && break; done
[ -n "$entry" ] || { echo "no plugin.rs / src/lib.rs in $dir"; exit 1; }
deps=""
if [ -f "$dir/Cargo.toml" ]; then
  deps=$(awk '/^\[dependencies\]/{f=1;next} /^\[/{f=0} f' "$dir/Cargo.toml")
fi
cat > "$work/Cargo.toml" <<TOML
[package]
name = "check_${name//-/_}"
version = "0.1.0"
edition = "2024"
[lib]
path = "$entry"
crate-type = ["cdylib"]
[dependencies]
csrs = { path = "$root/crates/csrs" }
serde = { version = "1", features = ["derive"] }
$deps
[workspace]
TOML
CARGO_TARGET_DIR="$root/target" "${CARGO:-$HOME/.cargo/bin/cargo}" build --release --manifest-path "$work/Cargo.toml" "${@:2}"
