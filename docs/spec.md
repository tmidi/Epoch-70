# Epoch70

## 1. Product

A multi-tenant platform that finds vulnerable hosts, patches them safely, and proves
it worked. A Rust agent on each host makes outbound connections to a central API.
Each tenant is an organization with hundreds of hosts or more.

**In scope for this plan**

- Ubuntu LTS and Debian stable hosts
- Package inventory and CVE matching
- Signed package upgrades and reboots
- Staged rollouts with automatic halt
- Web dashboard, roles and audit log
- Full local development without an AWS account

**Out of scope: do not build**

- Kernel live patching
- Arbitrary remote scripts or shell commands
- Windows, macOS and RHEL agents (keep the OS layer behind a trait so they can follow)
- Configuration management, host metrics, billing, SSO
- Kafka, Kubernetes, or a separate metrics database

**Targets**

| Target | Value |
|---|---|
| Urgent job reaches online hosts | 95% within 60 seconds |
| New CVE visible after our feed import sees it | Within 1 hour |
| Simulated hosts on one developer machine | 1,000 |
| First-year production design size | 10,000 hosts |

## 2. Working rules for the coding agent

1. Build one milestone at a time. Stop for review after each.
2. Never claim a check passed without running it. Show the real output. If a check
   cannot run in your environment, say so and give me the command.
3. Write tests before or alongside the code. Every security rule in section 6 needs a
   test that tries to break it.
4. Check current documentation before using a crate, the AWS Emulator or StackPort.
   Do not rely on remembered APIs. Commit `Cargo.lock`.
5. Do not weaken a rule in section 6 to make a test pass. Stop and ask.
6. Do not add services, frameworks or features that this plan does not name. Propose them.
7. Record each significant decision in `docs/decisions/NNNN-title.md`, in one page or less.
8. No secrets in Git. No `unsafe` Rust. No `unwrap` or `expect` outside tests and startup.
9. CI must run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
   `cargo test`, `cargo deny check`, and the web lint, type check and tests.
10. Never connect to a real AWS account before Milestone 8.

## 3. Architecture

```text
Developer machine
|- api      (container)   --+--> Postgres      (Docker, 127.0.0.1:5432)
|- worker   (container)   --+--> AWS Emulator  (Docker, https://127.0.0.1:9297)
|- signer   (container)   --+
|- web      (Vite dev server, container) --> api
|- StackPort (container, 127.0.0.1:8080)  --> AWS Emulator
`- Ubuntu/Debian VMs
     |- patchfleet-agent   (unprivileged, network) --> api only
     `- patchfleet-helper  (root, no network) <-- Unix socket -- agent
```

The diagram shows `api`, `worker`, `signer`, `web` and StackPort as containers.
(Amended 2026-12-22, decision 0005.)

| Component | Responsibility |
|---|---|
| `api` | User and agent HTTP endpoints. Cannot sign jobs. |
| `worker` | Outbox relay, SQS consumers, feed import, CVE matching, rollouts |
| `signer` | Checks that a job is approved, signs it, does nothing else |
| `agent` | Enrollment, check-in, job download, result upload |
| `helper` | Verifies job signatures itself, then runs a fixed set of actions |
| `web` | Dashboard |

**Technology**

| Area | Choice |
|---|---|
| Rust services | `tokio`, `axum`, `sqlx`, `serde`, `tracing`, `aws-sdk-*` |
| Agent | `tokio`, `reqwest` with `rustls`, `rusqlite` (bundled SQLite) |
| Signatures | ECDSA P-256 with SHA-256, using `p256` and AWS KMS |
| Database | PostgreSQL, current stable major version |
| Web | React, TypeScript, Vite |
| Commands | `just` |
| Agent build | Static `musl` binaries for x86_64 and aarch64, packaged as `.deb` |
| Cloud | ECS Fargate, RDS, SQS, S3, KMS, Secrets Manager, Terraform |

**Repository**

```text
crates/
  protocol/     message types, signing, verification, version numbers
  db/           migrations, tenant-scoped transactions, queries
  api/
  worker/
  signer/
  agent/
  helper/
  os-linux/     dpkg inventory, apt actions, reboot detection
  vuln/         feed parsing, Debian version comparison, matching
  fleet-sim/    simulates many agents
  devtool/      seed command and local checks
web/
infra/          Terraform (Milestone 8)
dev/            Compose file, emulator Dockerfile, VM setup
docs/decisions/
docs/threat-model.md
justfile
```

