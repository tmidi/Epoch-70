# Local services in containers, web and API on the local network

Date: 2026-12-22. Approved by the owner on 2026-12-22 ("Web and API only").

## Intent

The owner wants to open the dashboard and the API from other devices on the
local network, and wants every local service to run as a container.

## What the owner decided

- Every service runs as a container: `api`, `worker`, `signer`, the web dev
  server and StackPort, next to Postgres and the emulator.
- Only the web dev server and the API are published on `0.0.0.0`.
- Postgres, the emulator and StackPort stay published on `127.0.0.1`.

This reverses three lines of spec section 4: "Publish ports on `127.0.0.1`
only", "Run `api`, `worker` and `signer` on the host, not in containers", and
StackPort's "run it on the host ... loopback only" (the host half).

## Goals

- `just dev` runs `api`, `worker`, `signer` and `web` as containers until Ctrl+C.
- `just ui` and `just ui-check` run StackPort as a container.
- Another device reaches the dashboard at `http://<machine>:5173` and the API at
  `http://<machine>:3000`.
- The start-up guard is unchanged: a local service still refuses an AWS endpoint
  that is not loopback.

## Not goals

- TLS for the API or the dashboard on the local network.
- Running `devtool`, the tests or `just check` in containers. They are tools.
- Exposing the emulator, Postgres or StackPort beyond loopback.
- Any change to the guard, to `appenv`, or to `dev/emulator.env`.

## What would make this a failure

- The guard is weakened, or a container can be pointed at real AWS.
- Postgres, the emulator or StackPort becomes reachable from the network.
- Stopping `just dev` stops the emulator, which would lose the seeded resources.
- The web container receives the database password or AWS variables.

## Constraints

- The emulator's certificate names only `localhost`, `127.0.0.1` and `::1`, and
  TLS verification must stay on.
- StackPort has no login, and its API can change the emulator and add endpoints.
- Port 8080 is taken on the development machine (`STACKPORT_PORT=8090` there).
- Recipes must work on Linux and macOS. macOS cannot be tested here.
- Other containers on the machine must not be touched. Compose project `epoch70`
  only.

## Approaches

1. **Share the emulator container's network** (chosen). `api`, `worker`,
   `signer` and StackPort join the emulator's network namespace, so
   `https://127.0.0.1:9297` is the emulator from inside each of them. The guard
   and the certificate check stay as they are. Tested on 2026-12-22: a second
   container in that namespace got HTTP 200 from the health endpoint with the
   certificate verified, and resolved the name `postgres`. Cost: ports for those
   containers are published on the emulator service, and they must be recreated
   when the emulator is.
2. **Host networking.** Simple on Linux. On macOS it needs a Docker Desktop
   setting, and the containers would share every host port. Rejected.
3. **A Compose hostname for the emulator** (`https://emulator:9297`). Needs a
   weaker guard and a certificate that names the host. Rejected: spec rule 5.

## Design

- **Compose** (`dev/compose.yaml`, project `epoch70`):
  - `api`, `worker`, `signer`: one image built from the workspace with the
    pinned toolchain; profile `app`; `network_mode: "service:emulator"`; run as
    the host user; `~/.aws/emulator` mounted read-only at the same path; the
    variables of `dev/emulator.env` passed through from the calling shell.
  - `web`: Node 26 image; profile `app`; on the project network; Vite listens on
    `0.0.0.0` inside the container; source changes on the host reload the page.
    It gets no database or AWS variables and no emulator files.
  - `stackport`: Python image with `stackport==0.4.16`; profile `ui`;
    `network_mode: "service:emulator"`; its settings stay inside the container.
  - Published ports: `127.0.0.1:5432` (Postgres); on the emulator service
    `127.0.0.1:9297`, `127.0.0.1:${STACKPORT_PORT}` and `${PUBLISH_ADDR}:3000`;
    on `web` `${PUBLISH_ADDR}:5173`.
- **`PUBLISH_ADDR`** in `dev/local.env`: an IPv4 address, `0.0.0.0` when unset.
  `just up` writes it into a new `dev/local.env` and refuses anything else.
- **Commands:** `just up` is unchanged in what it does. `just dev` builds and
  runs the four app containers and stops only those on Ctrl+C. `just ui` and
  `just ui-check` use the StackPort container. The Python `venv` path goes away.
- **Tests:** a test reads the resolved Compose file and fails if any port other
  than 3000 and 5173 can be published off loopback, for any `PUBLISH_ADDR`. A
  smoke check starts the containers, checks `/healthz` and the page, checks that
  a container refuses a non-loopback AWS endpoint, and that stopping leaves the
  emulator running. `just check` runs both.
- **Records:** the three spec lines are amended in place with the date and a
  pointer to decision 0005; README, threat model, decision 0004 and
  `docs/open-items.md` are updated.

## Calls made by the builder, not the owner

- No `DATABASE_URL` in the service containers yet: no service reads it before
  Milestone 2. From a container the database host is `postgres`.
- `just check` includes the container smoke check, so CI builds the images.
- The work goes on branch `milestone-1-environment`.
- 2026-12-22: the `web` container has its own Compose network instead of the
  project's default one, so it cannot reach the emulator's network or Postgres.
- 2026-12-22: the variables of `dev/emulator.env` are fixed values in
  `dev/compose.yaml`, not passed through from the calling shell as the Design
  section says, so the shell cannot point a container at another endpoint. A test
  compares them with `dev/emulator.env`.

## Known limits

- `0.0.0.0` is every network interface of the machine, not only the local
  network.
- The API is plain HTTP. From Milestone 2, logins would cross the network
  unencrypted. This is an open decision for the owner.
- Port 3000 is published as soon as `just up` runs, although nothing answers on
  it until `just dev` starts the API.
