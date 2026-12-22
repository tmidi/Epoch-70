# Milestone 1: Environment Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** From a clean clone, `just up` brings up Postgres and the AWS Emulator, migrates and seeds; a Rust integration test proves SQS, S3 and KMS P-256 work; every service refuses a non-loopback AWS endpoint; `just check` passes.

**Architecture:** A Cargo workspace with one crate per component in spec section 3, most of them empty skeletons that only fix names and lint policy. One small shared crate (`appenv`) owns `APP_ENV` parsing and the loopback guard, and is the only way to obtain an AWS SDK configuration, so no service can build an AWS client without passing the guard. Docker Compose runs Postgres and a signature-verified, version-pinned emulator image on loopback; the Rust services run on the host.

**Tech Stack:** Rust 1.100 (stable), `tokio`, `axum` 0.8, `sqlx` 0.9, `aws-config` 1.15 and `aws-sdk-{sqs,s3,kms,secretsmanager}`, `p256` 0.14, PostgreSQL 19, AWS Emulator 1.0.1354, Node 26 LTS with Vite, React and TypeScript, `just` 1.60, `cargo-deny` 0.22, StackPort 0.4.16. Versions are the latest stable on 2026-12-22; re-check each crate's current docs before first use (rule 4).

**Spec:** [docs/spec.md](../../spec.md). This plan implements section 9, Milestone 1, under the rules of sections 2, 4 and 6.

## Global Constraints