## 4. Local environment

### AWS Emulator

Source: https://github.com/aws/aws-emulator
Guide: https://docs.aws.amazon.com/emulator/latest/userguide/

Facts to design around (re-check them against the current guide):

- It serves every service over HTTPS on port 9297 with its own certificate.
- It writes credentials, config and `ca.pem` to `~/.aws/emulator/9297/`, and
  regenerates the certificate on each start.
- State is held in memory. A restart deletes everything, including KMS keys.
- Its RDS is not real PostgreSQL, and its ECS does not start containers. Use neither.
- It does not enforce IAM, KMS key policies or S3 bucket policies as AWS does.
- AWS documents a Dockerfile, not an official prebuilt image.
- Telemetry is on by default. Start it with `--telemetry off`.

Requirements:

- Publish Postgres, the emulator and StackPort on `127.0.0.1` only. The API (3000) and
  the web dev server (5173) are published at `PUBLISH_ADDR`, `0.0.0.0` by default.
  Mount `~/.aws/emulator` so the host can read `ca.pem`. (Amended 2026-12-22, decision 0005.)
- Print the emulator version during `just up`, and record the tested version in the README.
- Run `api`, `worker` and `signer` as containers that share the emulator container's
  network, so the endpoint stays `https://127.0.0.1:9297`. Never give the emulator a
  container hostname. (Amended 2026-12-22, decision 0005.)
- Use the emulator only for SQS, S3, KMS and Secrets Manager.

### Environment file

`dev/emulator.env`, sourced by the `just` commands:

```bash
unset AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY AWS_SESSION_TOKEN AWS_PROFILE
E=$HOME/.aws/emulator/9297
export APP_ENV=local
export AWS_ENDPOINT_URL=https://127.0.0.1:9297
export AWS_SHARED_CREDENTIALS_FILE=$E/emulator_credentials
export AWS_CONFIG_FILE=$E/config
export AWS_CA_BUNDLE=$E/ca.pem
export AWS_REGION=us-east-1
export AWS_DEFAULT_REGION=us-east-1
export AWS_EC2_METADATA_DISABLED=true
export AWS_DISABLE_HOST_PREFIX_INJECTION=true
```

The Rust services also need `SSL_CERT_FILE=$E/ca.pem`. This can replace the system
certificate roots, so the client that downloads public vulnerability feeds must use
bundled web roots (such as `webpki-roots`) instead.

**Safety guard:** when `APP_ENV=local`, every service and `devtool` must refuse to start
unless `AWS_ENDPOINT_URL` is a loopback address.

### StackPort

Source: https://github.com/DaviReisVieira/stackport

- Run it as a container on the emulator's network, published on `127.0.0.1` only; it
  documents no login. (Amended 2026-12-22, decision 0005.)
- The emulator is not on its list of named backends, so test the pairing in Milestone 1.
  If the certificate or a service fails, document the problem and use the AWS CLI.
  Do not turn off TLS verification, and do not block the milestone on it.
- It shows AWS resources only. It does not replace the product dashboard.

### Commands

| Command | Result |
|---|---|
| `just up` | Starts Postgres and the emulator, waits for health, migrates, seeds |
| `just seed` | Creates queues, dead-letter queues, buckets, keys, secrets and demo tenants. Safe to repeat. |
| `just dev` | Runs `api`, `worker`, `signer` and `web` as containers (Amended 2026-12-22, decision 0005.) |
| `just ui` | Starts StackPort |
| `just vm-up` / `just vm-down` | Creates or removes one Ubuntu and one Debian test VM |
| `just agent-install <vm>` | Builds, installs and enrolls the agent |
| `just test` | Unit and integration tests |
| `just reset` | Destroys local state and starts again |
| `just check` | Everything CI runs |

Support Linux and macOS as development machines. Use Lima for VMs unless a decision
record gives a better option. Use VMs, not containers, for anything involving systemd,
real upgrades or reboots.

### Signing keys locally

Define a `Signer` trait with two implementations:

- `LocalSigner`: a generated development key in a Git-ignored file. It is the default
  locally, so enrolled agents survive an emulator restart. It must refuse to load unless
  `APP_ENV=local`.
- `KmsSigner`: used in integration tests and production.

Both must pass the same test suite. KMS returns DER-encoded ECDSA signatures.

## 5. Data model

