# Campfire

A full-stack group chat example that rebuilds [`basecamp/once-campfire`](https://github.com/basecamp/once-campfire) (Ruby on Rails) with [`slabsframework/slabs`](https://github.com/slabsframework/slabs) (`v0.20.0`). Every HTTP route lives in a self-contained slab under [`slabs/`](slabs/) with raw SQL, explicit SQLite transactions, and co-located tests.

## Key features

- **First-run setup and accounts:** Account creation with join codes, email/password sign-up and sign-in, cookie sessions, transactional audit logging (`slabs_audit_log`), and rich `email_layout` HTML emails via `send_welcome_email`.
- **Rooms and memberships:** Open, closed, and direct rooms with per-room memberships, notification preferences (`everything`, `mentions`, `nothing`), and progressive-enhancement HTMX forms (`htmx::flash_redirect`, `htmx::form_error_response`, `error_summary`, `field_error`).
- **Live messaging and presence:** Post messages over JSON or HTMX forms, stream live updates over Server-Sent Events (`slabs/realtime/room_sse.rs`) and WebSockets with live room presence (`slabs/realtime/room_ws.rs`), and parse `@mentions` in the `notify_mentions` background job.
- **Emoji boosts, file uploads, and bug reports:** Toggle per-message emoji reactions, attach uploaded files backed by `slabs_blobs`, and file authenticated user bug reports (`slabs/support/report_bug.rs`) into `slabs_incidents` with isolated `bug_report` blob attachments.
- **Full-text search and bots:** Search room history through SQLite FTS5 (`messages_fts`) and create token-authenticated webhook bots that post into rooms.
- **Abuse limits:** Each route family has its own rate-limit namespace. Members hold at most 10 live streams and 10 sockets each. Uploads stop at 512 MiB stored by default (`CAMPFIRE_MAX_UPLOAD_STORAGE_BYTES`), and welcome and @mention emails count against each workspace's daily mail cap (`SLABS_MAIL_MAX_*`). The numbers live in [`slabs/_limits.rs`](slabs/_limits.rs).

## Structure

- **32 slabs** across `auth`, `bots`, `messages`, `pwa`, `realtime`, `rooms`, `setup`, `support`, `uploads`, and `web`, plus shared `html::Page` shells in [`slabs/_layout.rs`](slabs/_layout.rs) and compile-time typed `crate::routes::*` URL builders.
- **2 background jobs:** `jobs/notify_mentions.rs` and `jobs/send_welcome_email.rs`.
- **Schema snapshot:** [`schema.sql`](schema.sql) and [`migrations/`](migrations/).

## Running locally

From inside `campfire/`:

```bash
slabs dev
```

Open `http://127.0.0.1:3000` in your browser to complete first-run setup and create rooms.

## Deploying to production

See [`.env.example`](.env.example) for all required and optional production environment variables (including optional Litestream S3/R2 backups and `SLABS_METRICS_TOKEN` for `/_slabs/incidents`). Set `SLABS_PUBLIC_URL` to the public origin on every host, because `slabs doctor` and the boot log warn without it. When you build the image yourself, pass `--build-arg SLABS_GIT_SHA="$(git rev-parse HEAD)"` so incidents and error logs record the commit.

- **Fly.io** (from inside `campfire/`):
  ```bash
  fly apps create my-campfire
  # Edit SLABS_PUBLIC_URL in fly.toml to match your app's URL first.
  fly secrets set -a my-campfire SLABS_SECRET_KEY="$(openssl rand -hex 32)"
  fly deploy --app my-campfire
  ```
- **Railway:** Create a service with Root Directory `campfire`, set Config File to `railway.toml`, attach a volume at `/data`, and set `SLABS_SECRET_KEY` and `SLABS_PUBLIC_URL`.
- **Render:** Deploy from [`render.yaml`](render.yaml) inside this directory.
- **Linux VPS:** Copy `.env.example` to `.env`, set `SLABS_SECRET_KEY` and `CAMPFIRE_DOMAIN`, and run `docker compose -f deploy/docker-compose.yml up -d --build`.

## Testing

Run every isolated slab test and the end-to-end suite in parallel:

```bash
slabs check --no-docs --strict-explain
```

## License

MIT License. See [`LICENSE`](LICENSE). This is an independent, unofficial Rust reference implementation inspired by `basecamp/once-campfire` and is not affiliated with or endorsed by 37signals, LLC.
