#!/usr/bin/env bash
# The body of `just release-flags`: a release build of the agent must not have the
# option that lets it speak plain HTTP (spec section 6, rule 7). Builds the agent
# with --release and looks into the binary. Must work on Linux and macOS
# (bash 3.2).
set -euo pipefail

cd "$(dirname "$0")/.."

fail() {
    echo "just release-flags: $1" >&2
    exit 1
}

command -v cargo >/dev/null 2>&1 || fail "cargo is not installed or not on PATH"
cargo build --release --locked -p patchfleet-agent
binary=${CARGO_TARGET_DIR:-target}/release/patchfleet-agent
[ -x "$binary" ] || fail "$binary was not built"

# The names of the setting, as a parameter, a command-line option and an
# environment variable.
for text in allow_insecure_http allow-insecure-http ALLOW_INSECURE_HTTP; do
    # grep prints the number of matching lines, and fails when there are none.
    status=0
    count=$(LC_ALL=C grep -a -c -F -e "$text" "$binary") || status=$?
    case $status in
        0) fail "the release binary contains \`$text\` ($count matching lines)" ;;
        1) ;;
        *) fail "cannot search $binary" ;;
    esac
done

# Refused while the command line is read: nothing is contacted.
status=0
output=$("$binary" enroll --allow-insecure-http </dev/null 2>&1) || status=$?
case "$status $output" in
    "2 unknown option;"*) ;;
    *) fail "the release binary does not refuse --allow-insecure-http as an unknown option (exit $status)" ;;
esac

# And an http server is refused. The URL is checked before any token is read, so
# standard input is empty; nothing is contacted or written.
directory=$(mktemp -d "${TMPDIR:-/tmp}/patchfleet-release-flags.XXXXXX") ||
    fail "cannot make a temporary directory"
trap 'rm -rf "$directory"' EXIT
status=0
output=$("$binary" enroll --server http://127.0.0.1:1 --state-dir "$directory/state" </dev/null 2>&1) || status=$?
[ "$status $output" = "2 the server URL must use https" ] ||
    fail "the release binary does not refuse an http server URL (exit $status)"
[ ! -e "$directory/state" ] || fail "the release binary made a state directory for an http server URL"

echo "just release-flags: the release binary has no insecure HTTP option"