- Build one milestone at a time. Stop for review after each.
- Never claim a check passed without running it. Show the real output.
- Check current documentation before using a crate, the AWS Emulator or StackPort. Commit `Cargo.lock`.
- Do not add services, frameworks or features that the spec does not name. Propose them.
- Record each significant decision in `docs/decisions/NNNN-title.md`, in one page or less.
- No secrets in Git. No `unsafe` Rust. No `unwrap` or `expect` outside tests and startup.
- CI must run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo deny check`, and the web lint, type check and tests.
- Never connect to a real AWS account before Milestone 8.
- Emulator ports are published on `127.0.0.1` only. `~/.aws/emulator` is mounted so the host can read `ca.pem`.
- The emulator starts with `--telemetry off` and is used only for SQS, S3, KMS and Secrets Manager.
- `api`, `worker` and `signer` run on the host, not in containers.
- When `APP_ENV=local`, every service and `devtool` must refuse to start unless `AWS_ENDPOINT_URL` is a loopback address.
- StackPort: do not turn off TLS verification, and do not block the milestone on it.
- Never log tokens, keys, cookies, passwords or full request bodies.

## Spec facts re-checked on 2026-12-22

Checked against the emulator guide, the emulator repository (v1.0.1354) and StackPort 0.4.16.

| Spec statement | Current fact | Effect on this plan |
|---|---|---|
| Emulator writes credentials, config and `ca.pem` and regenerates the certificate on each start | True, and the access keys are also new on each start. On a clean stop the emulator **deletes** those files. Files are mode 0600. | Run the container as the host user. Running services must be restarted after an emulator restart. Preflight check gives a clear message when the files are missing. |
| AWS documents a Dockerfile, not a prebuilt image | True. It installs an RPM from `downloads.aws.com`; versioned URLs exist and packages have a detached GPG signature. | Pin the version and verify the signature in the image build. |
| Telemetry on by default | True. `--telemetry off` or `EMULATOR_TELEMETRY=off`. | Set both. |
| Rust needs `SSL_CERT_FILE` | True per the guide's SDK table. | Keep as specified. |
| StackPort does not name the emulator as a backend | **Outdated.** StackPort now names AWS Emulator and reads its keys and certificate from `~/.aws/emulator/<port>/` by itself. | The pairing is expected to work with no certificate settings. Still tested in Task 8. |
| StackPort on `127.0.0.1:8080` | Its default host is `127.0.0.1`. | On this machine port 8080 is taken by another container, so the port is a setting (see Open decisions). |
| (not in spec) | The emulator has an embedded mode for Rust tests, but it compiles the whole emulator into the test binary (100 GB of build output per the README). | Not used. Recorded in decision 0001. |
| (not in spec) | StackPort documents emulator limits: requests up to 16 MiB; S3 at most 64 MiB per bucket and 128 MiB in total. Not yet confirmed in AWS's own guide. | No effect on Milestone 1. **Milestone 5 risk:** raw OSV snapshots may exceed these limits locally. Recorded in decision 0001. |
| KMS returns DER-encoded ECDSA signatures | The emulator implements `Sign` and `GetPublicKey` for `ECC_NIST_P256` with `ECDSA_SHA_256`. | Covered by the Task 6 test. |

## Open decisions for the reviewer

These need a yes or a different answer before the tasks that use them.

1. **New crate `crates/appenv`** (not in the spec's repository list). It holds the loopback guard and the AWS configuration loader shared by `api`, `worker`, `signer` and `devtool`. Alternative: duplicate the guard in each binary.
2. **Libraries the spec does not name:** `url` (endpoint parsing), `thiserror` (error types), `uuid` (test resource names, later IDs), `rand` (seeded secret value). No CLI framework: `devtool` parses its two subcommands by hand.
3. **Seed scope in Milestone 1:** queues, dead-letter queue, bucket, KMS key and one secret. Demo tenants join the seed in Milestone 2, when the `tenants` table exists.
4. **`just vm-up`, `just vm-down`, `just agent-install`** are added in Milestone 3, not as stubs now.
5. **StackPort port:** default 8080 as in the spec, overridable with `STACKPORT_PORT` in `dev/local.env`. This machine needs another value, for example 8090.
6. **`cargo test` needs the local stack.** Integration tests fail with a clear message when the emulator or Postgres is not running; they are never skipped silently. `just test-unit` runs the tests that need nothing.
7. **Services in Milestone 1 do almost nothing:** `api` serves `GET /healthz` on `127.0.0.1:3000`; `worker` and `signer` pass the guard, log one line and wait for Ctrl+C. This is what lets `just dev` run.

## Prerequisites (before Task 1)

This machine has Docker 29, Compose v5, Python 3.12 and Git. Missing: Rust, `just`, `cargo-deny`, Node, the Python `venv` module. Lima and the AWS CLI are not needed until later.

- Rust: `rustup` with the stable toolchain, installed per user (no root).
- `just` and `cargo-deny`: `cargo install --locked just cargo-deny`.
- Node 26 LTS: installed by the reviewer's preferred version manager.
- Python venv: `sudo apt install python3.12-venv` (needs the reviewer's password).

## File structure

```text
.gitignore  rust-toolchain.toml  Cargo.toml  Cargo.lock  clippy.toml  deny.toml  justfile  README.md
.github/workflows/ci.yml
crates/appenv/         src/lib.rs (AppEnv, check), src/aws.rs (aws_sdk_config), tests/guard.rs
crates/db/             src/lib.rs (migrate), migrations/0001_baseline.sql, tests/migrate.rs
crates/api/            src/main.rs (guard, /healthz), src/lib.rs (router), tests/refuses_non_loopback.rs
crates/worker/         src/main.rs, tests/refuses_non_loopback.rs
crates/signer/         src/main.rs, tests/refuses_non_loopback.rs
crates/devtool/        src/main.rs (migrate | seed), src/lib.rs, src/seed.rs,
                       tests/refuses_non_loopback.rs, tests/seed.rs, tests/emulator_roundtrip.rs
