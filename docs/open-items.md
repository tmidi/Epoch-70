# Open items

Last updated: 2026-12-23, branch `main`.

This file tracks what was not run, what waits on the owner, what was left
unfixed, and the current state. Update it whenever an item opens or closes, and
move closed items to [Closed](#closed) with the date and the evidence.

## State

### Milestones

| Milestone | Status |
|---|---|
| 1: environment | Built and merged into `main` on 2026-12-22 at the owner's request. All five criteria passed in the final acceptance check on a clean clone of `7f49947`. |
| 2: tenants and identity | Built and merged into `main` on 2026-12-23 at the owner's request. All five criteria passed in the acceptance check on a clean clone of `52c6991`. |
| 3 to 8 | Not started. |

### Milestone 2 criteria

| # | Criterion | Result | Observed on | Evidence |
|---|---|---|---|---|
| 1 | For every tenant table, tenant A cannot read, insert, update or delete tenant B's rows | Pass | clean clone of `52c6991` | `crates/db/tests/isolation.rs`: 4 passed. `every_tenant_table_has_a_fixture` fails when a tenant table has no fixture, and `crates/db/tests/catalog.rs` pins each table's policy and the exact grants |
| 2 | A query with no tenant set returns zero rows | Pass | clean clone of `52c6991` | `no_tenant_set_returns_zero_rows` |
| 3 | Expired, exhausted and revoked tokens fail | Pass | clean clone of `52c6991` | `crates/db/tests/tokens.rs` (14 passed) and, through the route, `an_expired_an_exhausted_a_revoked_and_an_unknown_token_all_fail_the_same_way`. Live: a second enrollment with a used single-use token was refused and wrote no state |
| 4 | Altered, replayed, late and revoked-host requests fail | Pass | clean clone of `52c6991` | `crates/api/tests/agent_requests.rs`: nine `an_altered_…_fails` tests, `a_replayed_request_fails`, `a_request_301_seconds_old_fails`, `a_revoked_host_fails`. Live: a check-in after the host was revoked was refused with 401 |
| 5 | Two simultaneous uses of a single-use token enroll exactly one host | Pass | clean clone of `52c6991` | The race test in `crates/db/tests/tokens.rs` (50 rounds) and `two_simultaneous_requests_with_a_single_use_token_enroll_exactly_one_host` through the router (25 rounds) |

The acceptance check ran on 2026-12-23 on a clean clone of `52c6991`, the last
commit that changes code, with this project's volume deleted first:

- `just reset`: exit 0, `applied 4 migrations`, eight `created` lines (two
  queues, bucket, key, secret, tenant, signing key, admin user).
- `just up` again: exit 0, `applied 0 migrations`, eight `exists` lines, id and
  start time of both containers unchanged.
- `just check`: exit 0 in 300 s. 395 Rust tests passed, 0 failed, 2 ignored
  (helpers their parent tests run); 1 web test passed; `just release-flags`
  found no insecure HTTP option in the release agent; `cargo deny` ok;
  `dev-check: ok`.
- Live, against `just dev` in the clone, on 127.0.0.1:3000:
  - The seeded admin logged in (200). The cookie is `__Host-patchfleet_session`
    with `Secure; HttpOnly; SameSite=Strict; Max-Age=43200`.
  - A `POST` without the CSRF token: `403 csrf_failed`.
  - A token was created (201, one use, 24 hours). The database holds a 32-byte
    hash of it and no row with the token's text.
  - A debug-build agent enrolled over plain HTTP with `--allow-insecure-http`
    (`enrolled: host …, tenant …`). Its state directory has mode 700 and its
    three files mode 600.
  - The same token a second time: refused, exit 1, nothing written.
  - A check-in: `ok`, and `hosts.last_seen_at` went from empty to set. The agent
    has no check-in command yet (Milestone 3 builds its loop), so a ten-line
    throwaway program called the library function the tests use.
  - The audit log listed `host.enrolled` (by the token), `enrollment_token.created`
    and `session.created` (by the user), and the four seed entries.
  - The host was revoked (204), the next check-in was refused with 401, and
    `host.revoked` appeared in the audit log.
  - Logout 204; the old cookie then got `401 unauthenticated`.
  - The admin password, the token, the cookie and the CSRF token each occur 0
    times in the output of `just dev` and in the API container's log.
- `just dev` stopped with exit 0 on an interrupt to its process group, and only
  Postgres and the emulator were left.

Afterwards the main checkout's stack was restored with `just reset` (exit 0,
eight `created`) and `just up` (eight `exists`). With `just dev` there, the API
and the dashboard answered 200 on the machine's network address and the admin
logged in (200).

