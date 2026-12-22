# Local Containers and Network Access Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `just dev` and `just ui` run every local service as a container, the dashboard and the API are reachable from the local network, and everything else stays on loopback with the start-up guard unchanged.

**Architecture:** `api`, `worker`, `signer` and StackPort join the emulator container's network namespace (`network_mode: "service:emulator"`), so `https://127.0.0.1:9297` is the emulator from inside each of them and neither the guard nor the certificate check changes. Their ports are therefore published on the `emulator` service. The web dev server runs in its own container on the project network. One setting, `PUBLISH_ADDR`, decides where ports 3000 and 5173 are published; every other port is always on `127.0.0.1`. `devtool`, the tests and `just check` stay on the host.

**Tech Stack:** Docker Compose v5 with profiles, BuildKit; images `rust:1.100.1-slim-bookworm`, `debian:bookworm-slim`, `node:26.15.1-bookworm-slim`, `python:3.12-slim-bookworm` (all four tags existed on Docker Hub on 2026-12-22); Vite; StackPort 0.4.16; a Rust test in `patchfleet-devtool` that reads `docker compose config --format json`.

**Spec:** [docs/spec.md](../../spec.md), sections 2, 4 and 6, as amended by the owner on 2026-12-22. The approved design is [docs/superpowers/specs/2026-12-22-local-containers-lan-design.md](../specs/2026-12-22-local-containers-lan-design.md). Where the two differ on the three amended lines, the design wins; Task 4 amends the spec text.

## Global Constraints

- Never claim a check passed without running it. Show the real output. If a check cannot run here, say so and give the command.
- Write tests before or alongside the code.
- Check current documentation before using Docker Compose features (`network_mode: service:`, profiles, `up`/`run`/`down` behaviour), Vite options, or StackPort. Do not rely on remembered behaviour.
- Do not weaken a rule in spec section 6 or the start-up guard to make a test pass. Stop and ask.
- Do not add services, frameworks or features that this plan does not name. Propose them.
- No secrets in Git or in an image. No `unsafe` Rust. No `unwrap` or `expect` outside tests and startup.
- Never connect to a real AWS account. No container may receive real AWS credentials or a real AWS endpoint.
- When `APP_ENV=local`, every service and `devtool` must refuse to start unless `AWS_ENDPOINT_URL` is a loopback address. `crates/appenv` and `dev/emulator.env` are not changed by this plan.
- Only the web dev server (5173) and the API (3000) may be published off loopback, at the address in `PUBLISH_ADDR`. Postgres (5432), the emulator (9297) and StackPort are published on `127.0.0.1` only, whatever `PUBLISH_ADDR` says.
- The emulator starts with `--telemetry off`. Its state is in memory: nothing in this plan may stop or recreate the emulator container except `just up` (when its definition changed), `just down` and `just reset`.
- StackPort: TLS verification stays on. It has no login.
- Never log tokens, keys, cookies, passwords or full request bodies.
- Recipes and scripts must work on Linux and macOS (bash 3.2; no `ss`, no GNU-only flags). Verification steps may use Linux tools.
- This machine runs the owner's other containers. Touch nothing outside Compose project `epoch70`. Never run `docker system prune`, `docker volume prune` or `docker network prune`. Port 8080 is taken here; `dev/local.env` sets `STACKPORT_PORT=8090`.
- No `sudo`. Do not install system packages. Stop only processes and containers you started.
- Commit on branch `milestone-1-environment` only. Never push. End each commit message with `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`.
- Every shell needs `export PATH="$HOME/.cargo/bin:$PATH"`; for Node on the host also `export NVM_DIR="$HOME/.nvm"; . "$NVM_DIR/nvm.sh"; nvm use 26`.

## Review Focus

