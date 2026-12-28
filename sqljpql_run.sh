#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

echo "Compilando sqljpql-app en modo release..."
cargo build --release -p sqljpql-app

echo "Lanzando sqljpql-app..."
if [[ -f "$SCRIPT_DIR/target/release/sqljpql-app.exe" ]]; then
    "$SCRIPT_DIR/target/release/sqljpql-app.exe" &
else
    "$SCRIPT_DIR/target/release/sqljpql-app" &
fi