The first attempt of the check failed on a mistake in the check script, not in
the product: the script did not change `STACKPORT_PORT` in the clone's new
`dev/local.env`, and port 8080 is taken on this machine. That attempt had
already deleted the volume, so the local stack was down for a few minutes.

The final whole-branch review (Opus, 2026-12-23) found no critical issue and
nothing that an outsider, another tenant, a token holder or an enrolled host
could exploit. Its findings were fixed in one wave (`211b14a` to `52c6991`), and
one re-review found every item addressed. What it left open is under D21 to D27
and F39 to F74 below.

### Milestone 1 criteria

| # | Criterion | Result | Observed on | Evidence |
|---|---|---|---|---|
| 1 | From a clean clone, `just up` succeeds, and twice is harmless | Pass | `6858005`; clean clone of `7f49947` | On `7f49947`: first run exit 0 (`applied 1 migration`, five `created`); second run exit 0 (`applied 0 migrations`, five `exists`, id and start time of both containers unchanged). A new `dev/local.env` there has mode 600 and `PUBLISH_ADDR=0.0.0.0` |
| 2 | Integration test: SQS, S3, and a KMS P-256 signature verified with `p256` | Pass | `6858005`; clean clone of `7f49947` | `sqs_send_then_receive`, `s3_put_then_get`, `kms_p256_signature_verifies_with_p256` pass on the clean clone |
| 3 | Services refuse a non-loopback AWS endpoint | Pass | `6858005`; clean clone of `7f49947` | The `refuses_non_loopback` tests pass, and the `api`, `worker` and `signer` containers each exit 2 for `https://sqs.us-east-1.amazonaws.com` ("must be a loopback address") |
| 4 | StackPort shows the seeded queue and bucket | Pass (2026-12-22) | StackPort on the host, after `6858005`; as a container `b32ca21`, `83be665` and the clean clone of `7f49947` | On `7f49947`: `just ui-check` exit 0 and lists both queues and the bucket; `just ui` published on 127.0.0.1:8090 only, refused on the machine's network address, one endpoint with TLS verification on, Ctrl+C exit 0 with nothing left. Details in [decision 0004](decisions/0004-stackport-pairing.md) |
| 5 | `just check` passes | Pass | `6858005`; clean clone of `7f49947` | On `7f49947`: exit 0 in 236 s, 85 Rust tests passed, 2 ignored (helpers their parent tests run), 1 web test passed, `cargo deny` ok, `dev-check: ok` |

The final acceptance check ran on 2026-12-22 on a clean clone of `7f49947`, the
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
work. In the main checkout at `435857b`: `just up` exit 0 and nothing recreated,
`just check` exit 0 (23 Compose layout tests among them, then `just dev-check`).
`just ui-check` exit 0 at `b32ca21`. After the final review's fixes, in the main
checkout at `83be665`: `just check` exit 0 with 32 Compose layout tests. `just up`
(nothing recreated), `just dev`, `just ui` and `just ui-check` were run on the
same code just before it was committed. The criteria above have not been checked
again on a clean clone (see N10).

### Repository

- Branch `main` holds Milestone 1: `milestone-1-environment` was merged into it
  by fast-forward on 2026-12-22 at the owner's request, and then deleted.
- `milestone-2-tenants-identity` was merged into `main` by fast-forward on
  2026-12-23 at the owner's request, and then deleted. `just check` on `main`
  at `9b14397` then exit 0 (395 Rust tests passed, 2 ignored, 1 web test,
  `dev-check: ok`).
- Remote `origin` is `https://github.com/tmidi/Epoch-70.git`, a public
  repository. `main` was pushed to it on 2026-12-23 at the owner's request.
- Before that push, the author and committer address of all 81 commits was
  changed at the owner's request, which gave every commit a new id. The ids in
  this file are the new ones. Files, dates and messages are unchanged; a few
  commit messages still quote old ids. The branch
  `backup-before-address-rewrite` keeps the old commits locally and is not
  pushed.
- The build records (rulings, reviews, check output) are in
  `.superpowers/sdd/2026-12-22-milestone-1-environment/progress.md`,
  `.superpowers/sdd/2026-12-22-local-containers-lan/progress.md` and
  `.superpowers/sdd/2026-12-22-milestone-2-tenants-identity/progress.md`. They
  are Git-ignored, and the owner may delete them. The rulings that still stand
  are copied below.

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
  `patchfleet-local-artifacts`, one KMS key with its alias, the secret
  `patchfleet-local/session-key`, the tenant "Local development" with its
  job-signing key, and the admin user `admin@patchfleet.test`.
