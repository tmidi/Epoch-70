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

# True when dev/local.env assigns <name>.
assigned() {
    LC_ALL=C grep -E "^[[:space:]]*(export[[:space:]]+)?$1=" dev/local.env >/dev/null
}

# Ends the last line of dev/local.env if it lacks its newline, so that what is
# appended starts a line of its own.
end_last_line() {
    # The substitution drops a newline, so it is empty when the file ends with one.
    [ -z "$(tail -c 1 dev/local.env)" ] || echo >>dev/local.env
}

# Adds the settings of the database role `patchfleet_app` to a dev/local.env that
# lacks them: a new one, or one from before the role existed. Only appends, which
# keeps the file's mode and other lines. Never prints a value.
add_app_role_settings() {
    local app_password lines
    if assigned APP_DATABASE_PASSWORD; then
        ! assigned APP_DATABASE_URL || return 0
        # In a bash of its own: nothing else from the file reaches this script.
        app_password=$("$BASH" -euc '. dev/local.env >/dev/null; printf %s "$APP_DATABASE_PASSWORD"')
        [[ $app_password =~ ^[0-9a-f]{32,128}$ ]] ||
            fail "APP_DATABASE_PASSWORD in dev/local.env must be 32 to 128 lower-case hexadecimal digits: delete the line and run \`just up\` again"
        lines=
    else
        ! assigned APP_DATABASE_URL ||
            fail "dev/local.env has APP_DATABASE_URL without APP_DATABASE_PASSWORD: delete the line and run \`just up\` again"
        app_password=$(openssl rand -hex 24)
        lines="APP_DATABASE_PASSWORD=$app_password"$'\n'
    fi
    lines=${lines}APP_DATABASE_URL=postgres://patchfleet_app:$app_password@127.0.0.1:5432/patchfleet
    end_last_line
    printf '%s\n' "$lines" >>dev/local.env
    echo "Added the settings of the database role patchfleet_app to dev/local.env"
}

# Adds the address and a random password of the local admin user, which `devtool
# seed` creates, to a dev/local.env that lacks them. As above: only appends.
add_admin_settings() {
    local email= password=
    assigned DEV_ADMIN_EMAIL || email=missing
    assigned DEV_ADMIN_PASSWORD || password=missing
    [ -n "$email$password" ] || return 0
    end_last_line
    [ -z "$email" ] || echo 'DEV_ADMIN_EMAIL=admin@patchfleet.test' >>dev/local.env
    # Straight into the file: never in a variable, which `bash -x` would show.
    [ -z "$password" ] || openssl rand -hex 16 | sed 's/^/DEV_ADMIN_PASSWORD=/' >>dev/local.env
    echo "Added the settings of the local admin user to dev/local.env"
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
add_app_role_settings
add_admin_settings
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

# DATABASE_URL, the admin user's settings, and the variables for devtool's
# start-up guard and AWS calls. Under `bash -x` this would show the passwords.
{ set +x; } 2>/dev/null
set -a
. dev/local.env
set +a
. dev/emulator.env
cargo run --locked -p patchfleet-devtool -- migrate
cargo run --locked -p patchfleet-devtool -- seed
