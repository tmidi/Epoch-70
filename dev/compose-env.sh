# Sourced by every script and recipe that calls `docker compose`: the one place
# that prepares its environment. Must work on Linux and macOS (bash 3.2).
#
#   . dev/compose-env.sh
#   compose <docker compose arguments>
#
# Exports HOST_UID, HOST_GID, PUBLISH_ADDR, STACKPORT_PORT, POSTGRES_PASSWORD and
# APP_DATABASE_PASSWORD.
# Compose prefers the shell's variables, so the last four are taken from the
# local.env beside this file only, whatever the shell holds, and no variable can
# name another file: the tests use a copy of this directory instead. Also unsets
# the shell's COMPOSE_* variables that choose the project, the files or the
# profiles, and DEV_ADMIN_EMAIL and DEV_ADMIN_PASSWORD: a recipe that sources
# local.env afterwards has them from the file or not at all. So source this file
# before local.env, never after it: it also refuses a local.env with a syntax error
# or a line that fails, for which bash would print a message with parts of the file.
# That does not catch everything: a failing command substitution in an `export`
# line, as in `export NAME=$(command)`, passes and can still print its error when a
# recipe sources the file. Returns 1, with one line on standard error, when
#   - local.env exists but cannot be read, has Windows line endings, or a line of
#     it fails: the settings after that line would silently be the defaults;
#   - PUBLISH_ADDR or STACKPORT_PORT is mistyped, PUBLISH_ADDR is not an IPv4
#     address, or STACKPORT_PORT is not a free choice of port: 1024 to 65535, and
#     none of the stack's other ports;
#   - APP_DATABASE_PASSWORD, which becomes part of a URL, is there but is not 32 to
#     128 lower-case hexadecimal digits. The line does not show it.
# Without a local.env the settings are the defaults: `just up` creates it. It also
# adds a missing APP_DATABASE_PASSWORD, which is empty until then: whatever starts
# `api` calls check_app_password of dev/app-containers.sh first.

_compose_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
_compose_local_env=$_compose_dir/local.env

# From the list of Compose's pre-defined environment variables. With these set,
# `down -v` could act on another project, and a plain `up` could start profiles.
unset COMPOSE_PROJECT_NAME COMPOSE_PROFILES COMPOSE_FILE COMPOSE_PATH_SEPARATOR \
    COMPOSE_ENV_FILES

# Settings of `devtool seed` alone: nothing of the shell may stand in for them.
unset DEV_ADMIN_EMAIL DEV_ADMIN_PASSWORD

# Fails, with one line, unless the file is one that bash can read to its end.
_compose_check_file() {
    if [ ! -f "$_compose_local_env" ] || [ ! -r "$_compose_local_env" ]; then
        echo "dev/local.env: cannot be read: check that it is a file and its permissions" >&2
        return 1
    fi
    # Not `grep -q`, here and below: it can exit early and break a pipe under
    # `pipefail`.
    if LC_ALL=C grep $'\r$' "$_compose_local_env" >/dev/null; then
        echo "dev/local.env: has Windows line endings (CRLF): save it with Unix ones (LF)" >&2
        return 1
    fi
    # bash's own message could show a line that holds the password.
    if ! "$BASH" -n "$_compose_local_env" 2>/dev/null; then
        echo "dev/local.env: has a syntax error, such as a missing quote: run \`bash -n dev/local.env\` to see where" >&2
        return 1
    fi
}

# True when a line of the file names <name>, mistyped or not.
_compose_names() {
    grep -E "^[[:space:]]*(export[[:space:]]+)?$1([^A-Za-z0-9_]|\$)" "$_compose_local_env"
}

