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
# The path of the binary comes from cargo: with another target or target
# directory set, an older one can lie in target/release. One JSON message a line
# on standard output; the progress and the diagnostics stay on standard error.
messages=$(cargo build --release --locked -p patchfleet-agent --message-format=json-render-diagnostics) ||
    fail "the release build failed"
# Of the agent's artifacts, only the program has an executable.
binary=$(printf '%s\n' "$messages" |
    sed -n '/"reason":"compiler-artifact".*"name":"patchfleet-agent"/s/.*"executable":"\([^"]*\)".*/\1/p' |
    tail -n 1)
[ -n "$binary" ] || fail "cargo did not name the binary it built"
[ -x "$binary" ] || fail "$binary is not there"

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

echo "just release-flags: $binary has no insecure HTTP option"
