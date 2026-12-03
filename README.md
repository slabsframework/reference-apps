<p align="left">
  <img src="assets/slabs-logo.svg" alt="Slabs" height="44" />
</p>

# Example Applications

This Cargo workspace rebuilds three Ruby on Rails applications in Rust using the [`sogamoso/slabs`](https://github.com/sogamoso/slabs) web framework. Each app uses self-contained Transaction Scripts under `slabs/<feature>/<action>.rs`, background jobs under `jobs/`, raw SQLite queries via SQLx, and server-rendered Maud HTML with HTMX, Alpine.js, Basecoat UI, and Tailwind CSS v4.

- **Framework repository:** [`sogamoso/slabs`](https://github.com/sogamoso/slabs)
- **Live documentation site:** [sogamoso.github.io/slabs-docs](https://sogamoso.github.io/slabs-docs/) ([`sogamoso/slabs-docs`](https://github.com/sogamoso/slabs-docs))

## Included apps

| App | Rebuilt from (Ruby on Rails) | Slabs | Jobs | Summary |
| --- | --- | ---: | ---: | --- |
| [`campfire/`](campfire/README.md) | [`basecamp/once-campfire`](https://github.com/basecamp/once-campfire) | 28 | 2 | Group chat with live SSE and WebSocket rooms, FTS5 message search, emoji boosts, file uploads, and webhook bots. |
| [`fizzy/`](fizzy/README.md) | [`basecamp/fizzy`](https://github.com/basecamp/fizzy) | 37 | 2 | Kanban issue tracker with passwordless magic links, Bearer API tokens, multi-filter boards, card modals, signed webhooks, and scheduled entropy sweeps. |
| [`writebook/`](writebook/README.md) | [`basecamp/writebook`](https://github.com/basecamp/writebook) | 25 | 1 | Book publishing app with Markdown pages, section dividers, picture uploads, SHA-256 conflict checks, fractional leaf ordering, edit history, and FTS5 search. |

## Quickstart

Install the pinned toolchain (`rust`, standalone `tailwindcss`, and `cargo-nextest`) with [mise](https://mise.jdx.dev/), then run tests or boot any app locally:

```bash
mise install

# Run all 3 apps' tests in parallel
mise exec -- cargo nextest run --workspace

# Run Campfire on http://127.0.0.1:3000
mise exec -- cargo run -p campfire

# Run Fizzy on http://127.0.0.1:3000
mise exec -- cargo run -p fizzy

# Run Writebook on http://127.0.0.1:3000
mise exec -- cargo run -p writebook
```

Set `PORT` or `DATABASE_URL` in the environment to run multiple apps side by side or persist SQLite data to a custom file path.

## Deploying to production

Every app ships with a multi-stage `cargo-chef` + Litestream `Dockerfile`, a root-to-non-root volume entrypoint (`docker-entrypoint.sh` dropping to `uid 10001` via `setpriv`), `.env.example`, and ready-to-deploy manifests for platforms that support persistent disks for SQLite:

| Platform | Config | Notes |
| --- | --- | --- |
| **Fly.io** | [`campfire/fly.toml`](campfire/fly.toml), [`fizzy/fly.toml`](fizzy/fly.toml), [`writebook/fly.toml`](writebook/fly.toml) | Persistent `/data` volume, `strategy = "immediate"` (single SQLite writer), `kill_timeout = "20s"` for `PRAGMA wal_checkpoint(TRUNCATE)`, `/health/ready` checks. |
| **Railway** | [`campfire/railway.toml`](campfire/railway.toml), [`fizzy/railway.toml`](fizzy/railway.toml), [`writebook/railway.toml`](writebook/railway.toml) | Monorepo `dockerfilePath`, `numReplicas = 1`, dynamic `PORT` support, attach a volume at `/data`. |
| **Render** | [`render.yaml`](render.yaml) | Blueprint deploying all 3 Docker web services with `buildFilter`, `starter` persistent disks at `/data`, auto-generated `SLABS_SECRET_KEY` and `SLABS_METRICS_TOKEN`. |
| **Linux VPS** | [`deploy/vps/docker-compose.yml`](deploy/vps/docker-compose.yml), [`deploy/vps/Caddyfile`](deploy/vps/Caddyfile) | Auto-HTTPS Caddy reverse proxy (SSE/WebSocket flush enabled) + Docker Compose profiles (`--profile campfire`, `--profile fizzy`, `--profile writebook`, or `--profile all`). For Kamal 2 or bare `systemd`, run `slabs deploy init --target kamal\|vps`. |

### Quick deploy examples

```bash
# Fly.io (run from repo root)
fly apps create my-campfire
fly secrets set -a my-campfire SLABS_SECRET_KEY="$(openssl rand -hex 32)"
fly deploy --config campfire/fly.toml --app my-campfire

# Single Linux VPS (Docker Compose + Caddy auto-HTTPS)
cp campfire/.env.example campfire/.env   # set SLABS_SECRET_KEY
export CAMPFIRE_DOMAIN=chat.example.com
docker compose -f deploy/vps/docker-compose.yml --profile campfire up -d --build
```

> **Note on Fizzy mail delivery:** Fizzy signs users in with passwordless magic links and disables `/_slabs/mail` in production. Configure `SLABS_RESEND_API_KEY` (or `SLABS_SMTP_URL`) and `SLABS_MAIL_FROM` before deploying Fizzy.
>
> **Why Heroku, Cloud Run, and Shuttle are omitted:** These example apps store state in local SQLite + `/data/storage`. Ephemeral-filesystem PaaS targets wipe local SQLite files on restart unless you move to PostgreSQL (`DATABASE_URL=postgres://...`) and S3-compatible object storage (`SLABS_S3_*`), and Shuttle requires a proprietary runtime macro that breaks standard Docker/binary portability.

## Running checks

Verify formatting across the workspace and all auto-discovered slab and job files, then run Clippy and nextest:

```bash
mise exec -- cargo fmt --all -- --check
mise exec -- rustfmt --edition 2021 --check campfire/slabs/*/*.rs campfire/jobs/*.rs fizzy/slabs/*/*.rs fizzy/jobs/*.rs writebook/slabs/*/*.rs writebook/jobs/*.rs
mise exec -- cargo clippy --workspace --all-targets -- -D warnings
mise exec -- cargo nextest run --workspace
```

## License

MIT. See [`LICENSE`](LICENSE).
