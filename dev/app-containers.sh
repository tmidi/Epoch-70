# Sourced by dev/dev.sh and dev/dev-check.sh, after dev/compose-env.sh: what they
# share about the four app containers. Must work on Linux and macOS (bash 3.2).

# Where job control is used here and by the callers: `set +m` comes before
# `wait`. After a `wait` under job control, bash 5.2 can abort on a later Ctrl+C
# ("trap_handler: bad signal 2") in the middle of the clean-up.

app_services="api worker signer web"
remove_hint="docker rm -f epoch70-api-1 epoch70-worker-1 epoch70-signer-1 epoch70-web-1"

# run_shielded <interrupt status> <command>...
#
# Runs <command> in its own process group, so that Ctrl+C does not reach it, and
# acts on INT, TERM or HUP only once it has returned: the script then exits with
# <interrupt status>. Interrupting Compose while it creates containers can leave
# ones that appear after the clean-up. Returns the command's status, and leaves
# those signals trapped as `exit <interrupt status>`.
run_shielded() {
    local interrupted_status=$1 pid status signalled=
    shift
    trap 'signalled=yes' INT TERM HUP
    set -m
    "$@" </dev/null &
    pid=$!
    set +m
    # A trapped signal ends `wait` early.
    while true; do
        status=0
        wait "$pid" || status=$?
        kill -0 "$pid" 2>/dev/null || break
    done
    trap "exit $interrupted_status" INT TERM HUP
    [ -z "$signalled" ] || exit "$interrupted_status"
    return "$status"
}

# start_app_containers <interrupt status>
#
# Creates and starts the four. --no-deps: postgres and the emulator are never
# stopped, restarted or recreated.
start_app_containers() {
    run_shielded "$1" compose --profile "*" up -d --no-build --no-deps $app_services
}

# Stops and removes the four. The caller ignores INT, TERM and HUP. Compose
# handles SIGINT even when the script ignores it, so it runs in its own process
# group, where a further Ctrl+C does not reach it. When it fails, prints its
# error and returns 1.
remove_app_containers() {
    local pid status=0
    set -m
    (
        # Unquoted: one argument per service name.
        errors=$(compose --profile "*" rm --stop --force $app_services 2>&1) || {
            printf '%s\n' "$errors" >&2
            exit 1
        }
    ) </dev/null &
    pid=$!
    set +m
    wait "$pid" || status=$?
    return "$status"
}
