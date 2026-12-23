#!/usr/bin/env bash
# The body of `just check`: everything CI runs. The first failure stops it.
# Must work on Linux and macOS (bash 3.2).
#
#   dev/check.sh <path to just>
set -euo pipefail

cd "$(dirname "$0")/.."
just=${1:?usage: dev/check.sh <path to just>}

for tool in cargo npm; do
    command -v "$tool" >/dev/null 2>&1 || {
        echo "just check: $tool is not installed or not on PATH" >&2
        exit 1
    }
done
dev/web-deps.sh

"$just" fmt
"$just" lint
"$just" test
"$just" release-flags
"$just" deny
npm --prefix web run lint
npm --prefix web run typecheck
"$just" dev-check