1. **Stopping `just dev` or `just ui` stops the emulator.** Expected: Ctrl+C and SIGTERM stop only the containers that command started; the emulator keeps its start time and its seeded resources. Tests: Task 2 Step 6, Task 3 Step 5.
2. **A variable in the calling shell beats `dev/local.env`.** Compose prefers the shell's value. Expected: `PUBLISH_ADDR`, `STACKPORT_PORT` and `POSTGRES_PASSWORD` come from `dev/local.env` only, so `PUBLISH_ADDR=0.0.0.0 just up` cannot widen a checkout set to `127.0.0.1`. Test: Task 1 Step 6.
3. **A bad `PUBLISH_ADDR`** (empty, a hostname, `0.0.0.0/0`, spaces, an IPv6 address). Expected: `just up` stops with one clear line before Docker runs; an existing `dev/local.env` without the line means `0.0.0.0`. Test: Task 1 Step 6.
4. **`just up` run twice, or run while `just dev` is running.** Expected: the second run recreates nothing (criterion 1 of Milestone 1). If `just up` does recreate the emulator, the app containers do not keep running against a dead network: they are recreated or stopped with a clear message. Tests: Task 1 Step 7, Task 2 Step 6.
5. **Files leaking in or out of containers.** Expected: the build context excludes `dev/local.env`; no container writes root-owned files into the checkout or `~/.aws/emulator`; the web container has no database or AWS variables. Tests: Task 1 Step 2, Task 2 Step 2.

---

## File structure

| File | Responsibility |
|---|---|
| `.dockerignore` (new) | Keeps secrets, build output and Git data out of build contexts |
| `dev/services/Dockerfile` (new) | One image with the `patchfleet-api`, `-worker`, `-signer` binaries |
| `dev/web/Dockerfile` (new) | Node image with the web dependencies from `package-lock.json` |
| `dev/stackport/Dockerfile` (new) | Python image with the pinned StackPort |
| `dev/compose.yaml` | Adds `api`, `worker`, `signer`, `web` (profile `app`) and `stackport` (profile `ui`); new published ports |
| `dev/compose-env.sh` (new) | The one place that prepares the environment for every `docker compose` call |
| `dev/up.sh` | Writes and validates `PUBLISH_ADDR`; checks port 3000 |
| `dev/dev.sh` | Body of `just dev`: runs the four app containers |
| `dev/dev-check.sh` (new) | Body of `just dev-check`: container smoke check |
| `dev/stackport.sh` | Body of `just ui` and `just ui-check`, now with the container |
| `dev/check.sh`, `justfile`, `.github/workflows/ci.yml` | Wire the new recipes in |
| `crates/devtool/tests/compose_layout.rs` (new) | Fails if the resolved Compose file breaks a network or isolation rule |
| `docs/…`, `README.md` | Spec amendment, decision 0005, updated records |

---

### Task 1: Service image, `api`/`worker`/`signer` in Compose, `PUBLISH_ADDR`

**Files:**
- Create: `.dockerignore`, `dev/services/Dockerfile`, `dev/compose-env.sh`, `crates/devtool/tests/compose_layout.rs`
- Modify: `dev/compose.yaml`, `dev/up.sh`, `justfile` (`down`, `reset`, and any recipe that calls `docker compose`), `dev/preflight.sh` only if it calls `docker compose`

**Interfaces:**
- Consumes: binaries `patchfleet-api` (reads `API_BIND`, serves `GET /healthz`), `patchfleet-worker`, `patchfleet-signer`; each exits 2 when the guard refuses, logs one `ready` line, exits 0 on SIGTERM.
- Produces:
  - Compose services `api`, `worker`, `signer`, all `profiles: ["app"]`, image name `epoch70-services`.
  - `dev/compose-env.sh`: sourced by scripts (`. dev/compose-env.sh`). After it, the shell has `HOST_UID`, `HOST_GID` exported, `PUBLISH_ADDR`, `STACKPORT_PORT` and `POSTGRES_PASSWORD` taken **only** from `dev/local.env` (unset first, then read; defaults `0.0.0.0` and `8080`), and a function `compose` that runs `docker compose -f dev/compose.yaml "$@"`. It fails with one line if `PUBLISH_ADDR` is not a dotted IPv4 address (four numbers 0–255).
  - Test helper in `compose_layout.rs`: `fn resolved(vars: &[(&str, &str)]) -> serde_json::Value`, used by Tasks 2 and 3.

- [ ] **Step 1: Write the failing layout test**

