# Open items

Last updated: 2026-12-22, branch `main`.

This file tracks what was not run, what waits on the owner, what was left
unfixed, and the current state. Update it whenever an item opens or closes, and
move closed items to [Closed](#closed) with the date and the evidence.

## State

### Milestones

| Milestone | Status |
|---|---|
| 1: environment | Built. All five criteria passed again in the final acceptance check on a clean clone of `b74705d` (2026-12-22). Waiting for the owner's review. |
| 2 to 8 | Not started. |

### Milestone 1 criteria

| # | Criterion | Result | Observed on | Evidence |
|---|---|---|---|---|
| 1 | From a clean clone, `just up` succeeds, and twice is harmless | Pass | `97df6d1`; clean clone of `b74705d` | On `b74705d`: first run exit 0 (`applied 1 migration`, five `created`); second run exit 0 (`applied 0 migrations`, five `exists`, id and start time of both containers unchanged). A new `dev/local.env` there has mode 600 and `PUBLISH_ADDR=0.0.0.0` |
| 2 | Integration test: SQS, S3, and a KMS P-256 signature verified with `p256` | Pass | `97df6d1`; clean clone of `b74705d` | `sqs_send_then_receive`, `s3_put_then_get`, `kms_p256_signature_verifies_with_p256` pass on the clean clone |
| 3 | Services refuse a non-loopback AWS endpoint | Pass | `97df6d1`; clean clone of `b74705d` | The `refuses_non_loopback` tests pass, and the `api`, `worker` and `signer` containers each exit 2 for `https://sqs.us-east-1.amazonaws.com` ("must be a loopback address") |
| 4 | StackPort shows the seeded queue and bucket | Pass (2026-12-22) | StackPort on the host, after `97df6d1`; as a container `bb1665e`, `8d7f2f6` and the clean clone of `b74705d` | On `b74705d`: `just ui-check` exit 0 and lists both queues and the bucket; `just ui` published on 127.0.0.1:8090 only, refused on the machine's network address, one endpoint with TLS verification on, Ctrl+C exit 0 with nothing left. Details in [decision 0004](decisions/0004-stackport-pairing.md) |
| 5 | `just check` passes | Pass | `97df6d1`; clean clone of `b74705d` | On `b74705d`: exit 0 in 236 s, 85 Rust tests passed, 2 ignored (helpers their parent tests run), 1 web test passed, `cargo deny` ok, `dev-check: ok` |

The final acceptance check ran on 2026-12-22 on a clean clone of `b74705d`, the
last commit of the containers work, with this project's volume deleted first.
Besides the five criteria it covered: `just reset` (exit 0, five `created`);
`just dev` with `/healthz` and the dashboard answering 200 on 127.0.0.1 and on
the machine's network address, while 5432, 9297 and the StackPort port were
refused on that address; `just up` while `just dev` ran (nothing recreated);
Ctrl+C (exit 0, nothing left, Postgres and the emulator untouched); and the
emulator restarted under `just dev` (N13). Its first attempt stopped for three
hours on a mistake in the check script, not in the product: the script sent the
interrupt to `just` alone instead of to its process group, as a terminal does,
and then waited without a limit.

### Containers and network access (2026-12-22)

Requested by the owner and built on the same branch
([decision 0005](decisions/0005-local-containers-and-network-access.md)), after
the checks above. It changed how `just up`, `dev`, `ui`, `ui-check` and `check`
work. In the main checkout at `c187cdb`: `just up` exit 0 and nothing recreated,
`just check` exit 0 (23 Compose layout tests among them, then `just dev-check`).
`just ui-check` exit 0 at `bb1665e`. After the final review's fixes, in the main
checkout at `8d7f2f6`: `just check` exit 0 with 32 Compose layout tests. `just up`
(nothing recreated), `just dev`, `just ui` and `just ui-check` were run on the
same code just before it was committed. The criteria above have not been checked
again on a clean clone (see N10).

### Repository

- Branch `main` holds all the work: `milestone-1-environment` was merged into it
  by fast-forward on 2026-12-22 at the owner's request, and then deleted.
- No remote. Nothing is pushed.
- The build records (rulings, reviews, check output) are in
  `.superpowers/sdd/2026-12-22-milestone-1-environment/progress.md` and
  `.superpowers/sdd/2026-12-22-local-containers-lan/progress.md`. They are
  Git-ignored and are to be deleted once the branch is merged. The rulings that
  still stand are copied below.

### Local stack on the development machine

Compose project `epoch70`. Postgres and the emulator run all the time, healthy
and seeded; the others only while their recipe runs.

| Container | Runs | Published ports | Image |
|---|---|---|---|
| `epoch70-postgres-1` | while the stack is up | 127.0.0.1:5432 | `postgres:19` |
| `epoch70-emulator-1` | while the stack is up | 127.0.0.1:9297; 0.0.0.0:3000 (for `api`); 127.0.0.1:8090 (for StackPort) | `epoch70-emulator` |
| `epoch70-api-1`, `-worker-1`, `-signer-1` | while `just dev` runs | none of their own: they share the emulator's network | `epoch70-services` |
| `epoch70-web-1` | while `just dev` runs | 0.0.0.0:5173 | `epoch70-web` |
| `epoch70-stackport-1` | while `just ui` runs | none of its own | `epoch70-stackport` |

- Networks: `epoch70_default`, and `epoch70_web` for `web` alone.
- Seeded: queue `patchfleet-local-events` with its dead-letter queue, bucket
  `patchfleet-local-artifacts`, one KMS key with its alias, one secret.
- `dev/local.env` (Git-ignored) sets `STACKPORT_PORT=8090`, because the UniFi
  controller holds port 8080 on this machine. It has no `PUBLISH_ADDR` line, so
  ports 3000 and 5173 are published on `0.0.0.0`.

### Changes made to the development machine

- Rust 1.100.1 through rustup (`~/.cargo`, `~/.rustup`, `PATH` line in the shell
  profile); `just` 1.60.0 and `cargo-deny` 0.22.3 through `cargo install`.
- nvm and Node 26.15.1.
- `python3.12-venv`, installed by the owner with `apt`. Nothing here needs it any
  more.
- `~/.aws/emulator/`, which the emulator writes on each start.
- Docker: images `amazonlinux:2023`, `postgres:19`, `epoch70-emulator`,
  `epoch70-services`, `epoch70-web`, `epoch70-stackport` and `rhysd/actionlint`;
  volume `epoch70_postgres-data`; the two networks above; build cache, and
  untagged old `epoch70-*` images from rebuild timing. Nothing was pruned.
- In the checkout, Git-ignored: `dev/local.env`, `target/`, `web/node_modules/`,
  and `dev/.venv-stackport/` and `dev/.stackport/`. The last two are no longer
  used and the owner may delete them.
- No other container on the machine was touched.

## Not run

| ID | What | Why | How to close |
|---|---|---|---|
| N1 | Anything on macOS | No macOS machine. Scripts were written for bash 3.2 and BSD tools but never run there. | Run `just up` twice, `just check`, `just dev`, `just ui-check` on a Mac |
| N2 | Anything on arm64 | No arm64 machine. The emulator image and the Rust build are untested there. | Same commands on an arm64 machine |
| N3 | The CI workflow, which now also builds the emulator, services and web images (not StackPort's) | The repository has no remote. The file passes `actionlint` only. The pinned action commits were checked once, early, and not again at the end. A cold `just check`, images rebuilt, took about 6 minutes on the development machine; the job's limit is 45. | Add a remote, push, and read the first run |
| N4 | Building the images, and StackPort, behind an HTTP proxy | No proxy in use here. `pip`, `npm` and `cargo` now run inside image builds, and StackPort's container sets `NO_PROXY=127.0.0.1`. | Run `just ui-check` and `just dev` on a machine that needs a proxy |
| N5 | The emulator health check when Docker injects proxy settings into containers | Not reproduced. The check uses `--noproxy '*'`. | Run `just up` on a machine whose Docker config sets a proxy |
| N6 | The StackPort page in a browser | Only the API behind the page was queried. | Open `http://127.0.0.1:8090` while `just ui` runs |
| N7 | The containers, the address lookup in `just dev` (`lan_address`, its `route` and `ipconfig` branch) and hot reload on macOS, with bash 3.2. Doubtful there: `env -0` in `compose_layout.rs`; `"${out##*$'\n'}"` in `dev/dev-check.sh`; noise from `ipconfig getifaddr ""` with no default route (`dev/dev.sh`); whether Docker Desktop binds `0.0.0.0:3000` and `:5173` on IPv6 too | No macOS machine | With N1, also run `just dev-check`, edit a web file while `just dev` runs, run `just dev` with no network, and `lsof -nP -iTCP -sTCP:LISTEN` |
| N8 | (closed 2026-12-22, see Closed) | | |
| N9 | `just up` replacing the emulator while `just ui` runs | Exercised live with `just dev` only; `just ui` uses the same code | Change `STACKPORT_PORT`, run `just up` while `just ui` runs |
| N10 | (closed 2026-12-22, see Closed) | | |
| N11 | Whether a host firewall filters ports 3000 and 5173 | Not verified on this machine. Docker's documentation says published ports bypass ufw and are accepted by firewalld (see the README) | From a second device, with the firewall as you intend to use it |
| N12 | `PUBLISH_ADDR` set to one non-loopback address of the machine | Only the Compose configuration tests use such a value; it was never run live | Set it in `dev/local.env`, run `just up`, then `just dev` and `just dev-check` |
| N13 | A crash or replacement of the emulator while `just ui` runs | The restart under `just dev` was run live (see Closed). `just ui` uses the same loop; its reaction was run once with a pretended loss only. | While `just ui` runs, `docker restart epoch70-emulator-1`; then `just up` |
| N14 | `just up` against a real Docker Engine older than 28 | Only 29.10.2 is here. A stub `docker` that reported 27.5.1, `garbage` and nothing was refused before any Compose project command. | Run `just up` on a machine with an older engine |

## Decisions for the owner

| ID | Decision | Notes |
|---|---|---|
| D1 | (closed 2026-12-22, see Closed) | |
| D2 | Accept Milestone 1 and start Milestone 2 | Milestone 2 starts with a plan for review. |
| D5 | Spec gaps found while writing the threat model | (a) A compromised API server could forge approvals. (b) It could enrol an attacker's host key (rule 4). (c) Key rotation (rule 15) does not recover from a stolen signing key. (d) Proposal: add a bucket-policy check to Milestone 8. See [the threat model](threat-model.md). |
| D6 | `DATABASE_URL` is not covered by the start-up guard, and `sqlx` is built without TLS | Fine while the database is reachable on loopback only, which decision 0005 keeps. No service container has a `DATABASE_URL` yet; from a container the host will be `postgres`, over the Compose network. Must change before Milestone 8. |
| D7 | `API_BIND` accepts any address | In its container the API listens on `0.0.0.0:3000` (decision 0005), and `PUBLISH_ADDR` decides who reaches it. An `api` started on the host still defaults to `127.0.0.1:3000`. |
| D8 | Base images are pinned by tag, not by digest | `postgres:19`, `amazonlinux:2023`, `rust:1.100.1-slim-bookworm`, `debian:bookworm-slim`, `node:26.15.1-bookworm-slim`, `python:3.12-slim-bookworm`. |
| D9 | `dev/emulator.env` keeps the spec's exact text | It does not clear per-service endpoint or web-identity variables for tools outside the Rust guard, such as the AWS CLI. |
| D10 | StackPort's own Python dependencies are not pinned | Only `stackport==0.4.16` is. The rest are resolved when the image is built. |
| D11 | `devtool` and the tests connect as the `postgres` superuser | Service roles arrive with Milestone 2. |
| D12 | Emulator size limits (risk for Milestone 5) | StackPort's documentation says the emulator limits requests to 16 MiB and S3 to 64 MiB per bucket, 128 MiB in total. Not confirmed in AWS's guide. Matters for raw OSV snapshots. |
| D13 | Libraries beyond the spec's list | Listed with reasons in the [README](../README.md#libraries-beyond-the-specs-list). |
| D14 | The API and the dashboard are plain HTTP on the local network | Logins arrive in Milestone 2; passwords and session cookies would cross the network unencrypted. Choose TLS, or `PUBLISH_ADDR=127.0.0.1` as the default, before then. |
| D15 | The minimum Docker Engine version is now 28.0.0 | Before it, other devices on the network segment can reach ports published on 127.0.0.1: StackPort (no login), the emulator and Postgres. `just up` refuses an older engine, a version it cannot read, and pre-releases of 28.0.0. The cost is that a developer on an old engine must upgrade. |
| D16 | StackPort can be reached by web pages in the developer's browser | A page could try cross-site requests (CSRF) or DNS rebinding against `127.0.0.1` while `just ui` runs. StackPort has no login. Not examined. |
| D17 | The `web` container may open connections to the internet, the local network and host services on `0.0.0.0` | Its own network separates it from the stack only. Blocking this needs an internal network or firewall rules. |
| D18 | The API, which is reachable from the network, shares a network namespace with StackPort and the emulator | Harmless while it serves only `/healthz`. From Milestone 2, a server-side request forgery flaw in it would reach both on 127.0.0.1. |
| D19 | Rootless Docker, a remote `DOCKER_HOST` and a remote `DOCKER_CONTEXT` are unsupported, and nothing checks for them | On a remote engine, "127.0.0.1" and the mounted directories are the other machine's. Decide whether `just up` should refuse them. |
| D20 | The API may see Docker's address instead of the client's, because of address translation | Not examined. Matters for the rate limits of Milestone 2. |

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
| R15 | StackPort sees only `https://127.0.0.1:9297`, keeps its settings inside its container (in `dev/.stackport` until decision 0005), and `ui-check` matches whole names | Saved StackPort settings are lost when the container is removed |
| R19 | The guard accepts an endpoint only in its exact canonical loopback form | An unusual but valid loopback spelling is refused with an error |
| R20 | The final fix wave left out F17 and F18 below | Both stay open |
| L0 | After the owner approved the design, the plan was written and carried out without a second stop for plan review | Rework on a branch nobody has merged |
| L1 | With `just dev` running, `just dev-check` checks its containers and leaves them; with only some of them there it fails; with none it starts its own | One script branch |
| L2 | Commit trailers name the model that wrote the commit | None |
| L4 | SIGTERM sent to the `just` process exits 143, while the containers are still removed; Ctrl+C and SIGHUP exit 0 | A supervisor that sends SIGTERM to `just` sees a failure |
| L5 | `just up` removes the app and StackPort containers when it replaced the emulator, and never recreates them | `just dev` or `just ui` is started again by hand |
| L7 | That removal also runs when `up` replaced the emulator and then failed | A few lines in `dev/up.sh` |
| L8 | The `web` container has a network of its own | Milestone 2 must add a deliberate link if the dev server is to proxy the API |
| L11 | `just up` refuses a Docker Engine older than 28, or one whose version it cannot read, instead of warning (see D15) | A developer on an older engine must upgrade Docker before `just up` works |

R5, R9 and R14 were withdrawn or superseded. R16, R17, R18, L3 and L6 were
about the order of work and have no lasting effect. R ids are from Milestone 1,
L ids from the containers work.

One action was blocked: auto mode refused a step that would have installed `pip`
with `get-pip.py` to get around the missing `venv` module. That approach was
dropped and not retried another way.

During the containers work the permission system blocked one command of a
subagent. It combined a dry run of `down` with a direct `compose up` that would
have recreated the emulator outside `just up`. It was not retried. `just down`
and `just reset` with the new profiles had not been run when this was written
(N10).

In the final fix wave it blocked a second one: a test script of a subagent that
ran `rm` on its own scratch files. None of it ran; the subagent ran the tests
again without the removals, and nobody retried the blocked command.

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
| F13 | The API has no drain timeout, and a second Ctrl+C is ignored | `crates/api/src/main.rs` | Milestone 2 |
| F14 | Testing Library's cleanup between tests is not registered | `web/vite.config.ts` | Before a second render test |
| F15 | The same environment loading is repeated across scripts and recipes | `dev/*.sh`, `justfile` | Any time |
| F17 | `SSL_CERT_FILE` is exported before `cargo` downloads; works on Ubuntu, unchecked elsewhere | `dev/emulator.env` users | With N1 |
| F18 | Nothing enforces that only `appenv` builds AWS configuration | Workspace lints | Start of Milestone 2, before a service gets an AWS client |
| F19 | An endpoint refused for a username or an uppercase scheme is reported as "not a valid URL" | `crates/appenv/src/lib.rs` | Any time |
| F21 | Unit tests use predictable temporary directory names | `crates/appenv` tests | Any time |
| F23 | A bad `PUBLISH_ADDR` or `STACKPORT_PORT`, or a `dev/local.env` that is unreadable, has Windows line endings or contains a failing line, also stops `just down` and `just reset` (with a one-line message) | `dev/compose-env.sh` | Any time |
| F24 | If the dashboard never becomes healthy, `just dev` keeps following the container logs but prints no addresses | `dev/app-containers.sh` | Any time |
| F25 | Concurrent runs of `just dev-check` share the name `epoch70-dev-check`, and a second run removes the container of the first (the wrong hint is fixed, see Closed) | `dev/dev-check.sh` | Any time |
| F26 | When it starts its own containers, `dev-check` does not check that port 5173 is free on the host, so a Vite server there could answer instead (likely on macOS only) | `dev/dev-check.sh` | With N7 |
| F27 | Two `just dev` started at the same instant can both pass the free check | `dev/dev.sh` | Any time |
| F30 | No repeatable test for the clean-up of `just up` after a failed `up`; it was checked once with a stub `docker` | `dev/up.sh` | Before the next change to that step |
| F31 | The one-off containers of `just ui-check` have no signal handling of their own | `dev/stackport.sh` | Any time |
| F32 | `just up` does not notice an emulator that was restarted under the same container id **before** it ran, for example by `docker restart`. `just dev` and `just ui` notice and stop by themselves, so this leaves only containers whose `just dev` was killed. A restart by `just up` itself is noticed (see Closed) | `dev/up.sh` | Any time; `docker rm -f` the app containers |
| F33 | A program that starts `just dev` as a session leader and then drops the terminal leaves it running; an interactive shell does not | `dev/dev.sh` | If such a caller appears |
| F35 | Port checks always probe 127.0.0.1. With `PUBLISH_ADDR` set to one address of the machine they can report a false "in use", or miss a program that holds the port on that address | `dev/port.sh`, `dev/up.sh`, `dev/dev.sh` | With N12 |
| F36 | `just dev-check` reads Vite's output format (`import` at the start of a line, double quotes); a Vite upgrade can make `just check` fail falsely | `dev/dev-check.sh` | At the next Vite upgrade |
| F37 | `just down` while `just dev` runs: everything is removed and `just down` exits 0, but `just dev` ends with exit 1 and the misleading line "could not remove the containers: run `docker rm -f ...`", because its own removal meets the one already in progress. Seen in the final acceptance check on `b74705d`. | `dev/app-containers.sh` | Any time |
| F38 | A program that sends an interrupt to `just` alone, not to its process group, does not stop `just dev`: `just` waits for the recipe, which never received the signal. A terminal's Ctrl+C reaches the whole group and works (exit 0). Related to F33. | `justfile`, `dev/dev.sh` | If such a caller appears |

## Closed

| Date | Item | Evidence |
|---|---|---|
| 2026-12-22 | Milestone 1 criterion 4: StackPort pairing never run | Owner installed `python3.12-venv`. The run with StackPort on the host: `just ui-check` exit 0; `just ui` listened on 127.0.0.1:8090 only; one endpoint, TLS verification on. As a container it is published there instead, by the emulator container (decision 0005). See [decision 0004](decisions/0004-stackport-pairing.md). |
| 2026-12-22 | D3: which local services listen on `0.0.0.0` | Owner: "Web and API only". `docker ps` shows 0.0.0.0 on 3000 and 5173 only; `compose_layout` tests assert it. [Decision 0005](decisions/0005-local-containers-and-network-access.md). |
| 2026-12-22 | D4: run every service in a container | Owner approved the design. `api`, `worker`, `signer`, `web` and StackPort run as containers; `just dev-check` and `just ui-check` exit 0. Decision 0005. |
| 2026-12-22 | F12: a signal at start-up could leave a child process running | `dev/dev.sh` starts no host process of its own services. On `cff18d5`, SIGINT at 12 moments between 0.1 and 4 s after start: status 0, nothing left. The signal handling was rewritten in `6412fa4` (10 moments there) and moved to `dev/app-containers.sh` in `bb1665e`; the timing sweep was not repeated after the move. |
| 2026-12-22 | F16: `dev/dev.sh` assumed binaries in `target/debug` | The services run from the `epoch70-services` image; the script names no target directory. |
| 2026-12-22 | F20: canonical-form rule not documented | Added to the README's safety guard and to decision 0002. |
| 2026-12-22 | F22: after a failed `up` that had replaced the emulator, app containers could stay up on a dead network | `dev/up.sh` now removes them whether or not `up` succeeded (`bb1665e`); checked with a stub `docker`: removal ran, exit status 17 kept. |
| 2026-12-22 | F25 (the hint): a leftover `epoch70-dev-check` container led to a wrong message | `just dev-check` removes it first (`8d7f2f6`). Run with such a container left on purpose: exit 0, nothing left. |
| 2026-12-22 | F28: a comment named `remove_app_containers` | Corrected in `8d7f2f6`. |
| 2026-12-22 | F29: a Compose error was reported as "does not publish ..." | `check_published` in `dev/app-containers.sh` reports it separately, for `just ui`, `dev` and `dev-check` (`8d7f2f6`); test `a_port_published_elsewhere_is_noticed`. |
| 2026-12-22 | F32 (in part): an emulator started again under the same id was not noticed | `just up` compares id and start time before and after; `just dev` and `just ui` watch both (`8d7f2f6`). Tested with made-up values; the live check is N13. |
| 2026-12-22 | F34: `just dev` did not notice port 3000 published on another address | `just dev` and `just dev-check` stop before building or starting anything (`8d7f2f6`). The helper was run against the live emulator with the expected address, another address and an unreachable daemon. |
| 2026-12-22 | Final review: loopback ports on old engines, unreadable `dev/local.env` meaning `0.0.0.0`, `dev/.env` and `PATCHFLEET_LOCAL_ENV` changing settings, weak layout tests | Fixed in `2b9eedb` and `8d7f2f6`; each has a test in `compose_layout.rs`. |
| 2026-12-22 | N10: `just down` and `just reset` with the `app` and `ui` profiles; the criteria on a clean clone | Final acceptance check on `b74705d`. `just down` while `just dev` ran: exit 0, no container of the project left (see F37 for the line `just dev` prints). `just reset` in the clean clone: exit 0, `applied 1 migration`, five `created`. The five criteria: see the table under State. |
| 2026-12-22 | N13 (in part): the emulator restarted while `just dev` runs | On `b74705d`, `docker restart` of the emulator of a throwaway stack: `just dev` exited 1 within a second with "the emulator was restarted or replaced: run `just up`, then `just dev` again" and removed its four containers; `just up` then exit 0 with five `created`; `just dev-check` ok. |
| 2026-12-22 | The local database password printed once in a subagent's session output | The volume was deleted for the acceptance check and `dev/local.env` was regenerated, so the printed password is no longer in use. |
| 2026-12-22 | N8: the dashboard from a second device | The owner opened the dashboard at the machine's network address from another device on the same network while `just dev` ran from the main checkout ("Works now"). An earlier attempt by the owner had failed while the acceptance check's copy of the stack was serving; that failure was not reproduced and its cause is not known. The API address was not reported separately. |
| 2026-12-22 | D1: keep the branch, or merge it into `main` | Owner: "Merge to main". Fast-forward of `main` to `9badc23`; `just check` on `main` then exit 0 (85 Rust tests passed, 2 ignored, 1 web test, `dev-check: ok`). Not pushed: there is no remote. |
