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
| Docker Engine 28.0.0 or later, with the Compose plugin and BuildKit | Your user must be able to reach the daemon. `just up` refuses an older engine (see below) | Docker 29.10, Compose v5.8 |
| Rust via `rustup` | `rust-toolchain.toml` picks the version; for `up`, `seed`, `test`, `check` | 1.100.1 |
| C compiler and linker | Debian/Ubuntu: `build-essential`. `cmake` was not needed on Linux x86_64 | |
| `just` | `cargo install --locked just` | 1.60.0 |
| `cargo-deny` | `cargo install --locked cargo-deny`; for `just check` | 0.22.3 |
| Node | Version in `web/.nvmrc` (`26`); for `test` and `check` | 26.15.1 |
| `openssl`, `curl` | `just up` uses both; `dev`, `dev-check`, `ui` and `ui-check` use `curl` | |

Before Docker Engine 28.0.0, other devices on the same network segment can reach
ports published on 127.0.0.1
([port publishing](https://docs.docker.com/engine/network/port-publishing/),
[moby#45610](https://github.com/moby/moby/issues/45610), fixed in
[28.0.0](https://docs.docker.com/engine/release-notes/28/#2800)). Postgres, the
emulator and StackPort depend on that limit. `just up` also refuses a version it
cannot read and pre-releases of 28.0.0.

The services, the web dev server and StackPort run in containers. `just dev`
needs no Rust or Node on the host, and no Python is needed.

The tested emulator is **AWS Emulator 1.0.1354**. `just up` prints the
version it runs. The database is the `postgres:19` image.

What has been run was run on Linux x86_64 (Ubuntu, kernel 6.8) only. See
[Not run yet](#not-run-yet).

## First run

    just up      # start Postgres and the emulator, migrate, seed
    just check   # everything CI runs
    just dev     # api, worker, signer and web as containers, until Ctrl+C

Every local service runs as a container. `api` answers `GET /healthz` and the
login, enrollment-token and audit-log routes under `/api/v1`, `worker` and
`signer` only start and wait, and the dashboard is a page with a heading that
does not call the API yet.

The first `just dev`, `just check` and `just ui` build container images, which
takes a few minutes.

The first `just up` creates `dev/local.env`. It is Git-ignored and holds:

| Setting | Meaning |
|---|---|
| `POSTGRES_PASSWORD`, `DATABASE_URL` | The database owner: for `devtool migrate` and the tests |
| `APP_DATABASE_PASSWORD`, `APP_DATABASE_URL` | `patchfleet_app`, the role for the services. It owns no table and sees one tenant at a time. `just up` adds both to a file that lacks them and gives the role the password |
| `DEV_ADMIN_EMAIL`, `DEV_ADMIN_PASSWORD` | The admin user that `devtool seed` creates (see [Log in locally](#log-in-locally)). The password is random on each machine. `just up` adds both to a file that lacks them |
| `STACKPORT_PORT` | StackPort's port |
| `PUBLISH_ADDR` | Where the API and the dashboard are published |

**The default, `PUBLISH_ADDR=0.0.0.0`, lets other devices reach the API and the
dashboard** (see [Access from the local network](#access-from-the-local-network)).
A `dev/local.env` without the line means the same. `POSTGRES_PASSWORD` is also
stored in the database volume. If you delete the file while the volume exists, run
`just reset`.

## Log in locally

`just up` and `just seed` create the tenant "Local development", its
job-signing key and one user with the role `admin`. They never change what is
there: not the key, not the user's password.

The private key is `dev/keys/local-job-signing.pem`, Git-ignored and left out of
the images. The database holds its public half. If you delete the key file or
`dev/local.env`, run `just reset`: without it, the seed stops over the missing
key, and a new password in `dev/local.env` does not open the old user.
`just reset` keeps the key file and registers it again.

With `just dev` running, this logs in, creates an enrollment token and enrolls an
agent on this machine. It prints no password or token:

```bash
(
    umask 077
    unset DEV_ADMIN_EMAIL DEV_ADMIN_PASSWORD
    # Output dropped: bash would show the value of a mistyped line.
    . ./dev/local.env >/dev/null 2>&1
    : "${DEV_ADMIN_EMAIL:?run just up}" "${DEV_ADMIN_PASSWORD:?run just up}"
    set -eu
    api=http://127.0.0.1:3000
    dir=$(mktemp -d)
    trap 'rm -rf "$dir"' EXIT
    printf '{"email":"%s","password":"%s"}' "$DEV_ADMIN_EMAIL" "$DEV_ADMIN_PASSWORD" |
        curl -sf -D "$dir/headers" -o "$dir/session" -H 'Content-Type: application/json' \
            --data-binary @- "$api/api/v1/session"
    sed -n 's/^set-cookie: \([^;]*\).*/Cookie: \1/p' "$dir/headers" >"$dir/auth"
    sed -n 's/.*"csrf_token":"\([^"]*\)".*/X-CSRF-Token: \1/p' "$dir/session" >>"$dir/auth"
    curl -sf -H "@$dir/auth" -H 'Content-Type: application/json' --data '{}' \
        "$api/api/v1/enrollment-tokens" |
        sed -n 's/.*"token":"\([^"]*\)".*/\1/p' |
        cargo run --locked -p patchfleet-agent -- enroll --allow-insecure-http \
            --server "$api" --state-dir target/dev-agent
    curl -sf -H "@$dir/auth" "$api/api/v1/audit-log?limit=5"
    echo
)
```

The session cookie is `Secure`: a browser keeps it from `http://localhost` only,
and `curl` does not send it back over plain HTTP by itself, so the example passes
it by hand. `target/dev-agent` holds the agent's private key; delete it before
you enroll again.

In a checkout from before 2026-12-22, run `just up` once first: it recreates the
emulator with its new ports and seeds it again.

Two checkouts on one machine share one stack, because the Compose project name
is always `epoch70`: `just reset` in one also deletes the other's database. Every
recipe ignores the shell's `COMPOSE_PROJECT_NAME`, `COMPOSE_PROFILES`,
`COMPOSE_FILE`, `COMPOSE_PATH_SEPARATOR` and `COMPOSE_ENV_FILES`. It also takes
`PUBLISH_ADDR`, `STACKPORT_PORT`, `POSTGRES_PASSWORD` and `APP_DATABASE_PASSWORD`
from `dev/local.env` only, not from the shell. No variable can name another settings file, and a
`dev/.env` file is ignored. A `dev/local.env` that cannot be read to its end (no
permission, a syntax error, a line that fails, Windows line endings) stops the
recipe with one line.

## Commands

| Command | Result |
|---|---|
| `just up` | Starts Postgres and the emulator, prints the addresses it publishes on, waits for health, migrates, seeds |
| `just seed` | Creates a queue, its dead-letter queue, a bucket, a KMS signing key and a secret, then the local tenant, its job-signing key and the admin user. Safe to repeat |
| `just dev` | Builds and runs `api`, `worker`, `signer` and `web` as containers until Ctrl+C, then removes those four |
| `just ui` | Runs StackPort as a container until Ctrl+C (see [StackPort](#stackport)) |
| `just vm-up` / `just vm-down` | Milestone 3 |
| `just agent-install <vm>` | Milestone 3 |
| `just test` | All Rust and web tests; needs the stack |
| `just reset` | Asks first, then deletes the database and emulator state and starts again |
| `just check` | Format, lint, tests, `cargo deny`, web lint and type check, then `just dev-check`; needs the stack |

Other recipes:

| Command | Result |
|---|---|
| `just down` | Stops the stack. The database is kept; the emulator's content is lost |
| `just test-unit` | Rust tests that need no local services |
| `just test-db` / `just test-emulator` | `db` and `api` tests / `devtool` tests against the stack |
| `just fmt` / `just lint` / `just deny` | One check each |
| `just ui-check` | Fails unless StackPort lists the seeded queue and bucket |
| `just dev-check` | Checks the app containers: the API and dashboard answer, the API refuses an unknown user's login (so it reaches the database), the web container has no database or AWS variables, the API container none of the database owner's, each service refuses a real AWS endpoint. With `just dev` running it checks those containers and leaves them; with none of the four there, it starts its own and removes them; in any other case (some missing or not running) it fails |

Ctrl+C or closing the terminal ends `just dev` and `just ui` with status 0.
SIGTERM sent to the `just` process itself makes `just` exit 143, although the
containers are still removed.

## Ports

| Port | Published on | Used by | Answers |
|---|---|---|---|
| 5432 | 127.0.0.1 | Postgres | while the stack is up |
| 9297 | 127.0.0.1 | AWS Emulator (HTTPS) | while the stack is up |
| 3000 | `PUBLISH_ADDR` (`0.0.0.0` by default) | `api` | while `just dev` runs |
| 5173 | `PUBLISH_ADDR` (`0.0.0.0` by default) | Web dev server | while `just dev` runs |
| 8080 | 127.0.0.1 | StackPort (`STACKPORT_PORT` in `dev/local.env` overrides) | while `just ui` runs |

The API, `worker`, `signer` and StackPort share the emulator container's network,
so ports 3000 and 8080 are published by the emulator container: Docker holds
them from `just up` on, even when nothing answers.

`STACKPORT_PORT` must be from 1024 to 65535 and not 3000, 5173, 5432 or 9297.
Changing it or `PUBLISH_ADDR` needs `just up`, which replaces the emulator
container and seeds it again; what was in the emulator is lost. Until then
`just dev` and `just dev-check` (for `PUBLISH_ADDR`) and `just ui` (for
`STACKPORT_PORT`) stop with a line that says so.

## Access from the local network

With `just dev` running, another device opens:

- the dashboard at `http://<machine address>:5173`
- the API at `http://<machine address>:3000` (`/healthz`, and the routes under `/api/v1`, which need a login)

`just dev` prints both, with the address your machine uses for its default route.
This was tried from the development machine against its own network address, not
yet from a second device.

To keep both on this machine, set `PUBLISH_ADDR=127.0.0.1` in `dev/local.env` and
run `just up`. `PUBLISH_ADDR` must be an IPv4 address; it can also be one address
of this machine, but that has only been tested in the resolved configuration,
never run.

Limits:

- `0.0.0.0` is every network interface of the machine, not only the local
  network, so a VPN or a public interface is included.
- A host firewall such as ufw or firewalld usually does not filter them: Docker
  diverts traffic to published ports before ufw's rules, and puts its networks in
  a firewalld zone that accepts it
  ([Docker's documentation](https://docs.docker.com/engine/network/packet-filtering-firewalls/)).
  Not verified on the development machine.
- Both are plain HTTP: a password or token sent over the network can be read on
  the way. The dashboard has no login.
- Use the IP address, not a host name: the Vite dev server refuses host names it
  does not know.
- Postgres, the emulator and StackPort stay on 127.0.0.1 whatever `PUBLISH_ADDR`
  says.

## Safety guard

With `APP_ENV=local`, `api`, `worker`, `signer` and `devtool` refuse to start
(exit code 2) unless `AWS_ENDPOINT_URL`, and every `AWS_ENDPOINT_URL_<SERVICE>`
that is set, is an `https` URL with a loopback IP address. Host names, including
`localhost`, are refused. The address must be written in its canonical form,
such as `https://127.0.0.1:9297`: another spelling of a loopback address, a
username in the URL or an uppercase scheme is refused. A missing or unknown
`APP_ENV` is refused too. The guard does not check `DATABASE_URL`. The same guard
runs in the containers, where `127.0.0.1` is the emulator. See
[decision 0002](docs/decisions/0002-appenv-crate-and-loopback-guard.md).

## Troubleshooting

**The emulator restarted or stopped.** It keeps everything in memory and makes
new access keys and a new certificate on each start. Run `just up` (it seeds
again), then restart `just dev`. `just dev` and `just ui` notice, remove their
containers and exit 1. Messages such as
`emulator is not running: run just up` mean the same.

**A port is already in use.** Stop the other program. `just up` names port 5432,
9297, 3000 or the StackPort port; 3000 cannot be changed. For StackPort you can
instead set another `STACKPORT_PORT` in `dev/local.env`. `just dev` names port
5173; the dev server does not move to another port.

**`just dev` or `just ui` stops with "... is gone, not by this ..." or "... was
stopped, not by this ..." after `just up`.** `just up` replaced the emulator, so it removed the containers that shared its
network. It prints a line saying so. Start `just dev` or `just ui` again.

**"the emulator was restarted or replaced".** The same cause, or the emulator
restarted by itself. Run `just up`, then `just dev` or `just ui` again.

**"does not publish port ...".** `PUBLISH_ADDR` or `STACKPORT_PORT` changed, or
the emulator container is from before port 3000 was added. Run `just up`.

**"app containers are already running".** Another `just dev` runs, or one was
killed without cleaning up. The message gives the `docker rm -f` command.

**HTTP proxy variables.** The Rust services and `devtool` ignore `HTTPS_PROXY`
and similar variables for AWS calls. This is deliberate. The containers get none
of your shell's variables, and StackPort's container sets `NO_PROXY=127.0.0.1`.
Building the images and running StackPort behind a proxy have not been tried.

**"must be a loopback address".** The guard found an endpoint that leaves this
machine, often an `AWS_ENDPOINT_URL_<SERVICE>` variable set in your shell.
Unset it. This concerns `devtool` and the tests; the containers do not read your
shell's variables.

## Raising the emulator version

1. Change `ARG EMULATOR_VERSION` in `dev/emulator/Dockerfile`.
2. Run `just up`. It rebuilds the image, which checks the package signature,
   and replaces the container. Start `just dev` or `just ui` again if it was
   running.
3. Run `just check`.
4. Update the tested version in this file.

## StackPort

StackPort is a third-party web console for looking at the emulator. Version
0.4.16 is pinned; `just ui` and `just ui-check` build it into a container image
and run it on the emulator's network, published on 127.0.0.1 only.

It was run as a container on the development machine on 2026-12-22 against AWS
Emulator 1.0.1354. `just ui-check` exited 0 and listed the seeded queue and
bucket, and `just ui` was published on 127.0.0.1 only, with TLS verification on.
[Decision 0004](docs/decisions/0004-stackport-pairing.md) has the details. Port
8080 was taken on that machine, so `STACKPORT_PORT` is set to 8090 there.

StackPort has no login, and its page can change and delete what is in the
emulator and add other AWS endpoints. Keep it on loopback.

## Not run yet

The full list, with open decisions and deferred fixes, is in
[docs/open-items.md](docs/open-items.md).

- macOS, containers included
- arm64
- Access from a second device on the network
- The CI workflow (`.github/workflows/ci.yml`): the repository has no remote; the
  file passes `actionlint` only
- Image builds and StackPort behind an HTTP proxy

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
