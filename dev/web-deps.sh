#!/usr/bin/env bash
# Installs the web dependencies when web/node_modules is missing or older than
# web/package-lock.json. Must work on Linux and macOS (bash 3.2).
set -euo pipefail

cd "$(dirname "$0")/.."

command -v npm >/dev/null 2>&1 || {
    echo "npm is not installed or not on PATH" >&2
    exit 1
}

# npm writes this file at the end of an install.
installed=web/node_modules/.package-lock.json
if [ ! -f "$installed" ] || [ web/package-lock.json -nt "$installed" ]; then
    npm ci --prefix web
fi
