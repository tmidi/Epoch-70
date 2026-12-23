#!/usr/bin/env bash
# The body of `just dev-check`: a smoke check of the four app containers. Needs
# the local stack (`just up`). With `just dev` running, checks its containers and
# leaves them; with none of the four there, starts them, checks them and removes
# them. Never stops or recreates postgres or the emulator.
# Must work on Linux and macOS (bash 3.2).
set -euo pipefail

cd "$(dirname "$0")/.."

recipe="just dev-check"

fail() {
    echo "$recipe: $1" >&2
    exit 1
}

pass() {
    echo "dev-check: $1"
}

for tool in docker curl; do
    command -v "$tool" >/dev/null 2>&1 || fail "$tool is not installed or not on PATH"
done
[ -f dev/local.env ] || fail "dev/local.env is missing: run \`just up\`"
dev/preflight.sh emulator
dev/preflight.sh postgres
. dev/compose-env.sh
. dev/app-containers.sh

check_app_password
check_published 3000 "$PUBLISH_ADDR:3000" PUBLISH_ADDR

# The name of the one-off containers of the refusal checks.
one_off=epoch70-dev-check

# Set once this script may have created the four.
created=

# In its own process group, as in remove_containers.
remove_one_off() {
    local pid
    set -m
    docker rm --force "$one_off" </dev/null >/dev/null 2>&1 &
    pid=$!
    set +m
    wait "$pid" || true
}

# Unquoted, here and below: one argument per service name.
cleanup() {
    local removed=yes
    set +e
    trap '' INT TERM HUP
    remove_one_off
    if [ -n "$created" ]; then
        remove_containers $app_services || removed=
    fi
    if [ -z "$removed" ]; then
        echo "$recipe: could not remove the containers: run \`$remove_hint\`" >&2
        exit 1
    fi
}
trap cleanup EXIT
trap 'exit 1' INT TERM HUP

# One left by a killed run counts as a container of its service, below.
remove_one_off

existing=$(compose --profile "*" ps --all --services $app_services) || fail "cannot list the containers"
running=$(compose --profile "*" ps --services --status running $app_services) ||
    fail "cannot list the containers"
if [ -z "$existing" ]; then
    own=yes
elif [ "$(printf '%s\n' "$running" | grep -c .)" -eq 4 ]; then
    own=
else
    fail "only some of the app containers exist and run: stop \`just dev\` first, or run \`$remove_hint\`"
fi

emulator=$(emulator_instance) || fail "cannot read the emulator's start time"

if [ -n "$own" ]; then
    compose --profile "*" build api web
    # See dev/dev.sh.
    mkdir -p web/node_modules
    existing=$(compose --profile "*" ps --all --services $app_services) || fail "cannot list the containers"
    [ -z "$existing" ] || fail "stop \`just dev\` first"
    created=yes
    start_containers 1 $app_services || fail "could not start the containers"
else
    pass "checking the containers that are already running"
fi

address=127.0.0.1
[ "$PUBLISH_ADDR" = 0.0.0.0 ] || address=$PUBLISH_ADDR

# The status and then the body of GET <url>; fails when nothing answers.
get() {
    curl --silent --noproxy '*' --max-time 5 --write-out '\n%{http_code}' "$1"
}

api_answers() {
    local out
    out=$(get "http://$address:3000/healthz") && [ "${out##*$'\n'}" = 200 ]
}

web_answers() {
    local out
    out=$(get "http://$address:5173/") && [ "${out##*$'\n'}" = 200 ] &&
        [[ $out == *'<div id="root">'* ]]
}

# Fails, with the containers' output, unless <command> succeeds before the time
# is up.
deadline=$((SECONDS + 120))
wait_for() {
    local what=$1
    shift
    until "$@"; do
        if [ "$SECONDS" -ge "$deadline" ]; then
            compose --profile "*" logs --tail 50 $app_services >&2 || true
            fail "$what did not answer within 120 seconds"
        fi
        sleep 1
    done
    pass "$what answers"
}

wait_for "GET http://$address:3000/healthz" api_answers
wait_for "GET http://$address:5173/" web_answers

# The API looked for the user in the database, which it reaches as
# patchfleet_app, and it does not start without its session key. The address is a
# new one each time: five attempts with the same one would block it.
login=$(curl --silent --noproxy '*' --max-time 30 --write-out '\n%{http_code}' \
    --header 'Content-Type: application/json' \
    --data "{\"email\":\"nobody-$(date +%s)-$$@dev-check.invalid\",\"password\":\"none\"}" \
    "http://$address:3000/api/v1/session") || fail "POST /api/v1/session did not answer"
