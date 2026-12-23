# Threat model

Date: 2026-12-23 (Milestone 2)

Milestones 1 and 2 are built. Jobs, approvals, signing, the helper and the
dashboard's pages are not. "Rule N" means a rule in section 6 of
[the spec](spec.md). "Will" marks what is planned and not present. Test files are
named from `crates/`.

## What exists today and what is planned

**The local environment (Milestone 1):**

- Local development only. No real AWS account is used (spec section 2, rule 10).
- The loopback guard: `api`, `worker`, `signer` and `devtool` refuse an AWS
  endpoint that is not on this machine.
- Every local service runs as a container
  ([decision 0005](decisions/0005-local-containers-and-network-access.md)).
- **The API (3000) and the dashboard (5173) are reachable from the local network,
  over plain HTTP, by default.** `PUBLISH_ADDR` is `0.0.0.0` unless set, which is
  every network interface of the machine. The API serves `/healthz`, the routes
  under `/api/v1` and the two agent routes; the dev server serves the web sources
  to whoever reaches it.
- Postgres, the emulator and StackPort are published on 127.0.0.1 only, whatever
  `PUBLISH_ADDR` says. StackPort has no login and can change the emulator.
  This holds from Docker Engine 28.0.0 on: before it, other devices on the same
  network segment can reach ports published on 127.0.0.1
  ([moby#45610](https://github.com/moby/moby/issues/45610)). `just up` refuses an
  older engine, or one whose version it cannot read.
- `PUBLISH_ADDR` comes from `dev/local.env` alone. No variable of the calling
  shell and no `dev/.env` file can change it, the project or the profiles, and a
  `dev/local.env` that cannot be read to its end is refused.
- The `api`, `worker`, `signer`, `web` and StackPort containers run as the host
  user, with a read-only root file system, no capabilities and
  `no-new-privileges`. The only host directory mounted in `api`, `worker`,
  `signer` and StackPort is the emulator's (`~/.aws/emulator`), read-only. The
  `web` container mounts only `web/`, read-only, gets no database or AWS
  variables, and has a network of its own, so it cannot connect to Postgres or
  the emulator's network by container address.
- The emulator container runs as the host user and mounts `~/.aws/emulator`
  read-write; it has no read-only root file system, no capability drop and no
  `no-new-privileges`. The Postgres container has none of these three and no
  `user` setting; it mounts only its data volume.
- The emulator package is version-pinned and its signature checked.
- `PUBLIC` has no rights on the database schema.

**Tenants and identity (Milestone 2):** forced row-level security, login with
Argon2id passwords, sessions and CSRF tokens, login limits, four roles,
enrollment tokens, agent enrollment, signed agent requests, host revocation and an
audit log that the services cannot change. Decisions
[0006](decisions/0006-tenant-isolation-and-database-roles.md),
[0007](decisions/0007-sessions-csrf-and-login-limits.md) and
[0008](decisions/0008-enrollment-and-signed-agent-requests.md).

**Not built:** inventory, jobs, approvals, the signing service, the helper and
user management. **In the four scenarios from "Stolen host key" on, what concerns
jobs is planned, not present.**

**Gaps today:** the guard does not check `DATABASE_URL`; the database connection
has no TLS; `devtool` and the tests connect as the `postgres` superuser, which
row-level security does not bind (the API connects as `patchfleet_app`); other
programs on the developer machine can reach the local ports; other devices can
reach the API and the dashboard, and a flaw in the Vite dev server would be open
to them; the `web` container's own network does not block outgoing connections,
so the configuration allows it to reach the internet (not probed) and the ports
that the host publishes to the network (it reached the API's through the host).
The API shares a network namespace with the emulator and StackPort, so a flaw
that made it send requests of an attacker's choosing would reach both on
127.0.0.1. The [known limits](#known-limits) list the rest.

## Assets

- Root on customer hosts, through the helper. This is the most valuable asset.
- Job-signing keys, one per tenant, and host private keys.
- Tenant data: inventory, findings, users, the audit log.
- Enrollment tokens, password hashes, session cookies, the session key.

## Trust boundaries

| Boundary | What crosses it, or will |
|---|---|
| User's browser to `api` | Passwords, session cookies, actions |
| Host to `api` | Signed requests, inventory, signed jobs, agent packages |
| `agent` to `helper` on a host | Jobs, over a Unix socket |
| `api` and `worker` to the database and queues | All tenant data |
| `signer` to the database and signing key | Approved jobs, signatures |
| Public vulnerability feeds to `worker` | Untrusted input from outside (spec section 7) |

`api` does not depend on the signer or the KMS client
(`devtool/tests/dependency_rules.rs`: `the_api_cannot_sign`); only IAM in a real
account can enforce that it cannot sign (see the last section). The helper will
not trust the agent, the API or the network: it will check each job's signature
itself.

## Tenant isolation

**What holds.** Every tenant table has forced row-level security. A statement of
`patchfleet_app` sees and changes only the rows of the tenant named in
`app.tenant_id` for its transaction, and none when no tenant is set. So a query
that forgets its tenant leaks nothing, and an ID of another tenant in a path or a
cursor finds nothing. Shown by `db/tests/isolation.rs`
(`a_tenant_cannot_reach_another_tenants_rows`,
`no_tenant_set_returns_zero_rows`), `db/tests/catalog.rs`
(`every_table_with_a_tenant_id_has_forced_rls_and_a_policy`),
`api/tests/enrollment_tokens.rs`
(`one_tenant_cannot_list_or_revoke_anothers_token`), `api/tests/hosts.rs`
(`revoking_another_tenants_host_is_404`) and `api/tests/audit_log.rs`
(`one_tenant_never_sees_anothers_entries`).

**SQL injection in the API.** Every statement the services run binds its values,
and no injection is known; no test can show that there is none. **Row-level
security would not contain one.** Whoever can run SQL of their choosing as
`patchfleet_app` can set `app.tenant_id` to any tenant whose ID they know (the
isolation test sets the other tenant that way), and the six
`patchfleet_definer` functions work without any tenant. They are the only way
past an unset tenant:

| Function | What it gives a caller |
|---|---|
| `login_lookup` | For an e-mail address: the user ID, the password hash, the tenants with their names and the roles |
| `session_lookup` | For the hash of a session token: who and which tenant |
| `host_lookup` | For a host ID: its tenant, public key and status |
| `enroll_host` | A new host, for whoever has the hash of a usable token |
| `throttle_attempt`, `throttle_forgive` | Count, block or clear login limits |

So a known e-mail address leads to the user's tenant ID, and from there, within
that tenant, the role's grants allow:

- reading its memberships, sessions, tokens, hosts, public signing key and audit
  log;
- **adding a session for any member**: through the API it reads what that user
  can read, for as long as its expiry allows: 13 hours at most, after which a
  new one is needed. Unsafe methods need a CSRF token bound to that user and
  tenant, and making one needs the session key, which is not in the database.
  Moving the row of one's own session to another member does not carry its token
  over (`api/tests/csrf.rs`:
  `a_session_row_moved_to_another_member_cannot_change_anything`);
- deleting sessions, which logs users out, and adding an enrollment token, with
  which to enroll a rogue host;
- revoking hosts and tokens, and writing any time as an active host's "last seen";
- **adding false audit entries, with any actor**. One whose details the API cannot
  read, such as a number that is too large, is shown with `{"unreadable": true}`
  in their place and does not hide the others (`api/tests/audit_log.rs`:
  `an_entry_with_unreadable_details_is_marked_and_the_others_stay`).

They do not allow undoing a revocation or changing a revoked host; deleting a
nonce that a captured request could still use; choosing the ID or the time of an
audit entry, session, token or nonce; a token for more than 10,000 uses or 8
days (`db/tests/app_role_limits.rs`, migration 0004). Nor do they allow changing
or deleting audit entries; reading the `users` or `login_throttle` tables
directly; or changing passwords, memberships, roles, tenants or signing keys.
Shown by `db/tests/catalog.rs` (`the_app_role_has_exactly_these_table_grants`,
`the_restrictive_policies_are_exactly_these`,
`the_app_role_cannot_change_the_audit_log`,
`the_app_role_cannot_bypass_rls_and_owns_nothing`) and `db/tests/identity.rs`
(`definer_functions_are_not_executable_by_public`,
`a_temporary_table_does_not_deceive_a_definer_function`,
`the_app_role_cannot_read_users_directly`). The list above follows from these
grants; apart from the moved session, no test plays such an attack through. The
direct access matters more than a forged session, since it includes the changes
listed above, which the session cannot make through the API; what the session
adds is read access that can outlast the injection. The API refuses to start as
a role that row-level security would not bind (`api/tests/startup.rs`:
`the_api_refuses_the_owner_database_role`).

## Passwords, sessions and CSRF

**Another web site, in the user's browser,** is meant to be stopped by
`SameSite=Strict` and `HttpOnly` on the cookie, by the `X-CSRF-Token` header on
every unsafe method, and on the login by the demand for `application/json`. The
API sends no CORS headers. Tests: `api/tests/login.rs`
(`a_correct_password_opens_a_session` for the attributes,
`a_form_encoded_login_is_refused`) and `api/tests/csrf.rs`. No browser was used.

**Whoever guesses passwords** gets 5 attempts per address and 30 per client
address in 15 minutes (`login.rs`:
`the_sixth_wrong_password_is_rate_limited_even_if_correct`,
`many_addresses_from_one_client_are_rate_limited`; `db/tests/identity.rs`:
`twenty_simultaneous_attempts_with_a_limit_of_five_allow_exactly_five`). Unknown
address, wrong password and no membership answer alike
(`a_wrong_password_an_unknown_user_and_a_user_without_membership_look_the_same`,
`an_unknown_address_costs_as_much_as_a_wrong_password`). Failed and refused
logins are not in the audit log; only the API's log shows them.

**Whoever reads the database** finds Argon2id hashes (`passwords_are_stored_as_argon2id`)
and the SHA-256 of session tokens, which is not a cookie
(`the_database_stores_a_hash_not_the_cookie_value`).

**Whoever has a session cookie** can read what the user can read, for up to 12
hours. To change anything they also need the CSRF token, which cannot be made
from the cookie (`csrf.rs`: `with_a_malformed_token_it_is_refused`). **Whoever
sees the traffic gets both, and the password**: there is no TLS. Logout deletes
the session (`logging_out_ends_the_session`), and so does removing the
membership. **Suspending the tenant does not:** its sessions are refused while it
is suspended (`a_session_ends_when_its_tenant_is_suspended`) and work again on
reactivation until they expire, a stolen cookie included.

**Whoever has the session key** can compute CSRF tokens; it opens no session.
Changing it does not end sessions.

Passwords, cookies, CSRF tokens, enrollment tokens, their hashes, the session
key, signatures, nonces and agent bodies were not in the log at any level in
`api/tests/log_secrecy.rs` (`no_secret_is_logged_at_any_level`), for the
requests that the test makes.

## The enrollment token

**Whoever has a usable token** can enroll hosts of their own into that one
tenant, up to the uses left, until it expires or is revoked. Suspending the
tenant refuses the token only while it is suspended. For each host they get
the host and tenant IDs and the tenant's public signing key, and the host can
check in. The token opens nothing else: no user route, no other host.

**Controls.** Shown once, stored as a hash (`api/tests/enrollment_tokens.rs`:
`the_token_is_shown_once`); 1 use and 24 hours by default, at most 10,000 and 7
days (`defaults_are_one_use_and_24_hours`, `limits_are_enforced`); uses are
counted atomically (`db/tests/tokens.rs`:
`sixteen_racers_for_three_uses_enroll_exactly_three`,
`a_revoke_racing_an_enrollment_never_enrolls_after_the_revoke`); only admins
create and revoke (`api/tests/roles.rs`); every failure looks the same
(`api/tests/enroll.rs`:
`an_expired_an_exhausted_a_revoked_and_an_unknown_token_all_fail_the_same_way`).
The agent takes it from standard input or a file, never as an argument
(`agent/tests/enroll.rs`: `the_token_is_not_accepted_as_an_argument`).

**Noticing and recovery.** Each enrollment has an audit entry naming the token
(`enrollment_writes_one_audit_entry_and_no_token_in_it`). Revoke the token and
each unknown host: revoking the token does not revoke the hosts it enrolled.
There is no list of hosts yet; their IDs are in the audit log.

## The agent request signature

**What it stops.** A request counts only if the host's key signed its method,
path and query, timestamp, nonce, host ID and body (`api/tests/agent_requests.rs`:
the `an_altered_` tests, `a_request_signed_by_another_hosts_key_fails`,
`host_a_cannot_act_as_host_b_of_another_tenant`). Enrollment is signed with the
new key in a context of its own (`an_enrollment_signature_is_not_a_request_signature`,
`api/tests/enroll.rs`: `a_signature_by_another_key_fails_and_uses_no_token_use`),
and one key enrolls one host (`a_key_enrolled_in_one_tenant_cannot_enroll_in_another`).
The private key is made on the host and not sent (`agent/tests/enroll.rs`:
`the_private_key_never_appears_in_the_request`); its file is mode 0600
(`the_key_file_is_private_and_the_directory_too`).

**Replay.** A timestamp more than 300 seconds off either way is refused
(`a_request_301_seconds_old_fails`, `a_request_301_seconds_ahead_fails`). Within
the window a nonce counts once (`a_replayed_request_fails`,
`of_simultaneous_copies_of_a_request_one_passes`). Nonces are kept 15 minutes,
and the window is checked again after the nonce is recorded
(`a_body_that_ends_after_the_window_is_too_late`). A host's old nonces are
removed when its next one is recorded (`db/tests/hosts.rs`:
`old_nonces_are_removed`). An enrollment's nonce is not stored: a copy is refused
because the key is enrolled (`a_repeated_enrollment_makes_no_second_host`).

The signature does not name the server, and answers are not signed: both rest on
TLS. The agent refuses `http`, follows no redirect and checks certificates
(`agent/tests/transport.rs`: `http_is_refused_without_the_setting`,
`a_redirect_is_not_followed`, `an_untrusted_certificate_is_refused`). Only a
debug build has `--allow-insecure-http`; `just release-flags` checks the release
binary. With that option the token and every request cross the network in clear.

## Stolen host key

**The attacker can** pose as that one host: today, check in, which changes the
host's "last seen" time. From Milestone 3 on they will be able to send false
inventory and job results, so that it looks patched or healthy, and to fetch
that host's jobs. With root on the host, the attacker already controls it,
including the stored tenant public key.

**Limits.** The key is made on the host and never sent (rule 2). Requests are
bound to the host ID, with timestamp and nonce checks (rules 5, 6), as above. A
host key will not be able to sign jobs (rule 13), and a job will name one host
and tenant (rules 8, 10).

**Noticing it.** The spec defines no detection of a copied key, and nothing
detects one. Signs would be conflicting boot IDs or inventory, or check-ins that
do not match the real host. Success will be judged from what the host reports,
so check a suspect host directly.

**Recovery.** Revoke the host; its requests are then rejected (rule 6;
`api/tests/agent_requests.rs`: `a_revoked_host_fails`). Clean or rebuild it,
then enroll it again with a new token and key (rules 1 to 3). Suspending the
tenant is no substitute: its hosts are refused only while it is suspended, and
pass again on reactivation.

## Compromised API server

**The attacker can**

- Read and change what the API's database access allows. Row-level security does
  not stop this: the API itself chooses the tenant for each transaction (see
  [tenant isolation](#tenant-isolation)).
- Capture passwords at login, use sessions, read the session key, and create
  enrollment tokens.
- Hide or delay jobs and results, and show a false dashboard.
- Write job and approval records that `signer` will accept. This is the known
  limit below, reached through the API's write access; the spec defines no
  database permission that prevents it.
- Give a newly enrolling host the attacker's own public key (rule 4), and then
  sign jobs that this host will accept.
- Serve a malicious agent package from the release endpoint. The spec requires
  signed agent updates only before customer use.

**Limits.** The API has no signing key (rule 13). It will not be able to alter a
signed job (rule 9) or make an enrolled helper run it twice or after expiry
(rules 8, 10). There will be no shell action (rule 11), and package names will be
validated (rule 12). A new tenant key will need the current key's signature
(rule 15). Passwords are hashed with Argon2id (rule 16). Secrets are not logged
by the code as it is (rule 19), which does not bind changed code.

**Noticing it.** The application role cannot update or delete the audit log
(rule 18; `db/tests/catalog.rs`: `the_app_role_cannot_change_the_audit_log`). A
compromised API can still omit entries or add false ones. The spec defines no
intrusion detection. Look for jobs, users, tokens or hosts that no person
recognises.

**Recovery.** Take the API offline and redeploy from a known good build. Rotate
its database credentials, any AWS credentials it could reach, and the session
secret. End all sessions, reset passwords, revoke tokens. Changing the session
secret ends no session, and there is no command for the first two: today they are
done in the database as the owner. The API's database role cannot make a revoked
host or token usable again. Review jobs and approvals in the window. Re-enroll,
from a clean server, every host enrolled in that window.

## Compromised admin account

**The attacker can** today: create enrollment tokens that enroll rogue hosts,
revoke tokens and hosts, and read the audit log. Rule 17 also gives an admin the
users; there is no route for that yet. Once there is, and jobs exist, they will
be able to add accounts, including their own operator and approver, and create
and approve upgrades and reboots. The two-person rule will not stop one attacker
who controls two accounts, and will not apply to a tenant with fewer than two
approvers.

**Limits.** Tokens are limited in uses and expire, by default after 24 hours
(rule 1). Only admins manage tokens and revoke hosts (`api/tests/roles.rs`:
`each_role_can_do_what_the_table_says`). The account reaches no other tenant
(see [tenant isolation](#tenant-isolation)). Jobs will be limited to the three
actions (rule 11), and the account will not be able to sign them (rule 13). Login
limits (rule 16) make guessing slower. The spec has no second login factor.

**Noticing it.** Every state change through the API has an audit entry in the
same transaction (rule 18; `api/tests/audit_log.rs`:
`each_state_changing_route_writes_one_audit_entry_with_the_actor`;
`db/tests/audit.rs`: `a_rolled_back_change_leaves_no_audit_entry`). Check-ins and
failed logins are not audited.

**Recovery.** Revoke the account's tokens and every host they enrolled, and read
the audit log for the whole period. **No route or command disables a user,
changes a password or ends another user's sessions.** Today that is done in the
database as the owner: removing the membership ends the user's sessions in that
tenant.

## Compromised signing key

This includes taking over `signer` or its right to use the key.

**The attacker can** sign jobs. A single stolen key reaches only the hosts of its
tenant. Control of `signer`, or of its permission to use the keys, reaches the
hosts of every tenant whose key it can use (rule 13). They also need a way to
deliver the jobs: control of the API, or of the agent user on a host (rule 14).
They can sign a new tenant key that hosts will accept (rule 15) and so lock out
the real owner.

**Limits.** There will be one key per tenant, so a single stolen key will be
limited to that tenant. This will not limit someone who controls `signer` or its
key permission. Actions will stay closed and validated (rules 11, 12). The
helper's expiry and job ID checks (rules 8, 10) will not stop an attacker who
can sign new jobs.

**Noticing it.** Jobs seen on hosts that have no approval or audit entry. KMS
usage logs could show unexpected signing; the spec does not yet require either
check.

**Recovery.** Stop `signer` and disable every affected key. Rotation under rule
15 could not be trusted, because the attacker could use the old key too. Put a
new public key on each affected host by another route, for example by
re-enrolling it, and check those hosts for unwanted changes. The spec requires a
written incident plan for this before any customer uses the product.

## Known limit: forged approvals

Someone who controls the database will be able to forge an approval that
`signer` accepts. Rule 13 will not help, because `signer` will read the approval
from that database. The later fix is approvals signed by the user's own hardware
key.

## Known limits

None of these is fixed. "No milestone" means that none is set.

| Limit | Consequence | To be closed |
|---|---|---|
| The API and the dashboard are plain HTTP on the network, on `PUBLISH_ADDR` (`0.0.0.0` by default) | A password or session cookie used from another device crosses the network in clear. Browsers drop a `Secure` cookie from a plain-HTTP address other than localhost, so a dashboard login from another device will not work (no browser was tried, and there is no login page yet) | When TLS exists; the owner has not decided |
| The login limit per client address, behind Docker's published port. **Not measured** whether clients on the network keep their own address | If each keeps it, the limit works per device. If all share one, 30 bad logins from anyone block every login for up to 15 minutes, again in each window if repeated | No milestone |
| Five attempts against a known e-mail address, from anyone, block it until the 15 minutes from the first are over | Its owner cannot log in for up to 15 minutes; someone who repeats five attempts as each window ends keeps the owner out indefinitely | By design |
| No limit on simultaneous Argon2id checks (about 19 MiB each; the blocking pool allows 512 threads) | Many logins at once, from many clients, could exhaust memory | No milestone |
| No time limit on a slow request body (login and agent routes) | Slow senders can hold connections open | No milestone |
| The app role's password is part of an `ALTER ROLE` statement | A server with `log_statement` set to `ddl` or `all` logs it | No milestone |
| The local owner of the database is a superuser | Row-level security does not bind it; a run with another owner was done by hand only | No milestone |
| Stale `login_throttle` rows, expired sessions and the old nonces of a host that sends nothing more are never cleaned up | The tables grow | No milestone |
| Revocation is not checked again inside an agent request's transaction, except where the request updates its host's row, as a check-in does (`api/tests/revoked_in_flight.rs`) | Another kind of request, already past the host lookup, could complete after the admin's revocation returned | Milestone 3 must, before agents claim jobs |
| Each agent handler must call `VerifiedAgent::commit()`, and the compiler does not enforce it | A handler that omits it would answer without keeping its changes or the nonce | Milestone 3 must, before agents claim jobs |
| An authentic agent request whose handler fails does not use up its nonce | The same request can be sent again within its window | By design |
| A lost `201` on enrollment | The agent discards its key. A host may exist that an administrator must revoke; enroll again with a new key and usually a new token | No milestone |
| The agent trusts the system's certificate store, and `SSL_CERT_FILE` or `SSL_CERT_DIR` can replace it (no test shows this) | Whoever controls the agent's environment chooses whom it trusts. Verification cannot be turned off | No milestone |
| The owner of the agent's state directory is not checked, and the tenant's public key is kept there | The agent user can change that key; rule 4 wants a root-owned file written by an installer | No milestone |
| The release build's `https_only` setting has no test of its own | The URL check refuses `http` first, and `just release-flags` runs the release binary against an `http` URL | No milestone |
| Two `devtool seed` runs at the same moment on a new database | They can create two "Local development" tenants | No milestone |
| Row-level security does not contain an SQL injection in the API | Such a flaw would reach any tenant whose ID it learns, within the app role's grants (see [tenant isolation](#tenant-isolation)) | No milestone |
| The app role can read every tenant by setting it, add sessions that read as any member, and insert audit entries with any actor | Code that runs as that role can read everything it has a grant on and add false entries to the record; it cannot undo a revocation, free a fresh nonce or choose an entry's time | No milestone |
| Failed and rate-limited logins and refused agent requests are not audited | Guessing and forged requests show only in the API's log | No milestone |
| Suspending and then reactivating a tenant clears no session, enrollment token or host | Whatever was stolen and has not expired or been revoked works again on reactivation | No milestone |
| No route or command disables a user, changes a password or ends another user's sessions | A compromised account is dealt with in the database as the owner (see [compromised admin account](#compromised-admin-account)) | No milestone |
| No OpenAPI document (spec section 8) | Clients have the README only | No milestone |

## What local testing cannot show

The emulator does not enforce IAM, KMS key policies or S3 bucket policies as AWS
does. No local test shows that only `signer` can sign, or that a bucket is
closed. Milestone 8 will have to show that the `api` role is denied `kms:Sign`
and that only `signer` is allowed. The spec has no check for bucket policies; we
propose that the reviewer adds one.

The API container has the emulator's credentials file and endpoint, as `worker`
and `signer` do (`dev/compose.yaml`), so locally the API process can call the
emulator's KMS.