crates/{protocol,agent,helper,os-linux,vuln,fleet-sim}/   src/lib.rs with a one-line crate doc only
web/                   Vite + React + TypeScript skeleton, ESLint, Vitest, one smoke test
dev/compose.yaml  dev/emulator/Dockerfile  dev/emulator.env  dev/preflight.sh
dev/stackport/requirements.txt
docs/threat-model.md  docs/decisions/0001..0004-*.md
```

Package names are `patchfleet-<directory>`; binaries are `patchfleet-api`, `patchfleet-worker`, `patchfleet-signer`, `patchfleet-devtool`. Git-ignored: `target/`, `dev/local.env`, `dev/.venv-stackport/`, `web/node_modules/`, `web/dist/`.

## Review Focus

Inputs the spec implies but does not spell out, most likely first. Each has a test in the task named.

1. **Endpoint look-alikes.** `https://localhost:9297`, `https://127.0.0.1.example.com`, `https://127.0.0.1@example.com`, a per-service variable such as `AWS_ENDPOINT_URL_S3` pointing off the machine while the global one is loopback. Expected: refused; only a loopback IP literal over HTTPS passes. Task 2.
2. **`APP_ENV` missing or misspelled** (`Local`, `dev`, empty). Expected: refuse to start, never fall through to real AWS. Task 2.
3. **Emulator stopped or restarted since `just up`.** Its key, certificate and every resource are gone. Expected: `just seed`, `just test` and `just dev` stop at once with "emulator is not running: run `just up`"; `just up` seeds again from empty. Tasks 3, 5 and 6.
4. **Half-finished seed.** A queue without its redrive policy, a secret that already exists, a second run. Expected: the run converges and the signing alias still points to the same key. Task 5.
5. **Machine state `just up` cannot control.** Port 5432, 9297 or the StackPort port already in use; `~/.aws/emulator` owned by root from an earlier `docker run`. Expected: a message naming the port or path, not a Compose stack trace. Task 3.

---

### Task 1: Workspace, lint policy and CI skeleton

**Files:**
- Create: `.gitignore`, `rust-toolchain.toml`, `Cargo.toml`, `clippy.toml`, `deny.toml`, `justfile`, `.github/workflows/ci.yml`, `crates/*/Cargo.toml`, `crates/*/src/{lib,main}.rs`

**Interfaces:**
- Produces: workspace members listed under File structure; `[workspace.lints]` that every crate inherits with `lints.workspace = true`; `just fmt`, `just lint`, `just deny`, `just test-unit`.

- [ ] **Step 1:** `git init -b main`. Write `.gitignore` with the entries under File structure.
- [ ] **Step 2:** `rust-toolchain.toml` pins `channel = "1.100.1"` with components `rustfmt`, `clippy`.
- [ ] **Step 3:** Root `Cargo.toml`: `resolver = "3"`, `edition = "2024"`, shared `[workspace.dependencies]`, and

```toml
[workspace.lints.rust]
unsafe_code = "forbid"

[workspace.lints.clippy]
unwrap_used = "deny"
expect_used = "deny"
```

  `clippy.toml`: `allow-unwrap-in-tests = true`, `allow-expect-in-tests = true`. Startup code returns `Result` from `main`, so it needs no exception.
- [ ] **Step 4:** Create the twelve crates. Skeleton libraries contain only a `//!` line naming the milestone that fills them.
- [ ] **Step 5:** `deny.toml`: advisories on; sources limited to crates.io; licenses as an explicit allow-list built from what `cargo deny check licenses` reports for the dependency tree; bans `openssl-sys` and `native-tls` (the stack is `rustls` only).
- [ ] **Step 6:** `justfile` recipes `fmt` (`cargo fmt --all --check`), `lint` (`cargo clippy --workspace --all-targets -- -D warnings`), `deny` (`cargo deny check`), `test-unit` (`cargo test --workspace --lib --bins`).
- [ ] **Step 7: Prove the lint policy bites.** Add `let _ = std::env::var("X").unwrap();` to `crates/api/src/main.rs`; run `just lint`. Expected: FAIL naming `clippy::unwrap_used`. Add `unsafe {}`; expected: FAIL naming `unsafe_code`. Remove both.
- [ ] **Step 8:** Run `just fmt && just lint && just deny && just test-unit`. Expected: all pass.
- [ ] **Step 9:** `.github/workflows/ci.yml`: one job on `ubuntu-latest`; third-party actions pinned by commit SHA; installs the toolchain from `rust-toolchain.toml`, `just`, `cargo-deny` and Node from `web/.nvmrc`; runs `just up` then `just check`. (`just up` and `just check` arrive in Tasks 3 and 7; the workflow is completed there.)
- [ ] **Step 10:** Commit: `chore: workspace skeleton, lint policy and CI outline`.

### Task 2: `appenv`: environment check and loopback guard

**Files:**
- Create: `crates/appenv/src/lib.rs`, `crates/appenv/src/aws.rs`, `crates/appenv/tests/guard.rs`
- Create: `crates/{api,worker,signer,devtool}/tests/refuses_non_loopback.rs`
- Modify: `crates/{api,worker,signer,devtool}/src/main.rs`

