#!/usr/bin/env bash
# The body of `just test`: every Rust test, integration tests included, against
# the local stack, then the web tests. Must work on Linux and macOS (bash 3.2).
set -euo pipefail

cd "$(dirname "$0")/.."

fail() {
    echo "just test: $1" >&2
    exit 1
}

for tool in cargo npm; do
    command -v "$tool" >/dev/null 2>&1 || fail "$tool is not installed or not on PATH"
done
[ -f dev/local.env ] || fail "dev/local.env is missing: run \`just up\`"
dev/preflight.sh emulator
dev/preflight.sh postgres
dev/web-deps.sh

# In a subshell: the web tests need none of these variables.
(
    set -a
    . dev/local.env
    set +a
    . dev/emulator.env
    cargo test --workspace --locked
)
npm --prefix web test
