# Threat model

Date: 2026-12-22 (Milestone 1)

This is a first version. Most of the product is not built. "Rule N" means a rule
in section 6 of [the spec](spec.md).

## What exists today and what is planned

**Exists (Milestone 1):**

- Local development only. No real AWS account is used (spec section 2, rule 10).
- The loopback guard: `api`, `worker`, `signer` and `devtool` refuse an AWS
  endpoint that is not on this machine.
- Postgres and the emulator are published on 127.0.0.1 only. `api` and the web
  dev server listen there by default.
- The emulator package is version-pinned and its signature checked.
- `PUBLIC` has no rights on the database schema.

**Not built:** enrollment, agent requests, jobs, signing, users, roles, tenant
isolation and the audit log. **Every control in the four scenarios below is
planned, not present.** The text says "will" for these.

**Gaps today:** the guard does not check `DATABASE_URL`; the database connection
has no TLS; services and tools use the `postgres` superuser; other programs on
the developer machine can reach the local ports.

## Assets

- Root on customer hosts, through the helper. This is the most valuable asset.
- Job-signing keys, one per tenant, and host private keys.
- Tenant data: inventory, findings, users, the audit log.
- Enrollment tokens, password hashes, session cookies.

## Trust boundaries (planned design)

| Boundary | What crosses it |
|---|---|
| User's browser to `api` | Passwords, session cookies, actions |
| Host to `api` | Signed requests, inventory, signed jobs, agent packages |
| `agent` to `helper` on a host | Jobs, over a Unix socket |
| `api` and `worker` to the database and queues | All tenant data |
| `signer` to the database and signing key | Approved jobs, signatures |

`api` cannot sign jobs. The helper does not trust the agent, the API or the
network: it checks each job's signature itself.

## Stolen host key

**The attacker can** pose as that one host: send false inventory and job results,
so it looks patched or healthy, and fetch that host's jobs. With root on the
host, the attacker already controls it, including the stored tenant public key.

**Limits.** The key is made on the host and never sent (rule 2). Requests are
bound to the host ID, with timestamp and nonce checks (rules 5, 6). A host key
cannot sign jobs (rule 13), and a job names one host and tenant (rules 8, 10).

**Noticing it.** The spec defines no detection of a copied key. Signs would be
conflicting boot IDs or inventory, or check-ins that do not match the real host.
Success is judged from what the host reports, so check a suspect host directly.

**Recovery.** Revoke the host; its requests are then rejected (rule 6). Clean or
rebuild it, then enroll it again with a new token and key (rules 1 to 3).

## Compromised API server

**The attacker can**

- Read and change what the API's database access allows. Row-level security will
  not stop this: the API itself chooses the tenant for each transaction.
- Capture passwords at login, use sessions, and create enrollment tokens.
- Hide or delay jobs and results, and show a false dashboard.
- Write job and approval records that `signer` accepts. This is the known limit
  below, reached through the API's write access; the spec defines no database
  permission that prevents it.
- Give a newly enrolling host the attacker's own public key (rule 4), and then
  sign jobs that this host accepts.
- Serve a malicious agent package from the release endpoint. The spec requires
  signed agent updates only before customer use.

**Limits.** The API has no signing key (rule 13). It cannot alter a signed job
(rule 9) or make an enrolled helper run it twice or after expiry (rules 8, 10).
There is no shell action (rule 11), and package names are validated (rule 12).
A new tenant key needs the current key's signature (rule 15). Passwords are
hashed with Argon2id (rule 16). Secrets are not logged (rule 19).

**Noticing it.** The audit log (rule 18) cannot be updated or deleted by the
application role, but a compromised API can omit entries or add false ones. The
spec defines no intrusion detection. Look for jobs, users, tokens or hosts that
no person recognises.

**Recovery.** Take the API offline and redeploy from a known good build. End all
sessions, reset passwords, revoke tokens. Review jobs and approvals in the
window. Re-enroll, from a clean server, every host enrolled in that window.

## Compromised admin account

**The attacker can** manage users and tokens (rule 17): add accounts, including
their own operator and approver, and create tokens that enroll rogue hosts.
With those accounts they can create and approve upgrades and reboots. The
two-person rule does not stop one attacker who controls two accounts, and does
not apply to a tenant with fewer than two approvers.

**Limits.** Tokens are limited in uses and expire, by default within 24 hours
(rule 1). Jobs are limited to the three actions (rule 11). The account cannot
sign jobs (rule 13) or reach another tenant. Login protections (rule 16) make
takeover harder. The spec has no second login factor.

**Noticing it.** Every state change has an audit entry in the same transaction
(rule 18): new users, tokens, approvals.

**Recovery.** Disable the account and end its sessions. Remove accounts it
created, revoke its tokens and the hosts they enrolled, cancel its rollouts, and
read the audit log for the whole period.

## Compromised signing key

This includes taking over `signer` or its right to use the key.

**The attacker can** sign jobs for any host of that tenant. They also need a way
to deliver them: control of the API, or of the agent user on a host (rule 14).
They can sign a new tenant key that hosts will accept (rule 15) and so lock out
the real owner.

**Limits.** One key per tenant. Actions stay closed and validated (rules 11,
12). The helper still checks tenant, host, expiry and job ID (rules 8, 10). Only
`signer` may use keys (rule 13). A local development key will be refused unless
`APP_ENV=local` (spec section 4).

**Noticing it.** Jobs seen on hosts that have no approval or audit entry. KMS
usage logs could show unexpected signing; the spec does not yet require either
check.

**Recovery.** Stop `signer` and disable the key. Rotation under rule 15 cannot
be trusted, because the attacker holds the old key too. Put a new public key on
each host by another route, for example by re-enrolling it, and check the hosts
for unwanted changes. The spec requires a written incident plan for this before
any customer uses the product.

## Known limit: forged approvals

Someone who controls the database could forge an approval that `signer` accepts.
Rule 13 does not help, because `signer` reads the approval from that database.
The later fix is approvals signed by the user's own hardware key.

## What local testing cannot show

The emulator does not enforce IAM, KMS key policies or S3 bucket policies as
AWS does. No local test shows that only `signer` can sign, or that a bucket is
closed. Those are checked against real AWS in Milestone 8.
