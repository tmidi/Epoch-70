#!/usr/bin/env bash
# The body of `just ui` and `just ui-check`: StackPort, a web console for the
# local emulator, installed into dev/.venv-stackport. Must work on Linux and
# macOS (bash 3.2).
#
#   dev/stackport.sh ui       serve on 127.0.0.1 until Ctrl+C
#   dev/stackport.sh check    fail unless StackPort lists the seeded queue and bucket
set -euo pipefail

cd "$(dirname "$0")/.."
. dev/port.sh

case "${1:-}:$#" in
    ui:1) recipe="just ui" ;;
    check:1) recipe="just ui-check" ;;
    *)
        echo "usage: dev/stackport.sh ui | check" >&2
        exit 1
        ;;
esac

fail() {
    echo "$recipe: $1" >&2
    exit 1
}

# Drops what dev/emulator.env leaves in place and could send boto3 elsewhere.
# AWS_CONFIG_FILE and AWS_SHARED_CREDENTIALS_FILE stay set, to the emulator's
# files: without them boto3 reads the ones in ~/.aws.
isolate_aws_env() {
    local v
    # A per-service endpoint takes precedence over AWS_ENDPOINT_URL.
    for v in $(compgen -e); do
        case $v in AWS_ENDPOINT_URL_*) unset "$v" ;; esac
    done
    # The first names a profile; the second makes boto3 ignore the endpoint.
    unset AWS_DEFAULT_PROFILE AWS_IGNORE_CONFIGURED_ENDPOINT_URLS
    # Other sources of credentials.
    unset AWS_WEB_IDENTITY_TOKEN_FILE AWS_ROLE_ARN \
        AWS_CONTAINER_CREDENTIALS_RELATIVE_URI AWS_CONTAINER_CREDENTIALS_FULL_URI
}

# Keeps StackPort's requests to the emulator off any proxy. Call it only after
# `pip install`, which may need the proxy.
isolate_proxy_env() {
    unset HTTP_PROXY HTTPS_PROXY ALL_PROXY http_proxy https_proxy all_proxy
    export NO_PROXY=127.0.0.1 no_proxy=127.0.0.1
}

dev/preflight.sh emulator
. dev/emulator.env
isolate_aws_env

# StackPort may only ever see the local emulator: no real AWS account.
[ "${AWS_ENDPOINT_URL:-}" = https://127.0.0.1:9297 ] ||
    fail "AWS_ENDPOINT_URL must be https://127.0.0.1:9297 after sourcing dev/emulator.env"
# No other endpoints: none from the shell, none saved in ~/.stackport.
unset STACKPORT_ENDPOINTS
export STACKPORT_DATA_DIR=$PWD/dev/.stackport

if [ "$1" = ui ]; then
    # In a subshell: StackPort needs nothing else from dev/local.env.
    port=$(
        unset STACKPORT_PORT
        if [ -f dev/local.env ]; then . dev/local.env; fi
        echo "${STACKPORT_PORT:-8080}"
    )
    if port_in_use "$port"; then
        fail "port $port on 127.0.0.1 is already in use: stop what holds it, or set another STACKPORT_PORT in dev/local.env"
    fi
fi

venv=dev/.venv-stackport
# No working pip means no virtual environment, or a half-made one.
if ! "$venv/bin/python" -m pip --version >/dev/null 2>&1; then
    rm -rf "$venv"
    # Python's own explanation runs to several lines; the one below replaces it.
    if ! python3 -m venv "$venv" >/dev/null 2>&1; then
        rm -rf "$venv"
        fail "cannot create $venv: Python 3 with its venv module is required (Debian/Ubuntu: \`sudo apt install python3-venv\`)"
    fi
fi

# Written after a successful install.
installed=$venv/.requirements-installed
if [ ! -f "$installed" ] || [ dev/stackport/requirements.txt -nt "$installed" ]; then
    "$venv/bin/python" -m pip install -r dev/stackport/requirements.txt ||
        fail "could not install dev/stackport/requirements.txt"
    touch "$installed"
fi
isolate_proxy_env

if [ "$1" = ui ]; then
    # StackPort has no login: loopback only, whatever the shell says.
    export STACKPORT_HOST=127.0.0.1
    export STACKPORT_PORT=$port
    exec "$venv/bin/stackport"
fi

# True when the text holds <name> as a whole resource name, not as part of a
# longer one such as <name>-dlq. <name> may hold letters, digits and hyphens.
lists_name() {
    local text=$1 name=$2 other='[^A-Za-z0-9._-]'
    # Not `grep -q`: it can exit early and break the pipe under `pipefail`.
    printf '%s\n' "$text" | LC_ALL=C grep -E "(^|$other)$name($other|\$)" >/dev/null
}

# Fails unless `stackport list <service>` shows <name>.
expect_listed() {
    local service=$1 name=$2 out
    if ! out=$("$venv/bin/stackport" list "$service"); then
        printf '%s\n' "$out"
        fail "\`stackport list $service\` failed"
    fi
    printf '%s\n' "$out"
    lists_name "$out" "$name" ||
        fail "\`stackport list $service\` does not show $name: run \`just seed\`"
}

expect_listed sqs patchfleet-local-events
expect_listed s3 patchfleet-local-artifacts