**Interfaces:**
- Produces:

```rust
pub enum AppEnv { Local }                       // `Production` is added in Milestone 8
pub struct CheckedEnv { /* private */ }         // can only be built by `check`
impl CheckedEnv {
    pub fn app_env(&self) -> AppEnv;
    pub fn aws_endpoint(&self) -> &url::Url;
}
pub fn check(vars: &BTreeMap<String, String>) -> Result<CheckedEnv, EnvError>;
pub fn check_process_env() -> Result<CheckedEnv, EnvError>;
pub mod aws { pub async fn aws_sdk_config(env: &CheckedEnv) -> aws_config::SdkConfig; }

pub enum EnvError {
    AppEnvMissing,
    AppEnvUnknown,
    EndpointMissing,
    EndpointInvalid { var: String },
    EndpointNotHttps { var: String },
    EndpointNotLoopback { var: String, host: String },
}
```

  Rules: `APP_ENV` must equal `local` exactly. `AWS_ENDPOINT_URL` and every variable whose name starts with `AWS_ENDPOINT_URL_` must parse as a URL with scheme `https` whose host is an IP literal for which `is_loopback()` is true. Host names, including `localhost`, are refused. Error text names the variable and the host only, never the full URL (it may carry credentials). `aws_sdk_config` is `loader(env).load().await`, where the private `loader(env: &CheckedEnv) -> aws_config::ConfigLoader` sets the endpoint explicitly from `CheckedEnv`, so a config-file endpoint cannot override it. `check_process_env` reads `std::env::vars_os`; a checked variable that is not UTF-8 is `EndpointInvalid`.

  Edition 2024 makes `std::env::set_var` an `unsafe` call, and `unsafe` is forbidden here. Tests therefore pass variables as a map to `check`, or as the environment of a child process; they never change the test process's own environment.

- [ ] **Step 1: Write the failing tests** in `tests/guard.rs` as tables over `check`:

| `AWS_ENDPOINT_URL` | Expected |
|---|---|
| `https://127.0.0.1:9297`, `https://127.0.0.2:9297`, `https://[::1]:9297` | `Ok` |
| `https://localhost:9297`, `https://127.0.0.1.example.com:9297`, `https://127.0.0.1@example.com:9297`, `https://example.com/#@127.0.0.1`, `https://[::ffff:127.0.0.1]:9297`, `https://0.0.0.0:9297`, `https://169.254.169.254`, `https://10.0.0.5:9297`, `https://sqs.us-east-1.amazonaws.com` | `EndpointNotLoopback` |
| `http://127.0.0.1:9297` | `EndpointNotHttps` |
| empty string, `127.0.0.1:9297`, `not a url` | `EndpointInvalid` |
| variable absent | `EndpointMissing` |

  Further tests: global endpoint loopback plus `AWS_ENDPOINT_URL_S3=https://s3.amazonaws.com` gives `EndpointNotLoopback { var: "AWS_ENDPOINT_URL_S3", .. }`; plus `AWS_ENDPOINT_URL_SQS=https://127.0.0.1:9297` gives `Ok`. `APP_ENV` absent gives `AppEnvMissing`; `Local`, `LOCAL`, ` local`, `dev`, `production` and empty give `AppEnvUnknown`. The `Display` of the error for `https://user:hunter2@example.com` does not contain `hunter2`, and the `Display` of `EndpointNotLoopback` for `AWS_ENDPOINT_URL` contains `AWS_ENDPOINT_URL must be a loopback address`. In a unit test inside `src/aws.rs`: with a temporary AWS config file whose default profile sets `endpoint_url = https://192.0.2.1:1`, passed with the loader's `profile_files` method, `loader(&env).profile_files(..).load().await.endpoint_url()` is `Some("https://127.0.0.1:9297")`.
