# 0005: Local services as containers, web and API on the local network

Date: 2026-12-22

## Status

Accepted and implemented. The owner approved the
[design](../superpowers/specs/2026-12-22-local-containers-lan-design.md) on
2026-12-22 ("Web and API only").

## Context

The owner wants to open the dashboard and the API from other devices on the local
network, and wants every local service to run as a container. This reverses three
lines of spec section 4: "publish ports on `127.0.0.1` only", "run `api`,
`worker` and `signer` on the host", and StackPort "on the host".

## Decision

- `api`, `worker`, `signer` and StackPort join the emulator container's network
  namespace (`network_mode: "service:emulator"`). `https://127.0.0.1:9297` is the
  emulator from inside each, so the start-up guard and TLS verification hold
  unchanged.
- `web`, the Vite dev server, has a Compose network of its own. It gets no
  database or AWS variables and no emulator files, and cannot connect to Postgres
  or to the emulator's network by container address.
- Only 3000 (API) and 5173 (web) are published at `PUBLISH_ADDR`, an IPv4 address
  in `dev/local.env`, `0.0.0.0` when unset.
- On `127.0.0.1`, whatever `PUBLISH_ADDR` says: the emulator, whose certificate
  names only loopback; StackPort, which has no login; Postgres, which has no TLS.
- `just up` needs Docker Engine 28.0.0 or later. On an older one, other devices
  on the same network segment can reach ports published on `127.0.0.1`
  ([moby#45610](https://github.com/moby/moby/issues/45610)). An unreadable version
  and pre-releases of 28.0.0 are refused too.
- `PUBLISH_ADDR` is read from `dev/local.env` only. A file that cannot be read to
  its end is an error, not `0.0.0.0`; no variable names another file, and Compose
  ignores `dev/.env`.
- `devtool`, the tests and `just check` stay on the host.

## Alternatives rejected

- **Host networking.** On macOS it needs a Docker Desktop setting, and the
  containers would share every host port.
- **A container hostname for the emulator.** It needs a weaker guard and a
  certificate that names the host (spec section 2, rule 5).

## Consequences

- Ports of the containers that share the emulator's network are published on the
  `emulator` service. Port 3000, and the StackPort port, are published as soon as
  `just up` runs; nothing answers until `just dev` or `just ui` runs.
- Changing `PUBLISH_ADDR` or `STACKPORT_PORT` recreates the emulator at the next
  `just up`, which loses its content; `just up` seeds it again.
- When `just up` replaces the emulator, or starts the same container again, it
  removes the running app and StackPort containers. `just dev` and `just ui` also
  watch the emulator's id and start time: when either changes, or it stops, they
  remove their own containers and exit 1. The developer starts them again.
- After a change of `PUBLISH_ADDR` or `STACKPORT_PORT`, `just dev`,
  `just dev-check` and `just ui` refuse to start until `just up` has run.
- `0.0.0.0` is every network interface of the machine, not only the local
  network. A `dev/local.env` without `PUBLISH_ADDR` means `0.0.0.0`.
- The API and the dashboard are plain HTTP on the network.
- From a container the database host is `postgres`, not `127.0.0.1`. No service
  has a `DATABASE_URL` yet.
- `just check` builds the services and web images, and CI runs `just up` first,
  which builds the emulator's. CI does not build StackPort's image.
