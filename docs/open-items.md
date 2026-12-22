# Open items

Last updated: 2026-12-22, branch `milestone-1-environment`.

This file tracks what was not run, what waits on the owner, what was left
unfixed, and the current state. Update it whenever an item opens or closes, and
move closed items to [Closed](#closed) with the date and the evidence.

## State

### Milestones

| Milestone | Status |
|---|---|
| 1: environment | Built. All five criteria pass (see below). Waiting for the owner's review. |
| 2 to 8 | Not started. |

### Milestone 1 criteria

| # | Criterion | Result | Evidence |
|---|---|---|---|
| 1 | From a clean clone, `just up` succeeds, and twice is harmless | Pass | Clean clone of `97df6d1`: first run exit 0 (`applied 1 migration`, five `created`); second run exit 0 (`applied 0 migrations`, five `exists`, containers not restarted) |
| 2 | Integration test: SQS, S3, and a KMS P-256 signature verified with `p256` | Pass | `sqs_send_then_receive`, `s3_put_then_get`, `kms_p256_signature_verifies_with_p256` pass on the clean clone |
| 3 | Services refuse a non-loopback AWS endpoint | Pass | `api`, `worker`, `signer` and `devtool` each exit 2 for `https://sqs.us-east-1.amazonaws.com` |
| 4 | StackPort shows the seeded queue and bucket | Pass (2026-12-22) | `just ui-check` exit 0; `just ui` on 127.0.0.1 only. Details in [decision 0004](decisions/0004-stackport-pairing.md) |
| 5 | `just check` passes | Pass | Clean clone of `97df6d1`: exit 0, 53 Rust tests passed, 2 ignored (helpers their parent tests run), 1 web test passed |

Criteria 1, 2, 3 and 5 were checked on a clean clone of `97df6d1`. Criterion 4
was checked in the main checkout after that commit; only documentation changed
in between.

### Repository

- Branch `milestone-1-environment`, based on `main`. `main` holds only the spec
  and the plan.
- No remote. Nothing is merged or pushed.
- The build record (rulings, reviews, check output) is in
  `.superpowers/sdd/2026-12-22-milestone-1-environment/progress.md`. It is
  Git-ignored and is to be deleted once the branch is merged. The rulings that
  still stand are copied below.

### Local stack on the development machine

- Compose project `epoch70`: `epoch70-postgres-1` on 127.0.0.1:5432 and
  `epoch70-emulator-1` on 127.0.0.1:9297, both healthy.
- Seeded: queue `patchfleet-local-events` with its dead-letter queue, bucket
  `patchfleet-local-artifacts`, one KMS key with its alias, one secret.
- `api`, `worker`, `signer` and the web dev server run on the host, only while
  `just dev` runs. StackPort runs on the host, only while `just ui` runs.
- `dev/local.env` (Git-ignored) sets `STACKPORT_PORT=8090`, because the UniFi
  controller holds port 8080 on this machine.

### Changes made to the development machine

- Rust 1.100.1 through rustup (`~/.cargo`, `~/.rustup`, `PATH` line in the shell
  profile); `just` 1.60.0 and `cargo-deny` 0.22.3 through `cargo install`.
- nvm and Node 26.15.1.
- `python3.12-venv`, installed by the owner with `apt`.
- `~/.aws/emulator/`, which the emulator writes on each start.
- Docker: images `amazonlinux:2023`, `postgres:19`, `epoch70-emulator` and
  `rhysd/actionlint`; volume `epoch70_postgres-data`.
- In the checkout, Git-ignored: `dev/local.env`, `dev/.venv-stackport/`,
  `dev/.stackport/`, `target/`, `web/node_modules/`.
- No other container on the machine was touched.

## Not run

| ID | What | Why | How to close |
|---|---|---|---|
| N1 | Anything on macOS | No macOS machine. Scripts were written for bash 3.2 and BSD tools but never run there. | Run `just up` twice, `just check`, `just dev`, `just ui-check` on a Mac |
| N2 | Anything on arm64 | No arm64 machine. The emulator image and the Rust build are untested there. | Same commands on an arm64 machine |
| N3 | The CI workflow | The repository has no remote. The file passes `actionlint` only. The pinned action commits were checked once, early, and not again at the end. | Add a remote, push, and read the first run |
| N4 | `pip install` and StackPort behind an HTTP proxy | No proxy in use here. The script clears proxy variables before StackPort starts. | Run `just ui-check` with `HTTPS_PROXY` set |
| N5 | The emulator health check when Docker injects proxy settings into containers | Not reproduced. The check uses `--noproxy '*'`. | Run `just up` on a machine whose Docker config sets a proxy |
| N6 | The StackPort page in a browser | Only the API behind the page was queried. | Open `http://127.0.0.1:8090` while `just ui` runs |

## Decisions for the owner

| ID | Decision | Notes |
|---|---|---|
| D1 | Keep the branch, or merge it into `main` | There is no remote, so a pull request is not possible yet. |
| D2 | Accept Milestone 1 and start Milestone 2 | Milestone 2 starts with a plan for review. |
| D3 | Which local services listen on `0.0.0.0` | Requested 2026-12-22. Reverses "Publish ports on `127.0.0.1` only" and StackPort's "loopback only" in spec section 4. Design proposed; waiting for approval. |
| D4 | Run every service in a container | Requested 2026-12-22. Reverses "Run `api`, `worker` and `signer` on the host" in spec section 4. Design proposed; waiting for approval. |
| D5 | Spec gaps found while writing the threat model | (a) A compromised API server could forge approvals. (b) It could enrol an attacker's host key (rule 4). (c) Key rotation (rule 15) does not recover from a stolen signing key. (d) Proposal: add a bucket-policy check to Milestone 8. See [the threat model](threat-model.md). |
| D6 | `DATABASE_URL` is not covered by the start-up guard, and `sqlx` is built without TLS | Fine while the database is reachable on loopback only. Must change before Milestone 8, or sooner if D3 exposes Postgres. |
| D7 | `API_BIND` accepts any address | Today the default is `127.0.0.1:3000`. Tied to D3. |
| D8 | Base images are pinned by tag, not by digest | `postgres:19`, `amazonlinux:2023`. |
| D9 | `dev/emulator.env` keeps the spec's exact text | It does not clear per-service endpoint or web-identity variables for tools outside the Rust guard, such as the AWS CLI. |
| D10 | StackPort's own Python dependencies are not pinned | Only `stackport==0.4.16` is. |
| D11 | `devtool` and the tests connect as the `postgres` superuser | Service roles arrive with Milestone 2. |
| D12 | Emulator size limits (risk for Milestone 5) | StackPort's documentation says the emulator limits requests to 16 MiB and S3 to 64 MiB per bucket, 128 MiB in total. Not confirmed in AWS's guide. Matters for raw OSV snapshots. |
| D13 | Libraries beyond the spec's list | Listed with reasons in the [README](../README.md#libraries-beyond-the-specs-list). |

### Rulings made on the owner's behalf

Each stands unless overturned. The cost is what it takes to undo.

| ID | Ruling | Cost if wrong |
|---|---|---|
| R0 | Work on a branch in the only checkout, with no Git worktree | None |
| R1 | `just test-unit` also runs the guard tests, which need no local stack | One recipe line |
| R2 | StackPort defaults to port 8080 as the spec says; 8090 on this machine | None |
| R3 | The clean-clone check deletes this project's database volume before and after | The local database is lost each time |
| R4 | Recipes and scripts must work on Linux and macOS | Small portability cost; see N1 |
| R6 | In local mode the services use the emulator's static keys, an explicit endpoint and region, and no shared AWS config or profile | Services ignore the emulator's `config` file |
| R7 | `cargo-deny` allows duplicate crate versions | No warning when a crate appears twice |
| R8 | A non-UTF-8 `APP_ENV` is reported as an unknown environment | None |
| R10 | Four identical `refuses_non_loopback.rs` test files, one per binary | Four edits if the refusal changes |
| R11 | `serde_json` is used to compare the SQS redrive policy | One more library |
| R12 | The SQS test's first receive uses a visibility timeout of 0, so the empty second receive proves the delete | None |
| R13 | `worker` and `signer` have identical `main.rs` files until they diverge | Duplicate edits until Milestones 2 and 4 |
| R15 | StackPort sees only `https://127.0.0.1:9297`, keeps its settings in `dev/.stackport`, and `ui-check` matches whole names | StackPort settings are per checkout |
| R19 | The guard accepts an endpoint only in its exact canonical loopback form | An unusual but valid loopback spelling is refused with an error |
| R20 | The final fix wave left out F17 and F18 below | Both stay open |

R5, R9 and R14 were withdrawn or superseded. R16, R17 and R18 were about the
order of work and have no lasting effect.

One action was blocked: auto mode refused a step that would have installed `pip`
with `get-pip.py` to get around the missing `venv` module. That approach was
dropped and not retried another way.

## Deferred and not fixed

"When" is the latest sensible point; none blocks Milestone 1.

| ID | Item | Where | When |
|---|---|---|---|
| F1 | Uses two AWS SDK interfaces not meant for public use (`os_shim_internal`, `build_with_connector_fn`); an SDK update may break the build | `crates/appenv/src/aws.rs` | At the next SDK update |
| F2 | A missing, unreadable or malformed credentials file all give the same error | `crates/appenv/src/aws.rs` | Any time |
| F3 | `child_loads_the_sdk_config` passes without checking anything when run by itself | `crates/appenv` tests | Any time |
| F4 | The test for an unparsable database URL should assert `DbError::InvalidUrl` | `crates/db` tests | Any time |
| F5 | A non-UTF-8 `DATABASE_URL` is reported as "not set" | `crates/devtool` | Any time |
| F6 | Seed reports `exists` for a secret that is scheduled for deletion | `crates/devtool/src/seed.rs` | Before Milestone 4 |
| F7 | Seed does not check the state, type or usage of the key behind the alias | `crates/devtool/src/seed.rs` | Before Milestone 4 |
| F8 | `CreateBucket` sends no location constraint, which is right only for `us-east-1` | `crates/devtool/src/seed.rs` | Milestone 8 |
| F9 | A seed that fails part-way does not print what it already created | `crates/devtool/src/seed.rs` | Any time |
| F10 | No test for a redrive policy that is present but wrong | `crates/devtool/tests` | Any time |
| F11 | The delete-queue helper exists twice in the tests | `crates/devtool/tests` | Any time |
| F12 | A signal in a short window at start-up can leave one child process running | `dev/dev.sh` | Goes away if D4 is approved |
| F13 | The API has no drain timeout, and a second Ctrl+C is ignored | `crates/api/src/main.rs` | Milestone 2 |
| F14 | Testing Library's cleanup between tests is not registered | `web/vite.config.ts` | Before a second render test |
| F15 | The same environment loading is repeated across scripts and recipes | `dev/*.sh`, `justfile` | Any time |
| F16 | Assumes binaries are in `${CARGO_TARGET_DIR:-target}/debug` | `dev/dev.sh` | Goes away if D4 is approved |
| F17 | `SSL_CERT_FILE` is exported before `cargo` and `pip` download; works on Ubuntu, unchecked elsewhere | `dev/emulator.env` users | With N1 |
| F18 | Nothing enforces that only `appenv` builds AWS configuration | Workspace lints | Start of Milestone 2, before a service gets an AWS client |
| F19 | An endpoint refused for a username or an uppercase scheme is reported as "not a valid URL" | `crates/appenv/src/lib.rs` | Any time |
| F20 | The README and decision 0002 do not mention the canonical-form rule (R19) | `README.md`, `docs/decisions/0002-*.md` | Any time |
| F21 | Unit tests use predictable temporary directory names | `crates/appenv` tests | Any time |

## Closed

| Date | Item | Evidence |
|---|---|---|
| 2026-12-22 | Milestone 1 criterion 4: StackPort pairing never run | Owner installed `python3.12-venv`. `just ui-check` exit 0; `just ui` listened on 127.0.0.1:8090 only; one endpoint, TLS verification on. See [decision 0004](decisions/0004-stackport-pairing.md). |
