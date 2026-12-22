# Threat model

Date: 2026-12-22 (Milestone 1)

This is a first version. Most of the product is not built. "Rule N" means a rule
in section 6 of [the spec](spec.md).

## What exists today and what is planned

**Exists (Milestone 1):**

- Local development only. No real AWS account is used (spec section 2, rule 10).
- The loopback guard: `api`, `worker`, `signer` and `devtool` refuse an AWS
  endpoint that is not on this machine.
- Every local service runs as a container
  ([decision 0005](decisions/0005-local-containers-and-network-access.md)).
- **The API (3000) and the dashboard (5173) are reachable from the local network,
  over plain HTTP, by default.** `PUBLISH_ADDR` is `0.0.0.0` unless set, which is
  every network interface of the machine. The API serves only `/healthz`; the dev
  server serves the web sources to whoever reaches it.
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

**Not built:** enrollment, agent requests, jobs, signing, users, roles, tenant
isolation and the audit log. **Every control in the four scenarios below is
planned, not present.** They are written with "will". What an attacker can do
describes the planned system.

**Gaps today:** the guard does not check `DATABASE_URL`; the database connection
has no TLS; `devtool` and the tests connect as the `postgres` superuser (the
services do not use the database yet); other programs on the developer machine
can reach the local ports; other devices can reach the API and the dashboard, and
a flaw in the Vite dev server would be open to them; the `web` container's own
network does not block outgoing connections, so the configuration allows it to
reach the internet (not probed) and the ports that the host publishes to the
network (it reached the API's through the host).

## Assets

- Root on customer hosts, through the helper. This is the most valuable asset.
- Job-signing keys, one per tenant, and host private keys.
- Tenant data: inventory, findings, users, the audit log.
- Enrollment tokens, password hashes, session cookies.

## Trust boundaries (planned design)

| Boundary | What will cross it |
|---|---|
| User's browser to `api` | Passwords, session cookies, actions |
| Host to `api` | Signed requests, inventory, signed jobs, agent packages |
| `agent` to `helper` on a host | Jobs, over a Unix socket |
| `api` and `worker` to the database and queues | All tenant data |
| `signer` to the database and signing key | Approved jobs, signatures |
| Public vulnerability feeds to `worker` | Untrusted input from outside (spec section 7) |

`api` will not be able to sign jobs. The helper will not trust the agent, the
API or the network: it will check each job's signature itself.

## Stolen host key

**The attacker can** pose as that one host: send false inventory and job results,
so it looks patched or healthy, and fetch that host's jobs. With root on the
host, the attacker already controls it, including the stored tenant public key.

**Limits.** The key will be made on the host and never sent (rule 2). Requests
will be bound to the host ID, with timestamp and nonce checks (rules 5, 6). A
host key will not be able to sign jobs (rule 13), and a job will name one host
and tenant (rules 8, 10).

**Noticing it.** The spec defines no detection of a copied key. Signs would be
conflicting boot IDs or inventory, or check-ins that do not match the real host.
Success will be judged from what the host reports, so check a suspect host
directly.

**Recovery.** Revoke the host; its requests will then be rejected (rule 6). Clean
or rebuild it, then enroll it again with a new token and key (rules 1 to 3).

## Compromised API server

**The attacker can**

- Read and change what the API's database access allows. Row-level security will
  not stop this: the API itself will choose the tenant for each transaction.
- Capture passwords at login, use sessions, and create enrollment tokens.
- Hide or delay jobs and results, and show a false dashboard.
- Write job and approval records that `signer` will accept. This is the known
  limit below, reached through the API's write access; the spec defines no
  database permission that prevents it.
- Give a newly enrolling host the attacker's own public key (rule 4), and then
  sign jobs that this host will accept.
- Serve a malicious agent package from the release endpoint. The spec requires
  signed agent updates only before customer use.

**Limits.** The API will have no signing key (rule 13). It will not be able to
alter a signed job (rule 9) or make an enrolled helper run it twice or after
expiry (rules 8, 10). There will be no shell action (rule 11), and package names
will be validated (rule 12). A new tenant key will need the current key's
signature (rule 15). Passwords will be hashed with Argon2id (rule 16). Secrets
will not be logged (rule 19).

**Noticing it.** Planned (rule 18): the application role will not be able to
update or delete the audit log. A compromised API will still be able to omit
entries or add false ones. The spec defines no intrusion detection. Look for
jobs, users, tokens or hosts that no person recognises.

**Recovery.** Take the API offline and redeploy from a known good build. Rotate
its database credentials, any AWS credentials it could reach, and the session
secret. End all sessions, reset passwords, revoke tokens. Review jobs and
approvals in the window. Re-enroll, from a clean server, every host enrolled in
that window.

## Compromised admin account

**The attacker can** manage users and tokens (rule 17): add accounts, including
their own operator and approver, and create tokens that enroll rogue hosts.
With those accounts they can create and approve upgrades and reboots. The
two-person rule will not stop one attacker who controls two accounts, and will
not apply to a tenant with fewer than two approvers.

**Limits.** Tokens will be limited in uses and will expire, by default within 24
hours (rule 1). Jobs will be limited to the three actions (rule 11). The account
will not be able to sign jobs (rule 13) or reach another tenant. Login
protections (rule 16) will make takeover harder. The spec has no second login
factor.

**Noticing it.** Planned (rule 18): every state change will have an audit entry
in the same transaction, including new users, tokens and approvals.

**Recovery.** Disable the account and end its sessions. Remove accounts it
created, revoke its tokens and the hosts they enrolled, cancel its rollouts, and
read the audit log for the whole period.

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

## What local testing cannot show

The emulator does not enforce IAM, KMS key policies or S3 bucket policies as AWS
does. No local test shows that only `signer` can sign, or that a bucket is
closed. Milestone 8 will have to show that the `api` role is denied `kms:Sign`
and that only `signer` is allowed. The spec has no check for bucket policies; we
propose that the reviewer adds one.
