# Beacon Probes

Beacon Probes is a self-hosted uptime monitor and public status page built on [Slabs v0.21.5](https://github.com/slabsframework/slabs/releases/tag/v0.21.5). Every HTTP route lives in a self-contained slab under [`slabs/`](slabs/) with raw SQL, explicit SQLite transactions, Light/Dark/System theme switching, and co-located tests.

- **Live deployment:** [beaconprobes.com](https://beaconprobes.com/)

## Key features

- **Public landing, status dashboard & SEO/AEO discovery:** Dedicated landing page (`GET /`) with answer-first specifications, FAQ, Open Graph/Twitter cards, and JSON-LD `@graph` (`Organization`, `WebSite`, `SoftwareApplication`, `FAQPage`), cached (`ctx.cache`) live status dashboard (`GET /dashboard`) serving responsive Maud HTML or JSON (`HtmlOrJson`), dynamic `/robots.txt`, `/sitemap.xml`, and `/llms.txt`, live Server-Sent Events (`slabs/realtime/status_sse.rs`), signed Light/Dark/System theme preference cookies (`Theme` + `sign_cookie` / `verify_cookie`), safe external redirects (`redirect_external`), and embedded `json_script` payloads.
- **Monitors & SSRF-safe HTTP checks:** Create, pause/resume, reorder (`position::between`), inspect, and delete HTTP monitors via cookie sessions or Bearer Personal Access Tokens (`require_auth` / `require_write_auth`). Each token only reaches the organization it was created in, and each user can hold 5 tokens across all their organizations. Optional monitor `Authorization` headers and heartbeat webhook secrets are encrypted at rest with purpose-bound AES-256-GCM (`encrypt_str` / `decrypt_str`), and outbound probes run through `ctx.http_client()`.
- **Incidents, optimistic locking, and war rooms.** Full-text FTS5 incident search (`fts5_query`), sanitized Markdown bodies (`render_markdown`), optimistic offline locking (`WHERE id = ? AND version = ?` returning HTTP 409 Conflict), signed acknowledgement links (`sign_url` and `verify_signed_url`), WebSocket responder presence (`ws_stream`, `presence`, and `validate_ws_origin`), and delayed 15-minute escalation jobs (`enqueue_with_options_in_tx`) guarded by `slabs_idempotency_keys`. Monitor probes, inbound heartbeats, acknowledgements, edits, and escalations share a pure transition module in [`slabs/_incident_state.rs`](slabs/_incident_state.rs) (re-exported by [`slabs/incidents/_state.rs`](slabs/incidents/_state.rs)) verified by a Stateright model and a live SQLite conformance test in [`tests/formal_incident_lifecycle.rs`](tests/formal_incident_lifecycle.rs).
- **Subscribers, webhooks & branding:** Double opt-in email subscriptions with signed confirm/unsubscribe links, responsive HTML alert emails (`email_layout`) via Resend or SMTP, outgoing signed webhooks (`register` + `dispatch_in_tx`), incoming timestamped HMAC heartbeats with idempotency (`verify_signed_timestamped_webhook` + `claim_idempotency_in_tx`), resized PNG brand logos (`put_resized_image` + `get_scoped_stream`), and built-in bug reports (`slabs/support/report_bug.rs`).
- **Authentication & security:** Organization signup (a new account starts an organization and becomes its admin, unless the person is joining from an invitation), constant-time password verification, session rotation on login, passwordless magic links, password change and emailed-code password reset flows that sign out other sessions and email a notice, per-IP and per-account rate limits in separate namespaces (`check_in`), progressive-enhancement HTMX 422 form errors (`form_error_response` / `form_error_retarget`), and transactional audit logging.
- **Abuse and cost limits.** Each IP can hold 5 live status streams, and each user can hold 5 war-room sockets. Outbound email stops at 200 messages per hour, 1,000 per day, and 50 per organization per day. Each organization can register 5 webhooks, and bug report attachments share 250 MiB of storage. Beacon stops sending to a webhook after 50 failed delivery attempts in a row. An organization admin can turn it back on. Webhook deliveries run on 2 of Beacon's 6 job workers and alert emails on 1, so slow webhook endpoints never delay monitor checks or alerts. Framework housekeeping deletes audit log rows after 90 days, sent email records after 30 days, and webhook deliveries after 14 days.

## Structure

- **78 slabs** across `auth`, `docs`, `incidents`, `monitors`, `organizations`, `password_resets`, `pwa`, `realtime`, `seo`, `settings`, `status`, `subscribers`, `support`, and `webhooks`, plus shared `html::Page` shells in [`slabs/_layout.rs`](slabs/_layout.rs).
- **4 background jobs:** `jobs/check_monitors.rs` (60s schedule that skips a tick while the previous sweep still runs), `jobs/send_alert_email.rs`, `jobs/escalate_incident.rs`, and `jobs/prune_checks.rs` (daily 30-day retention schedule).
- **Schema snapshot:** [`schema.sql`](schema.sql) and [`migrations/`](migrations/).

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
- **Signup and bug report notifications.** Set `BEACON_SIGNUP_NOTIFY_EMAIL` to one address or a comma-separated list to receive an email with user and request details whenever a new account signs up or a signed-in user submits a bug report. For real-time framework incident alerts (5xx responses, panics, slow requests, dead jobs), configure `SLABS_INCIDENT_WEBHOOK_URL` and `SLABS_INCIDENT_WEBHOOK_SECRET`.
- **Outbound email.** Set `SLABS_MAIL_FROM` with either `SLABS_RESEND_API_KEY` or `SLABS_SMTP_URL`. Without mail credentials, Beacon Probes records messages in the `slabs_mail_outbox` table without sending them.
- **Continuous SQLite backups.** Set `LITESTREAM_BUCKET`, `LITESTREAM_ENDPOINT`, `LITESTREAM_REGION`, `AWS_ACCESS_KEY_ID`, and `AWS_SECRET_ACCESS_KEY` to stream SQLite WAL frames to S3, Cloudflare R2, Tigris, or Backblaze B2 via [`litestream.yml`](litestream.yml). On a cold boot with an empty `/data` volume, [`docker-entrypoint.sh`](docker-entrypoint.sh) restores `/data/beacon.db` from the replica before starting the server.
- **Metrics and runtime incidents.** Set `SLABS_METRICS_TOKEN` to protect `/_slabs/metrics` and `/_slabs/incidents/*` with a Bearer token.

### First-time setup

After the server responds with `200 OK` on `/health/ready`, open `/login` and create an account. The first signup creates your organization and assigns you the admin role. From `/settings`, you can update the site name, tagline, logo, outgoing webhooks, and personal access tokens.

## Testing

Run every isolated slab test and the end-to-end suite in parallel:

```bash
slabs check --no-docs --strict-explain
./scripts/verify-bombadil.sh
# or: mise exec -- cargo nextest run
```

## License

MIT License. See [`LICENSE`](LICENSE).
