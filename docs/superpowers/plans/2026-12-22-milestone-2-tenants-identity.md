# Milestone 2: Tenants and Identity Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Tenants with forced row-level security, password login with roles, enrollment tokens, agent enrollment, signed agent requests and an insert-only audit log, each proven by tests that try to break it.

**Architecture:** One migration set creates the tenant tables, two database roles (`patchfleet_app` for the services, `patchfleet_definer` for a few narrow `SECURITY DEFINER` functions) and forced row-level security. The `db` crate hides the pool behind tenant-scoped transactions; every state change and its audit entry are one `db` function. The `protocol` crate holds the request-signing rules that both the API and the agent use, so they cannot drift. The API gains sessions, CSRF, rate limits, role checks, token endpoints, enrollment and a signed-request layer; the agent gains `enroll` and a signed client.

**Tech Stack:** Rust 1.100.1 (edition 2024), `axum` 0.8, `sqlx` 0.9 (runtime queries only), PostgreSQL 19, `p256`, `argon2`, `sha2`, `hmac`, `reqwest` with `rustls`, `just`, Docker Compose.

**Spec:** `docs/spec.md` (sections 2, 4 "Signing keys locally", 5, 6, 8 and Milestone 2 in section 9).

## Global Constraints

From the spec, verbatim; every task's requirements include them.

- "Never claim a check passed without running it. Show the real output."
- "Write tests before or alongside the code. Every security rule in section 6 needs a test that tries to break it."
- "Check current documentation before using a crate, the AWS Emulator or StackPort. Do not rely on remembered APIs. Commit `Cargo.lock`."
- "Do not weaken a rule in section 6 to make a test pass. Stop and ask."
- "Do not add services, frameworks or features that this plan does not name. Propose them."
- "No secrets in Git. No `unsafe` Rust. No `unwrap` or `expect` outside tests and startup."
- "Never connect to a real AWS account before Milestone 8."
- "All IDs are UUIDv7 and all times are UTC `timestamptz`."
- "Every tenant-owned table has a non-null `tenant_id`, and row-level security is both enabled and forced."
- "Services connect as a role that does not own the tables and lacks `BYPASSRLS`."
- "With no tenant set, queries must return zero rows."
- "Host authentication and token redemption happen before the tenant is known. Use narrow `SECURITY DEFINER` functions with a fixed `search_path` that return only what is needed."
- "The `db` crate must not expose a raw connection pool to other crates."
- "Foreign keys between tenant tables include `tenant_id`."
- Section 6, rules 1 to 7 and 16 to 19, as written in the spec. In particular: tokens are "shown once, stored hashed, limited in uses"; requests are "signed over the method, path and query, timestamp, nonce, host ID and SHA-256 of the body"; "The API rejects timestamps more than 5 minutes off, reused nonces, unknown hosts and revoked hosts"; "Release builds must not contain that option" (`allow_insecure_http`); "Hash passwords with Argon2id. Use secure, HTTP-only, same-site session cookies, CSRF protection and login rate limits"; "Write an audit entry in the same transaction as every state-changing action. The application role has no update or delete permission on `audit_log`"; "Never log tokens, keys, cookies, passwords or full request bodies."
- `LocalSigner` "must refuse to load unless `APP_ENV=local`".

From this repository and machine:

- Use `sqlx::query` / `query_as` / `query_scalar` checked at run time. Never the `query!` macros: the services image is built without a database.
- The start-up guard (`crates/appenv`) and `dev/emulator.env` do not change. The `emulator` and `postgres` service definitions in `dev/compose.yaml` do not change.
- Scripts work on Linux and macOS (bash 3.2; no GNU-only flags, no `timeout`, no `ss`).
- This machine runs the owner's other containers: touch nothing outside Compose project `epoch70`; no prune commands; no `sudo`; send signals only to processes you started. `just up` is allowed. `just reset` is allowed when a migration that was already applied has changed (it deletes this project's local database only).
- Never print or commit the contents of `dev/local.env`. No machine-specific address in a committed file.
- New crates: add each to `[workspace.dependencies]` with `default-features = false` and only the features used; run `just deny` and add a license only when it reports one.
- If the permission system denies a command, do not retry it another way: report it.

## Decisions fixed by this plan

These are the builder's calls; Task 8 records them in `docs/decisions/`.

| # | Decision |
|---|---|
| P1 | Milestone 2 creates only the tables it uses: `tenants`, `users`, `memberships`, `sessions`, `login_throttle`, `enrollment_tokens`, `hosts`, `tenant_signing_keys`, `agent_nonces`, `audit_log`. Later milestones add theirs; a catalog test makes a new table without forced RLS, or without an isolation fixture, fail. |
| P2 | Services read `APP_DATABASE_URL` (role `patchfleet_app`). Only `devtool migrate` and `devtool seed` read `DATABASE_URL` (the owner). The API refuses to start when its role is a superuser, has `BYPASSRLS`, or owns a table. |
| P3 | `SECURITY DEFINER` functions are owned by `patchfleet_definer`, a `NOLOGIN` role without `BYPASSRLS` that has its own permissive policy and column grants on exactly the tables it needs. So the functions behave the same whether or not the migration owner is a superuser. |
| P4 | Sessions are rows in Postgres. The cookie `__Host-patchfleet_session` carries 32 random bytes (base64url); the table stores their SHA-256. Attributes: `Secure; HttpOnly; SameSite=Strict; Path=/`. Lifetime 12 hours. |
| P5 | CSRF: every `POST`, `PUT`, `PATCH`, `DELETE` under `/api/v1` except login needs `X-CSRF-Token` = base64url(HMAC-SHA256(session key, `"patchfleet-csrf-v1\0"` + stored session hash)), compared in constant time. The session key is the Secrets Manager secret seeded in Milestone 1 (`patchfleet-local/session-key`, 64 hex characters). |
| P6 | Login rate limit, kept in Postgres: 5 failures per e-mail address and 30 per client address in 15 minutes, then `429` with `Retry-After`. The client address is the socket peer; no forwarded header is trusted. |
| P7 | Enrollment tokens: `pfe_` + base64url of 32 random bytes; stored as SHA-256. Default one use and 24 hours; at most 10,000 uses and 7 days. Every failure to redeem gives the same `401 enrollment_token_invalid`. |
| P8 | Agent request signature: ECDSA P-256 / SHA-256, 64-byte `r‖s`, base64url, over `"patchfleet-request-v1\0"` + `METHOD\npath?query\ntimestamp\nnonce\nhost_id\nhex(sha256(body))`. Enrollment uses the context `"patchfleet-enroll-v1\0"` and an empty host ID, verified with the key in the body. |
| P9 | A minimal `POST /agent/v1/checkin` (records last seen, returns the server time) exists now so that signed requests have a real target. Milestone 3 extends it. Check-ins are not audited. |
| P10 | `POST /api/v1/hosts/{id}/revoke` is built now (admin only) because revoked hosts are in this milestone's criteria. `GET /api/v1/hosts` waits for Milestone 3. |
| P11 | `devtool seed` creates one tenant ("Local development"), its job-signing public key (from the `LocalSigner` key file `dev/keys/local-job-signing.pem`, Git-ignored) and one admin user whose e-mail and generated password are in `dev/local.env`. |
| P12 | `Signer` and `LocalSigner` live in the library of `crates/signer`. `devtool` may depend on it; `api` must not (a test checks the dependency graph). `KmsSigner` and the signing service are Milestone 4. |
| P13 | The OpenAPI document is not generated in this milestone; the error format and cursor pagination are. |
| P14 | Errors are `{"error":{"code":"snake_case","message":"text"}}`. Lists are `{"items":[...],"next_cursor":string|null}` with `?limit=` (1 to 200, default 50) and an opaque `?cursor=`. |

