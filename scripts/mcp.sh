#!/bin/sh
# Starts the MCP server for .mcp.json. MCP clients give up after about 30 seconds, less than a
# compile takes, so this runs the newest existing binary and only builds when there is none.
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd) || exit 1
target=${CARGO_TARGET_DIR:-$root/target}
binary=$(ls -t \
    "$target/debug/rust_modeler" \
    "$target/release/rust_modeler" \
    "$target/debug/rust_modeler.exe" \
    "$target/release/rust_modeler.exe" \
    2>/dev/null | head -n 1)

if [ -z "$binary" ]; then
    echo "rust_modeler is not built yet; building it (run 'cargo build' if the client times out)" >&2
    cargo build --quiet --manifest-path "$root/Cargo.toml" >&2 || exit 1
    if [ -f "$target/debug/rust_modeler.exe" ]; then
        binary=$target/debug/rust_modeler.exe
    else
        binary=$target/debug/rust_modeler
    fi
elif [ -n "$(find "$root/src" "$root/Cargo.toml" -newer "$binary" -type f 2>/dev/null | head -n 1)" ]; then
    echo "rust_modeler is older than its source; run 'cargo build' and reconnect to update it" >&2
fi
exec "$binary" --mcp
