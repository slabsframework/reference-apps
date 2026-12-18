# Campfire

Campfire rebuilds the Ruby on Rails group chat app [`basecamp/once-campfire`](https://github.com/basecamp/once-campfire) with [Slabs v0.22.1](https://github.com/slabsframework/slabs/releases/tag/v0.22.1). Every HTTP route lives in a self-contained slab under [`slabs/`](slabs/) with raw SQL, explicit SQLite transactions, and co-located tests.

- **Live read-only demo.** [slabs-campfire.fly.dev](https://slabs-campfire.fly.dev/) runs a locked example account with `DEMO_MODE=true`. Clone this repository to run a writable instance.
- **Source and contributions.** Development happens in [`slabsframework/reference-apps`](https://github.com/slabsframework/reference-apps/tree/main/campfire). Open issues and pull requests there.

## Key features

- **First-run setup and accounts.** Members create accounts with join codes, sign up and sign in with email and password, and authenticate with cookie sessions. Campfire records transactional audit events in `slabs_audit_log` and sends HTML welcome emails with `email_layout` from `send_welcome_email`.
- **Rooms and memberships.** Teams create open, closed, and direct rooms with per-room memberships and three notification settings: `everything`, `mentions`, and `nothing`. Forms use progressive-enhancement HTMX helpers, including `htmx::flash_redirect`, `htmx::form_error_response`, `error_summary`, and `field_error`.
- **Live messaging and presence.** Clients post messages over JSON or HTMX forms. `slabs/realtime/room_sse.rs` streams live updates over Server-Sent Events, `slabs/realtime/room_ws.rs` tracks room presence over WebSockets, and `notify_mentions` parses `@mentions` in the background.
- **Emoji boosts, file uploads, and bug reports.** Members toggle per-message emoji reactions and attach uploaded files stored in `slabs_blobs`. Signed-in users file bug reports through `slabs/support/report_bug.rs` into `slabs_incidents` with isolated `bug_report` attachments.
- **Full-text search and bots.** Campfire indexes room history in the `messages_fts` SQLite FTS5 table. Teams can create token-authenticated webhook bots that post into rooms.
- **Abuse limits.** Each route family has its own rate-limit namespace. Members hold at most 10 live streams and 10 sockets each. Uploads stop at 512 MiB stored by default through `CAMPFIRE_MAX_UPLOAD_STORAGE_BYTES`, and welcome and `@mention` emails count against each workspace's daily mail cap in `SLABS_MAIL_MAX_*`. The numbers live in [`slabs/_limits.rs`](slabs/_limits.rs).

## Structure

- **32 slabs.** Slabs cover `auth`, `bots`, `messages`, `pwa`, `realtime`, `rooms`, `setup`, `support`, `uploads`, and `web`. They share `html::Page` shells in [`slabs/_layout.rs`](slabs/_layout.rs) and compile-time typed `crate::routes::*` URL builders.
- **2 background jobs.** `jobs/notify_mentions.rs` sends `@mention` notifications and `jobs/send_welcome_email.rs` delivers welcome emails.
- **Schema snapshot.** The schema lives in [`schema.sql`](schema.sql) and [`migrations/`](migrations/).

## Running locally

Run this command inside `campfire/`:

```bash
slabs dev
```

Open `http://127.0.0.1:3000` in your browser to complete first-run setup and create rooms.

## Deploying to production

See [`.env.example`](.env.example) for required and optional production environment variables, including Litestream S3 or R2 backups and `SLABS_METRICS_TOKEN` for `/_slabs/incidents`. Set `SLABS_PUBLIC_URL` to the public origin on every host, because `slabs doctor` and the boot log warn without it. When you build the image yourself, pass `--build-arg SLABS_GIT_SHA="$(git rev-parse HEAD)"` so incidents and error logs record the commit.

- **Fly.io.** Run these commands inside `campfire/`:
  ```bash
  fly apps create my-campfire
  # Edit SLABS_PUBLIC_URL in fly.toml to match your app's URL first.
  fly secrets set -a my-campfire SLABS_SECRET_KEY="$(openssl rand -hex 32)"
  fly deploy --app my-campfire
  ```
- **Railway.** Create a service with Root Directory `campfire`, set Config File to `railway.toml`, attach a volume at `/data`, and set `SLABS_SECRET_KEY` and `SLABS_PUBLIC_URL`.
- **Render.** Deploy from [`render.yaml`](render.yaml) inside this directory.
- **Linux VPS.** Copy `.env.example` to `.env`, set `SLABS_SECRET_KEY` and `CAMPFIRE_DOMAIN`, and run `docker compose -f deploy/docker-compose.yml up -d --build`.

## Testing

Run every isolated slab test and the end-to-end suite in parallel:

```bash
slabs check --no-docs --strict-explain
```

## License

MIT License. See [`LICENSE`](LICENSE). This is an independent, unofficial Rust reference implementation inspired by `basecamp/once-campfire` and is not affiliated with or endorsed by 37signals, LLC.
