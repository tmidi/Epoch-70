# 0003: Integration tests need the local stack

Date: 2026-12-22

## Status

Accepted and implemented. The CI workflow has not been run.

## Context

The milestone requires a Rust test against SQS, S3 and KMS P-256, and tests of
migrations and the seed. A test that is skipped silently looks like a pass.

## Decision

- Tests in `crates/db`, `crates/api`, `crates/agent` and `crates/devtool` need
  the local stack. Without it they fail; they are not skipped. By recipe
  (updated 2026-12-23, Milestone 2):

  | Recipe | Runs | Needs |
  |---|---|---|
  | `just test-unit` | Every test of the crates other than `agent`, `api`, `db` and `devtool`; the unit tests of those four; `agent`'s `transport.rs`, `api`'s `api_bind.rs` and both `refuses_non_loopback.rs`, `devtool`'s `dependency_rules.rs` | No local services |
  | `just test-db` | All tests of `db`, `api` and `agent` | Postgres, migrated by `just up`; for the API's start-up tests, the emulator too |
  | `just test-emulator` | All tests of `devtool` | The emulator and Postgres; `compose_layout.rs` also needs Docker Compose |

  `test-db` and `test-emulator` check for both services before they start. The
  database tests create databases of their own (`pf_test_…`) with the owner's
  URL, and a later run drops them.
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
- A crate that gains tests needing services must be excluded in the `test-unit`
  recipe in the `justfile`, and added to `test-db` or `test-emulator`.
