# Sourced by every script and recipe that calls `docker compose`: the one place
# that prepares its environment. Must work on Linux and macOS (bash 3.2).
#
#   . dev/compose-env.sh
#   compose <docker compose arguments>
#
# Exports HOST_UID, HOST_GID, PUBLISH_ADDR, STACKPORT_PORT and POSTGRES_PASSWORD.
# Compose prefers the shell's variables, so the last three are taken from
# dev/local.env only, whatever the shell holds. Also unsets the shell's COMPOSE_*
# variables that choose the project, the files or the profiles. Returns 1, with
# one line on standard error, when PUBLISH_ADDR or STACKPORT_PORT is mistyped,
# PUBLISH_ADDR is not an IPv4 address, or STACKPORT_PORT is not a free choice of
# port: 1024 to 65535, and none of the stack's other ports.
#
# PATCHFLEET_LOCAL_ENV names another file to read instead of dev/local.env. It is
# for the tests. (Not an argument: a sourced file without one sees the caller's.)

_compose_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
_compose_local_env=${PATCHFLEET_LOCAL_ENV:-$_compose_dir/local.env}

# The value of <name> in the file, or <default> when the file does not set it.
_compose_local_value() {
    (
        unset "$1"
        # In a subshell: nothing else from the file reaches the caller.
        if [ -f "$_compose_local_env" ]; then . "$_compose_local_env" >/dev/null; fi
        printf '%s' "${!1-$2}"
    )
}

# From the list of Compose's pre-defined environment variables. With these set,
# `down -v` could act on another project, and a plain `up` could start profiles.
unset COMPOSE_PROJECT_NAME COMPOSE_PROFILES COMPOSE_FILE COMPOSE_PATH_SEPARATOR \
    COMPOSE_ENV_FILES

# Fails, with one line, on a line of the file that names <name> without being a
# plain assignment of one value. Checked before the file is sourced: a line such
# as `PUBLISH_ADDR= 127.0.0.1` sets nothing, which must not mean the default, and
# runs `127.0.0.1` as a command.
_compose_check_line() {
    local name=$1 what=$2
    local named="^[[:space:]]*(export[[:space:]]+)?$name([^A-Za-z0-9_]|\$)"
    local assigned="^[[:space:]]*(export[[:space:]]+)?$name=('[^']*'|\"[^\"]*\"|[^[:space:]'\"]+)[[:space:]]*(#.*)?\$"
    [ -f "$_compose_local_env" ] || return 0
    # Not `grep -q`: it can exit early and break the pipe under `pipefail`.
    if grep -E "$named" "$_compose_local_env" | grep -Ev "$assigned" >/dev/null; then
        echo "dev/local.env: write $name=<$what> with no spaces around \`=\` and nothing after the $what" >&2
        return 1
    fi
}

_compose_check_line PUBLISH_ADDR address || return 1
_compose_check_line STACKPORT_PORT port || return 1

HOST_UID=$(id -u)
HOST_GID=$(id -g)
unset PUBLISH_ADDR STACKPORT_PORT POSTGRES_PASSWORD
STACKPORT_PORT=$(_compose_local_value STACKPORT_PORT 8080)
POSTGRES_PASSWORD=$(_compose_local_value POSTGRES_PASSWORD "")
PUBLISH_ADDR=$(_compose_local_value PUBLISH_ADDR 0.0.0.0)
export HOST_UID HOST_GID PUBLISH_ADDR STACKPORT_PORT POSTGRES_PASSWORD

# Four numbers from 0 to 255, without leading zeros.
_compose_octet='(25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9]?[0-9])'
_compose_ipv4="^$_compose_octet(\\.$_compose_octet){3}\$"
if [[ ! $PUBLISH_ADDR =~ $_compose_ipv4 ]]; then
    echo "dev/local.env: PUBLISH_ADDR must be an IPv4 address such as 0.0.0.0 or 127.0.0.1, not '$PUBLISH_ADDR'" >&2
    return 1
fi

# Not below 1024, and no port the stack publishes already. The pattern comes
# first: it keeps leading zeros and anything but digits out of the arithmetic.
_compose_port='^[1-9][0-9]{3,4}$'
if [[ ! $STACKPORT_PORT =~ $_compose_port ]] ||
    [ "$STACKPORT_PORT" -lt 1024 ] || [ "$STACKPORT_PORT" -gt 65535 ] ||
    [[ " 3000 5173 5432 9297 " == *" $STACKPORT_PORT "* ]]; then
    echo "dev/local.env: STACKPORT_PORT must be a port from 1024 to 65535, not 3000, 5173, 5432 or 9297, not '$STACKPORT_PORT'" >&2
    return 1
fi

_compose_yaml=$_compose_dir/compose.yaml
compose() {
    docker compose -f "$_compose_yaml" "$@"
}
