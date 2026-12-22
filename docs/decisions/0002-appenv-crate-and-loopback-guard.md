# 0002: The `appenv` crate and the loopback guard

Date: 2026-12-22

## Status

Accepted and implemented. `appenv` is a new crate, not in the spec's list.

## Context

Local development must never reach a real AWS account (spec section 2, rule 10).
The SDK's default chains read environment variables, shared config files and
proxy settings, any of which could send a request to AWS. Every service and
`devtool` need the same guard.

## Decision

One small crate, `crates/appenv`, owns the guard and the AWS configuration.

**Guard.** `APP_ENV` must be `local`. `AWS_ENDPOINT_URL` must be set. It, and
every `AWS_ENDPOINT_URL_*` variable, must be an `https` URL whose host is a
loopback IP literal. Host names, including `localhost`, are refused. Each binary
runs the guard first and exits with code 2 if it fails. Every endpoint variable
must also be written in its canonical form, such as `https://127.0.0.1:9297`:
another spelling of a loopback address, a username in the URL or an uppercase
scheme is refused.

**Containers** (since 2026-12-22, [decision 0005](0005-local-containers-and-network-access.md)).
`api`, `worker` and `signer` run as containers in the emulator container's network
namespace, so `127.0.0.1:9297` is the emulator there and the guard and the
certificate check are unchanged. Compose sets their variables to the fixed values
of `dev/emulator.env`; the calling shell cannot change them.

**Proof of validation.** The guard returns `CheckedEnv`, which only `check` can
build. `aws_sdk_config` requires one. It is the one intended way to get an SDK
configuration; the compiler does not stop a crate from building its own.

**Local mode configuration**, all set in code:

- the checked endpoint and `AWS_REGION`, with no fallback;
- static keys from the emulator's credentials file
  (`AWS_SHARED_CREDENTIALS_FILE`);
- no shared config or profile files, so services do not use the emulator's
  `config` file;
- HTTPS with a client that ignores proxy variables;
- the emulator's CA trusted through `SSL_CERT_FILE`.

## Consequences

- A developer's own AWS profile, keys or proxy cannot redirect service calls.
- The guard covers AWS endpoints only, not `DATABASE_URL`.
- `aws.rs` uses two SDK-internal entry points, `aws_types::os_shim_internal` and
  `build_with_connector_fn`, and some deprecated profile types. An SDK update
  may break them.
- `SSL_CERT_FILE` can replace the system certificate roots. The later client
  that downloads public feeds must use bundled web roots.
- Real AWS (Milestone 8) needs a second mode, added on purpose.
- The alternative, a copy of the guard in each binary, was rejected.