All IDs are UUIDv7 and all times are UTC `timestamptz`.

| Table | Key contents |
|---|---|
| `tenants` | name, status |
| `users`, `memberships` | password hash, role per tenant |
| `enrollment_tokens` | token hash, expiry, max uses, use count, revoked time |
| `hosts` | tenant, hostname, OS, architecture, public key, status, last seen, boot ID |
| `host_packages` | host, binary name, version, architecture, source name, source version |
| `advisories`, `advisory_packages` | global feed data: CVE, OS release, source package, fixed version |
| `host_findings` | host, CVE, package, fixed version, status, first seen, resolved time |
| `rollouts`, `rollout_rings` | action, targets, rings, thresholds, state |
| `jobs` | host, payload, signature, key ID, state, attempts, expiry, result |
| `tenant_signing_keys` | public key, KMS key reference, status |
| `maintenance_windows` | time zone, weekly schedule, targets |
| `outbox` | events written in the same transaction as the change |
| `audit_log` | actor, action, target, details, time. Insert only. |
| `tenant_stats` | precomputed dashboard counts |

**Tenant isolation**

- Every tenant-owned table has a non-null `tenant_id`, and row-level security is both
  enabled and forced.
- Services connect as a role that does not own the tables and lacks `BYPASSRLS`.
- Every query runs in a transaction that first sets the tenant:

```sql
SELECT set_config('app.tenant_id', $1, true);

CREATE POLICY tenant_isolation ON hosts
  USING      (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid)
  WITH CHECK (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid);
```

- With no tenant set, queries must return zero rows.
- Host authentication and token redemption happen before the tenant is known. Use narrow
  `SECURITY DEFINER` functions with a fixed `search_path` that return only what is needed.
- The `db` crate must not expose a raw connection pool to other crates.
- Foreign keys between tenant tables include `tenant_id`.

**Job states**

```text
draft -> approved -> signed -> delivered -> running -> succeeded | failed
draft | approved | signed -> cancelled
approved | signed | delivered -> expired
running -> unknown   (no result before the deadline)
```

Enforce transitions in one place. Reject and log invalid ones.

## 6. Security rules

These rules are fixed. The helper runs as root on customer machines, so a mistake here
affects every host.

**Enrollment**

1. An admin creates a token that is shown once, stored hashed, limited in uses, and
   expires within 24 hours by default.
2. `patchfleet-agent enroll` generates the host's P-256 key locally. The private key
   never leaves the host.
3. The enrollment request is signed with that key to prove possession.
4. The response supplies the host ID and the tenant's job-signing public key. The
   installer stores the public key in a root-owned file the agent user cannot change.

**Agent requests**

5. Each request is signed over the method, path and query, timestamp, nonce, host ID and
   SHA-256 of the body.
6. The API rejects timestamps more than 5 minutes off, reused nonces, unknown hosts and
   revoked hosts.
7. TLS is always required, except when both a debug build and an explicit
   `allow_insecure_http` setting are present. Release builds must not contain that option.

**Jobs**

8. The signed payload contains a protocol version, job ID, tenant ID, host ID, action,
   issue time and expiry time.
9. Send the exact signed bytes with the signature. Verify those bytes before parsing
   them. Prefix the signed data with a fixed context string such as
   `patchfleet-job-v1\0`, so a signature cannot be reused for another purpose.
10. The helper, not only the agent, verifies the signature, tenant, host and expiry. It
    records each job ID durably before running it and never runs the same ID twice.
11. Actions are a closed Rust enum: `UpgradePackages`, `RebootHost`, `RefreshPackageIndex`.
    There is no shell action.
12. The helper validates package names and versions strictly and calls programs with
    argument arrays, never through a shell. It uses fixed program paths and a clean
    environment.
13. Only `signer` can use signing keys. It re-reads the job and its approval from the
    database before signing.
14. The helper accepts socket connections only from the agent's user, checked with peer
    credentials.
15. Key rotation: a new tenant key is accepted only when signed by the current one.

**Users and audit**

16. Hash passwords with Argon2id. Use secure, HTTP-only, same-site session cookies, CSRF
    protection and login rate limits.
17. Roles: `viewer` reads, `operator` creates jobs, `approver` approves them, `admin`
    manages users and tokens. For tenants with two or more approvers, the creator of a
    rollout cannot approve it.
18. Write an audit entry in the same transaction as every state-changing action. The
    application role has no update or delete permission on `audit_log`.
