# 0004: StackPort pairing

Date: 2026-12-22

## Status

Accepted. Verified on the development machine on 2026-12-22, first as a host
process and then, after [decision 0005](0005-local-containers-and-network-access.md),
as a container (see Verification below).

## Context

Developers want to look at the emulator's queues and buckets with StackPort
(https://github.com/DaviReisVieira/stackport), a third-party web console. The
spec asks for a test of the pairing that the milestone does not depend on.

## Decision

- StackPort 0.4.16, pinned in `dev/stackport/requirements.txt`, against AWS
  Emulator 1.0.1354.
- It runs as a container built from `dev/stackport/Dockerfile`, in the emulator
  container's network namespace. `just ui` serves it and `just ui-check` lists
  queues and buckets. (Until 2026-12-22 it ran on the host, in
  `dev/.venv-stackport`.)
- It is published on 127.0.0.1 only, because it has no login. The host port is
  `STACKPORT_PORT` in `dev/local.env`, 8080 if unset; inside the container it
  listens on 8080. The emulator service publishes the port, so changing it needs
  `just up`.
- TLS verification stays on. StackPort's documentation says it finds the
  emulator's keys and certificate in `~/.aws/emulator/<port>/`; that directory is
  mounted read-only, at the same path.
- It may only see the local emulator, never a real AWS account.
  `dev/compose.yaml` sets the container's variables to fixed values: those of
  `dev/emulator.env`, and no credentials, other endpoint or proxy, whatever the
  calling shell holds. A test in `crates/devtool` asserts the exact set.
- Its settings, and any endpoint saved in it, are on a tmpfs and are gone with
  the container.
- The container runs as the host user, with a read-only root file system, no
  capabilities and `no-new-privileges`.
- It shows AWS resources only. It does not replace the product dashboard.

## Verification

Run on 2026-12-22 on Ubuntu (x86_64), StackPort 0.4.16 in a `python:3.12`
container, against AWS Emulator 1.0.1354:

- `just ui-check` exited 0. `stackport list sqs` showed
  `patchfleet-local-events` and `patchfleet-local-events-dlq`;
  `stackport list s3` showed `patchfleet-local-artifacts`.
- While `just ui` ran with `STACKPORT_PORT=8090`, `ss -ltn` showed the port on
  127.0.0.1 only. A request from the same machine to its network address was
  refused.
- `GET /api/endpoints` returned one endpoint, `https://127.0.0.1:9297`, with
  `tls_verify` true and health `healthy`.
- A second `just ui` exited 1 and left the first one running. Ctrl+C removed the
  container and exited 0, and the emulator was not restarted.
- The `web` container could not connect to StackPort.

Seen in the earlier run on the host and not repeated on the container:
`GET /api/health` named the emulator as the source of both the keys and the TLS
trust, and `GET /api/sqs/queues` and `GET /api/s3/buckets`, which the page uses,
returned the seeded queues and bucket.

Not checked: the page in a browser, StackPort behind an HTTP proxy, and macOS.

## Consequences

- StackPort's API can create, change and delete resources in the emulator, and
  can add and switch endpoints (`POST /api/endpoints`). With no login, whoever
  can reach its port can do all of that. This is why it stays on loopback.
- To verify again after raising either version, with the stack up, run
  `just ui-check` and `just ui`, and repeat the checks above.
- If the certificate or a service fails, record the exact error here and in the
  README, and use the AWS CLI instead, with `dev/emulator.env` sourced (for
  example `aws sqs list-queues` and `aws s3 ls`). Never turn TLS verification
  off.
