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
- When `just up` replaces the emulator, it removes the running app and StackPort
  containers. `just dev` or `just ui` exits 1, and the developer starts it again.
- `0.0.0.0` is every network interface of the machine, not only the local
  network. A `dev/local.env` without `PUBLISH_ADDR` means `0.0.0.0`.
- The API and the dashboard are plain HTTP on the network.
- From a container the database host is `postgres`, not `127.0.0.1`. No service
  has a `DATABASE_URL` yet.
- `just check` builds the services and web images, and CI runs `just up` first,
  which builds the emulator's. CI does not build StackPort's image.
