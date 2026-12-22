# Epoch70 (PatchFleet)

PatchFleet is a multi-tenant platform that finds vulnerable Ubuntu and Debian
hosts, patches them with signed jobs, and proves it worked. So far only
Milestone 1 exists: the local development environment, with services that do
almost nothing yet.

The plan is in [docs/spec.md](docs/spec.md), the security view in
[docs/threat-model.md](docs/threat-model.md), and decisions in
[docs/decisions/](docs/decisions/).

## Prerequisites

| Tool | Notes | Version used |
|---|---|---|
| Docker with Compose v2 | Your user must be able to reach the daemon | Docker 29.10, Compose v5.8 |
| Rust via `rustup` | `rust-toolchain.toml` picks the version | 1.100.1 |
| C compiler and linker | Debian/Ubuntu: `build-essential`. `cmake` was not needed on Linux x86_64 | |
| `just` | `cargo install --locked just` | 1.60.0 |
| `cargo-deny` | `cargo install --locked cargo-deny`; for `just check` | 0.22.3 |
| Node | Version in `web/.nvmrc` (`26`); for `dev`, `test`, `check` | 26.15.1 |
| `openssl`, `curl` | Used by `just up` | |
| Python 3 with `venv` | Only for StackPort | |

The tested emulator is **AWS Emulator 1.0.1354**. `just up` prints the
version it runs. The database is the `postgres:19` image.