## Review Focus

1. A request that reaches the database with no tenant set, or with another tenant's ID in a path or body: expect zero rows or `404`, never data. (Tasks 1, 2, 4, 5)
2. Two enrollments racing for the last use of a token, and a revoke racing an enrollment: expect exactly `max_uses` hosts, never one more. (Tasks 2, 5)
3. Secrets in logs, audit details or error bodies: password, session cookie, CSRF token, enrollment token, private key. (Tasks 4, 5, 6)
4. A signed request whose bytes differ in any signed part (method, path, query order, timestamp, nonce, host, body), or whose headers are missing, repeated or oversized: expect `401`, with the nonce not consumed. (Tasks 3, 5)
5. An existing developer machine: `dev/local.env` and a database volume from Milestone 1 without the new settings; `just up` must upgrade both without losing the database, and twice must stay harmless. (Tasks 1, 7)

---

### Task 1: Schema, roles and forced row-level security

**Files:**
- Create: `crates/db/migrations/0002_identity_schema.sql`, `crates/db/src/testing.rs`, `crates/db/tests/isolation.rs`, `crates/db/tests/catalog.rs`
- Modify: `crates/db/src/lib.rs`, `crates/db/Cargo.toml`, `crates/db/tests/migrate.rs`, `crates/devtool/src/main.rs`, `dev/up.sh`, `justfile`, `Cargo.toml`, `README.md` (settings table only)

**Interfaces:**
- Consumes: `patchfleet_db::migrate(database_url)` (exists).
- Produces:
  - Roles: `patchfleet_app` (created `NOLOGIN`; `devtool migrate` gives it `LOGIN` and the password) and `patchfleet_definer` (`NOLOGIN`, no `BYPASSRLS`). Role creation tolerates "already exists" and concurrent creation (`duplicate_object`).
  - Tables of P1. Every one except `users`, `login_throttle` and `tenants` has `tenant_id uuid NOT NULL`; `tenants` is isolated on `id`. Primary keys default to `uuidv7()`. Tenant tables have `UNIQUE (tenant_id, id)`, and foreign keys between them are composite on `(tenant_id, …)`.
  - Policy on every tenant table, exactly as the spec writes it: `USING (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid)` with the same `WITH CHECK`, plus `ENABLE` and `FORCE ROW LEVEL SECURITY`.
  - Grants to `patchfleet_app`: only what Tasks 2 to 5 need; on `audit_log` only `SELECT, INSERT`; none on `users` and `login_throttle` (reached through functions only).
  - Columns (names are binding for later tasks): `tenants(id, name, status, created_at)`; `users(id, email UNIQUE (stored lower-case), password_hash, created_at)`; `memberships(tenant_id, user_id, role CHECK in viewer|operator|approver|admin, created_at, PK (tenant_id, user_id))`; `sessions(id, tenant_id, user_id, token_hash bytea UNIQUE, created_at, expires_at)`; `login_throttle(key text PK, window_start, failures)`; `enrollment_tokens(id, tenant_id, token_hash bytea UNIQUE, max_uses, use_count, expires_at, revoked_at, created_by, created_at, CHECK use_count <= max_uses)`; `hosts(id, tenant_id, hostname, os_id, os_version, architecture, public_key bytea UNIQUE, status CHECK in active|revoked, last_seen_at, boot_id, enrolled_with, created_at)`; `tenant_signing_keys(id, tenant_id, public_key bytea, kms_key_ref text NULL, status CHECK in active|retired, created_at)` with at most one `active` per tenant; `agent_nonces(tenant_id, host_id, nonce bytea, seen_at, PK (tenant_id, host_id, nonce))`; `audit_log(id, tenant_id, actor_type CHECK in user|host|enrollment_token|system, actor_id uuid NULL, action, target_type, target_id uuid NULL, details jsonb, created_at)`.
  - `patchfleet_db::set_app_role_password(owner_url, password) -> Result<(), DbError>`; `devtool migrate` calls it after migrating, with `APP_DATABASE_PASSWORD`.
  - `patchfleet_db::testing` (behind the crate feature `testing`): `TestDatabase::shared() -> &'static TestDatabase` (one database `pf_test_<pid>_<hex>` per test process, created and migrated through `DATABASE_URL`; leftover `pf_test_*` databases without connections are dropped first), `.owner_url()`, `.app_url()`. Tests isolate themselves by creating their own tenants.
  - `dev/local.env` gains `APP_DATABASE_PASSWORD` and `APP_DATABASE_URL=postgres://patchfleet_app:<password>@127.0.0.1:5432/patchfleet`. `just up` adds them to an existing file that lacks them (mode stays 600, other lines untouched). `just test-db`, `just test-emulator` and `dev/test.sh` already export the file.

- [ ] **Step 1: Write the failing tests** (connect as `patchfleet_app` through `TestDatabase`, set up rows as the owner)

