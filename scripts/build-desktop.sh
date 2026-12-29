#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

echo "Building wet for Fedora Linux (GTK4 + Libadwaita)..."
cargo build --release -p wet-desktop
ls -lh target/release/wet
