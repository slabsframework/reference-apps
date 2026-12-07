# Beacon

A self-hosted uptime monitor and public status page built on [`slabsframework/slabs`](https://github.com/slabsframework/slabs) (`v0.15.3`). Every HTTP route lives in a self-contained slab under [`slabs/`](slabs/) with raw SQL, explicit SQLite transactions, Light/Dark/System theme switching, and co-located tests.

- **Live deployment:**  [https://slabs-beacon.fly.dev/](https://beaconprobes.com/)

## Key features

- **Public landing, status dashboard & content negotiation:** Dedicated landing page (`GET /`) and cached (`ctx.cache`) live status dashboard (`GET /dashboard`) serving responsive Maud HTML or JSON (`HtmlOrJson`), live Server-Sent Events (`slabs/realtime/status_sse.rs`), signed Light/Dark/System theme preference cookies (`Theme` + `sign_cookie` / `verify_cookie`), safe external redirects (`redirect_external`), and embedded `json_script` payloads.
- **Monitors & SSRF-safe HTTP checks:** Create, pause/resume, reorder (`position::between`), inspect, and delete HTTP monitors via cookie sessions or Bearer Personal Access Tokens (`require_auth` / `require_write_auth`). Optional monitor `Authorization` headers and heartbeat webhook secrets are encrypted at rest with purpose-bound AES-256-GCM (`encrypt_str` / `decrypt_str`), and outbound probes run through `ctx.http_client()`.
- **Incidents, optimistic locking & war rooms:** Full-text FTS5 incident search (`fts5_query`), sanitized Markdown bodies (`render_markdown`), optimistic offline locking (`WHERE id = ? AND version = ?` → `409 Conflict`), one-click signed acknowledgement links (`sign_url` / `verify_signed_url`), managed WebSocket responder presence (`ws_stream` + `presence` + `validate_ws_origin`), and delayed 15-minute escalation jobs (`enqueue_with_options_in_tx`).
- **Subscribers, webhooks & branding:** Double opt-in email subscriptions with signed confirm/unsubscribe links, responsive HTML alert emails (`email_layout`) via Resend or SMTP, outgoing signed webhooks (`register` + `dispatch_in_tx`), incoming timestamped HMAC heartbeats with idempotency (`verify_signed_timestamped_webhook` + `claim_idempotency_in_tx`), resized PNG brand logos (`put_resized_image` + `get_scoped_stream`), and built-in bug reports (`slabs/support/report_bug.rs`).
- **Authentication & security:** Organization signup (a new account starts an organization and becomes its admin, unless the person is joining from an invitation), constant-time password verification, session rotation on login, passwordless magic links, per-IP + per-account rate limiting (`check_pair`), progressive-enhancement HTMX 422 form errors (`form_error_response` / `form_error_retarget`), and transactional audit logging.

## Structure

- **46 slabs** across `auth`, `incidents`, `monitors`, `organizations`, `pwa`, `realtime`, `settings`, `status`, `subscribers`, `support`, and `webhooks`, plus shared `html::Page` shells in [`slabs/_layout.rs`](slabs/_layout.rs).
- **4 background jobs:** `jobs/check_monitors.rs` (60s schedule), `jobs/send_alert_email.rs`, `jobs/escalate_incident.rs`, and `jobs/prune_checks.rs` (daily 30-day retention schedule).
- **Schema snapshot:** [`schema.sql`](schema.sql) and [`migrations/`](migrations/).

## Running locally

From inside `beacon/`:

```bash
slabs dev
```

Open `http://127.0.0.1:3000` in your browser, or sign up at `/login`. Signup starts an organization and makes you its admin.

## Deploying to production

See [`.env.example`](.env.example) for all required and optional production environment variables (including Resend/SMTP mail, `BEACON_PUBLIC_URL`, `SLABS_METRICS_TOKEN`, and optional Litestream S3/R2 backups).

- **Fly.io** (from inside `beacon/`):
  ```bash
  fly apps create my-beacon
  fly volumes create my_beacon_data --region iad --size 1 --app my-beacon
  fly secrets set -a my-beacon SLABS_SECRET_KEY="$(openssl rand -hex 32)"
  fly deploy --app my-beacon --ha=false
  ```
- **Railway:** Create a service with Root Directory `beacon`, set Config File to `railway.toml`, attach a volume at `/data`, and set `SLABS_SECRET_KEY`.
- **Render:** Deploy from [`render.yaml`](render.yaml) inside this directory.
- **Linux VPS:** Copy `.env.example` to `.env`, set `SLABS_SECRET_KEY`, `BEACON_PUBLIC_URL`, and `BEACON_DOMAIN`, and run `docker compose -f deploy/docker-compose.yml up -d --build`.

## Testing

Run every isolated slab test and the end-to-end suite in parallel:

```bash
slabs check --no-docs --strict-explain
./scripts/verify-bombadil.sh
# or: mise exec -- cargo nextest run
```

## License

MIT License. See [`LICENSE`](LICENSE).