`crates/devtool/tests/compose_layout.rs`. `resolved` runs `docker compose -f <workspace>/dev/compose.yaml --profile "*" config --format json` with a cleared environment plus `PATH`, `HOME`, `HOST_UID=1000`, `HOST_GID=1000` and `vars`, and parses standard output. It never calls `std::env::set_var`. Check the real JSON shape of `ports`, `environment`, `volumes` and `network_mode` before asserting on it. Tests:

```rust
// For PUBLISH_ADDR in ["0.0.0.0", "192.0.2.7"]: every published port of every
// service has host_ip "127.0.0.1", except container ports 3000 and 5173, whose
// host_ip equals PUBLISH_ADDR. Port 3000 must be present.
#[test] fn only_the_api_and_web_ports_follow_publish_addr()
// With no PUBLISH_ADDR, port 3000 has host_ip "0.0.0.0".
#[test] fn publish_addr_defaults_to_every_interface()
// With PUBLISH_ADDR=127.0.0.1 every published port has host_ip "127.0.0.1".
#[test] fn a_loopback_publish_addr_keeps_every_port_on_loopback()
// Ports 5432 and 9297 are present with host_ip "127.0.0.1" for PUBLISH_ADDR=0.0.0.0.
#[test] fn postgres_and_the_emulator_stay_on_loopback()
// api, worker, signer: network_mode == "service:emulator", no ports of their own,
// APP_ENV == "local", AWS_ENDPOINT_URL == "https://127.0.0.1:9297".
#[test] fn services_reach_the_emulator_over_its_own_loopback()
// For api: each variable that `. dev/emulator.env` exports (run in bash with a
// cleared environment and the same HOME) has the same value in the service.
#[test] fn service_environment_matches_emulator_env()
// api, worker, signer: exactly one volume, a read-only bind of $HOME/.aws/emulator
// at the same path. No service has network_mode "host", `privileged`, or a
// mount of the Docker socket.
#[test] fn services_are_isolated_from_the_host()
// The FROM line of dev/services/Dockerfile names rust:<channel>- with the
// channel in rust-toolchain.toml.
#[test] fn the_service_image_uses_the_pinned_toolchain()
// .dockerignore has the lines `dev/local.env`, `target/` and `.git/`.
#[test] fn build_contexts_exclude_secrets()
```

- [ ] **Step 2: Run it and see it fail**

Run: `cargo test --locked -p patchfleet-devtool --test compose_layout`
Expected: FAIL (no services `api`…, no port 3000, files missing).

- [ ] **Step 3: Write `.dockerignore` and `dev/services/Dockerfile`**

`.dockerignore`: `.git/`, `target/`, `dev/local.env`, `dev/.venv-stackport/`, `dev/.stackport/`, `web/node_modules/`, `web/dist/`, `.superpowers/`, `docs/`.

`dev/services/Dockerfile`, build context the repository root. Build stage `FROM rust:1.100.1-slim-bookworm`: `cargo build --locked -p patchfleet-api -p patchfleet-worker -p patchfleet-signer` (debug profile), with BuildKit cache mounts for the Cargo registry and the target directory, and the three binaries copied out of the cache mount. Final stage `FROM debian:bookworm-slim` with only the three binaries in `/usr/local/bin`, no shell entrypoint, `USER 65534:65534` as the default. If the build needs a system package (a C compiler is a known prerequisite on the host), install it in the build stage only and say why in a comment.

- [ ] **Step 4: Add the services to `dev/compose.yaml`**

- A YAML anchor `x-emulator-env` with explicit values equal to what `dev/emulator.env` exports (`APP_ENV: local`, `AWS_ENDPOINT_URL: https://127.0.0.1:9297`, the three file paths under `${HOME}/.aws/emulator/9297`, `SSL_CERT_FILE`, both regions, `AWS_EC2_METADATA_DISABLED`, `AWS_DISABLE_HOST_PREFIX_INJECTION`). Explicit values, not pass-through: the calling shell must not be able to change them.
- `api`, `worker`, `signer`: `profiles: ["app"]`; `image: epoch70-services` with the build defined once; `command` the binary; `network_mode: "service:emulator"`; `user: "${HOST_UID:?…}:${HOST_GID:?…}"`; the `~/.aws/emulator` read-only bind; `read_only: true`; `cap_drop: [ALL]`; `security_opt: ["no-new-privileges:true"]`; `depends_on` the emulator healthy, recreated when the emulator is. `api` also gets `API_BIND: 0.0.0.0:3000`.
- `emulator`: add port `"${PUBLISH_ADDR:-0.0.0.0}:3000:3000"`. Update the comment at the top of the file: it no longer says every port is on `127.0.0.1`.
- No `DATABASE_URL` for any service yet (no service reads it before Milestone 2).

