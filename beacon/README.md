# Beacon Probes

Beacon Probes is a self-hosted uptime monitor and public status page built on [Slabs v0.21.5](https://github.com/slabsframework/slabs/releases/tag/v0.21.5). Every HTTP route lives in a self-contained slab under [`slabs/`](slabs/) with raw SQL, explicit SQLite transactions, Light/Dark/System theme switching, and co-located tests.

- **Live deployment.** [beaconprobes.com](https://beaconprobes.com/)

## What Beacon Probes does

- **Public landing and status dashboard.** The landing page at `GET /` publishes technical specifications, frequently asked questions, Open Graph and Twitter cards, and JSON-LD structured data. The cached status dashboard at `GET /dashboard` serves Maud HTML or JSON via `HtmlOrJson` and streams live probe updates over Server-Sent Events from `slabs/realtime/status_sse.rs`. Theme preferences persist in signed cookies across Light, Dark, and System modes. Discovery endpoints serve `/robots.txt`, `/sitemap.xml`, and `/llms.txt`.
- **Monitors and SSRF-safe HTTP checks.** Signed-in users and Bearer Personal Access Tokens create, pause, resume, reorder, inspect, and delete HTTP monitors. Each token accesses only the organization where it was created, and each user can hold 5 tokens across all organizations. Beacon Probes encrypts optional monitor `Authorization` headers and heartbeat webhook secrets at rest with purpose-bound AES-256-GCM, and runs outbound probes through `ctx.http_client()`.
- **Incidents, optimistic locking, and war rooms.** Operators search incidents with SQLite FTS5, write sanitized Markdown updates, and edit safely with optimistic locking that returns HTTP 409 Conflict on stale versions. Signed URLs let responders acknowledge outages in one click, WebSockets show live responder presence, and delayed jobs escalate unacknowledged outages after 15 minutes. Monitor probes, inbound heartbeats, acknowledgements, edits, and escalations share the transition logic in [`slabs/_incident_state.rs`](slabs/_incident_state.rs), verified by a Stateright model and a live SQLite conformance test in [`tests/formal_incident_lifecycle.rs`](tests/formal_incident_lifecycle.rs).
- **Subscribers, webhooks, and branding.** Email subscribers confirm via signed links before receiving alerts, and every alert email includes a signed one-click unsubscribe link. Beacon Probes delivers HTML and plaintext email through Resend or SMTP, sends signed outgoing webhooks on incident events, and accepts timestamped HMAC heartbeat check-ins with idempotency keys. Organization admins can upload a logo resized to 128x128 PNG, and signed-in users can file bug reports from any page.
- **Authentication and security.** Signing up creates an organization and assigns the creator as its admin, unless the user joins through an invitation. Beacon Probes verifies passwords in constant time, rotates sessions on login, sends 6-digit sign-in and verification codes, and signs out other sessions when a password changes or resets. Separate per-IP and per-account rate limits guard auth routes, HTMX forms return 422 inline validation errors, and state-changing actions write to an audit log.
- **Abuse and cost limits.** Each IP can hold 5 live status streams, and each user can hold 5 war-room sockets. Outbound email stops at 200 messages per hour, 1,000 per day, and 50 per organization per day. Each organization can register 5 webhooks, and bug report attachments share 250 MiB of storage. Beacon Probes stops sending to a webhook after 50 failed delivery attempts in a row, and an organization admin can turn it back on. Webhook deliveries run on 2 of the 6 job workers and alert emails run on 1, so slow webhook endpoints never delay monitor checks or alerts. Framework housekeeping deletes audit log rows after 90 days, sent email records after 30 days, and webhook deliveries after 14 days.

## Structure

- **78 slabs.** Organized across `auth`, `docs`, `incidents`, `monitors`, `organizations`, `password_resets`, `pwa`, `realtime`, `seo`, `settings`, `status`, `subscribers`, `support`, and `webhooks`, sharing `html::Page` layouts in [`slabs/_layout.rs`](slabs/_layout.rs).
- **4 background jobs.** `jobs/check_monitors.rs` runs every 60 seconds and skips a tick if the previous sweep is still running, `jobs/send_alert_email.rs` delivers email, `jobs/escalate_incident.rs` escalates unacknowledged incidents after 15 minutes, and `jobs/prune_checks.rs` deletes checks older than 30 days once per day.
- **Schema snapshot.** Defined in [`schema.sql`](schema.sql) and [`migrations/`](migrations/).

## Running locally

From inside `beacon/`:

```bash
slabs dev
```

Open `http://127.0.0.1:3000` in your browser, or sign up at `/login`. Signup starts an organization and makes you its admin.

## Self-hosting

Beacon Probes runs as a single Rust binary backed by a SQLite database file and a local storage directory under `/data`. It needs no external database server, message queue, or Node.js runtime. Keep a single active writer instance per `/data` volume because SQLite accepts one writer at a time.

### Linux VPS with Docker Compose and Caddy

The repository includes [`Dockerfile`](Dockerfile), [`deploy/docker-compose.yml`](deploy/docker-compose.yml), and [`deploy/Caddyfile`](deploy/Caddyfile) for a single-server deployment with automatic HTTPS.

1. Point your domain's `A` and `AAAA` DNS records at your server.
2. Copy the `beacon/` directory to the server and enter it.
3. Create `.env` from [`.env.example`](.env.example):

```bash
cp .env.example .env
```

4. Generate a 32-byte signing key with `openssl rand -hex 32` and set it as `SLABS_SECRET_KEY` in `.env`.
5. Set `SLABS_PUBLIC_URL` in `.env` to your public HTTPS origin, such as `https://status.example.com`.
6. Export your domain for Caddy and start both containers:

```bash
export BEACON_DOMAIN=status.example.com
docker compose -f deploy/docker-compose.yml up -d --build
```

Caddy terminates TLS on ports 80 and 443 and proxies traffic to Beacon Probes on port 3000. The container mounts a persistent `beacon_data` volume at `/data` and runs `/health/ready` health checks every 15 seconds.

### Managed container hosts

You can also deploy `beacon/` directly to any single-volume Docker host:

- **Fly.io.** Run these commands from inside `beacon/`:
  ```bash
  fly apps create my-beacon
  fly volumes create my_beacon_data --region iad --size 1 --app my-beacon
  fly secrets set -a my-beacon SLABS_SECRET_KEY="$(openssl rand -hex 32)"
  fly deploy --app my-beacon --ha=false
  ```
- **Railway.** Create a service with Root Directory set to `beacon`, set the Config File to [`railway.toml`](railway.toml), attach a persistent volume at `/data`, and set `SLABS_SECRET_KEY`.
- **Render.** Create a Blueprint from [`render.yaml`](render.yaml) inside `beacon/`.

### Configuration, email, and backups

See [`.env.example`](.env.example) for the full list of variables.

- **Required in production.** `SLABS_SECRET_KEY` must be at least 32 random bytes. Beacon Probes refuses to boot in production without it.
- **Public URL.** Set `SLABS_PUBLIC_URL` so outbound email links point to your domain.
- **Signup and bug report notifications.** Set `BEACON_SIGNUP_NOTIFY_EMAIL` to one address or a comma-separated list to receive an email with user and request details whenever a new account signs up or a signed-in user submits a bug report. Set `SLABS_INCIDENT_WEBHOOK_URL` and `SLABS_INCIDENT_WEBHOOK_SECRET` to receive framework alerts on 5xx responses, panics, slow requests, and dead jobs.
- **Outbound email.** Set `SLABS_MAIL_FROM` with either `SLABS_RESEND_API_KEY` or `SLABS_SMTP_URL`. Without mail credentials, Beacon Probes records messages in the `slabs_mail_outbox` table without sending them.
- **Continuous SQLite backups.** Set `LITESTREAM_BUCKET`, `LITESTREAM_ENDPOINT`, `LITESTREAM_REGION`, `AWS_ACCESS_KEY_ID`, and `AWS_SECRET_ACCESS_KEY` to stream SQLite WAL frames to S3, Cloudflare R2, Tigris, or Backblaze B2 via [`litestream.yml`](litestream.yml). On a cold boot with an empty `/data` volume, [`docker-entrypoint.sh`](docker-entrypoint.sh) restores `/data/beacon.db` from the replica before starting the server.
- **Metrics and runtime incidents.** Set `SLABS_METRICS_TOKEN` to protect `/_slabs/metrics` and `/_slabs/incidents/*` with a Bearer token.

### First-time setup

After the server responds with `200 OK` on `/health/ready`, open `/login` and create an account. The first signup creates your organization and assigns you the admin role. Open `/organization` to update the site name, tagline, logo, members, and outgoing webhooks, and open `/account` to manage personal access tokens.

## Testing

Run every isolated slab test and the end-to-end suite in parallel:

```bash
slabs check --no-docs --strict-explain
./scripts/verify-bombadil.sh
# or: mise exec -- cargo nextest run
```

## License

MIT License. See [`LICENSE`](LICENSE).
