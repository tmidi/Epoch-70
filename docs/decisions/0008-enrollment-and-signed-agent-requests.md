# 0008: Enrollment and signed agent requests

Date: 2026-12-23

## Status

Accepted and implemented in Milestone 2. Plan decisions P7 to P13.

## Context

Spec rules 1 to 7: a host gets a key with a limited token, then signs every
request.

## Decision

- **Tokens (P7):** `pfe_` and 32 random bytes, shown once, stored as SHA-256.
  Default 1 use and 24 hours; at most 10,000 uses and 7 days; at least 60
  seconds (not in the plan). Every failed redemption answers the same
  `401 enrollment_token_invalid`.
- **Signature (P8):** ECDSA P-256 over a context string, method, path and query,
  timestamp, nonce, host ID and SHA-256 of the body. Low-S only. Enrollment uses
  its own context, an empty host ID and the key in the body. The timestamp may be
  5 minutes off. Nonces are kept **15 minutes** (the plan said 10), 5 more than
  the accepted span, and the window is checked again once the nonce is recorded.
- **Check-in (P9):** `POST /agent/v1/checkin` records last seen; not audited.
- **Revocation (P10):** `POST /api/v1/hosts/{id}/revoke`, admin. No host list
  until Milestone 3.
- **Seed (P11):** one tenant, its job-signing public key and one admin user.
- **Signer (P12):** `Signer` and `LocalSigner` are the library of
  `crates/signer`; `api` must not depend on it.
- **No OpenAPI document yet (P13).**
- **Agent:** it treats only the API's own documented refusals as "nothing was
  enrolled"; any other failure after sending is "unconfirmed".

## Tests that show it

- `crates/api/tests/enroll.rs`:
  `an_expired_an_exhausted_a_revoked_and_an_unknown_token_all_fail_the_same_way`,
  `two_simultaneous_requests_with_a_single_use_token_enroll_exactly_one_host`
- `crates/api/tests/enrollment_tokens.rs`: `the_token_is_shown_once`,
  `limits_are_enforced`
- `crates/api/tests/agent_requests.rs`: the `an_altered_` tests,
  `a_replayed_request_fails`, `a_request_301_seconds_old_fails`,
  `a_revoked_host_fails`, `a_body_that_ends_after_the_window_is_too_late`,
  `a_signed_checkin_succeeds_and_records_last_seen`
- `crates/protocol/src/request.rs`: `the_high_s_twin_of_a_signature_is_refused`
- `crates/agent/tests/transport.rs`:
  `only_the_apis_own_refusals_say_that_nothing_happened`
- `crates/api/tests/hosts.rs`: `an_admin_revokes_a_host`
- `crates/devtool/tests/seed_identity.rs`:
  `the_first_seed_creates_the_tenant_key_and_admin`, `a_second_seed_changes_nothing`
- `crates/devtool/tests/dependency_rules.rs`: `the_api_cannot_sign`
- `crates/signer/src/local.rs`: `local_signer_refuses_to_load_outside_local`

No test is about P13.

## Consequences

- A lost `201` can leave a host that an administrator must revoke.
- A request whose handler fails does not use up its nonce.
- Each agent handler must call `VerifiedAgent::commit()`; the compiler does not
  enforce it. Only a check-in notices a revocation inside that transaction.
  Milestone 3 must close both before agents claim jobs.

## Rejected

- Remembering nonces for the 10 minutes of the plan: no margin between the clocks
  of the API and the database.
- Recording a nonce before the signature is checked: whoever cannot sign could
  use one up.
