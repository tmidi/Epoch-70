# Sourced by dev/dev.sh, dev/dev-check.sh and dev/stackport.sh, after
# dev/compose-env.sh: what they share about the containers they start on the
# emulator's network and the web dev server's. Must work on Linux and macOS
# (bash 3.2).

# Where job control is used here and by the callers: `set +m` comes before
# `wait`. After a `wait` under job control, bash 5.2 can abort on a later Ctrl+C
# ("trap_handler: bad signal 2") in the middle of the clean-up.

# The containers of `just dev`.
app_services="api worker signer web"

# The command that removes the containers of <service>... by hand.
remove_hint_for() {
    local service hint="docker rm -f"
    for service; do
        hint="$hint epoch70-$service-1"
    done
    echo "$hint"
}

# Unquoted, here and below: one argument per service name.
remove_hint=$(remove_hint_for $app_services)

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

# start_containers <interrupt status> <service>...
#
# Creates and starts them. --no-deps: postgres and the emulator are never
# stopped, restarted or recreated.
start_containers() {
    local interrupted_status=$1
    shift
    run_shielded "$interrupted_status" compose --profile "*" up -d --no-build --no-deps "$@"
}

# remove_containers <service>...
#
# Stops and removes them. The caller ignores INT, TERM and HUP. Compose handles
# SIGINT even when the script ignores it, so it runs in its own process group,
# where a further Ctrl+C does not reach it. When it fails, prints its error and
# returns 1.
remove_containers() {
    local pid status=0
    set -m
    (
        errors=$(compose --profile "*" rm --stop --force "$@" 2>&1) || {
            printf '%s\n' "$errors" >&2
            exit 1
        }
    ) </dev/null &
    pid=$!
    set +m
    wait "$pid" || status=$?
    return "$status"
}

# Those of <service>... whose container is running.
running_services() {
    compose --profile "*" ps --services --status running "$@"
}

# What follows is for run_in_foreground. It uses the caller's `fail`, and its
# `recipe`, the name of the recipe the caller is the body of.

# The services run_in_foreground runs.
foreground_services=

# Process id of `compose logs`; also the id of its process group.
logs_pid=

# The first of the services that is not in <list of running services>.
first_stopped() {
    local name
    for name in $foreground_services; do
        printf '%s\n' "$1" | grep -x "$name" >/dev/null || {
            echo "$name"
            return
        }
    done
}

# Fails, naming <service>. None of the services ends by itself with status 0 or
# 143: that, like a missing container, means someone else stopped it.
fail_stopped() {
    local status what others=
    case $foreground_services in
        *" "*) others=": stopping the others" ;;
    esac
    status=$(compose --profile "*" ps -a --format '{{.ExitCode}}' "$1") || status=
    case $status in
        '') what="is gone" ;;
        0 | 143) what="was stopped" ;;
        *) fail "$1 exited with status $status$others" ;;
    esac
    fail "$1 $what, not by this \`$recipe\` (\`just up\` replacing the emulator has this effect)$others"
}

stop_foreground() {
    local tries=0 removed=yes
    set +e
    trap '' INT TERM HUP
    remove_containers $foreground_services || removed=
    if [ -n "$logs_pid" ]; then
        # It ends by itself once it has shown the last lines.
        while kill -0 "$logs_pid" 2>/dev/null && [ "$tries" -lt 10 ]; do
            sleep 0.2
            tries=$((tries + 1))
        done
        kill -- "-$logs_pid" 2>/dev/null
    fi
    if [ -z "$removed" ]; then
        echo "$recipe: could not remove the containers: run \`$(remove_hint_for $foreground_services)\`" >&2
        exit 1
    fi
}

# run_in_foreground <service with a health check> <command> <service>...
#
# Starts the services' containers, shows their output here and runs <command>
# once the first argument is healthy. Does not return: on INT, TERM or HUP it
# removes the containers and exits 0; if one of them exits, or someone else stops
# or removes it, removes them all and exits 1. So does a failed removal.
run_in_foreground() {
    local health_service=$1 on_healthy=$2 running stopped exited ready=
    shift 2
    foreground_services="$*"

    # From here on, the containers are this script's to remove.
    trap stop_foreground EXIT
    if ! start_containers 0 $foreground_services; then
        compose --profile "*" logs $foreground_services >&2 || true
        # Only a container that ran and exited is named: after a failure such as
        # a taken port, they are left created, not exited.
        exited=$(compose --profile "*" ps --services --status exited $foreground_services | head -n 1) ||
            exited=
        [ -z "$exited" ] || fail_stopped "$exited"
        fail "could not start the containers"
    fi

    # Job control gives it its own process group: Ctrl+C then leaves it running,
    # to show what the services log while they stop.
    set -m
    compose --profile "*" logs --follow $foreground_services </dev/null &
    logs_pid=$!
    set +m

    while true; do
        sleep 1
        # A failure prints Compose's own message; try again.
        running=$(running_services $foreground_services) || continue
        stopped=$(first_stopped "$running")
        [ -z "$stopped" ] || fail_stopped "$stopped"
        if [ -z "$ready" ] &&
            [ "$(compose --profile "*" ps --format '{{.Health}}' "$health_service" || true)" = healthy ]; then
            "$on_healthy"
            ready=yes
        fi
    done
}
