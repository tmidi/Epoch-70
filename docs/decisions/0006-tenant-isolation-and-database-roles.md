# 0006: Tenant isolation and database roles

Date: 2026-12-23

## Status

Accepted and implemented in Milestone 2. Plan decisions P1 to P3.

## Context

Tenants share one database. A query that lacks a `WHERE` on the tenant must not
show another tenant's rows, and some lookups (login, session, enrollment, host)
happen before the tenant is known.

## Decision

- **Only the tables this milestone uses.** `users` and `login_throttle` are
  global. `tenants` and every table with a `tenant_id` have row-level security
  enabled and forced, on `app.tenant_id`, which is set for one transaction.
  Foreign keys between them include the tenant. The `db` crate keeps its pool
  private and hands out tenant-scoped transactions.
- **Services connect as `patchfleet_app`** (`APP_DATABASE_URL`). Only
  `devtool migrate`, `devtool seed` and the tests use the owner's
  `DATABASE_URL`. `Db::connect` refuses a role that is a superuser, bypasses
  row-level security or has the tables' owner among its roles. It checks both the
  login role and the current role, which is more than the plan asked for.
- **Six `SECURITY DEFINER` functions** do what needs no tenant: `login_lookup`,
  `throttle_attempt`, `throttle_forgive`, `session_lookup`, `enroll_host`,
  `host_lookup`. Their owner, `patchfleet_definer`, cannot log in, has no
  `BYPASSRLS`, and has its own policies and column grants on what they touch. So
  they behave the same whether or not the migration owner is a superuser.
- **Migration 0004 limits `patchfleet_app` within a tenant too.** Restrictive
  policies make revocations final and keep nonces for 10 minutes; column grants
  leave IDs and times to the database; checks bound session and token lifetimes
  and a token's uses, and give every audit actor but the system an ID.

## Tests that show it

In `crates/db/tests/`:

- `isolation.rs`: `a_tenant_cannot_reach_another_tenants_rows`,
  `no_tenant_set_returns_zero_rows`,
  `a_tenant_setting_does_not_outlive_its_transaction`
- `catalog.rs`: `every_table_with_a_tenant_id_has_forced_rls_and_a_policy` and,
  with `isolation.rs`'s `every_tenant_table_has_a_fixture`, a new tenant table
  without either fails; `every_other_table_is_a_known_global_table`,
  `foreign_keys_between_tenant_tables_include_tenant_id`,
  `the_app_role_has_exactly_these_table_grants`,
  `the_restrictive_policies_are_exactly_these`,
  `the_definer_role_has_exactly_these_grants`
- `app_role_limits.rs`: tries what migration 0004 forbids
- `identity.rs`: `connecting_as_the_owner_is_refused` and the other
  `connecting_as_` tests, `definer_functions_are_not_executable_by_public`,
  `a_temporary_table_does_not_deceive_a_definer_function`

`crates/api/tests/startup.rs`: `the_api_refuses_the_owner_database_role`.
`crates/devtool/tests/compose_layout.rs`: `only_the_api_gets_the_database_url`.
That the pool is private has no test: it is a `pub(crate)` field.

## Consequences

- Row-level security confines a statement to the tenant that is set. It does not
  stop code that can run its own SQL from setting another tenant
  ([threat model](../threat-model.md)).
- The local owner is a superuser. A run with an owner that is not was done by
  hand only; no test repeats it.
- A new tenant table needs forced row-level security, the policy and a fixture
  before the tests pass; any other new table must be listed as global. A new
  grant must be added to the exact list. A table without grants fails no test.

## Rejected

- Filtering by tenant in the queries alone: one forgotten condition leaks.
- Functions owned by the migration owner: what they may read would depend on
  whether that owner is a superuser.