- [ ] **Step 5: Write `dev/compose-env.sh` and use it everywhere**

Every `docker compose` call in `dev/*.sh` and the `justfile` goes through `compose` from `dev/compose-env.sh`, replacing the scattered `-f dev/compose.yaml --env-file dev/local.env` and the `unset POSTGRES_PASSWORD` line. `dev/up.sh` writes `PUBLISH_ADDR=0.0.0.0` into a new `dev/local.env` and checks port 3000 the way it checks 5432 and 9297 (in use is fine only when this project's container publishes it). `just down` and `just reset` must also remove containers of the `app` and `ui` profiles (`--profile "*"`; check the Compose documentation for the exact behaviour of `down` with profiles).

- [ ] **Step 6: Tests for the settings**

Add to `compose_layout.rs` (run `bash dev/compose-env.sh`-sourcing snippets as child processes with a cleared environment and a temporary copy of the files needed; do not touch the real `dev/local.env`):

```rust
// For each of "", "localhost", "0.0.0.0/0", "1.2.3", "256.0.0.1", " 0.0.0.0",
// "::": sourcing dev/compose-env.sh fails and standard error names PUBLISH_ADDR.
#[test] fn a_bad_publish_addr_is_refused()
// local.env says PUBLISH_ADDR=127.0.0.1 and the calling environment says
// PUBLISH_ADDR=0.0.0.0 and STACKPORT_PORT=1: after sourcing, PUBLISH_ADDR is
// 127.0.0.1 and STACKPORT_PORT is the file's value (or 8080).
#[test] fn the_calling_shell_cannot_override_local_env()
// local.env without a PUBLISH_ADDR line gives 0.0.0.0.
#[test] fn a_missing_publish_addr_means_every_interface()
```

`dev/compose-env.sh` therefore needs a way to be pointed at another `local.env` (an argument or a variable; your choice, documented in its header).

- [ ] **Step 7: Run everything**

```bash
cargo test --locked -p patchfleet-devtool --test compose_layout     # all pass
just up            # exit 0; recreates the emulator once (new port), reseeds
just up            # exit 0; emulator StartedAt unchanged; five `exists`
. dev/compose-env.sh && compose --profile app up -d --build api worker signer
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:3000/healthz          # 200
curl -s -o /dev/null -w '%{http_code}\n' "http://$(hostname -I | awk '{print $1}'):3000/healthz"   # 200
compose logs api worker signer | grep -c ready                                    # 3
compose --profile app run --rm --no-deps -e AWS_ENDPOINT_URL=https://sqs.us-east-1.amazonaws.com api; echo $?   # message, then 2
compose --profile app rm -sf api worker signer     # then: emulator StartedAt unchanged, `just seed` prints five `exists`
just check         # exit 0
```

Also show: `docker image inspect epoch70-services` user and size; that the image holds no `local.env` (`docker run --rm --entrypoint /bin/sh` is not available in a shell-less image, so list the layers' files another way, or show the Dockerfile's final stage copies only three files); `find . ~/.aws/emulator -user root -not -path './target/*' | head` prints nothing.

- [ ] **Step 8: Commit**

```bash
git add .dockerignore dev crates/devtool justfile Cargo.lock
git commit -m "feat(dev): api, worker and signer as containers on the emulator's network; PUBLISH_ADDR"
```

---

### Task 2: Web container, `just dev`, container smoke check

**Files:**
- Create: `dev/web/Dockerfile`, `dev/dev-check.sh`
- Modify: `dev/compose.yaml`, `dev/dev.sh` (rewritten), `dev/check.sh`, `justfile`, `.github/workflows/ci.yml` (timeout only, if the measured time needs it), `web/vite.config.ts` (comment only), `crates/devtool/tests/compose_layout.rs`

**Interfaces:**
- Consumes: `compose` and the variables from `dev/compose-env.sh`; services `api`, `worker`, `signer`; `resolved` in `compose_layout.rs`; `dev/preflight.sh emulator|postgres`; `dev/port.sh` (`port_in_use <port>`).
- Produces: Compose service `web` (`profiles: ["app"]`, image `epoch70-web`); recipes `just dev` and `just dev-check`; `just check` ends with `just dev-check`.

- [ ] **Step 1: Extend the layout test, see it fail**

```rust
// Port 5173 is present on service `web`, and follows PUBLISH_ADDR (the existing
// tests then cover it for every address).
#[test] fn the_web_port_is_published_by_the_web_service()
// web: no variable named DATABASE_URL, POSTGRES_PASSWORD or starting with AWS_;
// network_mode is not "service:emulator"; every bind source is inside <workspace>/web
// and read-only; no bind of $HOME.
#[test] fn the_web_container_gets_no_secrets()
// The FROM line of dev/web/Dockerfile names node:<major>. with the major in web/.nvmrc.
#[test] fn the_web_image_uses_the_pinned_node()
```

- [ ] **Step 2: `dev/web/Dockerfile` and the `web` service**

Requirements, in order of importance:
1. Dependencies come from `web/package-lock.json` with `npm ci`, inside the image. The container never uses the host's `web/node_modules` (a macOS host has different native binaries).
2. Editing a file under `web/` on the host changes what the dev server serves, without a rebuild. Mount directories, not single files: an editor that saves by renaming breaks a single-file bind mount.
3. The checkout is mounted read-only and nothing in it is written. Vite's cache goes somewhere inside the container.
4. No environment variables, no emulator files, not on the emulator's network; `read_only: true` with a tmpfs where Vite must write; `cap_drop: [ALL]`; `no-new-privileges`.
5. Vite listens on `0.0.0.0:5173` inside the container, with `strictPort` kept. `web/vite.config.ts` keeps `host: '127.0.0.1'` for a server started on the host; the container passes `--host 0.0.0.0`.
6. Port `"${PUBLISH_ADDR:-0.0.0.0}:5173:5173"` on `web`.

One layout that meets these: mount `web/` read-only at `/src/web`, install dependencies in the image at `/src/node_modules` (Node looks in parent directories), mask `/src/web/node_modules` with a tmpfs owned by the image's `node` user, and run `/src/node_modules/.bin/vite --host 0.0.0.0` in `/src/web` as `node`. Use another layout if it meets the requirements better, and say why in the report.

- [ ] **Step 3: Rewrite `dev/dev.sh`**

Behaviour of `just dev`:
- Fails with one line if `docker` is missing, `dev/local.env` is missing, the emulator or Postgres preflight fails, or port 5173 is in use by something that is not this project's container.
- Builds the images, then runs `api`, `worker`, `signer` and `web`, with their output on the terminal.
- Prints, once they run, where to reach them: for `PUBLISH_ADDR=0.0.0.0` the lines `Dashboard: http://<address>:5173` and `API: http://<address>:3000` for `127.0.0.1` and for each of the machine's non-loopback IPv4 addresses that can be found portably (none found is fine); otherwise for `PUBLISH_ADDR` itself.
- On Ctrl+C, SIGTERM or SIGHUP: stops and removes those four containers and exits 0.
- If one of the four exits by itself: stops and removes the other three and exits 1, naming the one that exited.
- Never stops, restarts or recreates `postgres` or `emulator`.
- A second `just dev` while one runs fails with one line and leaves the first running.

Check the Compose documentation for how `up` with named services treats their dependencies on Ctrl+C and with `--abort-on-container-exit`; do not assume. Host `cargo` and `npm` are no longer needed by `just dev`.

- [ ] **Step 4: `dev/dev-check.sh` and `just dev-check`**

A smoke check that leaves no app container behind, whatever happens (trap):
1. Fail if any of the four app containers already exists: `just dev-check: stop \`just dev\` first`.
2. Record the emulator container's `StartedAt`.
3. Build; start the four detached; wait up to 120 s for `GET http://<addr>:3000/healthz` = 200 and `GET http://<addr>:5173/` = 200 with `<div id="root">` in the body, where `<addr>` is `127.0.0.1` unless `PUBLISH_ADDR` is another specific address. Use `curl --noproxy '*'`.
4. `compose exec -T web env` shows no `DATABASE_URL`, `POSTGRES_PASSWORD` or `AWS_*`.
5. For each of `api`, `worker`, `signer`: `compose run --rm --no-deps -e AWS_ENDPOINT_URL=https://sqs.us-east-1.amazonaws.com <service>` exits 2 and standard error contains `must be a loopback address`.
6. Stop and remove the four; then the emulator's `StartedAt` is unchanged and `dev/preflight.sh emulator` passes.
7. Print one line per check as it passes, and `dev-check: ok` at the end.

Add `"$just" dev-check` as the last line of `dev/check.sh`. Measure a cold `just check` (after `docker builder prune` is **not** allowed here: measure with `--no-cache` on these two images instead) and raise `timeout-minutes` in the workflow if the total with a margin exceeds 30.

- [ ] **Step 5: Run the layout tests and the smoke check**

Run: `cargo test --locked -p patchfleet-devtool --test compose_layout` and `just dev-check`
Expected: all pass; `dev-check: ok`; exit 0.

- [ ] **Step 6: Verify `just dev` by hand, showing output**

```bash
just dev            # in the background, output to a file; wait for the Dashboard line
curl -s --noproxy '*' http://127.0.0.1:5173/ | grep -c 'id="root"'                    # 1
curl -s --noproxy '*' "http://$(hostname -I | awk '{print $1}'):5173/" | grep -c 'id="root"'   # 1
```

- Hot reload: fetch `http://127.0.0.1:5173/src/App.tsx`, add a marker comment to `web/src/App.tsx`, fetch again and show the marker, then restore the file (`git diff --exit-code web/` must be clean).
- Send SIGINT to the `just dev` process: exit status 0; `docker ps` shows none of the four; emulator `StartedAt` unchanged; `just seed` prints five `exists`.
- Start it again, `docker kill` the worker container: `just dev` exits 1 naming the worker; none of the four remain; emulator unchanged.
- Start it again, run `just dev` a second time: one-line failure, first still serves.
- With `just dev` running, run `just up`: exit 0 and nothing is recreated (`StartedAt` of all containers unchanged).
- `find web ~/.aws/emulator -user root | head` prints nothing; `git status --short` shows no untracked files.
- `just check`: exit 0. Report the time.

- [ ] **Step 7: Commit**

```bash
git add dev crates/devtool justfile web/vite.config.ts .github/workflows/ci.yml
git commit -m "feat(dev): web dev server as a container; just dev runs containers; container smoke check"
```

---

### Task 3: StackPort as a container

**Files:**
- Create: `dev/stackport/Dockerfile`
- Modify: `dev/compose.yaml`, `dev/stackport.sh` (rewritten), `dev/up.sh` (port check), `justfile` (recipe comments), `crates/devtool/tests/compose_layout.rs`

**Interfaces:**
- Consumes: `compose` and `STACKPORT_PORT` from `dev/compose-env.sh`; the `x-emulator-env` anchor; `resolved`; `dev/stackport/requirements.txt` (`stackport==0.4.16`); `dev/port.sh`.
- Produces: Compose service `stackport` (`profiles: ["ui"]`, image `epoch70-stackport`); `just ui` and `just ui-check` with the same names and meaning as before.

Facts from the run on the host on 2026-12-22 (StackPort 0.4.16): `stackport` with no arguments serves; it honours `STACKPORT_HOST`, `STACKPORT_PORT`, `STACKPORT_DATA_DIR`; it finds the emulator's keys and certificate under `~/.aws/emulator/9297/` (`HOME` must point there); `stackport list sqs` prints queue URLs and `stackport list s3` bucket names, without colour codes when output is not a terminal; `GET /api/endpoints` lists endpoints. Re-check against its documentation.

- [ ] **Step 1: Extend the layout test, see it fail**

```rust
// Service stackport: network_mode "service:emulator"; no ports of its own;
// AWS_ENDPOINT_URL == "https://127.0.0.1:9297"; no STACKPORT_ENDPOINTS variable;
// its only bind is $HOME/.aws/emulator, read-only; STACKPORT_DATA_DIR is not
// under a bind mount.
#[test] fn stackport_sees_only_the_local_emulator()
// For PUBLISH_ADDR=0.0.0.0 and STACKPORT_PORT in [unset, "8090"]: the emulator
// service publishes container port 8080 on host_ip "127.0.0.1", host port 8080
// or 8090.
#[test] fn stackport_is_published_on_loopback_only()
```

- [ ] **Step 2: Image and service**

`dev/stackport/Dockerfile`: `FROM python:3.12-slim-bookworm`, `pip install --no-cache-dir -r requirements.txt`, a non-root default user. Service `stackport`: `profiles: ["ui"]`; `network_mode: "service:emulator"`; the host user (the emulator's credentials file is mode 0600); `HOME: ${HOME}`; the read-only `~/.aws/emulator` bind; the `x-emulator-env` values; `STACKPORT_HOST: 0.0.0.0` and `STACKPORT_PORT: 8080` inside the container (a published port cannot reach a loopback listener); `STACKPORT_DATA_DIR` on a tmpfs; `NO_PROXY`/`no_proxy` `127.0.0.1` and no proxy variables; `read_only: true` with the tmpfs it needs; `cap_drop: [ALL]`; `no-new-privileges`. On `emulator`: port `"127.0.0.1:${STACKPORT_PORT:-8080}:8080"`. The host address is a literal `127.0.0.1`, never `PUBLISH_ADDR`.

- [ ] **Step 3: Rewrite `dev/stackport.sh`**

- `ui`: preflight the emulator; fail with one line when the emulator container does not publish `127.0.0.1:$STACKPORT_PORT` (message: run `just up` after changing `STACKPORT_PORT`); build; run the `stackport` container in the foreground; print `StackPort: http://127.0.0.1:<port>`; on Ctrl+C or SIGTERM stop and remove only that container, exit 0. Never touch the emulator.
- `check`: `compose --profile ui run --rm --no-deps stackport stackport list sqs` and `… list s3`, with the existing whole-name match for `patchfleet-local-events` and `patchfleet-local-artifacts` and the existing failure messages.
- Remove the virtual-environment code. Keep the `.gitignore` lines for `dev/.venv-stackport/` and `dev/.stackport/` (the directories exist on this machine; do not delete them).
- `dev/up.sh`: check `STACKPORT_PORT` like the other loopback ports, and refuse a value that is not a number from 1024 to 65535 or that equals 3000, 5173, 5432 or 9297.

- [ ] **Step 4: Run the layout tests**

Run: `cargo test --locked -p patchfleet-devtool --test compose_layout`
Expected: all pass.

- [ ] **Step 5: Verify, showing output**

```bash
just up                                   # exit 0; the emulator is recreated once (new port) and reseeded
just up                                   # exit 0; nothing recreated
just ui-check                             # exit 0; shows both names
just ui                                   # background, output to a file
ss -ltn | grep ':8090'                    # 127.0.0.1:8090 only
curl -s --noproxy '*' http://127.0.0.1:8090/api/endpoints      # one endpoint, https://127.0.0.1:9297, tls_verify true
curl -s --noproxy '*' -m 3 "http://$(hostname -I | awk '{print $1}'):8090/"; echo $?    # refused: 7
```

- Send SIGINT to `just ui`: exit 0; the `stackport` container is gone; emulator `StartedAt` unchanged; `just seed` prints five `exists`.
- `just ui` while the emulator publishes another port (temporarily use a copy of `dev/local.env` through the override from Task 1, not the real file): the one-line failure.
- `just check`: exit 0.

- [ ] **Step 6: Commit**

```bash
git add dev crates/devtool justfile
git commit -m "feat(dev): StackPort as a container on loopback"
```

---

### Task 4: Spec amendment, decision record, documentation

**Files:**
- Create: `docs/decisions/0005-local-containers-and-network-access.md`
- Modify: `docs/spec.md`, `docs/decisions/0002-appenv-crate-and-loopback-guard.md`, `docs/decisions/0004-stackport-pairing.md`, `README.md`, `docs/threat-model.md`, `docs/open-items.md`

**Interfaces:**
- Consumes: what Tasks 1 to 3 built; read `dev/compose.yaml`, `dev/*.sh`, the `justfile` and the three task reports before writing. State only what was run; the reports hold the evidence.

- [ ] **Step 1: Amend `docs/spec.md` in place**

Change only these places, and mark each with `(Amended 2026-12-22, decision 0005.)`:
- Section 3 diagram: `api`, `worker`, `signer` are `(container)`, `web` is `(Vite dev server, container)`, StackPort is `(container, 127.0.0.1:8080)`.
- "Publish ports on `127.0.0.1` only." becomes: publish Postgres, the emulator and StackPort on `127.0.0.1` only; the API (3000) and the web dev server (5173) are published at `PUBLISH_ADDR`, `0.0.0.0` by default.
- "Run `api`, `worker` and `signer` on the host, not in containers. The guide does not cover certificate validation for container hostnames." becomes: run them as containers that share the emulator container's network, so the endpoint stays `https://127.0.0.1:9297`; never give the emulator a container hostname.
- StackPort: "Install it with `pip` in a virtual environment and run it on the host…" becomes: run it as a container on the emulator's network, published on `127.0.0.1` only; it documents no login.
- Commands table: `just dev` "Runs `api`, `worker`, `signer` and `web` as containers".
Change nothing else in the spec. The safety-guard paragraph stays word for word.

- [ ] **Step 2: Decision 0005** (one page or less)

Context (the owner's request, the three reversed lines), decision (the design's choices, `PUBLISH_ADDR`, shared network namespace, what stays on loopback and why: certificate names, StackPort without login, Postgres without TLS), alternatives rejected (host networking; a hostname for the emulator), consequences (ports for the shared-network containers are published on the `emulator` service; port 3000 is published as soon as `just up` runs; changing `PUBLISH_ADDR` or `STACKPORT_PORT` recreates the emulator and `just up` reseeds; `0.0.0.0` is every interface; the API is plain HTTP on the network; from a container the database host will be `postgres`; `just check` builds images).

- [ ] **Step 3: Update the other records**

- Decision 0002: one paragraph that containers keep the guard unchanged, and one sentence on the canonical-form rule for endpoint variables (open item F20).
- Decision 0004: StackPort now runs as a container; replace the host verification with Task 3's evidence; keep the consequences.
- README: prerequisites (no Python; Docker with Compose and BuildKit; Rust and Node still needed for `just up`, `just check` and tests), command table, ports table with the address of each port, a section "Access from the local network" (the two URLs, `PUBLISH_ADDR` and how to go back to `127.0.0.1`, the limits: every interface, plain HTTP, use the IP address because Vite refuses unknown host names), troubleshooting (ports 3000 and 5173; `just dev` after `just up` recreated the emulator), the safety-guard paragraph gains the canonical-form sentence, "Not run yet" gains containers on macOS.
- Threat model, "What exists today": the API and dashboard are reachable from the local network over plain HTTP; which ports stay on loopback; the containers' limits (non-root, read-only, no capabilities, only the emulator directory mounted). Present tense only for what exists.
- `docs/open-items.md`: move D3, D4, F12, F16 and F20 to Closed with the evidence; rewrite D7 (the API listens on `0.0.0.0` in its container by decision 0005); add a decision "the API is plain HTTP on the local network; logins arrive in Milestone 2"; add not-run items "containers on macOS" and "access from a second device on the network"; update State (what runs where, ports, images, the unused `dev/.venv-stackport/` and `dev/.stackport/` directories the owner may delete).

- [ ] **Step 4: Check the documents against the code**

Run every command the README shows that this plan changed, and compare each port and address in the documents with `docker ps --format '{{.Names}} {{.Ports}}'` while `just dev` and `just ui` run. Fix any difference in the documents.

- [ ] **Step 5: Commit**

```bash
git add docs README.md
git commit -m "docs: spec amendment and decision 0005 for local containers and network access"
```