19. Never log tokens, keys, cookies, passwords or full request bodies.

**Known limit to document:** someone who controls the database could forge an approval
that `signer` accepts. Record this in the threat model. The later fix is approvals signed
by the user's own hardware key.

## 7. Key behaviours

**Check-in**

- Every 5 minutes with ±20% jitter, and exponential backoff with jitter after errors.
- Sends the agent version, OS details, boot ID, reboot status and an inventory hash.
- The server requests full inventory only when the hash changed.
- A separate long poll (about 50 seconds) delivers signed jobs quickly. If it fails, jobs
  still arrive at the next check-in.
- Responses include the server time. The agent reports large clock differences.
- The server supports the current and previous protocol versions.

**Inventory**

- Read packages with `dpkg-query`, including source package, source version and status.
- Count only installed packages.
- Report the running kernel separately from installed kernels. An installed kernel fix is
  not effective until the host reboots.

**Vulnerability matching**

- Start with OSV data for Ubuntu and Debian. Confirm the current download locations and
  ecosystem names. Store each raw snapshot in S3 and keep its source and time.
- Match on OS release and source package, not binary package name alone.
- Implement Debian version comparison in full, including epochs, tildes and revisions.
  Test it against `dpkg --compare-versions` using a large generated set.
- Separate "fix available", "no fix yet" and "fix requires Ubuntu Pro".
- Never report a host as secure when its data is stale. Show the inventory and feed ages.

**Applying upgrades**

- Run a simulation first. Refuse if it would remove packages, unless the job allows it.
- Each package carries a minimum version. Fail clearly if the available version is lower.
- Run without prompts, keep existing configuration files, and wait for the apt lock with
  a time limit.
- After the run, collect a new inventory. Success means the installed version is at least
  the minimum, not merely that `apt-get` exited with 0.
- Handle interruption: after a restart, inspect the package state, then report the result.
- Limit captured output to 1 MiB, remove obvious secrets, and store it in S3.

**Reboots**

- A reboot is needed if `/var/run/reboot-required` exists or the running kernel is older
  than the newest installed kernel of the same flavour.
- Confirm a reboot by a changed boot ID and a new check-in.
- Never reboot outside a maintenance window unless the job explicitly overrides it.

**Rollouts**

- Default rings: 1%, 10%, 50%, 100%, with at least one host in the first ring.
- Start the next ring only after a soak time and a passed health check.
- Healthy means that the job succeeded, the host checked in afterwards, and no new
  systemd units have failed.
- Halt on any failure in the first ring, or on more than 5% failures in a later ring.
  `unknown` counts as a failure. Hosts offline before delivery do not; list them separately.
- A halt stops delivery immediately. People must decide whether to resume or cancel.

**Messaging**

- Write events to `outbox` in the same transaction as the change, then relay them to SQS.
- SQS can deliver a message twice, so every consumer must be idempotent.
- Every queue has a dead-letter queue. Messages contain IDs, not large payloads.

## 8. API outline

**Agent**

```text
POST /agent/v1/enroll
POST /agent/v1/checkin
PUT  /agent/v1/inventory
GET  /agent/v1/jobs/wait
POST /agent/v1/jobs/{id}/status
GET  /agent/v1/releases/{version}/{arch}
```

Agents never receive S3 links locally, because those would point to the developer's
loopback address. Stream files through the API.

**User**

```text
POST   /api/v1/session                    DELETE /api/v1/session
GET    /api/v1/overview
GET    /api/v1/hosts                      GET    /api/v1/hosts/{id}
POST   /api/v1/hosts/{id}/revoke
GET    /api/v1/findings
GET    /api/v1/enrollment-tokens          POST   /api/v1/enrollment-tokens
DELETE /api/v1/enrollment-tokens/{id}
GET    /api/v1/rollouts                   POST   /api/v1/rollouts
GET    /api/v1/rollouts/{id}
POST   /api/v1/rollouts/{id}/{approve|pause|resume|cancel}
GET    /api/v1/audit-log
```

Use cursor pagination, a consistent error format, idempotency keys when creating
rollouts, and an OpenAPI document generated from the code.

## 9. Milestones

### Milestone 1: environment

Build the workspace, CI, Compose file, emulator image, seed command, `justfile`, README
and a first `docs/threat-model.md` covering a stolen host key, API server, admin account
and signing key.

