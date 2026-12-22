# Compose runs the emulator as this user.
export HOST_UID := `id -u`
export HOST_GID := `id -g`

# Start Postgres and the AWS Emulator.
up:
    dev/up.sh

# Stop the local stack. The database is kept; everything in the emulator is lost.
down:
    docker compose -f dev/compose.yaml down

# Delete the database and the emulator state, then start again.
[confirm("This deletes the local database and everything in the emulator. Continue? [y/N]")]
reset:
    docker compose -f dev/compose.yaml down -v
    {{ quote(just_executable()) }} up

# Check formatting.
fmt:
    cargo fmt --all --check

# Run clippy on every target and treat warnings as errors.
lint:
    cargo clippy --workspace --all-targets -- -D warnings

# Check advisories, licenses, bans and crate sources.
deny:
    cargo deny check

# Run the tests that need no local services.
test-unit:
    cargo test --workspace --exclude patchfleet-db --exclude patchfleet-devtool
    cargo test -p patchfleet-db -p patchfleet-devtool --lib --bins
