#!/usr/bin/env bash
# The body of `just up`. Safe to run again while the stack is up.
# Must work on Linux and macOS (bash 3.2).
set -euo pipefail

cd "$(dirname "$0")/.."

fail() {
    echo "just up: $1" >&2
    exit 1
}

for tool in docker cargo openssl curl; do
    command -v "$tool" >/dev/null 2>&1 || fail "$tool is not installed or not on PATH"
done
docker compose version >/dev/null 2>&1 || fail "the Docker Compose plugin is not installed"
docker info >/dev/null 2>&1 || fail "cannot reach the Docker daemon: is it running, and may you use it?"

# Create the directory before Docker does: Docker would make it owned by root.
emulator_home=$HOME/.aws/emulator
mkdir -p "$emulator_home" || fail "cannot create $emulator_home"
dev/preflight.sh owner "$emulator_home"
if [ -e "$emulator_home/9297" ]; then
    dev/preflight.sh owner "$emulator_home/9297"
fi

if [ ! -e dev/local.env ]; then
    password=$(openssl rand -hex 24)
    (
        umask 077
        cat >dev/local.env <<LOCAL_ENV
POSTGRES_PASSWORD=$password
DATABASE_URL=postgres://postgres:$password@127.0.0.1:5432/patchfleet
STACKPORT_PORT=8080
LOCAL_ENV
    )
    echo "Created dev/local.env"
fi

# A port that answers is fine only if one of this project's containers publishes it.
# Connecting from bash finds listeners of every user, on Linux and macOS alike.
ours=$(docker ps --filter label=com.docker.compose.project=epoch70 --format '{{.Ports}}')
for port in 5432 9297; do
    if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
        case "$ours" in
            *"127.0.0.1:$port->"*) ;;
            *) fail "port $port on 127.0.0.1 is already in use by another program: stop it and run \`just up\` again" ;;
        esac
    fi
done

# A variable in the shell would take precedence over the one in dev/local.env.
unset POSTGRES_PASSWORD
docker compose -f dev/compose.yaml --env-file dev/local.env up -d --build --wait

docker compose -f dev/compose.yaml exec -T emulator aws-emulator -v

# DATABASE_URL, and the variables for devtool's start-up guard and AWS calls.
set -a
. dev/local.env
set +a
. dev/emulator.env
cargo run -p patchfleet-devtool -- migrate
cargo run -p patchfleet-devtool -- seed
