# 0003: Integration tests need the local stack

Date: 2026-12-22

## Status

Accepted and implemented. The CI workflow has not been run.

## Context

The milestone requires a Rust test against SQS, S3 and KMS P-256, and tests of
migrations and the seed. A test that is skipped silently looks like a pass.

## Decision

- Some tests in `crates/db` and `crates/devtool` need the local stack: Postgres
  for `db`, the emulator or Postgres for `devtool`. Without it they fail; they
  are not skipped.
- `just test-unit` runs the tests that need no local services.
- `just test` runs preflight checks before any test and fails with a message
  that says to run `just up`. `just check` reaches the same checks at its test
  step, after format and lint.
- CI runs `just up`, then `just check`.
- Tests use unique name prefixes and clean up. A KMS key cannot be deleted at
  once, so it is scheduled for deletion.
- The emulator's embedded mode was rejected (see 0001).

Also: `sqlx` is built without a TLS feature, because the database is
loopback-only for now. **TLS must be enabled before any non-loopback database**
(Milestone 8). Nothing in the code enforces that `DATABASE_URL` is loopback.

## Consequences

- A plain `cargo test` fails on a machine without the running stack.
- The tests use the real protocols of the emulator and Postgres, not mocks.
- They do not test IAM or key policies.
- A crate that gains tests needing services must be added to the `test-unit`
  recipe in the `justfile`.
