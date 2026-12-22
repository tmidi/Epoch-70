# Sourced by every script and recipe that calls `docker compose`: the one place
# that prepares its environment. Must work on Linux and macOS (bash 3.2).
#
#   . dev/compose-env.sh
#   compose <docker compose arguments>
#
# Exports HOST_UID, HOST_GID, PUBLISH_ADDR, STACKPORT_PORT and POSTGRES_PASSWORD.
# Compose prefers the shell's variables, so the last three are taken from
# dev/local.env only, whatever the shell holds. Returns 1, with one line on
# standard error, when PUBLISH_ADDR is not an IPv4 address.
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

HOST_UID=$(id -u)
HOST_GID=$(id -g)
unset PUBLISH_ADDR STACKPORT_PORT POSTGRES_PASSWORD
STACKPORT_PORT=$(_compose_local_value STACKPORT_PORT 8080)
POSTGRES_PASSWORD=$(_compose_local_value POSTGRES_PASSWORD "")
PUBLISH_ADDR=$(_compose_local_value PUBLISH_ADDR unset)
if [ "$PUBLISH_ADDR" = unset ]; then
    PUBLISH_ADDR=0.0.0.0
    # A line such as `PUBLISH_ADDR= 127.0.0.1` sets nothing: it must not widen.
    if [ -f "$_compose_local_env" ] &&
        grep -Eq '^[[:space:]]*(export[[:space:]]+)?PUBLISH_ADDR' "$_compose_local_env"; then
        PUBLISH_ADDR=
    fi
fi
export HOST_UID HOST_GID PUBLISH_ADDR STACKPORT_PORT POSTGRES_PASSWORD

# Four numbers from 0 to 255, without leading zeros.
_compose_octet='(25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9]?[0-9])'
_compose_ipv4="^$_compose_octet(\\.$_compose_octet){3}\$"
if [[ ! $PUBLISH_ADDR =~ $_compose_ipv4 ]]; then
    echo "dev/local.env: PUBLISH_ADDR must be an IPv4 address such as 0.0.0.0 or 127.0.0.1, not '$PUBLISH_ADDR'" >&2
    return 1
fi

_compose_yaml=$_compose_dir/compose.yaml
compose() {
    docker compose -f "$_compose_yaml" "$@"
}