- [ ] **Step 2:** Run `cargo test -p patchfleet-appenv`. Expected: FAIL to compile (`check` not defined).
- [ ] **Step 3:** Implement `check`, `check_process_env` and `aws::aws_sdk_config`. Read the current `aws-config` loader docs first.
- [ ] **Step 4:** Run `cargo test -p patchfleet-appenv`. Expected: PASS.
- [ ] **Step 5: Write the failing binary tests.** In each of the four `refuses_non_loopback.rs` files, run the binary (`env!("CARGO_BIN_EXE_patchfleet-…")`) with a cleared environment plus `APP_ENV=local` and `AWS_ENDPOINT_URL=https://sqs.us-east-1.amazonaws.com`. Assert: exit code 2, stderr contains `AWS_ENDPOINT_URL must be a loopback address`, stdout is empty. A second case with `APP_ENV` unset asserts exit code 2 and stderr containing `APP_ENV`.
- [ ] **Step 6:** Run them. Expected: FAIL (the skeleton binaries exit 0).
- [ ] **Step 7:** Make each `main` call `check_process_env()` before anything else; on error print it to stderr and exit with code 2.
- [ ] **Step 8:** Run `cargo test --workspace --test refuses_non_loopback`. Expected: PASS, 8 tests.
- [ ] **Step 9:** Commit: `feat(appenv): refuse to start without a loopback AWS endpoint`.

### Task 3: Local stack: Compose, emulator image, `just up`

**Files:**
- Create: `dev/compose.yaml`, `dev/emulator/Dockerfile`, `dev/emulator.env`, `dev/preflight.sh`
- Modify: `justfile` (`up`, `down`, `reset`)

**Interfaces:**
- Produces: `dev/emulator.env` exactly as in spec section 4 plus `export SSL_CERT_FILE=$E/ca.pem`; `dev/local.env` (generated, Git-ignored) with `POSTGRES_PASSWORD`, `DATABASE_URL=postgres://postgres:<password>@127.0.0.1:5432/patchfleet` and `STACKPORT_PORT=8080`; `dev/preflight.sh <emulator|postgres>` exiting 0 when healthy, otherwise 1 with one line telling the reader to run `just up`; `dev/preflight.sh owner <path>` exiting 1 and naming the path when it is not owned by the current user.

- [ ] **Step 1:** `dev/emulator/Dockerfile`, two stages on `public.ecr.aws/amazonlinux/amazonlinux:2023`. Stage `fetch`: `ARG EMULATOR_VERSION=1.0.1354`; map `TARGETARCH` `amd64`/`arm64` to `x86_64`/`aarch64`; download `https://downloads.aws.com/aws-emulator/packages/aws-emulator/LTS/aws-emulator-${EMULATOR_VERSION}-1-${arch}.rpm` and its `.sig`; import `https://downloads.aws.com/keys/gpg/current.asc`; fail unless the key fingerprint is `98BC F336 A3BE 53B7 34E9 67C5 2E5B F49B D940 F624`; `gpg --verify`. Final stage: install the RPM, `ENV EMULATOR_BIND_ADDRESS=0.0.0.0 EMULATOR_TELEMETRY=off`, `ENTRYPOINT ["aws-emulator"]`.
- [ ] **Step 2:** `dev/compose.yaml`, project name `epoch70`:
  - `postgres`: image `postgres:19`, port `127.0.0.1:5432:5432`, database `patchfleet`, password from `dev/local.env`, named volume, `pg_isready` health check.
  - `emulator`: built from the Dockerfile; `user: "${HOST_UID}:${HOST_GID}"`; `HOME=${HOME}`; volume `${HOME}/.aws/emulator:${HOME}/.aws/emulator`; port `127.0.0.1:9297:9297`; command `-p 9297 --telemetry off`; `mem_limit: 2g`, `memswap_limit: 2g`; health check `curl -sf --cacert $HOME/.aws/emulator/9297/ca.pem https://127.0.0.1:9297/__admin/health`.
