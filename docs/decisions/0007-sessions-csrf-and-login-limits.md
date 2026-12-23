# 0007: Sessions, CSRF and login limits

Date: 2026-12-23

## Status

Accepted and implemented in Milestone 2. Plan decisions P4 to P6. The login limit
and the CSRF token's input differ from the plan.

## Context

Spec rule 16 asks for Argon2id, secure HTTP-only same-site session cookies, CSRF
protection and login rate limits.

## Decision

- **Sessions are rows in Postgres.** The cookie `__Host-patchfleet_session` holds
  32 random bytes; the table holds their SHA-256. `Secure; HttpOnly;
  SameSite=Strict; Path=/`, 12 hours, not extended by use. The role is read from
  the membership at each request.
- **CSRF token.** Every unsafe method behind a session needs `X-CSRF-Token`:
  HMAC-SHA256 under the session key (the secret `patchfleet-local/session-key`)
  of a context string, the tenant ID, the user ID and the stored session hash,
  compared in constant time. The plan's P5 had no IDs: a session row moved to
  another member would have kept its token. Login has no token; it takes
  `application/json` only.
- **Login limit, counted in Postgres:** 5 per e-mail address and 30 per client
  address (the socket peer; no forwarded header) in a window of 15 minutes, then
  `429` with `Retry-After`. **It limits attempts, not failures**, unlike the
  plan: the attempt is counted before the password is checked, so that attempts
  made at the same time cannot pass the limit. A success clears the e-mail count
  and takes its own attempt off the address count.
- **Passwords** are Argon2id (19 MiB, 2 passes), checked also for an unknown
  address.
- **A handler names its permission to get the session** (`Authorized<P>`). It
  must be the handler's first argument after the state; the compiler does not
  check the order.

## Tests that show it

In `crates/api/tests/`:

- `login.rs`: `a_correct_password_opens_a_session`,
  `the_database_stores_a_hash_not_the_cookie_value`,
  `passwords_are_stored_as_argon2id`, `an_expired_session_is_refused`,
  `the_sixth_wrong_password_is_rate_limited_even_if_correct`,
  `many_addresses_from_one_client_are_rate_limited` (forwarded headers too),
  `a_success_clears_the_count`, `a_form_encoded_login_is_refused`,
  `an_unknown_address_costs_as_much_as_a_wrong_password`
- `csrf.rs`: all five tests
- `roles.rs`: `each_role_can_do_what_the_table_says`,
  `the_role_is_checked_before_the_request_is_read`

`crates/db/tests/identity.rs`:
`twenty_simultaneous_attempts_with_a_limit_of_five_allow_exactly_five`,
`session_lookup_follows_a_role_change`.

## Consequences

- Five attempts from anyone block an e-mail address, for its owner too, for up
  to 15 minutes: the window is fixed and starts at the first. Repeating them in
  each window keeps the owner out indefinitely.
- Behind Docker's published port the API may see one address for every client.
  Not measured ([threat model](../threat-model.md)).
- The cookie is `Secure`, and the API has no TLS.
- Only its own logout or removing the membership deletes a session. A suspended
  tenant's are refused, and work again on reactivation until they expire.

## Rejected

- Trusting a forwarded header for the client address: any client can write it.
- Counting only after a failed check: parallel attempts would all pass.
- Storing a CSRF token per session: it can be derived.
