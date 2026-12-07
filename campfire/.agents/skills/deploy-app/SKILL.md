---
name: deploy-app
description: Production deployment, zero-downtime single-writer SQLite rollout, post-deploy verification, and fast rollback procedure for a Slabs application on Kamal 2, Fly.io, Railway, Render, or a bare Linux VPS with Caddy and systemd.
---

# Deploy a Slabs application

Follow this checklist before every production release and keep the rollback steps ready before running the deploy command. Run `slabs docs read principles` for why Slabs ships as a single static binary backed by SQLite and boring infrastructure.

## 1. Pre-flight verification

Run `slabs docs read deployment` if you need the version-matched deployment and environment reference for your `Cargo.lock`. Run every local gate before building an image:

```bash
slabs doctor
slabs check --no-docs
slabs css
```

Confirm all required production environment variables are set in your target secret store (and remove typos or stale `SLABS_*` variables: unknown `SLABS_*` env vars fail closed in `staging` and `production`):

- `SLABS_ENV=production` (enables fail-closed boot checks)
- `SLABS_SECRET_KEY` (at least 32 random bytes, for example `openssl rand -hex 32`; Slabs refuses to boot in `staging` or `production` with a short or default key)
- `SLABS_PREVIOUS_SECRET_KEYS` (optional comma-separated previous signing keys accepted during verification for zero-downtime key rotation; each key must be at least 32 bytes in `staging` or `production`)
- `SLABS_COOKIE_SECURE=true` (requires HTTPS for session and flash cookies)
- `SLABS_TRUST_PROXY=true` (only when running behind a trusted reverse proxy such as `kamal-proxy`, Fly Proxy, Railway, Render, or Caddy)
- `SLABS_METRICS_TOKEN` (protects `/_slabs/metrics` and `/_slabs/incidents` for post-deploy verification and incident triage)
- `SLABS_CORS_ORIGINS` (comma-separated allowlist only if cross-origin browser requests are required; leave unset to disallow cross-origin CORS)

## 2. Check migrations for expand-and-contract safety

Verify that any new SQL file in `migrations/` keeps the previous container image functional if you need to roll back immediately:

- Add nullable columns, defaults, or new tables first.
- Never drop or rename an actively read column in the same deploy that stops reading it; remove old schema elements in a later deploy.

## 3. Back up SQLite before migrating

Take an explicit pre-deploy backup so point-in-time recovery does not depend on luck:

- **SQLite on volume:**
  ```bash
  sqlite3 /data/<app>.db "VACUUM INTO '/data/backup-pre-deploy.db'"
  ```
- **SQLite with Litestream:** confirm the replica is current before deploying:
  ```bash
  litestream snapshots /data/<app>.db
  ```

## 4. Generate target config and tag images with a git SHA

If you have not generated deployment config yet, run one of:

```bash
slabs deploy init --target kamal
slabs deploy init --target fly
slabs deploy init --target vps
```

On Fly.io, build the image in CI, not on Fly.io's builder. `slabs deploy init --target fly` also writes `.github/workflows/deploy.yml`, which builds the image on a GitHub runner after CI passes on `main`, pushes `registry.fly.io/<app>:<sha>` with `SLABS_GIT_SHA` set, releases it with `flyctl deploy --image`, and checks that Fly.io runs the new commit. A `Cargo.lock` change recompiles every dependency, and Fly.io's builders are too slow for it: on 2026-12-07 one build took 42 minutes on the shared remote builder (8 shared CPUs with a combined baseline of 0.5 CPU, 7.35 of them throttled), and the Depot builder was still compiling after 28 minutes. The same build took about 4 minutes on a GitHub runner, and the full deploy about 5. Save a `fly tokens create deploy --app <app>` token as the `FLY_API_TOKEN` repository secret, and delete any other workflow that runs `flyctl deploy` on push.

Always tag Docker images with the immutable git commit SHA (never `:latest`) and pass `SLABS_GIT_SHA` so incidents and error logs record the exact deployed revision. The Kamal config and the Fly.io workflow that `slabs deploy init` writes already do both. For any other build:

```bash
SHA=$(git rev-parse --short HEAD)
docker build --build-arg SLABS_GIT_SHA="${SHA}" -t "registry.example.com/<app>:${SHA}" .
docker push "registry.example.com/<app>:${SHA}"
```

## 5. Single-writer SQLite rollout and container runtime

Only one writer process may mount `/data/<app>.db` at a time. Never run two active containers against the same SQLite volume. On `SIGTERM`, Slabs drains active requests and runs `PRAGMA wal_checkpoint(TRUNCATE)` before exiting so the replacement container opens a clean WAL:

- **Kamal 2:** keep `boot.limit: 1`, `proxy.buffering` enabled, and `drain_timeout: 20`. `kamal-proxy` holds incoming HTTP requests with zero dropped connections while the old container drains on `SIGTERM` and the replacement passes `GET /health/ready`.
- **Fly.io:** keep `[deploy] strategy = "immediate"` with `kill_signal = "SIGTERM"`, `kill_timeout = "20s"`, `/data` mount, and the `/health/ready` HTTP check.
- **Railway / Render (single-replica PaaS):** attach one persistent volume mounted at `/data`. The scaffolded `docker-entrypoint.sh` honors `PORT` automatically (binding `0.0.0.0:$PORT` when `SLABS_BIND` is unset), fixes `/data` ownership once at boot, and immediately drops privileges to non-root user `10001:10001` via `setpriv --reuid=10001 --regid=10001 --clear-groups`.
- **Bare VPS (Caddy + systemd):** place the new binary at `/opt/<app>/releases/<sha>/<app>`, write `SLABS_GIT_SHA=<sha>` to `/opt/<app>/releases/<sha>/release.env` (the generated unit reads it), flip `/opt/<app>/current` atomically with `ln -sfn`, and run `systemctl restart <app>`. `systemd` sends `SIGTERM` with `TimeoutStopSec=20s` and `ReadWritePaths=/data`, and Caddy checks `health_uri /health/ready`.

## 6. Post-deploy verification

Immediately after traffic shifts to the new revision, run all four checks against production:

```bash
curl -fsS https://<domain>/health/ready
curl -fsS -H "Authorization: Bearer $SLABS_METRICS_TOKEN" https://<domain>/_slabs/metrics
slabs incidents list --url https://<domain>
slabs incidents perf --url https://<domain>
```

Confirm:

- `/health/ready` returns `200 OK` and `/_slabs/metrics` reports healthy status.
- `slabs incidents list --url https://<domain>` reports **0 new `open` incidents** on the deployed `SLABS_GIT_SHA`.
- `slabs incidents perf --url https://<domain>` shows expected latency percentiles with no new regressions.

If any check fails, roll back immediately using Step 7 before investigating further.

## 7. Fast rollback procedure

If `/health/ready` fails, new `open` incidents appear, error rates spike, or latency regresses, roll back immediately to the previous SHA:

- **Kamal 2:**
  ```bash
  kamal rollback <previous-sha>
  ```
- **Fly.io:**
  ```bash
  fly releases list
  fly releases rollback <version>
  ```
- **Railway / Render:** redeploy the previous immutable release from the dashboard or CLI.
- **Bare VPS (systemd):**
  ```bash
  ln -sfn /opt/<app>/releases/<previous-sha> /opt/<app>/current
  systemctl restart <app>
  ```

If a bad write corrupted SQLite data, stop the service first, then restore from Litestream or the pre-deploy backup:

```bash
litestream restore -timestamp <RFC3339-before-deploy> -o /data/<app>.db /data/<app>.db
# Or copy /data/backup-pre-deploy.db back into place before restarting.
```
