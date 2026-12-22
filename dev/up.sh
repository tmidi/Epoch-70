#!/usr/bin/env bash
# The body of `just up`. Safe to run again while the stack is up.
# Must work on Linux and macOS (bash 3.2).
set -euo pipefail

cd "$(dirname "$0")/.."

recipe="just up"

fail() {
    echo "$recipe: $1" >&2
    exit 1
}

for tool in docker cargo openssl curl; do
    command -v "$tool" >/dev/null 2>&1 || fail "$tool is not installed or not on PATH"
done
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
PUBLISH_ADDR=0.0.0.0
LOCAL_ENV
    )
    echo "Created dev/local.env"
fi

# Stops here on a dev/local.env it cannot use, before Docker runs.
. dev/compose-env.sh
. dev/app-containers.sh
docker compose version >/dev/null 2>&1 || fail "the Docker Compose plugin is not installed"
docker info >/dev/null 2>&1 || fail "cannot reach the Docker daemon: is it running, and may you use it?"
engine=$(docker version --format '{{.Server.Version}}' 2>/dev/null) || engine=
dev/preflight.sh engine "$engine"

# A port that answers is fine only if one of this project's containers publishes it.
. dev/port.sh
ours=$(docker ps --filter label=com.docker.compose.project=epoch70 --format '{{.Ports}}')
for port in 5432 9297 3000 "$STACKPORT_PORT"; do
    if port_in_use "$port"; then
        case "$ours" in
            # Any host address: PUBLISH_ADDR may have changed since.
            *":$port->"*) ;;
            *)
                remedy="stop it"
                [ "$port" != "$STACKPORT_PORT" ] ||
                    remedy="stop it or set another STACKPORT_PORT in dev/local.env,"
                fail "port $port on 127.0.0.1 is already in use by another program: $remedy and run \`just up\` again"
                ;;
        esac
    fi
done

# So that a default is seen: a misspelt name in dev/local.env sets nothing.
echo "Publishing the API and dashboard on $PUBLISH_ADDR; StackPort on 127.0.0.1:$STACKPORT_PORT"

# The emulator before `up`, running or not; empty the first time.
emulator_before=$(emulator_instance)

# A failure is acted on below: `up` can replace the emulator and then fail, and a
# second run would see nothing replaced.
up_status=0
compose up -d --build --wait || up_status=$?

# The containers of the app and ui profiles share the emulator's network: a new
# emulator, or the same container started again, cuts them off. Each belongs to a command in the foreground that
# watches it (`just dev`, `just dev-check`, `just ui`), so they are removed, not
# recreated behind its back.
# --orphans=false: `ps` also lists containers of services since removed from the
# file, and naming one fails.
if emulator_replaced "$emulator_before" "$(emulator_instance || true)"; then
    running=$(compose --profile "*" ps --services --status running --orphans=false)
    others=$(printf '%s\n' "$running" | grep -vxE 'emulator|postgres' || true)
    if [ -n "$others" ]; then
        # Unquoted: one argument per service name. Its owner may be removing the
        # same containers at this moment, which fails: then once more.
        compose --profile "*" rm --stop --force $others >/dev/null 2>&1 ||
            { sleep 2; compose --profile "*" rm --stop --force $others; }
        echo "just up: the emulator was replaced or restarted, so its app containers were removed: start \`just dev\` (or \`just ui\`) again"
    fi
fi

# Compose has printed why.
[ "$up_status" -eq 0 ] || exit "$up_status"

compose exec -T emulator aws-emulator -v

# DATABASE_URL, and the variables for devtool's start-up guard and AWS calls.
set -a
. dev/local.env
set +a
. dev/emulator.env
cargo run --locked -p patchfleet-devtool -- migrate
cargo run --locked -p patchfleet-devtool -- seed