# Fails, with one line, on a line of the file that names <name> without being a
# plain assignment of one value. Checked before the file is sourced: a line such
# as `PUBLISH_ADDR= 127.0.0.1` sets nothing, which must not mean the default, and
# runs `127.0.0.1` as a command.
_compose_check_line() {
    local name=$1 what=$2
    local assigned="^[[:space:]]*(export[[:space:]]+)?$name=('[^']*'|\"[^\"]*\"|[^[:space:]'\"]+)[[:space:]]*(#.*)?\$"
    if _compose_names "$name" | grep -Ev "$assigned" >/dev/null; then
        echo "dev/local.env: write $name=<$what> with no spaces around \`=\` and nothing after the $what" >&2
        return 1
    fi
}

# <default>, or nothing when a line of the file names <name>: if that line then
# has no effect, for example inside a longer quoted value, the checks below must
# refuse it and not see the default.
_compose_default() {
    _compose_names "$1" >/dev/null || printf '%s' "$2"
}

# Sources the file and prints the four settings, quoted for `eval`. In a bash of
# its own: `-e` stops at the first line that fails, which a subshell inside a
# condition would ignore, and nothing else from the file reaches the caller. What
# the file prints is dropped: an error message could show the password.
_compose_read_file() {
    local settings
    settings=$("$BASH" -euc '
        unset PUBLISH_ADDR STACKPORT_PORT POSTGRES_PASSWORD APP_DATABASE_PASSWORD
        . "$1" >/dev/null
        printf "PUBLISH_ADDR=%q STACKPORT_PORT=%q POSTGRES_PASSWORD=%q APP_DATABASE_PASSWORD=%q" \
            "${PUBLISH_ADDR-$2}" "${STACKPORT_PORT-$3}" "${POSTGRES_PASSWORD-}" \
            "${APP_DATABASE_PASSWORD-}"
    ' bash "$_compose_local_env" "$1" "$2" 2>/dev/null) || settings=
    # Empty also when the file itself exits.
    if [ -z "$settings" ]; then
        echo "dev/local.env: a line in it fails: run \`bash -eu dev/local.env\` to see which. Its output may show that line, password included: do not share or paste it" >&2
        return 1
    fi
    printf '%s' "$settings"
}

HOST_UID=$(id -u)
HOST_GID=$(id -g)
unset PUBLISH_ADDR STACKPORT_PORT POSTGRES_PASSWORD APP_DATABASE_PASSWORD
PUBLISH_ADDR=0.0.0.0
STACKPORT_PORT=8080
POSTGRES_PASSWORD=
APP_DATABASE_PASSWORD=
# -L: a link that leads nowhere is not a missing file.
if [ -e "$_compose_local_env" ] || [ -L "$_compose_local_env" ]; then
    _compose_check_file || return 1
    _compose_check_line PUBLISH_ADDR address || return 1
    _compose_check_line STACKPORT_PORT port || return 1
    _compose_check_line APP_DATABASE_PASSWORD password || return 1
    _compose_settings=$(_compose_read_file "$(_compose_default PUBLISH_ADDR "$PUBLISH_ADDR")" \
        "$(_compose_default STACKPORT_PORT "$STACKPORT_PORT")") || return 1
    eval "$_compose_settings"
    unset _compose_settings
    # Empty is fine only when no line names it.
    if [[ ! $APP_DATABASE_PASSWORD =~ ^[0-9a-f]{32,128}$ ]] &&
        _compose_names APP_DATABASE_PASSWORD >/dev/null; then
        echo "dev/local.env: APP_DATABASE_PASSWORD must be 32 to 128 lower-case hexadecimal digits: delete the lines APP_DATABASE_PASSWORD and APP_DATABASE_URL and run \`just up\`" >&2
        return 1
    fi
fi
export HOST_UID HOST_GID PUBLISH_ADDR STACKPORT_PORT POSTGRES_PASSWORD APP_DATABASE_PASSWORD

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
    # A `.env` beside the Compose file could set the COMPOSE_* variables unset
    # above.
    COMPOSE_DISABLE_ENV_FILE=1 docker compose -f "$_compose_yaml" "$@"
}