What has been run was run on Linux x86_64 (Ubuntu, kernel 6.8) only. See
[Not run yet](#not-run-yet).

## First run

    just up      # start Postgres and the emulator, migrate, seed
    just check   # everything CI runs
    just dev     # api, worker, signer and web, until Ctrl+C

`api`, `worker` and `signer` run on the host, not in containers. In Milestone 1
`api` answers `GET /healthz`, and `worker` and `signer` only start and wait.

The first `just up` creates `dev/local.env`. It is Git-ignored and holds the
local database password, `DATABASE_URL` and `STACKPORT_PORT`. The password is
also stored in the database volume. If you delete the file while the volume
exists, run `just reset`.

Two checkouts on one machine share one stack, because the Compose project name
is always `epoch70`: `just reset` in one also deletes the other's database.

## Commands

| Command | Result |
|---|---|
| `just up` | Starts Postgres and the emulator, waits for health, migrates, seeds |
| `just seed` | Creates a queue, its dead-letter queue, a bucket, a signing key and a secret. Safe to repeat. No demo tenants before Milestone 2 |
| `just dev` | Runs `api`, `worker`, `signer` and `web` |
| `just ui` | Starts StackPort (see [StackPort](#stackport)) |
| `just vm-up` / `just vm-down` | Milestone 3 |
| `just agent-install <vm>` | Milestone 3 |
| `just test` | All Rust and web tests; needs the stack |
| `just reset` | Asks first, then deletes the database and emulator state and starts again |
| `just check` | Format, lint, tests, `cargo deny`, web lint and type check; needs the stack |

Other recipes:

| Command | Result |
|---|---|
| `just down` | Stops the stack. The database is kept; the emulator's content is lost |
| `just test-unit` | Rust tests that need no local services |
| `just test-db` / `just test-emulator` | `db` tests / `devtool` tests against the stack |
| `just fmt` / `just lint` / `just deny` | One check each |
| `just ui-check` | Fails unless StackPort lists the seeded queue and bucket |

## Ports

All are on 127.0.0.1.

| Port | Used by |
|---|---|
| 5432 | Postgres |
| 9297 | AWS Emulator (HTTPS) |
| 3000 | `api` (`API_BIND` overrides the address and port) |
| 5173 | Web dev server |
| 8080 | StackPort (`STACKPORT_PORT` in `dev/local.env` overrides) |

## Safety guard

With `APP_ENV=local`, `api`, `worker`, `signer` and `devtool` refuse to start
(exit code 2) unless `AWS_ENDPOINT_URL`, and every `AWS_ENDPOINT_URL_<SERVICE>`
that is set, is an `https` URL with a loopback IP address. Host names, including
`localhost`, are refused. A missing or unknown `APP_ENV` is refused too. The
guard does not check `DATABASE_URL`. See
[decision 0002](docs/decisions/0002-appenv-crate-and-loopback-guard.md).

## Troubleshooting

**The emulator restarted or stopped.** It keeps everything in memory and makes
new access keys and a new certificate on each start. Run `just up` (it seeds
again), then restart `just dev`. Messages such as
`emulator is not running: run just up` mean the same.

**A port is already in use.** Stop the other program. `just up` names port 5432
or 9297. For StackPort you can instead set another `STACKPORT_PORT` in
`dev/local.env`. For `just dev`: if port 3000 is busy, set
`API_BIND` to another address, such as `127.0.0.1:3001`. If port 5173 is busy,
the web dev server does not move to another port (`strictPort`), so stop the
other program.

**HTTP proxy variables.** The Rust services and `devtool` ignore `HTTPS_PROXY`
and similar variables for AWS calls. This is deliberate. It covers `api`,
`worker`, `signer` and `devtool` only. StackPort is a separate program:
`just ui` and `just ui-check` clear the proxy variables before they start it,
but after `pip install`, which may need them. StackPort has not been run behind
a proxy.

**"must be a loopback address".** The guard found an endpoint that leaves this
machine, often an `AWS_ENDPOINT_URL_<SERVICE>` variable set in your shell.
Unset it.

## Raising the emulator version

1. Change `ARG EMULATOR_VERSION` in `dev/emulator/Dockerfile`.
2. Run `just up`. It rebuilds the image, which checks the package signature,
   and replaces the container. Restart `just dev` if it was running.
3. Run `just check`.
4. Update the tested version in this file.

## StackPort

StackPort is a third-party web console for looking at the emulator. Version
0.4.16 is pinned, and `just ui` and `just ui-check` install and run it.

It was run on the development machine on 2026-12-22 against AWS Emulator
1.0.1354. `just ui-check` exited 0 and listed the seeded queue and bucket, and
`just ui` listened on 127.0.0.1 only, with TLS verification on.
[Decision 0004](docs/decisions/0004-stackport-pairing.md) has the details. Port
8080 was taken on that machine, so `STACKPORT_PORT` is set to 8090 there.

StackPort has no login, and its page can change and delete what is in the
emulator and add other AWS endpoints. Keep it on loopback.

## Not run yet

The full list, with open decisions and deferred fixes, is in
[docs/open-items.md](docs/open-items.md).

- macOS
- arm64
- The CI workflow (`.github/workflows/ci.yml`): the repository has no remote; the
  file passes `actionlint` only
- StackPort behind an HTTP proxy

## Libraries beyond the spec's list

| Library | Why |
|---|---|
| `url` | Parses endpoint URLs in the guard |
| `thiserror` | Error types |
| `uuid` | Unique names for test resources; IDs later |
| `rand` | The seeded secret value and test prefixes |
| `serde_json` | SQS redrive policy |
| `aws-config`, `aws-credential-types`, `aws-types` | Build the AWS SDK configuration |
| `aws-smithy-http-client` | An HTTPS client that uses no proxy |
| `aws-sdk-sts` (test only) | Sends a request in the proxy test |
| `tracing-subscriber` | Writes service logs |
| `tower` (test only) | Sends one request to the API router |
| `vitest`, `jsdom`, `@testing-library/react`, `@testing-library/dom` | Web tests |
| `eslint`, `@eslint/js`, `typescript-eslint`, `eslint-plugin-react-hooks`, `eslint-plugin-react-refresh`, `globals` | Web lint |
| `@vitejs/plugin-react`, `@types/node`, `@types/react`, `@types/react-dom` | React in Vite, and type definitions |
