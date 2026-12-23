# Sourced by dev/up.sh, dev/dev.sh, dev/dev-check.sh and dev/stackport.sh, after
# dev/compose-env.sh: what they share about the containers on the emulator's
# network and the web dev server's. Uses the caller's `fail`, and its `recipe`,
# the name of the recipe the caller is the body of. Must work on Linux and macOS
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

# Fails when dev/local.env is from before the database role of the API existed:
# `api` must not start with an empty password.
check_app_password() {
    [ -n "$APP_DATABASE_PASSWORD" ] ||
        fail "dev/local.env has no APP_DATABASE_PASSWORD: run \`just up\`, which adds it"
}

# check_published <container port> <address:port> <setting>
#
# Fails unless the emulator's container publishes the port there. `just up` fixed
# that when it created the container; <setting> may have changed since.
check_published() {
    local published error
    published=$(compose port emulator "$1" 2>/dev/null) || {
        # Again, for the reason. Not together above: Compose may also print
        # warnings when it succeeds.
        error=$(compose port emulator "$1" 2>&1 >/dev/null) || true
        case $error in
            *"no port $1/"*) published= ;;
            *) fail "cannot read where the emulator container publishes port $1: $error" ;;
        esac
    }
    [ "$published" = "$2" ] ||
        fail "the emulator container does not publish port $1 on $2 but on ${published:-no address}: run \`just up\` after changing $3"
}

# emulator_instance [<container id>]
#
# The id and the start time of the emulator's container, or `stopped` for the
# time; nothing when there is none. A new id, and a new start under the same id,
# are a new network namespace: containers that joined the old one are cut off.
emulator_instance() {
    local id=${1:-}
    [ -n "$id" ] || id=$(compose ps --all --quiet emulator) || return 1
    [ -n "$id" ] || return 0
    docker inspect --format \
        '{{.Id}} {{if .State.Running}}{{.State.StartedAt}}{{else}}stopped{{end}}' "$id"
}

# emulator_replaced <instance before> <instance after>
#
# True when containers that shared the first one's network are now cut off.
emulator_replaced() {
    [ -n "$1" ] && [ "$1" != "$2" ]
}

# emulator_lost <instance>
#
# True when that emulator has stopped, was started again or is gone. False when
# Docker does not answer.
emulator_lost() {
    local id=${1%% *} now
    if ! now=$(emulator_instance "$id" 2>/dev/null); then
        now=$(docker ps --all --quiet --no-trunc --filter "id=$id" 2>/dev/null) || return 1
        # Still there: `docker inspect` failed for another reason.
        [ -z "$now" ] || return 1
    fi
    emulator_replaced "$1" "$now"
}

# run_shielded <interrupt status> <command>...
#
# Runs <command> in its own process group, so that Ctrl+C does not reach it, and
# acts on INT, TERM or HUP only once it has returned: the script then exits with
# <interrupt status>. Interrupting Compose while it creates containers can leave
# ones that appear after the clean-up. Returns the command's status, and leaves
# those signals trapped as `exit <interrupt status>`. The first signal prints one
# line, because the wait can be long.
run_shielded() {
    local interrupted_status=$1 pid status signalled=
    shift
    # `|| true`: the terminal may be gone.
    trap '[ -n "$signalled" ] || {
        signalled=yes
        echo "$recipe: stopping once the containers have started..." >&2 || true
    }' INT TERM HUP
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

# What follows is for run_in_foreground.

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
# or removes it, removes them all and exits 1. So does a failed removal, and an
# emulator that was replaced or restarted, whose network they no longer share. It
# never touches the emulator.
run_in_foreground() {
    local health_service=$1 on_healthy=$2 running stopped exited ready= emulator
    shift 2
    foreground_services="$*"
    # Before the containers join its network.
    emulator=$(emulator_instance) || fail "cannot read the state of the emulator container"
    [ -n "$emulator" ] || fail "there is no emulator container: run \`just up\`"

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
        # First: it is the reason when the services have stopped too.
        ! emulator_lost "$emulator" ||
            fail "the emulator was restarted or replaced: run \`just up\`, then \`$recipe\` again"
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