if [ "${login##*$'\n'}" != 401 ] || [[ $login != *'"code":"invalid_credentials"'* ]]; then
    printf '%s\n' "$login" >&2
    fail "POST /api/v1/session with an unknown address did not answer 401 invalid_credentials"
fi
pass "POST /api/v1/session refuses an unknown user"

# The body of GET <path> on the dev server; fails unless it is JavaScript served
# with 200. A missing module can be answered with index.html and 200.
javascript() {
    local out
    out=$(curl --silent --noproxy '*' --max-time 30 --write-out '\n%{http_code} %{content_type}' \
        "http://$address:5173$1") || return 1
    [[ ${out##*$'\n'} == "200 "*javascript* ]] || return 1
    printf '%s\n' "${out%$'\n'*}"
}

# index.html is static: that it is served says nothing about the modules, above
# all the dependencies, which are outside Vite's root.
entry=$(javascript /src/main.tsx) || fail "the dev server does not serve /src/main.tsx"
dependency=$(printf '%s\n' "$entry" | grep -E '^import ' | grep -oE '"/(node_modules|@fs)/[^"]*"' |
    head -n 1 | tr -d '"') || fail "/src/main.tsx imports no dependency"
javascript "$dependency" >/dev/null || fail "the dev server does not serve $dependency"
pass "/src/main.tsx and a dependency it imports are served"

web_env=$(compose --profile "*" exec -T web env) || fail "cannot read the web container's environment"
# Names only: a value may be a secret.
secrets=$(printf '%s\n' "$web_env" | cut -d= -f1 | grep -E '^(DATABASE_URL$|POSTGRES_PASSWORD$|APP_DATABASE_|SESSION_KEY_|AWS_)' || true)
[ -z "$secrets" ] || fail "the web container has these variables: $(echo $secrets)"
pass "the web container has no database or AWS variables"

api_env=$(compose --profile "*" exec -T api env) || fail "cannot read the api container's environment"
secrets=$(printf '%s\n' "$api_env" | cut -d= -f1 | grep -E '^(DATABASE_URL|POSTGRES_PASSWORD)$' || true)
[ -z "$secrets" ] || fail "the api container has these variables: $(echo $secrets)"
pass "the api container has no variable of the database's owner"

# Each service must refuse a real AWS endpoint. `run` publishes no port, and the
# guard exits before anything else happens. Detached and watched: a service that
# did not refuse would otherwise keep running, with that endpoint.
for service in api worker signer; do
    run_shielded 1 compose --profile "*" run --detach --no-deps -T --name "$one_off" \
        -e AWS_ENDPOINT_URL=https://sqs.us-east-1.amazonaws.com "$service" >/dev/null ||
        fail "could not run $service"
    limit=$((SECONDS + 30))
    while true; do
        state=$(docker inspect --format '{{.State.Status}}' "$one_off") || fail "cannot inspect $one_off"
        [ "$state" != exited ] || break
        [ "$SECONDS" -lt "$limit" ] ||
            fail "$service did not refuse a non-loopback AWS_ENDPOINT_URL: still $state after 30 seconds"
        sleep 1
    done
    status=$(docker inspect --format '{{.State.ExitCode}}' "$one_off") || fail "cannot inspect $one_off"
    errors=$(docker logs "$one_off" 2>&1 >/dev/null) || fail "cannot read the output of $one_off"
    if [ "$status" -ne 2 ] || [[ $errors != *"must be a loopback address"* ]]; then
        printf '%s\n' "$errors" >&2
        fail "$service did not refuse a non-loopback AWS_ENDPOINT_URL (exit status $status)"
    fi
    docker rm "$one_off" >/dev/null || fail "cannot remove $one_off"
    pass "$service refuses a non-loopback AWS_ENDPOINT_URL"
done

if [ -n "$own" ]; then
    trap '' INT TERM HUP
    remove_containers $app_services || fail "could not remove the containers: run \`$remove_hint\`"
    trap 'exit 1' INT TERM HUP
    created=
    pass "removed the four containers"
fi
now=$(emulator_instance) || fail "cannot read the emulator's start time"
[ "$now" = "$emulator" ] || fail "the emulator container was restarted or replaced"
dev/preflight.sh emulator
pass "the emulator was not restarted and answers"

echo "dev-check: ok"