- [ ] **Step 3:** `just up`, in this order: fail with a named message if `docker` or `cargo` is missing; `mkdir -p ~/.aws/emulator` and run `dev/preflight.sh owner ~/.aws/emulator`; create `dev/local.env` if absent, with a password from `openssl rand -hex 24`; for each of 5432 and 9297, if the port is listening and not held by this Compose project, fail naming the port; `docker compose up -d --build --wait`; print `docker compose exec emulator aws-emulator -v`; run `devtool migrate` and `devtool seed` (wired in Tasks 4 and 5). `just down`: `docker compose down`. `just reset`: asks for confirmation, then `docker compose down -v` and `just up`.
- [ ] **Step 4:** `dev/preflight.sh`: `emulator` checks that `ca.pem` and `emulator_credentials` exist and that the health route answers `ok`; `postgres` checks `pg_isready` through `docker compose exec`.
- [ ] **Step 5: Verify.** Run `just up` twice. Expected: both exit 0; the second starts no container and prints the same emulator version. `ss -ltn` shows 5432 and 9297 on `127.0.0.1` only. `stat -c '%U %a' ~/.aws/emulator/9297/ca.pem` prints the current user and `600`. The emulator's first log lines show telemetry off.
- [ ] **Step 6: Verify the failure messages.** `just down`, then `dev/preflight.sh emulator`: exit 1, message tells the reader to run `just up`. With `python3 -m http.server 9297 --bind 127.0.0.1` running, `just up`: exit 1, message names port 9297. `dev/preflight.sh owner /etc`: exit 1, message names `/etc`.
- [ ] **Step 7:** Complete the CI workflow's `just up` step. Commit: `feat(dev): local Postgres and pinned, verified AWS Emulator`.

### Task 4: Migration runner

**Files:**
- Create: `crates/db/src/lib.rs`, `crates/db/migrations/0001_baseline.sql`, `crates/db/tests/migrate.rs`
- Modify: `crates/devtool/src/main.rs`, `justfile` (`test-db`)

**Interfaces:**
- Produces: `pub async fn migrate(database_url: &str) -> Result<usize, DbError>` returning the number of migrations newly applied. `patchfleet-db` exposes no pool or connection type. `patchfleet-devtool migrate` reads `DATABASE_URL`.

- [ ] **Step 1: Write the failing test** `migrate_twice_applies_once`: create a database `pf_test_<8 hex>` on the server in `DATABASE_URL`; `migrate` returns `1`, then `0`; `SELECT has_schema_privilege('public', 'public', 'CREATE')` is `false`; drop the database. With `DATABASE_URL` unset the test panics with `run 'just up' and use 'just test'`.
- [ ] **Step 2:** Run `just test-db` (`cargo test -p patchfleet-db`, with `dev/local.env` loaded). Expected: FAIL (`migrate` not defined).
- [ ] **Step 3:** `0001_baseline.sql`: `REVOKE ALL ON SCHEMA public FROM PUBLIC;`. Implement `migrate` with the embedded `sqlx` migrator. Read the `sqlx` 0.9 migration docs first.
- [ ] **Step 4:** Run the test. Expected: PASS.
- [ ] **Step 5:** Add the `migrate` subcommand to `devtool` and call it from `just up`. Run `just up` twice. Expected: `applied 1 migration`, then `applied 0 migrations`.
- [ ] **Step 6:** Commit: `feat(db): migration runner and baseline`.

### Task 5: Seed

**Files:**
- Create: `crates/devtool/src/lib.rs`, `crates/devtool/src/seed.rs`, `crates/devtool/tests/seed.rs`
- Modify: `crates/devtool/src/main.rs`, `justfile` (`seed`, `test-emulator`)

**Interfaces:**
- Consumes: `appenv::aws::aws_sdk_config`.
- Produces:

```rust
pub enum Outcome { Created, Updated, Exists }
pub struct SeedReport { pub items: Vec<(String, Outcome)> }
pub async fn seed(cfg: &aws_config::SdkConfig, prefix: &str) -> Result<SeedReport, SeedError>;
```

  For prefix `P` the seed ensures: queue `P-events-dlq`; queue `P-events` with a redrive policy to that queue and `maxReceiveCount` 5; bucket `P-artifacts`; a KMS key (`ECC_NIST_P256`, `SIGN_VERIFY`) under alias `alias/P-job-signing`; secret `P/session-key` holding 32 random bytes, hex encoded. `just seed` uses prefix `patchfleet-local` and prints one line per resource with its outcome; it never prints the secret value.

