# 0004: StackPort pairing

Date: 2026-12-22

## Status

Accepted, implemented and verified on the development machine on 2026-12-22
(see Verification below).

## Context

Developers want to look at the emulator's queues and buckets with StackPort
(https://github.com/DaviReisVieira/stackport), a third-party web console. The
spec asks for a test of the pairing that the milestone does not depend on.

## Decision

- StackPort 0.4.16, pinned in `dev/stackport/requirements.txt`, against AWS
  Emulator 1.0.1354.
- `just ui` serves it and `just ui-check` lists queues and buckets, on the
  host, in `dev/.venv-stackport`, with `dev/emulator.env`.
- It listens on 127.0.0.1 only, because it has no login. The port is
  `STACKPORT_PORT` in `dev/local.env`, 8080 if unset.
- TLS verification stays on. StackPort's documentation says it finds the
  emulator's keys and certificate in `~/.aws/emulator/<port>/`;
  `dev/emulator.env` points at the same files.
- It may only see the local emulator, never a real AWS account. The script
  stops unless `AWS_ENDPOINT_URL` is `https://127.0.0.1:9297` after sourcing
  `dev/emulator.env`, which unsets the credential variables.
- The script unsets `STACKPORT_ENDPOINTS`, every `AWS_ENDPOINT_URL_<SERVICE>`,
  `AWS_DEFAULT_PROFILE` and `AWS_IGNORE_CONFIGURED_ENDPOINT_URLS`.
- It also unsets the web identity and container credential variables and, after
  `pip install`, the proxy variables, and sets `NO_PROXY=127.0.0.1`.
- `STACKPORT_DATA_DIR` is `dev/.stackport` (Git-ignored). According to
  StackPort's documentation, endpoints saved in `~/.stackport` are then not
  loaded.
- It shows AWS resources only. It does not replace the product dashboard.

## Verification

Run on 2026-12-22 on Ubuntu (x86_64), StackPort 0.4.16 with boto3 1.45.6,
against AWS Emulator 1.0.1354, after `sudo apt install python3.12-venv`:

- `just ui-check` exited 0. `stackport list sqs` showed
  `patchfleet-local-events` and `patchfleet-local-events-dlq`;
  `stackport list s3` showed `patchfleet-local-artifacts`.
- While `just ui` ran with `STACKPORT_PORT=8090`, `ss -ltn` showed the port on
  127.0.0.1 only. A request to the machine's network address was refused.
- `GET /api/endpoints` returned one endpoint, `https://127.0.0.1:9297`, with
  `tls_verify` true. `GET /api/health` reported the emulator as the source of
  both the keys and the TLS trust.
- `GET /api/sqs/queues` and `GET /api/s3/buckets`, which the page uses,
  returned the seeded queues and bucket.
- The script's assumptions held: `stackport` with no arguments serves, `list`
  prints names without colour codes when its output is not a terminal, and
  0.4.16 honours `STACKPORT_DATA_DIR`, `STACKPORT_HOST` and `STACKPORT_PORT`.

Not checked: the page in a browser (only the API behind it), and StackPort
behind an HTTP proxy.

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