- [ ] From a clean clone, `just up` succeeds, and running it twice is harmless.
- [ ] A Rust integration test sends and receives an SQS message, stores an S3 object, and
      verifies a KMS P-256 signature with the `p256` crate.
- [ ] Services refuse to start locally with a non-loopback AWS endpoint.
- [ ] StackPort shows the seeded queue and bucket, or its failure is documented.
- [ ] `just check` passes.

### Milestone 2: tenants and identity

Build migrations, row-level security, login, roles, enrollment tokens, agent enrollment,
signed requests and the audit log.

- [ ] Tests for every tenant table show that tenant A cannot read, insert, update or
      delete tenant B's rows.
- [ ] A query with no tenant set returns zero rows.
- [ ] Expired, exhausted and revoked tokens fail.
- [ ] Altered, replayed, late and revoked-host requests fail.
- [ ] Two simultaneous uses of a single-use token enroll exactly one host.

### Milestone 3: check-in and inventory

Build the agent service, `.deb` package, check-in loop, inventory, and the Ubuntu and
Debian VMs.

- [ ] `just agent-install` enrolls both VMs, and their packages match `dpkg-query`.
- [ ] A second check-in with no changes sends no inventory.
- [ ] The agent recovers after the API has been down for 10 minutes.
- [ ] The agent process runs without root.

### Milestone 4: signed jobs

Build `signer`, `helper`, job delivery, package upgrades and reboots.

- [ ] A signed job upgrades an outdated package on both VMs, and the new inventory proves it.
- [ ] The helper refuses jobs that are altered, expired, replayed, or signed by the wrong
      key, or that name another host or tenant.
- [ ] Package names containing shell characters, option prefixes or path characters are refused.
- [ ] Killing the agent during an upgrade does not leave the job stuck or run it twice.
- [ ] A reboot is confirmed by a changed boot ID.
- [ ] `LocalSigner` and `KmsSigner` pass the same tests.

### Milestone 5: vulnerabilities

Build feed import, version comparison, matching and findings.

- [ ] Version comparison agrees with `dpkg` on at least 10,000 generated pairs.
- [ ] A deliberately outdated VM shows expected CVEs, checked by hand against the vendor's
      tracker for at least five packages.
- [ ] Patching clears those findings. Kernel findings clear only after a reboot.
- [ ] A failed or partial feed import keeps the last good data and shows its age.

### Milestone 6: dashboard

Build the overview, host list, host detail, findings, rollout, enrollment and audit pages.

- [ ] A browser test logs in, finds a vulnerable host, creates and approves a patch job,
      and sees it succeed.
- [ ] Each role can do only what section 6 allows, enforced by the API and not only hidden
      in the interface.
- [ ] Overview counts come from `tenant_stats` and match a direct count.
- [ ] Pages work with a keyboard and have clear loading, empty, error and stale-data states.

### Milestone 7: safe rollouts and scale

Build rings, soak time, health checks, automatic halt, maintenance windows and `fleet-sim`.

- [ ] With 1,000 simulated hosts, a patch that fails stops in the first ring and reaches
      no other host.
- [ ] 95% of online simulated hosts receive an urgent job within 60 seconds.
- [ ] Restarting `worker` during a rollout neither repeats nor skips hosts.
- [ ] Maintenance windows are correct across daylight-saving changes.
- [ ] The report lists hardware, request rate, latency and the first bottleneck found.

### Milestone 8: real AWS

Write Terraform for a sandbox account. **Ask me before creating anything, and show the
plan and an estimated monthly cost first.**

- [ ] The integration tests pass against real SQS, S3, KMS and RDS.
- [ ] The `api` role is denied `kms:Sign`; only `signer` is allowed.
- [ ] No service uses long-lived AWS keys.
- [ ] A database backup has been restored successfully.
- [ ] `terraform destroy` removes everything except resources listed as retained.

**Before any customer uses it:** an independent penetration test, an incident plan for a
compromised signing key, and signed agent updates with rollback.

## 10. After this plan

In rough order: signed agent self-updates, RHEL family, Windows (Windows Update Agent
API), SSO, approvals signed by hardware keys, macOS reporting, host metrics, and signed
scripts with approval.

## 11. Assumptions to confirm

- It is a hosted product, not self-hosted or air-gapped.
- The first users are small managed service providers or IT teams running Ubuntu and Debian.
- Email and password login is enough for the pilot.
- React is acceptable for the dashboard.
- One AWS region is enough at first.
