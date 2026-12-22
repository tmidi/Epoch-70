# 0004: StackPort pairing

Date: 2026-12-22

## Status

Accepted, implemented, **not yet verified on the development machine**. Python
3.12 is installed there without its `venv` module, so StackPort has never been
installed or run against this project's emulator.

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

## Consequences

To verify, with the stack up (`just up`), install `python3-venv` (on the
development machine: `python3.12-venv`), then run:

    just ui-check
    just ui

A pass is:

- `just ui-check` exits 0, and its output shows `patchfleet-local-events` and
  `patchfleet-local-artifacts`.
- While `just ui` runs, `ss -ltn` shows the StackPort port on 127.0.0.1 only
  (on macOS: `lsof -nP -iTCP -sTCP:LISTEN`), and the page at
  `http://127.0.0.1:<port>` lists that queue and bucket.
- The page shows only the local emulator endpoint.

The script also assumes the following; check each on the first run (the
documentation read is from `main`, not necessarily 0.4.16):

- `stackport` with no arguments starts the server.
- `stackport list sqs` and `list s3` print full names without colour codes (a
  code before a name would defeat the whole-name match).
- 0.4.16 honours `STACKPORT_DATA_DIR`, `STACKPORT_HOST` and `STACKPORT_PORT`.

Then update the Status above. If the certificate or a service fails, record the
exact error here and in the README, and use the AWS CLI instead, with
`dev/emulator.env` sourced (for example `aws sqs list-queues` and `aws s3 ls`).
Never turn TLS verification off.