`crates/db/tests/catalog.rs`:
- `every_table_with_a_tenant_id_has_forced_rls_and_a_policy`: from `pg_class`/`pg_policies`, for each table in `public` with a `tenant_id` column (and `tenants`): `relrowsecurity` and `relforcerowsecurity` are true, `tenant_id` is `NOT NULL`, and a policy exists whose `qual` and `with_check` both mention `app.tenant_id`.
- `every_other_table_is_a_known_global_table`: tables without `tenant_id` are exactly `users`, `login_throttle`, `tenants`, `_sqlx_migrations`.
- `foreign_keys_between_tenant_tables_include_tenant_id`: every foreign key whose both ends are tenant tables has `tenant_id` among its columns.
- `the_app_role_cannot_bypass_rls_and_owns_nothing`: `rolsuper`, `rolbypassrls`, `rolcreaterole`, `rolcreatedb` are false for `patchfleet_app` and `patchfleet_definer`; neither owns a table in `public`; `patchfleet_definer` cannot log in.
- `the_app_role_cannot_change_the_audit_log`: `UPDATE`, `DELETE` and `TRUNCATE` on `audit_log` each fail with SQLSTATE `42501`, with the row's tenant set.
- `ids_are_uuid_v7`: a row inserted with the default ID has version nibble 7.

`crates/db/tests/isolation.rs`:
- A fixture table in the test maps **every** tenant table name to SQL that inserts one valid row for a given tenant. `every_tenant_table_has_a_fixture` compares that map with the catalog and fails on a table with no fixture.
- For every tenant table (one test that loops and names the table in each failure message): with tenant A set, `SELECT` returns none of B's rows; `INSERT` of a row with B's `tenant_id` fails (`42501`); `UPDATE` and `DELETE` aimed at B's row affect 0 rows and B's row is unchanged; `UPDATE` that moves A's own row to B's `tenant_id` fails.
- `no_tenant_set_returns_zero_rows`: with no `set_config`, and with `app.tenant_id` set to the empty string, `SELECT count(*)` is 0 on every tenant table and an `INSERT` fails.
- `a_tenant_setting_does_not_outlive_its_transaction`: after commit, the same pooled connection sees zero rows.

- [ ] **Step 2: Run them and see them fail**

Run: `just test-db` — expected: the new tests fail (tables do not exist).

- [ ] **Step 3: Write `0002_identity_schema.sql`, `testing.rs`, `set_app_role_password`, and the `just up` / `devtool migrate` changes**

`set_app_role_password` accepts only `[0-9a-f]{32,128}` and never puts the password in an error. `just up` on a machine with a Milestone 1 `dev/local.env` and volume must end with a working `patchfleet_app` login.

- [ ] **Step 4: Run the tests and the recipes**

Run: `just test-db` (all pass); `just up` twice (second: `applied 0 migrations`, nothing recreated); `psql`-free check that the app role logs in: a test `the_app_role_logs_in_with_the_configured_password` in `migrate.rs`; `just check` (exit 0).

- [ ] **Step 5: Commit** (`feat(db): identity schema, database roles and forced row-level security`)

---

### Task 2: The `db` crate's identity operations

**Files:**
- Create: `crates/db/migrations/0003_identity_functions.sql`, `crates/db/src/{ids.rs,tenant.rs,provision.rs,users.rs,sessions.rs,tokens.rs,hosts.rs,audit.rs}`, `crates/db/tests/{identity.rs,tokens.rs,hosts.rs,audit.rs}`
- Modify: `crates/db/src/lib.rs`, `crates/db/Cargo.toml`, `Cargo.toml`