- [ ] **Step 1: Write the failing tests**, each with a fresh prefix `pf-test-<8 hex>`:
  - `second_run_changes_nothing`: first report is all `Created`; second is all `Exists`; `DescribeKey` on the alias returns the same key ID after both runs.
  - `repairs_queue_without_redrive`: create `P-events` by hand with no attributes, then `seed`; the `P-events` item is `Updated` and `GetQueueAttributes` shows a `RedrivePolicy` with `"maxReceiveCount":5` (compare parsed JSON, not the raw string).
  - `existing_secret_is_kept`: create `P/session-key` by hand with value `keep-me`, then `seed`; the item is `Exists` and the value is still `keep-me`.
- [ ] **Step 2:** Run `just test-emulator` (`cargo test -p patchfleet-devtool`, with `dev/emulator.env` sourced and `dev/preflight.sh emulator` first). Expected: FAIL (`seed` not defined).
- [ ] **Step 3:** Implement `seed`: look up before creating for the alias, bucket and secret; read the queue's redrive policy and set it only when it differs. Read the current SDK docs for each call first.
- [ ] **Step 4:** Run the tests. Expected: PASS, 3 tests.
- [ ] **Step 5:** Add the `seed` subcommand and `just seed`; call it from `just up`. Run `just up` twice. Expected: five `created` lines, then five `exists` lines.
- [ ] **Step 6: Verify recovery from a restart.** `docker compose restart emulator`, then `just up`. Expected: five `created` lines again.
- [ ] **Step 7:** Commit: `feat(devtool): repeatable seed for queues, bucket, key and secret`.

### Task 6: Emulator round-trip test (milestone criterion)

**Files:**
- Create: `crates/devtool/tests/emulator_roundtrip.rs`

**Interfaces:**
- Consumes: `appenv::check_process_env`, `appenv::aws::aws_sdk_config`.

- [ ] **Step 1: Write the tests.** Each creates its own resources named `pf-test-<8 hex>-…` and removes them at the end.
  - `sqs_send_then_receive`: send body `hello-<uuid>`; `ReceiveMessage` with `WaitTimeSeconds` 5 returns exactly that body; delete the message; a second receive with `WaitTimeSeconds` 1 returns none.
  - `s3_put_then_get`: put 1,024 bytes `0..=255` repeated; get returns identical bytes.
  - `kms_p256_signature_verifies_with_p256`: create an `ECC_NIST_P256` `SIGN_VERIFY` key; `GetPublicKey` bytes parse as a `p256::ecdsa::VerifyingKey` (SPKI DER); `Sign` with `MessageType` `RAW` and `ECDSA_SHA_256` over `b"patchfleet-job-v1\0test"`; the signature parses with `Signature::from_der` and verifies; the same signature over `b"patchfleet-job-v1\0tesT"` does **not** verify.
- [ ] **Step 2:** Run `just test-emulator`. Expected: PASS, 3 new tests. If one fails, the emulator differs from AWS on that call: stop, record the output, and report it; do not change the assertion to match the emulator.
- [ ] **Step 3:** Stop the emulator and run the same command. Expected: exit 1 from preflight with the `just up` message, and no test output.
- [ ] **Step 4:** Commit: `test: SQS, S3 and KMS P-256 round trip against the emulator`.

### Task 7: Minimal services, web skeleton, `just dev`, `just test`, `just check`

**Files:**
- Create: `crates/api/src/lib.rs`, `web/` (Vite React TypeScript template, `.nvmrc`, ESLint config, `src/App.test.tsx`)
- Modify: `crates/{api,worker,signer}/src/main.rs`, `justfile`, `.github/workflows/ci.yml`

**Interfaces:**
- Produces: `patchfleet_api::router() -> axum::Router` with `GET /healthz` returning 200 and body `ok`; `api` binds `API_BIND`, default `127.0.0.1:3000`. `web` scripts `lint`, `typecheck`, `test`. `just test` = preflight for both services, then `cargo test --workspace`, then the web tests. `just check` = `fmt`, `lint`, `test`, `deny`, web `lint` and `typecheck`. `just dev` runs the three services and `npm run dev`, and stops them all on Ctrl+C.