- `dev/local.env` (Git-ignored, mode 600) sets `STACKPORT_PORT=8090`, because
  the UniFi controller holds port 8080 on this machine, and
  `PUBLISH_ADDR=0.0.0.0`. Since Milestone 2 it also holds the password of the
  services' database role and the admin's e-mail address and random password.
- `dev/keys/local-job-signing.pem` (Git-ignored, directory mode 700, file mode
  600) is the local tenant's job-signing key. It is kept out of image builds.
- The database was created anew on 2026-12-23 by the acceptance check: it holds
  the seed only.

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
- Milestone 2: database roles `patchfleet_app` and `patchfleet_definer`; the
  new lines in `dev/local.env` and the key under `dev/keys/` named above. The
  project's volume was deleted and recreated twice on 2026-12-23 (acceptance
  check, then `just reset` in the main checkout).
- No other container on the machine was touched.
- The machine restarted twice during the Milestone 2 work (2026-12-22 and
  2026-12-23). Nothing here asked for it; the cause was not looked into. After
  each, `just up` was run and the work went on from the last commit.

## Not run

| ID | What | Why | How to close |
|---|---|---|---|
| N1 | Anything on macOS | No macOS machine. Scripts were written for bash 3.2 and BSD tools but never run there. | Run `just up` twice, `just check`, `just dev`, `just ui-check` on a Mac |
| N2 | Anything on arm64 | No arm64 machine. The emulator image and the Rust build are untested there. | Same commands on an arm64 machine |
| N3 | The CI workflow, which now also builds the emulator, services and web images (not StackPort's) | It had never run before the first push on 2026-12-23; its first run has not been read yet. The file passes `actionlint` only. The pinned action commits were checked once, early, and not again at the end. A cold `just check`, images rebuilt, took about 6 minutes on the development machine; the job's limit is 45. | Read the first run on GitHub |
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
| N15 | A login, token or enrollment from a second device on the network | Everything live ran on the development machine, also when it used the machine's network address | From another device: the README's "Log in locally" example with the machine's address in place of 127.0.0.1 |
| N16 | Which address the API sees for a client on another device (see D20) | Measured from the development machine only | A wrong login from another device, then `select key from login_throttle` |
| N17 | Migration 0004 on a database that holds used nonces and many rows | The local database held 4 sessions, 6 tokens, 6 hosts, 30 audit entries and no nonce when it was upgraded (`applied 1 migration`, every count unchanged; run by the fix subagent). A scratch database with one row of each kind was upgraded too. | Covered when a longer-lived database first exists |
| N18 | Any Milestone 2 code on macOS or another Linux distribution | No such machine. `just test` passes on Ubuntu or Debian only: the agent reads `/proc/sys/kernel/hostname` and `/etc/os-release` (README, prerequisites) | With N1 |
| N19 | The migrations as an owner that is not a superuser | Done once by hand in Task 2 by a subagent; nothing repeats it. Milestone 8 needs `GRANT patchfleet_definer … WITH SET TRUE` to the owner first | Before Milestone 8 |
| N20 | The agent's handling of links in its state directory (two cases) | Shown once with `strace` fault injection by a subagent, no automated test | F58 |
| N21 | The README's login example with `http_proxy` set | The example passes `--noproxy '*'` to every `curl`; never run with a proxy variable set | Run it with `http_proxy` set to an unused port |
| N22 | The fix subagents' own failing-first runs and the mutation runs in the task reviews | Reported by subagents with output; not repeated by the controller. The controller ran `just check` on each task's head and on `52c6991` | None needed unless a result is doubted |
| N23 | `just dev` started in the background straight from an interactive shell with job control | Once, on 2026-12-23, it ended within a second with exit 0 and no message. Started from a script, as in every other run, it worked. Not looked into (related: F33, F38) | `setsid just dev &` from an interactive bash, read its output |

## Decisions for the owner

| ID | Decision | Notes |
|---|---|---|
| D1 | (closed 2026-12-22, see Closed) | |
| D2 | (closed 2026-12-23, see Closed) | |
| D2a | Start Milestone 3 | It starts with a plan. It needs virtual machines for the agent; say where those may run. The merge of Milestone 2 is closed (see Closed). |
| D2b | What "implement the plan end to end" covered | Read as Milestone 2 only (ruling M0), because the spec says to stop for review after each milestone. If it meant all remaining milestones, say so. |
| D5 | Spec gaps found while writing the threat model | (a) A compromised API server could forge approvals. (b) It could enrol an attacker's host key (rule 4). (c) Key rotation (rule 15) does not recover from a stolen signing key. (d) Proposal: add a bucket-policy check to Milestone 8. See [the threat model](threat-model.md). |
| D6 | `DATABASE_URL` is not covered by the start-up guard, and `sqlx` is built without TLS | Fine while the database is reachable on loopback only, which decision 0005 keeps. No service container has a `DATABASE_URL` yet; from a container the host will be `postgres`, over the Compose network. Must change before Milestone 8. |
| D7 | `API_BIND` accepts any address | In its container the API listens on `0.0.0.0:3000` (decision 0005), and `PUBLISH_ADDR` decides who reaches it. An `api` started on the host still defaults to `127.0.0.1:3000`. |
| D8 | Base images are pinned by tag, not by digest | `postgres:19`, `amazonlinux:2023`, `rust:1.100.1-slim-bookworm`, `debian:bookworm-slim`, `node:26.15.1-bookworm-slim`, `python:3.12-slim-bookworm`. |
| D9 | `dev/emulator.env` keeps the spec's exact text | It does not clear per-service endpoint or web-identity variables for tools outside the Rust guard, such as the AWS CLI. |
| D10 | StackPort's own Python dependencies are not pinned | Only `stackport==0.4.16` is. The rest are resolved when the image is built. |
| D11 | `devtool migrate` and `seed`, and the tests' set-up, connect as the `postgres` superuser | The services now connect as `patchfleet_app`, which owns no table and cannot bypass row-level security ([decision 0006](decisions/0006-tenant-isolation-and-database-roles.md)). A non-superuser owner is needed before Milestone 8 (N19). |
| D12 | Emulator size limits (risk for Milestone 5) | StackPort's documentation says the emulator limits requests to 16 MiB and S3 to 64 MiB per bucket, 128 MiB in total. Not confirmed in AWS's guide. Matters for raw OSV snapshots. |
| D13 | Libraries beyond the spec's list | Listed with reasons in the [README](../README.md#libraries-beyond-the-specs-list). |
| D14 | **Due now.** The API and the dashboard are plain HTTP on the local network, and logins exist | With `PUBLISH_ADDR=0.0.0.0`, which the owner asked for, the admin password and the session cookie cross the network unencrypted when used from another device. Browsers also drop a `Secure` cookie on plain HTTP except on localhost, so a dashboard login from another device will not work in Milestone 6 without TLS. The admin password is random (32 hex digits) for that reason. Choose: TLS for local use, or `PUBLISH_ADDR=127.0.0.1` as the default. |
| D15 | The minimum Docker Engine version is now 28.0.0 | Before it, other devices on the network segment can reach ports published on 127.0.0.1: StackPort (no login), the emulator and Postgres. `just up` refuses an older engine, a version it cannot read, and pre-releases of 28.0.0. The cost is that a developer on an old engine must upgrade. |
| D16 | StackPort can be reached by web pages in the developer's browser | A page could try cross-site requests (CSRF) or DNS rebinding against `127.0.0.1` while `just ui` runs. StackPort has no login. Not examined. |
| D17 | The `web` container may open connections to the internet, the local network and host services on `0.0.0.0` | Its own network separates it from the stack only. Blocking this needs an internal network or firewall rules. |
| D18 | The API, which is reachable from the network, shares a network namespace with StackPort and the emulator | The API now serves logins and agent requests. It makes no outgoing request to an address a client supplies, so no such flaw is known. One in a later milestone would reach both on 127.0.0.1. |
| D19 | Rootless Docker, a remote `DOCKER_HOST` and a remote `DOCKER_CONTEXT` are unsupported, and nothing checks for them | On a remote engine, "127.0.0.1" and the mounted directories are the other machine's. Decide whether `just up` should refuse them. |
| D20 | The API sees Docker's address for some clients | Measured on 2026-12-23 from the development machine: a request to 127.0.0.1:3000 arrives from the Docker network's gateway address, so all clients on the machine share one address for the limit of 30 logins in 15 minutes. A request to the machine's network address arrives from that address. Another device was not measured (N16). The limit of 5 per e-mail address does not depend on this. |
| D21 | What suspending a tenant does | Today it shuts out the tenant's sessions, tokens and hosts while it lasts (ruling M7), and making it active again revives every one that has not expired. Nothing but a database function suspends a tenant yet. The final review recommends that suspension delete the sessions and leave hosts and tokens. Decide when a suspend command is built. |
| D22 | No way to disable a user, change a password or end another user's sessions | Rule 17 gives admins "users", and section 8 names no such route. Needed before any customer. Today the owner can remove a membership in the database. |
| D23 | Failed and rate-limited logins and refused agent requests are not in the audit log | Rule 18 covers state changes. A failed login for an unknown address has no tenant to record it under. They are in the service log. |
| D24 | No limit on password checks running at once | Each Argon2id check takes about 19 MiB. The limit of 30 attempts per client address bounds one source, not many. A limit needs a small addition the plan does not name. Related: no time limit on slow request bodies, and F13. |
| D25 | Row-level security does not contain an SQL injection in the API | The services' role can set the tenant to any value, as the spec's design requires. Since migration 0004 it cannot undo a revocation, delete fresh nonces or choose ids and times. It can still read every tenant, write an audit entry with a false actor, and insert a session row that reads as a member. Changing data through such a session needs a CSRF token bound to that user and tenant, made with a key that is not in the database. No injection is known. See the [threat model](threat-model.md). |
| D26 | Migration 0004 and the CSRF token's binding go beyond the plan | Both were added after the final review (rulings M21 and M22) and are merged. 0004 is applied to the local database; undoing it now needs a new migration. |
| D27 | `rcgen`, a library the plan does not name, is used by the agent's tests only | It makes a throwaway TLS certificate so that no test key is committed (ruling M16). |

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

Rulings of Milestone 2 (M ids):

| ID | Ruling | Cost if wrong |
|---|---|---|
| M0 | "Implement the plan end to end" means Milestone 2, planned and built without a separate stop for plan review, then a stop for the owner's review (see D2b) | Rework on an unmerged branch; or the later milestones still to start |
| M1 | The final review ran on Opus, since the owner named the three models to use | A weaker final review; the owner can ask for another |
| M2 | `patchfleet_db::testing` gives tests URLs, not a pool. Since the fix wave it also has two helpers that run a statement and return nothing (F72) | Move the helpers |
| M3 | The role `patchfleet_definer` is created by migration 0002, its grants and functions by 0003 | None |
| M4 | `devtool` may depend on the API crate for the password hash | Move the hashing to a small shared crate |
| M5, M9, M10, M13, M15, M17, M18, M20 | Minor review findings were fixed in the same round as the important ones instead of being deferred | Larger fix rounds |
| M6 | `create_user` takes a tenant and writes `user.created` there, because `users` has no tenant and every audit entry needs one | One signature |
| M7 | A tenant that is not active is shut out everywhere: login, sessions, enrollment and hosts (see D21) | One condition in each of four functions |
| M8 | The login limit counts an attempt before the password is checked, in one atomic step, and forgives it after a success | A correct login made while the limit is reached is refused too |
| M11 | One fix round was given to a new Haiku subagent with a written brief | None; its re-review passed |
| M12 | D14 stays the owner's decision; the default `0.0.0.0` is kept as the owner asked; the admin password must be random | See D14 |
| M14 | Used nonces are kept 15 minutes, not the plan's 10, with a compile-time check of the margin over the ±5-minute window | A slightly larger table |
| M16 | `rcgen` is allowed as a test-only dependency of the agent (D27) | One more library in the lock file |
| M19 | The acceptance check ran once, on the final commit after the final review's fixes | None |
| M21 | The CSRF token is bound to the user and the tenant, which changes the plan's decision P5 (D26) | Local sessions from before the change must log in again |
| M22 | Migration 0004 was added in the final fix wave (D25, D26) | A larger fix wave; undoing it after the merge needs a new migration |
| M23 | F18 was closed in the fix wave. F13 moved to Milestone 3 | A hanging connection is cut by Compose's stop timeout |
| M24 | This file is updated by the controller, not by a subagent | None |
| M25 | The one fixer finished the wave after its stop on `aws-config`, and also made the audit log tolerate an unreadable entry | Two more commits in the reviewed range |
| M26 | The re-review's three minor findings were not fixed, since there is one fix wave only (F39, F40, F72) | F39 needs SQL as the services' role and gives no access |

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

During Milestone 2 it blocked a third: in the Task 7 fix round, a subagent's
command to remove a throwaway directory of made-up values in the session's
scratch folder. The subagent went on without it, and nobody retried it.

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
| F13 | The API has no drain timeout, and a second Ctrl+C is ignored. Was due in Milestone 2; moved (ruling M23) | `crates/api/src/main.rs` | Milestone 3 |
| F14 | Testing Library's cleanup between tests is not registered | `web/vite.config.ts` | Before a second render test |
| F15 | The same environment loading is repeated across scripts and recipes | `dev/*.sh`, `justfile` | Any time |
| F17 | `SSL_CERT_FILE` is exported before `cargo` downloads; works on Ubuntu, unchecked elsewhere | `dev/emulator.env` users | With N1 |
| F18 | (closed 2026-12-23, see Closed) | | |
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
| F37 | `just down` while `just dev` runs: everything is removed and `just down` exits 0, but `just dev` ends with exit 1 and the misleading line "could not remove the containers: run `docker rm -f ...`", because its own removal meets the one already in progress. Seen in the final acceptance check on `7f49947`. | `dev/app-containers.sh` | Any time |
| F38 | A program that sends an interrupt to `just` alone, not to its process group, does not stop `just dev`: `just` waits for the recipe, which never received the signal. A terminal's Ctrl+C reaches the whole group and works (exit 0). Related to F33. | `justfile`, `dev/dev.sh` | If such a caller appears |

### From Milestone 2

None blocks Milestone 2. The first group must close before Milestone 3 adds its
next agent route or a host list.

| ID | Item | Where | When |
|---|---|---|---|
| F39 | The services' role can store `infinity` in `enrollment_tokens.revoked_at` or `-infinity` in `expires_at`, after which the token list answers 500 until the owner repairs the row. The same in `hosts.last_seen_at` would break a host list. Needs range checks in a migration 0005 | `crates/db/migrations` | Start of Milestone 3 |
| F41 | Nothing forces an agent route's handler to call `VerifiedAgent::commit()`; without it the nonce is not recorded | `crates/api/src/agent_auth.rs` | Before the next agent route |
| F42 | A host's revocation is not checked again inside the request's transaction. Check-in notices it; a future route would not | `crates/api/src/agent_auth.rs` | Before the next agent route |
| F43 | The tables of routes in `roles.rs`, `csrf.rs` and `agent_requests.rs` are written by hand; a new route left out goes untested | `crates/api/tests` | Before the next route |
| F44 | The argument order that makes the session check run before the request is read is not enforced by the compiler | `crates/api/src/session.rs` | Before the next route |
| F40 | The threat model says the services' role cannot choose an audit entry's time. A transaction held open backdates an entry by that long; the id still shows the true order | `docs/threat-model.md:147, 410` | Any time |
| F45 | The services' role's password is part of an `ALTER ROLE` statement; a server that logs statements would log it | `crates/db/src` | Before a shared database (Milestone 8) |
| F46 | Rows in `login_throttle` and expired rows in `sessions` are never deleted | `worker` | With the worker's first job |
| F47 | A test process killed mid-test leaves a `pf_test_…` login role (random password, local server) | `crates/db/src/testing.rs` | Any time |
| F48 | The two `revoke` functions share a structure without a common helper | `crates/db/src/hosts.rs`, `tokens.rs` | Any time |
| F49 | `tenant_required` does not list the user's tenants | `crates/api/src/routes/session.rs` | Milestone 6 |
| F50 | No route gives a CSRF token again after a page reload | `crates/api` | Milestone 6 |
| F51 | The start-up test's 3-second limit includes a request to the emulator | `crates/api/tests/startup.rs` | Any time |
| F52 | The "no active signing key" error does not name the tenant; `ApiError::Conflict` has a general name and a host-key message | `crates/api`, `crates/db` | Any time |
| F53 | No test fails if the agent's time limits, its refusal of proxies or its refusal to retry were removed; the release-only `https_only` setting has no test | `crates/agent/tests` | Any time |
| F54 | The agent trusts `SSL_CERT_FILE` and `SSL_CERT_DIR` from its environment | `crates/agent` | Packaging (Milestone 3) |
| F55 | The agent does not check the owner of its state directory or the modes of the directories above it; the tenant's key is not a root-owned file yet | `crates/agent/src/state.rs` | Packaging (Milestone 3) |
| F56 | If removing the temporary name of `host_key.pem` fails, a second name of the key stays without a message; a comment in `prepare` is false in that case | `crates/agent/src/state.rs` | Any time |
| F57 | A token passed as `--state-dir` by mistake is echoed in the error and becomes a directory name | `crates/agent/src/cli.rs` | Any time |
| F58 | The handling of links in the agent's state directory has no automated test (N20) | `crates/agent/tests` | Any time |
| F59 | The signer's test for a stale temporary key file uses a predictable path; the path taken after 16 failed attempts has no test | `crates/signer` | Any time |
| F60 | Two seeds at the same instant on a new database can create two "Local development" tenants | `crates/devtool/src/identity.rs` | Any time |
| F61 | `Provisioner::password_hash` returns a plain string (owner connection only) | `crates/db/src/provision.rs` | Any time |
| F62 | No test for a refused admin e-mail address; nothing fails if `set +x` is removed from `dev/up.sh` | `crates/devtool/tests`, `dev/up.sh` | Any time |
| F63 | Settings missing from `dev/local.env`, other than the two admin ones, can come from the caller's shell in `just seed` and the test recipes | `justfile` | Any time |
| F64 | `export DEV_ADMIN_PASSWORD= <value>` passes the file check with an empty password; `devtool` then refuses it | `dev/compose-env.sh` | Any time |
| F65 | Hostnames with an underscore are refused at enrollment (the plan fixes the character set) | `crates/protocol` | If such a host appears |
| F66 | `just test` passes on Ubuntu or Debian only (N18); the tests should pass a fixed identity | `crates/agent/tests` | With N1 |
| F67 | A user's tenant or role changed between the session check and the change itself applies one request late | `crates/api/src/session.rs` | With D22 |
| F68 | `409 conflict` at enrollment shows that a key is enrolled somewhere; the caller needs a valid token and that private key | `crates/api/src/routes/agent.rs` | Any time |
| F69 | The local service image holds debug builds; Milestone 8 needs its own image | `dev/` | Milestone 8 |
| F70 | The `aws-config` test enforces the dependency rule only; the SDK crates have public configuration builders | `crates/devtool/tests/dependency_rules.rs` | Any time |
| F71 | Two long lines in the README | `README.md` | Any time |
| F72 | The comment at the top of `crates/db/src/testing.rs` still says "Hands out URLs only"; no test checks that only tests enable that feature | `crates/db/src/testing.rs` | Any time |
| F73 | Method names with a `-` are refused by the signing format | `crates/protocol/src/request.rs` | If such a method is needed |
| F74 | A leftover directory `forms` of made-up values in the session's scratch folder (see the blocked command above) | Outside the repository | The owner may delete it |

## Closed

| Date | Item | Evidence |
|---|---|---|
| 2026-12-22 | Milestone 1 criterion 4: StackPort pairing never run | Owner installed `python3.12-venv`. The run with StackPort on the host: `just ui-check` exit 0; `just ui` listened on 127.0.0.1:8090 only; one endpoint, TLS verification on. As a container it is published there instead, by the emulator container (decision 0005). See [decision 0004](decisions/0004-stackport-pairing.md). |
| 2026-12-22 | D3: which local services listen on `0.0.0.0` | Owner: "Web and API only". `docker ps` shows 0.0.0.0 on 3000 and 5173 only; `compose_layout` tests assert it. [Decision 0005](decisions/0005-local-containers-and-network-access.md). |
| 2026-12-22 | D4: run every service in a container | Owner approved the design. `api`, `worker`, `signer`, `web` and StackPort run as containers; `just dev-check` and `just ui-check` exit 0. Decision 0005. |
| 2026-12-22 | F12: a signal at start-up could leave a child process running | `dev/dev.sh` starts no host process of its own services. On `86826cb`, SIGINT at 12 moments between 0.1 and 4 s after start: status 0, nothing left. The signal handling was rewritten in `ed17c44` (10 moments there) and moved to `dev/app-containers.sh` in `b32ca21`; the timing sweep was not repeated after the move. |
| 2026-12-22 | F16: `dev/dev.sh` assumed binaries in `target/debug` | The services run from the `epoch70-services` image; the script names no target directory. |
| 2026-12-22 | F20: canonical-form rule not documented | Added to the README's safety guard and to decision 0002. |
| 2026-12-22 | F22: after a failed `up` that had replaced the emulator, app containers could stay up on a dead network | `dev/up.sh` now removes them whether or not `up` succeeded (`b32ca21`); checked with a stub `docker`: removal ran, exit status 17 kept. |
| 2026-12-22 | F25 (the hint): a leftover `epoch70-dev-check` container led to a wrong message | `just dev-check` removes it first (`83be665`). Run with such a container left on purpose: exit 0, nothing left. |
| 2026-12-22 | F28: a comment named `remove_app_containers` | Corrected in `83be665`. |
| 2026-12-22 | F29: a Compose error was reported as "does not publish ..." | `check_published` in `dev/app-containers.sh` reports it separately, for `just ui`, `dev` and `dev-check` (`83be665`); test `a_port_published_elsewhere_is_noticed`. |
| 2026-12-22 | F32 (in part): an emulator started again under the same id was not noticed | `just up` compares id and start time before and after; `just dev` and `just ui` watch both (`83be665`). Tested with made-up values; the live check is N13. |
| 2026-12-22 | F34: `just dev` did not notice port 3000 published on another address | `just dev` and `just dev-check` stop before building or starting anything (`83be665`). The helper was run against the live emulator with the expected address, another address and an unreachable daemon. |
| 2026-12-22 | Final review: loopback ports on old engines, unreadable `dev/local.env` meaning `0.0.0.0`, `dev/.env` and `PATCHFLEET_LOCAL_ENV` changing settings, weak layout tests | Fixed in `3f7a891` and `83be665`; each has a test in `compose_layout.rs`. |
| 2026-12-22 | N10: `just down` and `just reset` with the `app` and `ui` profiles; the criteria on a clean clone | Final acceptance check on `7f49947`. `just down` while `just dev` ran: exit 0, no container of the project left (see F37 for the line `just dev` prints). `just reset` in the clean clone: exit 0, `applied 1 migration`, five `created`. The five criteria: see the table under State. |
| 2026-12-22 | N13 (in part): the emulator restarted while `just dev` runs | On `7f49947`, `docker restart` of the emulator of a throwaway stack: `just dev` exited 1 within a second with "the emulator was restarted or replaced: run `just up`, then `just dev` again" and removed its four containers; `just up` then exit 0 with five `created`; `just dev-check` ok. |
| 2026-12-22 | The local database password printed once in a subagent's session output | The volume was deleted for the acceptance check and `dev/local.env` was regenerated, so the printed password is no longer in use. |
| 2026-12-22 | N8: the dashboard from a second device | The owner opened the dashboard at the machine's network address from another device on the same network while `just dev` ran from the main checkout ("Works now"). An earlier attempt by the owner had failed while the acceptance check's copy of the stack was serving; that failure was not reproduced and its cause is not known. The API address was not reported separately. |
| 2026-12-22 | D1: keep the branch, or merge it into `main` | Owner: "Merge to main". Fast-forward of `main` to `5f55679`; `just check` on `main` then exit 0 (85 Rust tests passed, 2 ignored, 1 web test, `dev-check: ok`). Not pushed: there is no remote. |
| 2026-12-23 | D2: accept Milestone 1 and start Milestone 2 | Owner: "Merge to main", then "implement the plan end to end, and delegate to subagent using opus, sonnet and haiku". Milestone 2 was planned and built on its own branch (see D2a, D2b). |
| 2026-12-23 | F18: nothing enforced that only `appenv` builds AWS configuration | `9f74eeb`: the API's unused `aws-config` entry is gone, `devtool` uses a type re-exported by `appenv`, and `only_appenv_depends_on_aws_config` passes on the clean clone of `52c6991` (limit: F70). |
| 2026-12-23 | Final review: the CSRF token was not bound to the user or tenant | `211b14a`. `a_session_row_moved_to_another_member_cannot_change_anything` passes on the clean clone; the fix subagent showed it failing against the old token (201 instead of 403). |
| 2026-12-23 | Final review: the agent accepted a server URL with a path, which the API cannot serve or verify | `ca75d6c`: refused on the command line and from `host.json` with its own message. |
| 2026-12-23 | Final review: one unreadable audit entry made its page answer 500 | Migration 0004 checks the actor's shape (`7f6c6a8`); a `details` value that cannot be read comes back as `{"unreadable": true}` (`52c6991`). |
| 2026-12-23 | Final review: the services' role could undo a revocation, delete fresh nonces, and choose ids and times; no upper bounds on expiry and `max_uses` | Migration 0004 (`7f6c6a8`), with a test for each forbidden action in `crates/db/tests/app_role_limits.rs` and the exact grants and policies in `catalog.rs`. What remains: D25, F39. |
| 2026-12-23 | D20 (in part): which address the API sees | Measured from the development machine; see D20 and N16. |
| 2026-12-23 | A test in the agent failed once in `just check` on `28f82b4` | A freed port was reused by another test's server. Fixed in `57e52fd`; the file then passed 20 runs in a row, and every later `just check`. |
| 2026-12-23 | D2a (the merge): keep the Milestone 2 branch, or merge it into `main` | Owner: "Merge to main". Fast-forward of `main` from `7632cfa` to `9b14397`; `just check` on `main` then exit 0 in 190 s (395 Rust tests passed, 2 ignored, 1 web test, `dev-check: ok`). Not pushed: there is no remote. |
