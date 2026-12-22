# 0001: Local AWS Emulator

Date: 2026-12-22

## Status

Accepted and implemented. Run on Linux x86_64 only.

## Context

Development must not need an AWS account. AWS documents a Dockerfile for its
emulator, not a prebuilt image. The emulator keeps state in memory, makes new
keys and a new certificate on each start, and has telemetry on by default.

## Decision

- Build our own image in `dev/emulator/`. It installs the LTS RPM of version
  1.0.1354 and checks its GPG signature against the key fingerprint
  `98BC F336 A3BE 53B7 34E9 67C5 2E5B F49B D940 F624`. The fingerprint is not a
  build argument.
- Publish the port on 127.0.0.1 only. Start with `--telemetry off`.
- Run the container as the host user, and mount `~/.aws/emulator` at the same
  path, so the host can read `ca.pem` and the credentials.
- Limit memory (and memory plus swap) to 2 GB.
- Use it only for SQS, S3, KMS and Secrets Manager.
- Do not use the emulator's embedded mode for Rust tests. It compiles the whole
  emulator into the test binary (its README reports 100 GB of build output).

## Consequences

- A restart deletes all resources and keys. On a clean stop the emulator also
  deletes its files under `~/.aws/emulator/9297/`. After a restart, `just up`
  seeds again, and running services must be restarted.
- The base images (`amazonlinux:2023`, `postgres:19`) are tags, not digests, so
  in the images, only
  the emulator package is pinned exactly.
- The emulator does not check IAM, key policies or bucket policies as AWS does.
- StackPort's documentation says requests are limited to 16 MiB, and S3 to
  64 MiB per bucket and 128 MiB in total. They were not found in the pages of
  AWS's emulator guide that were read for this milestone. Unconfirmed. **Risk for Milestone 5:** raw OSV snapshots in S3 may exceed
  these limits locally. Check the real limits before building feed import.