- [ ] **Step 1: Write the failing tests.** Rust: `healthz_returns_ok` drives `router()` with one request and asserts 200 and `ok`. Web: `App.test.tsx` asserts the page has a level-one heading `PatchFleet`.
- [ ] **Step 2:** Run `cargo test -p patchfleet-api` and `npm test --prefix web`. Expected: both FAIL.
- [ ] **Step 3:** Implement `router()`. `worker` and `signer`: after the guard, log `ready` and wait for SIGINT or SIGTERM. Replace the template page with the heading.
- [ ] **Step 4:** Run both test commands. Expected: PASS.
- [ ] **Step 5:** Add `test`, `check` and `dev` to the `justfile`; finish the CI workflow so it runs `just up` then `just check`.
- [ ] **Step 6: Verify.** `just check`: exit 0. `just dev`, then `curl -s http://127.0.0.1:3000/healthz` prints `ok`; Ctrl+C leaves no `patchfleet-` or `vite` process (`pgrep -fa`). Lint the workflow with `docker run --rm -v "$PWD:/repo" -w /repo rhysd/actionlint`. The workflow itself cannot run until the repository has a GitHub remote; say so in the milestone report.
- [ ] **Step 7:** Commit: `feat: minimal services, web skeleton, just dev/test/check`.

### Task 8: StackPort pairing

**Files:**
- Create: `dev/stackport/requirements.txt` (`stackport==0.4.16`)
- Modify: `justfile` (`ui`, `ui-check`)

**Interfaces:**
- Produces: `just ui` creates `dev/.venv-stackport` if absent, installs the pinned requirement, and runs StackPort with `dev/emulator.env` sourced, `STACKPORT_HOST=127.0.0.1` and `STACKPORT_PORT` from `dev/local.env`; it fails naming the port if the port is in use. `just ui-check` runs `stackport list sqs` and `stackport list s3` in the same environment and fails unless the output contains `patchfleet-local-events` and `patchfleet-local-artifacts`.

- [ ] **Step 1:** Add the requirements file and both recipes.
- [ ] **Step 2: Verify.** After `just up`: `just ui-check` exits 0. `just ui`, then `ss -ltn` shows the StackPort port on `127.0.0.1` only, and the page lists the seeded queue and bucket.
- [ ] **Step 3:** If either check fails because of the certificate or a service, do not disable TLS verification. Record the exact error in decision 0004 and in the README, and document the equivalent AWS CLI commands instead.
- [ ] **Step 4:** Commit: `feat(dev): StackPort pairing`.

### Task 9: README, threat model, decision records, clean-clone check

**Files:**
- Create: `README.md`, `docs/threat-model.md`, `docs/decisions/0001-local-aws-emulator.md`, `0002-appenv-crate-and-loopback-guard.md`, `0003-integration-tests-need-the-local-stack.md`, `0004-stackport-pairing.md`

- [ ] **Step 1:** `README.md`: what the project is (two sentences); prerequisites with versions; the command table from spec section 4, marking the three VM commands as Milestone 3; the tested emulator version as printed by `just up`; what to do after an emulator restart (run `just up`, restart `just dev`); how to raise the pinned emulator version; the StackPort result.
- [ ] **Step 2:** `docs/threat-model.md`: assets and trust boundaries, then one section each for a stolen host key, a compromised API server, a compromised admin account and a compromised signing key. Each section states what the attacker can do, which section 6 rules limit it, how it would be noticed, and how to recover. Add the known limit from spec section 6 (a database controller can forge an approval that `signer` accepts; later fix: approvals signed by the user's hardware key) and a note that the emulator does not test IAM, key policies or bucket policies.
- [ ] **Step 3:** The four decision records, one page or less each. 0001 covers: pinned and signature-verified image, container runs as the host user, files deleted on stop, embedded mode rejected, the size limits and their Milestone 5 risk.
- [ ] **Step 4: Clean-clone check.** `just down`; clone the repository into a new scratch directory; there, run `just up` twice, `just check`, then `just down`. Expected: every command exits 0 and the second `just up` changes nothing.
- [ ] **Step 5:** Commit: `docs: README, threat model and decisions for Milestone 1`.
- [ ] **Step 6:** Report against the five Milestone 1 criteria with the real command output for each, list anything that could not be run, and stop for review.
