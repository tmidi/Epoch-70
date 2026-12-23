# List the recipes.
default:
    @just --list

# Start Postgres and the AWS Emulator, then migrate the database and seed both.
up:
    dev/up.sh

# Stop the local stack. The database is kept; everything in the emulator is lost.
down:
    #!/usr/bin/env bash
    set -euo pipefail
    . dev/compose-env.sh
    # Without the profiles, `down` leaves their containers running.
    compose --profile "*" down

# Delete the database and the emulator state, then start again.
[confirm("This deletes the local database and everything in the emulator. Continue? [y/N]")]
reset:
    #!/usr/bin/env bash
    set -euo pipefail
    . dev/compose-env.sh
    compose --profile "*" down -v
    {{ quote(just_executable()) }} up

# Create the local AWS resources, tenant, signing key and admin user. Safe to run again.
seed:
    #!/usr/bin/env bash
    set -euo pipefail
    [ -f dev/local.env ] || { echo "dev/local.env is missing: run \`just up\`" >&2; exit 1; }
    # First: it refuses a file that sourcing would echo lines of.
    . dev/compose-env.sh
    set -a
    . dev/local.env
    set +a
    . dev/emulator.env
    dev/preflight.sh emulator
    dev/preflight.sh postgres
    cargo run --locked -p patchfleet-devtool -- seed

# Run the services and the web dev server as containers until Ctrl+C.
# [continue]: without it, `just` fails after Ctrl+C even when the script exits 0.
[continue("SIGHUP", "SIGINT")]
dev:
    exec dev/dev.sh

# Check the app containers: they answer, hold only the secrets they need and refuse real AWS.
dev-check:
    exec dev/dev-check.sh

# Run StackPort, a web console for the emulator, as a container on 127.0.0.1 until Ctrl+C.
# [continue]: without it, `just` fails after Ctrl+C even when the script exits 0.
[continue("SIGHUP", "SIGINT")]
ui:
    exec dev/stackport.sh ui

# Check that StackPort, run as a container, lists the seeded queue and bucket.
ui-check:
    exec dev/stackport.sh check

# Run every test, Rust and web, against the local stack.
test:
    dev/test.sh

# Check that a release build of the agent has no option for plain HTTP.
release-flags:
    exec dev/release-flags.sh

# Run everything CI runs.
check:
    dev/check.sh {{ quote(just_executable()) }}

# Check formatting.
fmt:
    cargo fmt --all --check

# Run clippy on every target and treat warnings as errors.
lint:
    cargo clippy --workspace --all-targets --locked -- -D warnings

# Check advisories, licenses, bans and crate sources.
deny:
    cargo deny check

# Run the tests that need no local services.
# A crate that gains tests needing local services must be added to the first two lines.
test-unit:
    cargo test --locked --workspace --exclude patchfleet-agent --exclude patchfleet-api --exclude patchfleet-db --exclude patchfleet-devtool
    cargo test --locked -p patchfleet-agent -p patchfleet-api -p patchfleet-db -p patchfleet-devtool --lib --bins
    cargo test --locked -p patchfleet-agent -p patchfleet-api -p patchfleet-devtool --test transport --test api_bind --test refuses_non_loopback --test dependency_rules

# `just up` must have given the role patchfleet_app its password.
# The API's start-up tests read the session key from the emulator.
# The agent's enrollment tests start an API in the test process.
# Run the database, API and agent tests against the local stack.
test-db:
    #!/usr/bin/env bash
    set -euo pipefail
    [ -f dev/local.env ] || { echo "dev/local.env is missing: run \`just up\`" >&2; exit 1; }
    # First: it refuses a file that sourcing would echo lines of.
    . dev/compose-env.sh
    set -a
    . dev/local.env
    set +a
    . dev/emulator.env
    dev/preflight.sh emulator
    dev/preflight.sh postgres
    cargo test --locked -p patchfleet-db -p patchfleet-api -p patchfleet-agent

# Run the devtool tests against the local emulator and Postgres.
test-emulator:
    #!/usr/bin/env bash
    set -euo pipefail
    [ -f dev/local.env ] || { echo "dev/local.env is missing: run \`just up\`" >&2; exit 1; }
    # First: it refuses a file that sourcing would echo lines of.
    . dev/compose-env.sh
    set -a
    . dev/local.env
    set +a
    . dev/emulator.env
    dev/preflight.sh emulator
    dev/preflight.sh postgres
    cargo test --locked -p patchfleet-devtool
