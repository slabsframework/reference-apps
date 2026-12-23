<p align="left">
  <a href="https://beaconprobes.com/">
    <img src="assets/icon.svg" alt="Beacon Probes" width="64" height="64" />
  </a>
</p>

# Beacon Probes

Beacon Probes is a single-tenant uptime monitor and public status page built on [Slabs v0.22.2](https://github.com/slabsframework/slabs/releases/tag/v0.22.2). Every HTTP route lives in a self-contained slab under [`slabs/`](slabs/) with raw SQL, explicit SQLite transactions, and co-located tests.

- **Project homepage.** [beaconprobes.com](https://beaconprobes.com/)
- **Live status page.** [beaconprobes.app](https://beaconprobes.app/)
- **Production deployment guide.** [DEPLOY.md](DEPLOY.md)
- **Source and contributions.** Development happens in [`slabsframework/reference-apps`](https://github.com/slabsframework/reference-apps/tree/main/beacon). Open issues and pull requests there.

## What Beacon Probes does

- **Public status page, service history, RSS, and Statuspage JSON.** `GET /` renders the cached live status page as Maud HTML or JSON through `HtmlOrJson`. The top of the page quotes the latest incident update and the time of the next promised update. Each service shows one row with its status and a 30-day uptime strip with downtime tooltips. The page also lists active incidents with how long each has run, scheduled maintenance windows, and browser-local timestamps with UTC fallback. Integrations can follow live check results over Server-Sent Events from `slabs/realtime/status_sse.rs`. Each service also has a public history page at `/services/{slug}`. Feeds and integrations read `/feed.rss`, `/api/v2/summary.json`, and `/api/v2/status.json`. `GET /dashboard` returns a permanent 308 redirect to `/`. Visitors see one header button, Get updates, which jumps to the email signup and RSS feed link. The footer credits Beacon Probes and links its source. Beacon Probes follows your device's light or dark theme and serves `/robots.txt`, `/sitemap.xml`, and `/llms.txt`.
- **One-URL onboarding, SMTP, MCP, and heartbeat pings.** Paste a URL to start monitoring. Beacon Probes derives the name from the host, matches any 2xx response by default, and runs the first check immediately. SSRF checks block loopback, link-local, and private IP ranges. Monitors support HTTP checks, SMTP `EHLO` handshakes, remote MCP OAuth discovery checks, and private `/ping/{token}` URLs for cron jobs. Failed checks store a redacted plain-text response snippet capped at 8 KB for debugging. Optional monitor `Authorization` headers and ping tokens use purpose-bound AES-256-GCM encryption at rest.
- **Confirmation retries, recovery debounce, and auto-advancing maintenance.** When a 60-second check fails, Beacon Probes retries once after a short delay to filter transient blips before counting the failure. Two consecutive failures open an incident. Automated recovery waits for 5 consecutive minutes of passing checks before it resolves the incident and sends a recovery email. Active maintenance pauses recovery. Scheduled maintenance windows advance from `scheduled` to `in_progress` to `completed` on their timestamps. They suppress alerts starting 1 minute before `starts_at` and can target specific monitors or all services. Teammates pick the start and end in their own time zone, and the browser sends both in UTC. A start of now or earlier begins the window right away. A window can run up to 7 days and start up to a year ahead.
- **Multi-service incidents, suggestions, and inbox responses.** Incidents move through three states: down, degraded, and resolved. Each incident can link to one or more monitors. Every update appends a timestamped entry to `incident_updates` without overwriting prior notes. Each update can promise the next one in 15 minutes, 30 minutes, or 1 hour. The status page shows that time until it passes, and resolving the incident clears it. The incident composer suggests past titles checked against today's monitors on every load. Titles of deleted monitors drop out, and renamed monitors show their new name. The update composer suggests past human-written notes with affected service names swapped in. Outage emails include a signed `/incidents/{id}/respond` link so teammates can post an update from their inbox without signing in. Recovery emails report total downtime duration. `/incidents` lists ongoing incidents with their latest update first, then active and scheduled maintenance. Resolved incidents follow on one line each, grouped by month with how long each lasted, and older months load three at a time. Teammates post incidents and schedule maintenance from modal dialogs on that page. Monitor sweeps, manual checks, heartbeat pings, and timeline updates share the transition rules in [`slabs/_incident_state.rs`](slabs/_incident_state.rs). A Stateright model and live SQLite conformance tests in [`tests/formal_incident_lifecycle.rs`](tests/formal_incident_lifecycle.rs) verify those transitions.
- **Passwordless team setup.** On an empty database, `/setup` lets the first owner set the site name, add their name and email, and sign in without a password. Teammates join through a shareable `/join/{code}` link or an email invitation, and everyone signs in with a 6-digit email code. All teammates share equal access to monitors, incidents, maintenance windows, and settings. The header shows each teammate's photo, or their initials until they add one, and links to `/account`. That page adds, changes, or removes the photo. Beacon resizes photos to a 256x256 PNG and shows them only to signed-in teammates. The page also changes the name shown on incident updates and the team list, and it holds Sign out.
- **Subscribers, webhooks, branding, and bug reports.** Visitors confirm email subscriptions through signed links and unsubscribe in one click. Beacon Probes delivers HTML and plaintext email through Resend or SMTP and sends signed HMAC-SHA256 webhooks on selected incident events. It resizes uploaded brand logos to 128x128 PNG and lets signed-in teammates file bug reports with attachments from any page.
- **Abuse and cost limits.** Each IP can hold 5 live status streams. Outbound email stops at 200 messages per hour and 1,000 per day. Bug report attachments share 250 MiB of storage. Beacon Probes stops sending to a webhook after 50 failed delivery attempts in a row, and any teammate can turn it back on. Webhook deliveries run on 2 of the 6 job workers and alert emails run on 1, so slow webhook endpoints never delay monitor checks or alerts. Framework housekeeping deletes audit log rows after 90 days, sent email records after 30 days, and webhook deliveries after 14 days.

## Structure

- **62 slabs.** Slabs cover `account`, `auth`, `incidents`, `maintenance`, `monitors`, `pwa`, `realtime`, `seo`, `settings`, `status`, `subscribers`, `support`, `team`, and `webhooks`. They share `html::Page` layouts in [`slabs/_layout.rs`](slabs/_layout.rs).
- **3 background jobs.** `jobs/check_monitors.rs` advances maintenance windows and runs checks every 60 seconds, and it skips a tick when the previous sweep is still running. `jobs/send_alert_email.rs` delivers email. `jobs/prune_checks.rs` rolls up daily uptime, deletes passing checks after 24 hours, and deletes failed checks after 30 days or past the 20,000-row cap.
- **Schema snapshot.** The schema lives in [`schema.sql`](schema.sql) and [`migrations/`](migrations/).

## Running locally

Run this command inside `beacon/`:

```bash
slabs dev
```

Open `http://127.0.0.1:3000/setup` to claim a fresh instance. Local sign-in codes and alert emails appear at `http://127.0.0.1:3000/_slabs/mail`.

## Self-hosting

Read the step-by-step production deployment and setup guide in [`DEPLOY.md`](DEPLOY.md) for Fly.io, Docker Compose and Caddy, Railway, Render, email DNS authentication, and Litestream backups.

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
5. Set `SLABS_PUBLIC_URL` in `.env` to your public HTTPS origin on a domain separate from your product, such as `https://example-status.com`, and configure `SLABS_MAIL_FROM` with `SLABS_RESEND_API_KEY` or `SLABS_SMTP_URL`.
6. Export your domain for Caddy and start both containers:

```bash
export BEACON_DOMAIN=example-status.com
docker compose -f deploy/docker-compose.yml up -d --build
```

Caddy terminates TLS on ports 80 and 443 and proxies traffic to Beacon Probes on port 3000. The container mounts a persistent `beacon_data` volume at `/data` and runs `/health/ready` health checks every 15 seconds.

### Managed container hosts

You can also deploy `beacon/` to any single-volume Docker host:

- **Fly.io.** Update `app`, `mounts.source`, and `SLABS_PUBLIC_URL` in [`fly.toml`](fly.toml), then run these commands from inside `beacon/`:
  ```bash
  fly apps create my-beacon
  fly volumes create my_beacon_data --region iad --size 1 --app my-beacon
  fly secrets set -a my-beacon SLABS_SECRET_KEY="$(openssl rand -hex 32)"
  fly deploy --app my-beacon --ha=false
  ```
- **Railway.** Create a service with Root Directory set to `beacon`, set the Config File to [`railway.toml`](railway.toml), attach a persistent volume at `/data`, and set `SLABS_SECRET_KEY` and `SLABS_PUBLIC_URL`.
- **Render.** Create a Blueprint from [`render.yaml`](render.yaml) inside `beacon/`.

### Configuration, email, and backups

See [`.env.example`](.env.example) for the full list of variables.

- **Required in production.** `SLABS_SECRET_KEY` must be at least 32 random bytes. Beacon Probes refuses to boot in production without it.
- **Public URL.** Set `SLABS_PUBLIC_URL` so outbound email links point to your domain.
- **Bug report notifications.** Set `BEACON_SIGNUP_NOTIFY_EMAIL` to one address or a comma-separated list to receive an email whenever a teammate submits a bug report. Set `SLABS_INCIDENT_WEBHOOK_URL` and `SLABS_INCIDENT_WEBHOOK_SECRET` to receive framework alerts on 5xx responses, panics, slow requests, and dead jobs.
- **Outbound email.** Set `SLABS_MAIL_FROM` with either `SLABS_RESEND_API_KEY` or `SLABS_SMTP_URL`. Without mail credentials, Beacon Probes records messages in the `slabs_mail_outbox` table without sending them.
- **Continuous SQLite backups.** Set `LITESTREAM_BUCKET`, `LITESTREAM_ENDPOINT`, `LITESTREAM_REGION`, `AWS_ACCESS_KEY_ID`, and `AWS_SECRET_ACCESS_KEY` to stream SQLite WAL frames to S3, Cloudflare R2, Tigris, or Backblaze B2 via [`litestream.yml`](litestream.yml). On a cold boot with an empty `/data` volume, [`docker-entrypoint.sh`](docker-entrypoint.sh) restores `/data/beacon.db` from the replica before starting the server.
- **Metrics and runtime incidents.** Set `SLABS_METRICS_TOKEN` to protect `/_slabs/metrics` and `/_slabs/incidents/*` with a Bearer token.

### First-time setup

After the server responds with `200 OK` on `/health/ready`, open `/setup` and enter your site name, your name, and your email address. Open `/monitors` to add your first URL, and open `/settings` to share your `/join` link, upload a logo, or register outgoing webhooks.

## Testing

Run every isolated slab test and the end-to-end suite in parallel:

```bash
slabs check --no-docs --strict-explain
slabs verify ui
# or: mise exec -- cargo nextest run
```

## License

MIT License. See [`LICENSE`](LICENSE).
