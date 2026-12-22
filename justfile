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