**Interfaces:**
- Consumes: Task 1's tables, roles and `testing` module.
- Produces (all in `patchfleet_db`; no function returns or accepts a `sqlx` pool, connection or transaction type):
  - IDs: `TenantId`, `UserId`, `SessionId`, `TokenId`, `HostId`, `SigningKeyId`, `AuditId` — newtypes over `uuid::Uuid` with `Display`, `FromStr`, `serde`.
  - `Role { Viewer, Operator, Approver, Admin }` with `as_str` / `FromStr`.
  - `Db::connect(app_database_url: &str) -> Result<Db, DbError>`: fails with `DbError::PrivilegedRole` when the role is a superuser, has `BYPASSRLS`, or owns a table in `public`. `Db: Clone`.
  - `Db::begin(&self, tenant: TenantId) -> Result<TenantTx, DbError>`: opens a transaction and runs `SELECT set_config('app.tenant_id', $1, true)`. `TenantTx::commit(self)`. Dropping without commit rolls back.
  - `Actor { User(UserId), Host(HostId), EnrollmentToken(TokenId), System }`.
  - Before the tenant is known (methods on `Db`, each backed by one `SECURITY DEFINER` function owned by `patchfleet_definer`, `SET search_path = pg_catalog, public`, `REVOKE ALL … FROM PUBLIC`, `GRANT EXECUTE` to `patchfleet_app` only):
    - `login_lookup(email: &str) -> Option<LoginUser { user_id, password_hash, memberships: Vec<(TenantId, String /*tenant name*/, Role)> }>` (active tenants only)
    - `throttle_blocked(keys: &[String], limit_per_key: &[u32], window: Duration) -> Option<Duration /*retry after*/>`, `throttle_record_failure(keys)`, `throttle_clear(key)`
    - `session_lookup(token_hash: &[u8; 32]) -> Option<SessionInfo { session_id, tenant_id, user_id, role, expires_at }>` (unexpired only; role read from the current membership, so a removed member loses access at once)
    - `enroll_host(token_hash: &[u8; 32], new: NewHost { public_key, hostname, os_id, os_version, architecture }) -> Result<Enrolled { host_id, tenant_id, signing_key_id, signing_public_key }, EnrollError { TokenInvalid, NoSigningKey, DuplicateKey }>`: one function, one transaction: the conditional `UPDATE … SET use_count = use_count + 1 WHERE token_hash = $1 AND revoked_at IS NULL AND expires_at > now() AND use_count < max_uses RETURNING`, the host insert, and the `host.enrolled` audit entry with actor `enrollment_token`.
    - `host_lookup(host_id: HostId) -> Option<HostAuth { tenant_id, public_key, status }>`
  - With a tenant (`&mut TenantTx`); each mutating function writes its audit entry itself, in the same transaction:
    - `sessions::create(tx, user, token_hash, expires_at) -> SessionId` (`session.created`), `sessions::delete(tx, session_id, actor)` (`session.deleted`)
    - `tokens::create(tx, actor: UserId, token_hash, max_uses, expires_at) -> TokenRow` (`enrollment_token.created`), `tokens::list(tx, page: Page) -> Paged<TokenRow>`, `tokens::revoke(tx, actor, id) -> RevokeOutcome { Revoked, AlreadyRevoked, NotFound }` (`enrollment_token.revoked`, only on a change). `TokenRow` has no hash.
    - `hosts::revoke(tx, actor, id) -> RevokeOutcome` (`host.revoked`), `hosts::touch(tx, id)` (sets `last_seen_at`, no audit), `hosts::record_nonce(tx, host, nonce: &[u8], keep: Duration) -> NonceOutcome { Fresh, Replayed }` (also deletes that host's nonces older than `keep`)
    - `audit::list(tx, page) -> Paged<AuditRow>` (newest first)
    - `Page { limit: u32, after: Option<Uuid> }`, `Paged<T> { items: Vec<T>, next: Option<Uuid> }`
  - `provision` (takes the **owner** URL; for `devtool seed` and tests only): `Provisioner::connect(owner_url)`, `.create_tenant(name) -> TenantId`, `.find_tenant_by_name`, `.create_user(email, password_hash) -> UserId`, `.find_user_by_email`, `.add_membership(tenant, user, role)`, `.add_signing_key(tenant, public_key, kms_key_ref: Option<&str>) -> SigningKeyId`, `.active_signing_key(tenant)`. Each works under forced RLS (it sets the tenant itself) and writes an audit entry with actor `system`.

- [ ] **Step 1: Write the failing tests**

`identity.rs`: `connecting_as_the_owner_is_refused` (`Db::connect(owner_url)` → `PrivilegedRole`); `login_lookup_finds_a_user_whatever_the_case_of_the_address`; `login_lookup_of_an_unknown_address_is_none`; `login_lookup_skips_suspended_tenants`; `the_app_role_cannot_read_users_directly` (`42501`); `session_lookup_ignores_expired_sessions`; `session_lookup_follows_a_role_change`; `a_deleted_session_is_gone`; throttle: `the_sixth_failure_in_the_window_blocks`, `a_new_window_unblocks`, `clearing_a_key_unblocks`; `definer_functions_are_not_executable_by_public` (catalog: every `prosecdef` function in `public` has a fixed `search_path` in `proconfig`, is owned by `patchfleet_definer`, and `PUBLIC` lacks `EXECUTE`).

`tokens.rs`: `a_valid_token_enrolls_a_host`; `an_expired_token_fails`; `an_exhausted_token_fails` (`max_uses = 2`: third fails, `use_count` stays 2); `a_revoked_token_fails`; `an_unknown_token_fails`; `a_failed_enrollment_leaves_no_host_and_no_use` (duplicate public key: `use_count` unchanged); `two_simultaneous_uses_of_a_single_use_token_enroll_exactly_one_host` (two tasks released by a `tokio::sync::Barrier`, repeated 50 times: exactly one `Ok`, one `TokenInvalid`, one host row, `use_count = 1`); `sixteen_racers_for_three_uses_enroll_exactly_three`; `a_tenant_without_a_signing_key_cannot_enroll`; `listing_tokens_never_shows_another_tenant`; `revoking_another_tenants_token_is_not_found`; `list_pages_do_not_repeat_or_skip`.

`hosts.rs`: `host_lookup_returns_only_what_authentication_needs`; `a_revoked_host_is_reported_revoked`; `revoking_another_tenants_host_is_not_found`; `a_nonce_is_fresh_once_and_then_replayed`; `the_same_nonce_from_two_hosts_is_fresh_for_each`; `old_nonces_are_removed`.

`audit.rs`: for each mutating function, `it_writes_exactly_one_audit_entry` with the expected `action`, actor and target; `a_rolled_back_change_leaves_no_audit_entry`; `a_repeated_revoke_writes_no_second_entry`; `audit_details_never_hold_a_token_hash_or_password_hash`; `audit_list_is_newest_first_and_tenant_scoped`.

- [ ] **Step 2: Run them and see them fail** — `just test-db`

- [ ] **Step 3: Implement `0003_identity_functions.sql` and the modules above**

- [ ] **Step 4: Run** `just test-db` (all pass, the race tests included) and `just check` (exit 0)

- [ ] **Step 5: Commit** (`feat(db): tenant-scoped transactions and identity operations with audit entries`)

---

### Task 3: Request signing in `protocol`; `Signer` and `LocalSigner`

**Files:**
- Create: `crates/protocol/src/{request.rs,enroll.rs,encoding.rs}`, `crates/signer/src/lib.rs`, `crates/signer/src/local.rs`, `crates/signer/tests/contract.rs`, `crates/devtool/tests/dependency_rules.rs`
- Modify: `crates/protocol/src/lib.rs`, `crates/protocol/Cargo.toml`, `crates/signer/Cargo.toml`, `Cargo.toml`

**Interfaces:**
- Produces in `patchfleet_protocol` (no dependency on `appenv`, `sqlx`, `axum` or any AWS crate):
  - `PROTOCOL_VERSION: u32 = 1`; `SUPPORTED_PROTOCOL_VERSIONS: &[u32] = &[1]`
  - Headers: `HEADER_HOST = "x-patchfleet-host"`, `HEADER_TIMESTAMP = "x-patchfleet-timestamp"`, `HEADER_NONCE = "x-patchfleet-nonce"`, `HEADER_SIGNATURE = "x-patchfleet-signature"`
  - `MAX_CLOCK_SKEW_SECONDS: i64 = 300`; `NONCE_BYTES: usize = 16`
  - `enum Context { Request, Enroll }` → `b"patchfleet-request-v1\0"` / `b"patchfleet-enroll-v1\0"`
  - `struct SignedParts<'a> { method: &'a str, path_and_query: &'a str, timestamp: i64, nonce: &'a [u8], host_id: Option<uuid::Uuid>, body: &'a [u8] }`
  - `fn signing_input(context: Context, parts: &SignedParts) -> Vec<u8>` (layout of P8; method upper-case; nonce as base64url; host ID hyphenated lower-case or empty)
  - `fn sign(key: &p256::ecdsa::SigningKey, context, parts) -> [u8; 64]`; `fn verify(key: &p256::ecdsa::VerifyingKey, context, parts, signature: &[u8]) -> Result<(), VerifyError>` (rejects any length but 64 and high-S signatures if the crate's verifier does not already)
  - `fn timestamp_in_window(timestamp: i64, now: i64) -> bool`
  - `encoding::{b64url_encode, b64url_decode}` (no padding; decode rejects padding and non-canonical input); `public_key_to_sec1(&VerifyingKey) -> [u8; 65]`, `public_key_from_sec1(&[u8]) -> Result<VerifyingKey, _>` (uncompressed only)
  - `enroll::{EnrollRequest { protocol_version, token, public_key, hostname, os: OsInfo { id, version_id }, architecture }, EnrollResponse { host_id, tenant_id, job_signing_key: JobSigningKey { id, public_key }, server_time }, CheckinRequest { protocol_version }, CheckinResponse { server_time, protocol_version }}` — `serde`, `deny_unknown_fields` on requests; `EnrollRequest::validate()` (hostname 1 to 253 characters of `[A-Za-z0-9.-]`, `os.id` in `ubuntu|debian`, `architecture` in `x86_64|aarch64`, token at most 128 characters). `Debug` for `EnrollRequest` redacts the token.
- Produces in `patchfleet_signer` (library; the binary stays as it is):
  - `trait Signer { fn key_id(&self) -> &str; fn public_key_sec1(&self) -> [u8; 65]; fn sign(&self, message: &[u8]) -> impl Future<Output = Result<Vec<u8> /*DER*/, SignError>> + Send; }`
  - `LocalSigner::load_or_generate(path: &Path, app_env: AppEnv) -> Result<LocalSigner, LocalSignerError>`: `Err(NotLocal)` unless `AppEnv::Local`, before touching the file; creates the file with mode 0600 (`create_new`) holding a PKCS#8 PEM key; refuses an existing file that is group- or world-readable.
  - `pub fn contract_suite<S: Signer>(signer: &S)` (async): the signature is DER, verifies with `public_key_sec1()` over the message, differs per message, and fails for an altered message. Milestone 4 runs it for `KmsSigner`.

- [ ] **Step 1: Write the failing tests**

`protocol` unit tests: `a_signature_verifies_over_the_same_parts`; one test per signed part — `changing_the_{method,path,query,timestamp,nonce,host,body}_breaks_the_signature`; `a_request_signature_does_not_verify_as_an_enrollment` (context separation); `the_signing_input_matches_a_fixed_vector` (a literal expected byte string for one input); `a_signature_of_the_wrong_length_is_refused`; `a_signature_by_another_key_is_refused`; `timestamps_300_seconds_off_pass_and_301_fail` (both directions); `base64url_with_padding_or_stray_bits_is_refused`; `a_compressed_public_key_is_refused`; `an_enroll_request_with_an_unknown_field_is_refused`; `hostnames_with_shell_or_path_characters_are_refused`; `debug_output_never_shows_the_token`.

`signer/tests/contract.rs`: `local_signer_passes_the_contract`; `local_signer_refuses_to_load_outside_local` (file not created); `the_key_file_is_private` (mode 0600); `a_world_readable_key_file_is_refused`; `loading_twice_gives_the_same_key`.

`devtool/tests/dependency_rules.rs` (reads `cargo metadata --locked --format-version 1`): `the_api_cannot_sign` (`patchfleet-api`'s resolved dependencies contain neither `patchfleet-signer` nor `aws-sdk-kms`); `protocol_has_no_server_dependencies` (`patchfleet-protocol` depends on none of `patchfleet-appenv`, `sqlx`, `axum`, `aws-config`).

- [ ] **Step 2: Run** `cargo test --locked -p patchfleet-protocol -p patchfleet-signer` and the new devtool test — expected: fail to compile / fail
- [ ] **Step 3: Implement**
- [ ] **Step 4: Run** the same commands (pass), then `just check` (exit 0). Add both crates' tests to whichever `just test-unit` line fits (neither needs local services).
- [ ] **Step 5: Commit** (`feat(protocol,signer): signed request format, enrollment messages and LocalSigner`)

---

### Task 4: API — sessions, CSRF, rate limits, roles, tokens, audit log

**Files:**
- Create: `crates/api/src/{state.rs,error.rs,config.rs,password.rs,session.rs,csrf.rs,authz.rs,pagination.rs}`, `crates/api/src/routes/{mod.rs,session.rs,enrollment_tokens.rs,audit_log.rs}`, `crates/api/tests/{support/mod.rs,login.rs,csrf.rs,roles.rs,enrollment_tokens.rs,audit_log.rs,log_secrecy.rs,startup.rs}`
- Modify: `crates/api/src/{lib.rs,main.rs}`, `crates/api/Cargo.toml`, `Cargo.toml`, `dev/compose.yaml` (the `api` service's `environment` only), `dev/compose-env.sh`, `dev/dev-check.sh`, `crates/devtool/tests/compose_layout.rs`, `justfile`

**Interfaces:**
- Consumes: Task 2's `Db`, `TenantTx`, `Role`, `login_lookup`, throttle functions, `session_lookup`, `sessions`, `tokens`, `audit`, `provision` (tests).
- Produces:
  - `patchfleet_api::AppState::new(db: Db, session_key: [u8; 32]) -> AppState`; `patchfleet_api::router(state: AppState) -> Router` (serve it with `into_make_service_with_connect_info::<SocketAddr>()`); `/healthz` stays and needs no state.
  - `patchfleet_api::password::{hash(password) -> Result<String, _>, verify(password, phc) -> bool}`: Argon2id, 19 MiB memory, 2 iterations, 1 lane, PHC string; both run on `spawn_blocking`; `verify` against a fixed dummy hash when the user is unknown.
  - `main`: after the guard, reads `APP_DATABASE_URL` and `SESSION_KEY_SECRET_ID`, fetches that secret from Secrets Manager (64 hex characters → 32 bytes), connects, serves. Each failure is one line on stderr and exit 1, without the URL or the secret; a missing secret says to run `just up`.
  - Compose: `api` gets `APP_DATABASE_URL: postgres://patchfleet_app:${APP_DATABASE_PASSWORD}@postgres:5432/patchfleet` and `SESSION_KEY_SECRET_ID: patchfleet-local/session-key`; `dev/compose-env.sh` exports `APP_DATABASE_PASSWORD` from `dev/local.env` under its existing rules (hex only). `worker`, `signer`, `web` and `stackport` get nothing new.
  - Routes (P4 to P7, P14):
    - `POST /api/v1/session` `{email, password, tenant_id?}` → `200 {csrf_token, expires_at, user:{id,email}, tenant:{id,name}, role}` + cookie. Wrong password, unknown user, no membership, suspended tenant → the same `401 invalid_credentials`. Several memberships and no `tenant_id` → `400 tenant_required` (only after the password matched). Blocked → `429 rate_limited` + `Retry-After`, without checking the password. Body must be `application/json`, at most 4 KiB.
    - `DELETE /api/v1/session` → `204`, cookie cleared.
    - `GET /api/v1/enrollment-tokens` (admin) → list; `POST` (admin) `{max_uses?, expires_in_seconds?}` → `201 {id, token, max_uses, expires_at}`; `DELETE /api/v1/enrollment-tokens/{id}` (admin) → `204`, or `404`.
    - `GET /api/v1/audit-log` (every role) → list.
  - `authz::Permission { ReadAuditLog, ManageEnrollmentTokens, RevokeHost }` and `Role::allows(Permission)` — the single place where roles map to permissions.
  - An extractor `CurrentSession { session_id, tenant_id, user_id, role }` that reads the cookie, looks the session up, and for unsafe methods checks `X-CSRF-Token`; failures: `401 unauthenticated`, `403 csrf_failed`, `403 forbidden`.
  - `crates/api/tests/support`: `TestApp::new()` (shared `TestDatabase`, fixed test session key) with `.tenant_with_users()` → a tenant, a signing key and one user per role with known passwords; `.login(email, password) -> Session { cookie, csrf }`; `.request(...)`.

- [ ] **Step 1: Write the failing tests**

`login.rs`: `a_correct_password_opens_a_session` (cookie has `Secure`, `HttpOnly`, `SameSite=Strict`, `Path=/`, name `__Host-patchfleet_session`, no `Domain`); `the_database_stores_a_hash_not_the_cookie_value`; `passwords_are_stored_as_argon2id` (PHC starts `$argon2id$`); `a_wrong_password_an_unknown_user_and_a_user_without_membership_look_the_same` (status and body equal); `the_sixth_wrong_password_is_rate_limited_even_if_correct`; `a_success_clears_the_count`; `many_addresses_from_one_client_are_rate_limited`; `logging_out_ends_the_session` (cookie reuse → `401`); `an_expired_session_is_refused`; `a_user_with_two_tenants_must_choose` and `can_only_enter_a_tenant_they_belong_to`; `a_form_encoded_login_is_refused`.

`csrf.rs`: for each unsafe route, `without_the_header_it_is_refused` (`403 csrf_failed`, nothing changed, no audit entry); `with_another_sessions_token_it_is_refused`; `safe_methods_need_no_token`.

`roles.rs`: a table of (role, method, path) → allowed or `403`, covering every route of this task for all four roles; `no_cookie_is_401_on_every_protected_route`.

`enrollment_tokens.rs`: `the_token_is_shown_once` (not in the list, and neither the token nor its hash is in any column but `token_hash`); `defaults_are_one_use_and_24_hours`; `limits_are_enforced` (0 uses, 10,001 uses, 59 s, 7 days + 1 s → `400`); `one_tenant_cannot_list_or_revoke_anothers_token` (`404`); `revoking_twice_is_204_with_one_audit_entry`; `pagination_walks_every_token_once`; `a_bad_cursor_or_limit_is_400`.

`audit_log.rs`: each state-changing route `writes_one_audit_entry_with_the_actor`; `one_tenant_never_sees_anothers_entries`; `entries_are_newest_first`.

`log_secrecy.rs`: with a capturing `tracing` writer at `TRACE`, run login (right and wrong password), token creation, logout: the captured text contains none of the password, the cookie value, the CSRF token, the enrollment token, the session key (hex) — and the test first proves the capture works by finding a known harmless line.

`startup.rs` (runs the binary): `the_api_refuses_the_owner_database_role` (exit 1, message names the reason, no URL); `a_missing_app_database_url_is_one_line`; existing `refuses_non_loopback` still passes.

`compose_layout.rs`: change `service_environment_matches_emulator_env` so that `api` has exactly the emulator variables plus `API_BIND`, `APP_DATABASE_URL`, `SESSION_KEY_SECRET_ID`, and `worker`/`signer` exactly the emulator variables; add `only_the_api_gets_the_database_url`; add `a_bad_app_database_password_is_refused` (one stderr line).

- [ ] **Step 2: Run them and see them fail** — `just test`
- [ ] **Step 3: Implement**
- [ ] **Step 4: `dev/dev-check.sh`**: add one check — `POST /api/v1/session` with a made-up address answers `401` and a JSON `invalid_credentials` body (this proves the container reaches Postgres as `patchfleet_app` and loaded the session key). The api container's variables must not contain `POSTGRES_PASSWORD`.
- [ ] **Step 5: Run** `just up`, `just check` (exit 0), then `just dev` in the background: `/healthz` 200, the login check by hand with `curl`, Ctrl+C to the process group → exit 0, nothing left.
- [ ] **Step 6: Commit** (`feat(api): sessions, CSRF, login rate limits, roles, enrollment tokens and audit log`)

---

### Task 5: API — enrollment, signed agent requests, host revocation

**Files:**
- Create: `crates/api/src/agent_auth.rs`, `crates/api/src/routes/{agent.rs,hosts.rs}`, `crates/api/tests/{enroll.rs,agent_requests.rs,hosts.rs}`
- Modify: `crates/api/src/routes/mod.rs`, `crates/api/src/authz.rs`, `crates/api/tests/support/mod.rs`, `crates/api/tests/{roles.rs,csrf.rs,audit_log.rs,log_secrecy.rs}`, `crates/api/Cargo.toml`

**Interfaces:**
- Consumes: Task 2 (`enroll_host`, `host_lookup`, `hosts::{revoke,touch,record_nonce}`), Task 3 (`protocol`), Task 4 (state, errors, session extractor, test support).
- Produces:
  - `POST /agent/v1/enroll`: body `EnrollRequest` (at most 16 KiB) with headers timestamp, nonce, signature; verified with `Context::Enroll`, no host ID, the key from the body. Order: size → JSON and `validate()` → protocol version → timestamp window → signature → `enroll_host`. → `201 EnrollResponse`. Any token failure → `401 enrollment_token_invalid`; bad signature or timestamp → `401 agent_auth_failed`; unsupported version → `400 unsupported_protocol`; duplicate key → `409 conflict`.
  - `agent_auth::VerifiedAgent { host_id, tenant_id, body: Bytes }`: an extractor for every other `/agent/v1` route. Order: the four headers present, single-valued and well-formed (nonce exactly 16 bytes, timestamp an integer) → timestamp window → `host_lookup` → status `active` → signature over the exact received bytes (`Context::Request`, path and query as received) → `record_nonce` (keep 10 minutes) → `Fresh`. Every failure is `401 agent_auth_failed` with the same body; the reason goes to the log with the host ID only. Bodies above 64 KiB → `413 payload_too_large`.
  - `POST /agent/v1/checkin` (`CheckinRequest`) → `200 CheckinResponse`, sets `last_seen_at`.
  - `POST /api/v1/hosts/{id}/revoke` (admin, CSRF) → `204`; unknown or another tenant's → `404`.
  - Test support: `TestAgent { host_id, key }` with `.enroll(app, token)` and `.signed(method, path, body) -> Request` plus ways to tamper with one part after signing.

- [ ] **Step 1: Write the failing tests**

`enroll.rs`: `a_valid_token_and_proof_enroll_a_host` (response carries the tenant's active job-signing key; the host row has the hostname, OS, architecture, key); `an_expired_an_exhausted_a_revoked_and_an_unknown_token_all_fail_the_same_way`; `a_signature_by_another_key_fails_and_uses_no_token_use`; `a_late_enrollment_request_fails`; `two_simultaneous_requests_with_a_single_use_token_enroll_exactly_one_host` (through the router, barrier-released, 25 rounds); `the_token_of_tenant_a_never_enrolls_into_tenant_b`; `an_unsupported_protocol_version_is_refused`; `enrollment_writes_one_audit_entry_and_no_token_in_it`; `an_oversized_body_is_refused`.

`agent_requests.rs`: `a_signed_checkin_succeeds_and_records_last_seen`; one test per altered part — `an_altered_{method,path,query,timestamp,nonce,host_header,body}_fails`; `a_replayed_request_fails` (same bytes twice: `200` then `401`); `a_request_301_seconds_old_fails` and `301_seconds_ahead_fails`, `299_passes`; `an_unknown_host_fails`; `a_revoked_host_fails` (enroll, revoke through the user route, then check in); `a_request_signed_by_another_hosts_key_fails`; `a_failed_request_does_not_consume_its_nonce` (bad signature, then the correctly signed request with that nonce passes); `missing_repeated_or_malformed_headers_fail`; `every_failure_has_the_same_status_and_body`; `an_enrollment_signature_is_not_a_request_signature`; `host_a_cannot_act_as_host_b_of_another_tenant`.

`hosts.rs`: `an_admin_revokes_a_host`; `revoking_another_tenants_host_is_404`; `revoking_twice_writes_one_audit_entry`.

Extend `roles.rs` (revoke route, four roles), `csrf.rs` (revoke route), `audit_log.rs` (`host.enrolled`, `host.revoked`), `log_secrecy.rs` (an enrollment and a check-in: no enrollment token, no signature, no body in the log).

- [ ] **Step 2: Run them and see them fail** — `just test`
- [ ] **Step 3: Implement**
- [ ] **Step 4: Run** `just check` (exit 0)
- [ ] **Step 5: Commit** (`feat(api): agent enrollment, signed agent requests and host revocation`)

---

### Task 6: Agent — `enroll` and the signed client

**Files:**
- Create: `crates/agent/src/{main.rs,cli.rs,enroll.rs,client.rs,state.rs,transport.rs}`, `crates/agent/tests/{enroll.rs,transport.rs}`, `dev/release-flags.sh`
- Modify: `crates/agent/src/lib.rs`, `crates/agent/Cargo.toml`, `Cargo.toml`, `deny.toml` (only if `just deny` reports a license), `justfile`, `dev/check.sh`, `.gitignore`

**Interfaces:**
- Consumes: Task 3 (`protocol`), Task 5 (the API, as a dev-dependency for an in-process server on `127.0.0.1:0`).
- Produces:
  - `patchfleet-agent enroll --server <url> --state-dir <dir> [--token-file <path>]`; without `--token-file` the token is read from standard input. The token is never accepted as an argument. Debug builds only: `--allow-insecure-http`.
  - `transport::check_server_url(url, allow_insecure_http: bool) -> Result<Url, TransportError>`: `https` always passes; `http` passes only when `allow_insecure_http`; the parameter, the flag and the word `allow_insecure_http` exist only under `#[cfg(debug_assertions)]`.
  - `state::StateDir`: `host_key.pem` (PKCS#8, mode 0600, `create_new`: an existing key is never overwritten, and `enroll` on an enrolled directory fails), `host.json` (`host_id`, `tenant_id`, `server`), `tenant_signing_key.pem` (public). The directory is created with mode 0700.
  - `enroll::enroll(server, token, state_dir, identity: HostIdentity) -> Result<EnrollResponse, EnrollError>`: generates the key locally with the OS random source, signs the request (`Context::Enroll`), and writes the state only after a `201`. A failed enrollment leaves no key behind.
  - `client::AgentClient::from_state(state_dir)` with `.checkin() -> Result<CheckinResponse, ClientError>`: signs every request (`Context::Request`, fresh 16-byte nonce, current time).
  - `HostIdentity::detect()` reads the hostname, `/etc/os-release` (`ID`, `VERSION_ID`) and the architecture; nothing else.
  - `just release-flags` → `dev/release-flags.sh`: builds `patchfleet-agent` with `--release --locked`, then fails if the binary contains the bytes `allow_insecure_http` or `allow-insecure-http`, or if `enroll --allow-insecure-http` is not rejected as an unknown option. `dev/check.sh` runs it after `just test`.

- [ ] **Step 1: Write the failing tests**

`transport.rs`: `https_is_accepted`; `http_is_refused_without_the_setting`; `http_is_accepted_with_the_setting_in_a_debug_build`; `other_schemes_are_refused`.

`enroll.rs` (in-process API on a loopback port, shared `TestDatabase`): `enroll_writes_the_key_host_id_and_tenant_key`; `the_private_key_never_appears_in_the_request` (the server side records the bodies it saw); `the_key_file_is_private_and_the_directory_too`; `a_refused_token_leaves_no_key_file`; `enrolling_twice_into_one_directory_is_refused`; `the_token_is_not_accepted_as_an_argument` (runs the binary with a stray positional token: usage error); `a_signed_checkin_after_enrollment_succeeds`; `two_checkins_use_different_nonces`; `the_binary_enrolls_end_to_end` (runs `patchfleet-agent enroll --allow-insecure-http` with the token on standard input); `an_http_server_url_is_refused_without_the_flag`.

- [ ] **Step 2: Run them and see them fail** — `just test`
- [ ] **Step 3: Implement** (check the current `reqwest` documentation for its `rustls` features; no `native-tls`, no OpenSSL — `deny.toml` bans them)
- [ ] **Step 4: Run** `just release-flags` (passes; then prove it can fail: temporarily remove one `cfg`, see it fail, restore) and `just check` (exit 0)
- [ ] **Step 5: Commit** (`feat(agent): enroll command, signed client and TLS-only transport`)

---

### Task 7: Seed — local tenant, signing key and admin user

**Files:**
- Create: `crates/devtool/src/identity.rs`, `crates/devtool/tests/seed_identity.rs`
- Modify: `crates/devtool/src/{main.rs,lib.rs}`, `crates/devtool/Cargo.toml`, `dev/up.sh`, `dev/compose-env.sh` (only if a new setting must pass its form check), `.gitignore`, `.dockerignore`, `README.md`

**Interfaces:**
- Consumes: Task 2 (`provision`), Task 3 (`LocalSigner`), Task 4 (`password::hash`).
- Produces:
  - `dev/local.env` gains `DEV_ADMIN_EMAIL=admin@patchfleet.test` and `DEV_ADMIN_PASSWORD=<32 hex characters>`; `just up` adds them to an existing file that lacks them.
  - `devtool seed`, after the AWS resources, prints one `created` or `exists` line each for: `tenant Local development`, `signing key dev/keys/local-job-signing.pem`, `user admin@patchfleet.test`. An existing user's password is never changed; an existing tenant key is never replaced. The password is never printed.
  - `dev/keys/` is Git-ignored and excluded from every build context.

- [ ] **Step 1: Write the failing tests** (`seed_identity.rs`, against a `TestDatabase`): `the_first_seed_creates_the_tenant_key_and_admin`; `a_second_seed_changes_nothing` (same IDs, same password hash, same public key); `the_admin_can_log_in_through_the_api_with_the_configured_password` (builds the API router in-process); `the_stored_public_key_matches_the_key_file`; `seed_output_never_contains_the_password`; `seeding_outside_local_is_refused_before_the_key_file_is_touched`; extend `compose_layout.rs` `build_contexts_exclude_secrets` with `dev/keys`.
- [ ] **Step 2: Run them and see them fail** — `just test-emulator`
- [ ] **Step 3: Implement**
- [ ] **Step 4: Run** `just up` twice (second run: every line `exists`, `applied 0 migrations`, containers not restarted); then `just dev` in the background and log in with `curl` as the seeded admin (the cookie is `Secure`, so pass it back explicitly with `-H 'Cookie: …'`), create an enrollment token, enroll with `cargo run -p patchfleet-agent -- enroll --allow-insecure-http --server http://127.0.0.1:3000 --state-dir <scratch dir>`, read the audit log; Ctrl+C. Then `just check` (exit 0). README: the new settings, how to log in locally, where the key file is.
- [ ] **Step 5: Commit** (`feat(devtool): seed a local tenant, its signing key and an admin user`)

---

### Task 8: Decisions, threat model, README

**Files:**
- Create: `docs/decisions/0006-tenant-isolation-and-database-roles.md`, `docs/decisions/0007-sessions-csrf-and-login-limits.md`, `docs/decisions/0008-enrollment-and-signed-agent-requests.md`
- Modify: `docs/threat-model.md`, `README.md`, `docs/decisions/0003-integration-tests-need-the-local-stack.md` (which tests need what), `.github/workflows/ci.yml` (only if a step is missing for `just release-flags`; `just check` already runs it)

**Interfaces:**
- Consumes: the code of Tasks 1 to 7 as built; the table "Decisions fixed by this plan".

- [ ] **Step 1:** Write each decision record in one page or less: context, decision, consequences, and what was rejected. 0006 covers P1 to P3; 0007 covers P4 to P6; 0008 covers P7 to P13. Every statement about behaviour names the test that shows it; nothing is described as run that was not.
- [ ] **Step 2:** Threat model: add tenant isolation (what a SQL injection in the API could and could not reach; the `patchfleet_definer` functions as the only path around the tenant setting), sessions and CSRF, the enrollment token, the agent request signature (what a stolen host key allows; replay window; nonce storage), and the limits: plain HTTP on the local network with `Secure` cookies (login works from `127.0.0.1`/`localhost` only until TLS exists), rate limits per client address behind Docker's address translation, no OpenAPI document yet, the local owner role is a superuser.
- [ ] **Step 3:** README: an "Identity" section — the routes, the error format, the pagination, the local admin, a worked `curl` login and token creation, enrolling a local agent, the settings table, and the new recipe.
- [ ] **Step 4:** Check every command in the new text by running it; `just check` (exit 0).
- [ ] **Step 5: Commit** (`docs: decisions 0006 to 0008, threat model and README for tenants and identity`)

---

## Milestone 2 acceptance (run by the controller on the final commit, from a clean clone)

- [ ] `just up` twice, `just check` — exit 0.
- [ ] "Tests for every tenant table show that tenant A cannot read, insert, update or delete tenant B's rows." → `crates/db/tests/isolation.rs`, with `every_tenant_table_has_a_fixture`.
- [ ] "A query with no tenant set returns zero rows." → `no_tenant_set_returns_zero_rows`.
- [ ] "Expired, exhausted and revoked tokens fail." → `crates/db/tests/tokens.rs`, `crates/api/tests/enroll.rs`.
- [ ] "Altered, replayed, late and revoked-host requests fail." → `crates/api/tests/agent_requests.rs`.
- [ ] "Two simultaneous uses of a single-use token enroll exactly one host." → the two race tests.
- [ ] Live: the seeded admin logs in, creates a token, a local agent enrolls and checks in, the audit log shows each step.
