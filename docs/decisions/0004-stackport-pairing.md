# 0004: StackPort pairing

Date: 2026-12-22

## Status

Accepted, implemented, **not yet verified on the development machine**. Python
3.12 is installed there without its `venv` module, so StackPort has never been
installed or run against this project's emulator.

## Context

Developers want to look at the emulator's queues and buckets. StackPort
(https://github.com/DaviReisVieira/stackport) is a third-party web console for
local AWS emulators. The spec asks for the pairing to be tested in Milestone 1,
without making the milestone depend on it.

## Decision

- StackPort 0.4.16, pinned in `dev/stackport/requirements.txt`, against AWS
  Emulator 1.0.1354.
- It runs on the host, in `dev/.venv-stackport`, with `dev/emulator.env`.
  `just ui` serves it; `just ui-check` lists the queues and buckets.
- It listens on 127.0.0.1 only, because it has no login. The port is
  `STACKPORT_PORT` in `dev/local.env`, 8080 if unset.
- TLS verification stays on. StackPort's documentation says it reads the
  emulator's keys and certificate from `~/.aws/emulator/<port>/` by itself.
  `dev/emulator.env` also points at the same files for port 9297.
- It may only see the local emulator, never a real AWS account. The script
  stops unless `AWS_ENDPOINT_URL` is `https://127.0.0.1:9297` after sourcing
  `dev/emulator.env`, which unsets the credential variables.
- The script unsets `STACKPORT_ENDPOINTS`.
- `STACKPORT_DATA_DIR` is `dev/.stackport` (Git-ignored), so endpoints saved in
  `~/.stackport` are never loaded.
- It shows AWS resources only. It does not replace the product dashboard.

## Consequences

To verify, with the stack up (`just up`):

    sudo apt install python3.12-venv
    just ui-check
    just ui

A pass is:

- `just ui-check` exits 0, and its output shows `patchfleet-local-events` and
  `patchfleet-local-artifacts`.
- While `just ui` runs, `ss -ltn` shows the StackPort port on 127.0.0.1 only
  (on macOS: `lsof -nP -iTCP -sTCP:LISTEN`), and the page at
  `http://127.0.0.1:<port>` lists that queue and bucket.

Then update the Status above. If the certificate or a service fails, record the
exact error here and in the README, and use the AWS CLI instead, with
`dev/emulator.env` sourced (for example `aws sqs list-queues` and `aws s3 ls`).
Never turn TLS verification off.
