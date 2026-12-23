# Deploy Beacon Probes to production

Beacon Probes runs as a single Rust binary backed by one SQLite database file and a local storage directory under `/data`. It needs no external database server, Redis instance, or Node.js runtime. A 512 MB RAM container with a 1 GB persistent volume handles 60-second checks, daily rollups, and live status visitors for a team status page.

Run one active instance per `/data` volume because SQLite accepts one writer at a time.

## Prerequisites

You need:

1. A domain you control that is separate from your product's domain. If your product runs on `example.com`, serve Beacon Probes from a domain such as `example-status.com`. Avoid a subdomain like `status.example.com`, because it shares DNS, the registrar account and the domain renewal with the product. If any of those fails, the status page goes down with the product it reports on.
2. A container host that mounts a persistent volume at `/data`, such as Fly.io, a Linux VPS with Docker, Railway, or Render.
3. An outbound email provider, either [Resend](https://resend.com) or an SMTP server, to send 6-digit login codes, team invites, and outage emails.
4. Optional S3-compatible object storage, such as Cloudflare R2, Tigris, AWS S3, or Backblaze B2, for SQLite replication with Litestream.

## 1. Choose a host and deploy

### Fly.io

The repository includes [`fly.toml`](fly.toml) configured with `SIGTERM` request draining, `/health/ready` checks, and a `/data` volume mount.

1. Clone the repository and enter `beacon/`.

```bash
git clone https://github.com/slabsframework/reference-apps.git
cd reference-apps/beacon
```

2. Edit [`fly.toml`](fly.toml) to match your app name, volume name, region, and domain.

```toml
app = "my-beacon"
primary_region = "iad"

[env]
  SLABS_PUBLIC_URL = "https://example-status.com"

[[mounts]]
  source = "my_beacon_data"
  destination = "/data"
```

3. Create the Fly app and a persistent volume in the same region.

```bash
fly apps create my-beacon
fly volumes create my_beacon_data --region iad --size 1 --app my-beacon
```

4. Generate a 32-byte signing key and set your production secrets.

```bash
fly secrets set --app my-beacon \
  SLABS_SECRET_KEY="$(openssl rand -hex 32)" \
  SLABS_METRICS_TOKEN="$(openssl rand -hex 32)" \
  SLABS_MAIL_FROM="Status <status@example.com>" \
  SLABS_RESEND_API_KEY="re_your_api_key"
```

If you use SMTP instead of Resend, replace `SLABS_RESEND_API_KEY` with `SLABS_SMTP_URL="smtps://user:pass@smtp.example.com:465"`.

5. Deploy one machine without high-availability duplication.

```bash
fly deploy --app my-beacon --ha=false
```

6. Attach your custom domain and provision TLS.

```bash
fly certs add example-status.com --app my-beacon
```

Add the `A` and `AAAA` DNS records printed by `fly certs show example-status.com --app my-beacon` at your DNS provider.

7. Confirm the server responds with `200 OK`.

```bash
curl -fsS https://example-status.com/health/ready
```

### Linux VPS with Docker Compose and Caddy

The repository includes [`Dockerfile`](Dockerfile), [`deploy/docker-compose.yml`](deploy/docker-compose.yml), and [`deploy/Caddyfile`](deploy/Caddyfile) for a single-server setup with Let's Encrypt HTTPS.

1. Point your domain's `A` and `AAAA` DNS records at your server's public IP addresses. Open TCP ports `80` and `443` in your firewall.
2. Copy the `beacon/` directory to the server and enter it.
3. Copy the environment template.

```bash
cp .env.example .env
```

4. Edit `.env` and fill in your production values.

```dotenv
SLABS_SECRET_KEY=<output of openssl rand -hex 32>
SLABS_METRICS_TOKEN=<output of openssl rand -hex 32>
SLABS_PUBLIC_URL=https://example-status.com
SLABS_MAIL_FROM=Status <status@example.com>
SLABS_RESEND_API_KEY=re_your_api_key
```

5. Start Caddy and Beacon Probes.

```bash
export BEACON_DOMAIN=example-status.com
docker compose -f deploy/docker-compose.yml up -d --build
```

Caddy obtains and renews TLS certificates and redirects HTTP to HTTPS. It disables response buffering with `flush_interval -1` so the live Server-Sent Events status stream reaches clients without delay. It also strips `CF-Connecting-IP` and `Fly-Client-IP` headers from incoming requests.

To upgrade later, pull the latest commits and rebuild.

```bash
git pull
BEACON_DOMAIN=example-status.com docker compose -f deploy/docker-compose.yml up -d --build
```

### Railway

1. Create a Railway service from your fork or this repository and set Root Directory to `beacon`.
2. Open Settings, go to Config-as-code, and set Config File to `railway.toml`.
3. Attach a Persistent Volume mounted at `/data`.
4. Set `SLABS_SECRET_KEY` from `openssl rand -hex 32`, `SLABS_PUBLIC_URL` to your HTTPS origin, `SLABS_METRICS_TOKEN`, `SLABS_MAIL_FROM`, and either `SLABS_RESEND_API_KEY` or `SLABS_SMTP_URL`.
5. Leave `RAILWAY_RUN_UID` unset. [`docker-entrypoint.sh`](docker-entrypoint.sh) fixes `/data` ownership at boot and drops privileges to user `slabs`, user ID `10001` and group ID `10001`.
6. Keep replicas set to `1`.

### Render

1. Create a Blueprint in Render pointing at `beacon/` and [`render.yaml`](render.yaml).
2. Render generates `SLABS_SECRET_KEY` and `SLABS_METRICS_TOKEN` and mounts a 1 GB persistent disk at `/data`.
3. Set `SLABS_PUBLIC_URL`, `SLABS_MAIL_FROM`, and `SLABS_RESEND_API_KEY` or `SLABS_SMTP_URL` in the Render dashboard.
4. Keep the service at one instance on a plan with a persistent disk.

## 2. Configure email and DNS authentication

Beacon Probes sends 6-digit email codes for login, signed links for subscriber confirmation, and outage and recovery alerts. Without mail credentials, Beacon Probes writes messages to the `slabs_mail_outbox` SQLite table and skips delivery.

### Mail provider credentials

Choose one transport.

- **Resend.** Set `SLABS_MAIL_FROM="Beacon Probes <alerts@example.com>"` and `SLABS_RESEND_API_KEY="re_..."`.
- **SMTP.** Set `SLABS_MAIL_FROM="Beacon Probes <alerts@example.com>"` and `SLABS_SMTP_URL="smtps://user:pass@smtp.example.com:465"`.

### DNS records for email delivery

Add three DNS records on the sending domain so Gmail, Outlook, and corporate mail filters accept login codes and outage alerts.

1. **SPF.** Add the `TXT` record from Resend or your SMTP host to authorize its sending servers.
2. **DKIM.** Add the `CNAME` or `TXT` keys from your mail provider and verify the domain in their dashboard.
3. **DMARC.** Add a `TXT` record at `_dmarc.example.com` with this value.

```text
v=DMARC1; p=none; rua=mailto:dmarc@example.com
```

After delivery reports show passing checks, tighten `p=none` to `p=quarantine` or `p=reject`.

### Verify email delivery

Open `https://example-status.com/login`, enter your email address, and request a 6-digit sign-in code. Confirm the email arrives in your inbox and passes SPF, DKIM, and DMARC in the message headers.

## 3. Enable SQLite backups with Litestream

The Docker image bundles Litestream and [`litestream.yml`](litestream.yml). When `LITESTREAM_BUCKET` is set, [`docker-entrypoint.sh`](docker-entrypoint.sh) restores `/data/beacon.db` from your bucket on an empty volume and replicates SQLite write-ahead log frames while Beacon Probes runs.

Set these five environment variables in production.

```dotenv
LITESTREAM_BUCKET=my-beacon-backups
LITESTREAM_ENDPOINT=https://<account-id>.r2.cloudflarestorage.com
LITESTREAM_REGION=auto
AWS_ACCESS_KEY_ID=<bucket-access-key>
AWS_SECRET_ACCESS_KEY=<bucket-secret-key>
```

For AWS S3, omit `LITESTREAM_ENDPOINT` and set `LITESTREAM_REGION` to your bucket region, such as `us-east-1`. For Fly.io Tigris or Backblaze B2, set `LITESTREAM_ENDPOINT` to your provider's S3 endpoint URL.

Litestream backs up `/data/beacon.db`. Uploaded files under `/data/storage`, including your brand logo and bug report attachments, stay on the persistent `/data` volume. Snapshot your `/data` volume on your host's schedule if you want backups of `/data/storage`.

## 4. Complete first-time setup

1. Open `https://example-status.com/setup`. This route works only while the `users` table is empty.
2. Enter your status page name, your name, and your email address, then submit. Beacon Probes creates your account, signs you in, and closes `/setup`.
3. Open `/monitors` and add your first service.
   - **HTTP monitors.** Paste a URL such as `https://api.example.com/health`. Beacon Probes derives the name from the host, expects any `2xx` status by default, and runs the first check right away.
   - **SMTP monitors.** Choose SMTP and enter `host:port`, such as `mail.example.com:25` or `mail.example.com:587`, to verify the banner and `EHLO` handshake.
   - **MCP monitors.** Choose MCP and enter your remote MCP server URL to verify OAuth discovery metadata.
   - **Cron and job heartbeats.** Open any monitor detail page to copy its private `POST /ping/{token}` curl command and call it when a scheduled job finishes.
4. Open `/settings` to configure your status page.
   - Set your site name, tagline, and brand logo. Beacon Probes resizes uploaded PNG, JPEG, WebP, or GIF files to a 128x128 PNG.
   - Copy the `/join/{code}` link or send an email invite to add teammates. Every teammate has full access to monitors, incidents, maintenance windows, and settings.
   - Register outgoing webhooks to receive HMAC-SHA256 signed JSON payloads on incident creation, updates, resolution, and escalations.
5. Connect feeds and status integrations.
   - `/` serves the public status page.
   - `/feed.rss` serves the RSS 2.0 feed of outages, incidents, and maintenance windows.
   - `/api/v2/summary.json` and `/api/v2/status.json` serve Statuspage v2 JSON.
   - `/events/status` streams live check results over Server-Sent Events.
   - `/llms.txt` serves a Markdown overview of current service health and public endpoints.

## 5. Production environment reference

See [`.env.example`](.env.example) for a copy-ready template.

| Variable | Required | Default | Purpose |
| --- | --- | --- | --- |
| `SLABS_SECRET_KEY` | Yes | None | 32-byte signing key for cookies, CSRF tokens, and AES-256-GCM encryption of monitor authorization headers and ping tokens. |
| `SLABS_PUBLIC_URL` | Recommended | Request host | Canonical HTTPS origin for links in outbound emails, sitemaps, RSS feeds, and `/llms.txt`. |
| `SLABS_MAIL_FROM` | For email | None | Sender address for login codes, invites, and outage alerts. |
| `SLABS_RESEND_API_KEY` | For Resend | None | Resend API key for outbound email delivery. |
| `SLABS_SMTP_URL` | For SMTP | None | SMTP connection URL such as `smtps://user:pass@smtp.example.com:465`. |
| `SLABS_METRICS_TOKEN` | Recommended | None | Bearer token that protects `/_slabs/metrics` and `/_slabs/incidents/*`. |
| `SLABS_TRUSTED_PROXY_HEADER` | Behind Cloudflare or custom proxy | `fly-client-ip` on Fly.io | Proxy header that carries the client IP for rate limiting. Set `cf-connecting-ip` behind Cloudflare. |
| `SLABS_PREVIOUS_SECRET_KEYS` | Optional | Empty | Comma-separated previous `SLABS_SECRET_KEY` values accepted during zero-downtime key rotation. |
| `BEACON_SIGNUP_NOTIFY_EMAIL` | Optional | None | One email address or a comma-separated list notified when a teammate submits a bug report. |
| `SLABS_INCIDENT_WEBHOOK_URL` | Optional | None | Webhook endpoint for framework runtime alerts on 5xx errors, panics, slow requests, and dead jobs. |
| `SLABS_INCIDENT_WEBHOOK_SECRET` | Optional | None | HMAC signing secret for `SLABS_INCIDENT_WEBHOOK_URL`. |
| `SLABS_MAIL_MAX_PER_HOUR` | Optional | `200` | Hourly cap on outbound email messages. |
| `SLABS_MAIL_MAX_PER_DAY` | Optional | `1000` | Daily cap on outbound email messages. |
| `SLABS_JOB_QUEUE_WORKERS` | Optional | `alerts=1,webhooks=2` | Dedicated workers per queue out of 6 total workers so slow webhooks do not block checks or alerts. |
| `SLABS_WEBHOOK_DISABLE_AFTER_FAILURES` | Optional | `50` | Number of consecutive delivery failures before Beacon Probes disables an outgoing webhook. |
| `BEACON_MAX_BUG_STORAGE_BYTES` | Optional | `262144000` | Storage cap in bytes for bug report attachments, 250 MiB by default. |
| `LITESTREAM_BUCKET` | For backups | None | S3-compatible bucket name that enables Litestream restore and replication. |

## 6. Operations and troubleshooting

### Proxy and Server-Sent Events settings

- **Cloudflare.** If you proxy DNS through Cloudflare, set `SLABS_TRUSTED_PROXY_HEADER=cf-connecting-ip` so per-IP rate limits key on the visitor IP instead of Cloudflare edge IPs.
- **Nginx.** If you run Nginx instead of Caddy, disable response buffering on `/events/status` with `proxy_buffering off; proxy_http_version 1.1; proxy_set_header Connection "";` so live check events stream without buffering.

### Rotate `SLABS_SECRET_KEY` without downtime

1. Copy your current `SLABS_SECRET_KEY` into `SLABS_PREVIOUS_SECRET_KEYS`.
2. Set `SLABS_SECRET_KEY` to a new `openssl rand -hex 32` value and redeploy.
3. Wait until existing sessions expire, then remove `SLABS_PREVIOUS_SECRET_KEYS`.

### Monitor Beacon Probes itself

- `GET /health/live` returns `200 OK` when the process is running.
- `GET /health/ready` returns `200 OK` when SQLite is reachable and migrations are current.
- `GET /_slabs/metrics` exposes Prometheus metrics when called with `Authorization: Bearer $SLABS_METRICS_TOKEN`.
- `GET /_slabs/incidents` lists open framework runtime incidents, such as 5xx spikes, dead jobs, or teammate bug reports, when called with `Authorization: Bearer $SLABS_METRICS_TOKEN`.

### Common deployment issues

- **Container exits on boot with a `SLABS_SECRET_KEY` error.** Generate at least 32 random bytes with `openssl rand -hex 32` and set `SLABS_SECRET_KEY`.
- **`fly deploy` reports no matching volume.** Confirm the `source` name under `[[mounts]]` in `fly.toml` matches the volume name you created with `fly volumes create` in the same region.
- **Login codes do not arrive.** Confirm `SLABS_MAIL_FROM` and either `SLABS_RESEND_API_KEY` or `SLABS_SMTP_URL` are set. Check container logs for provider errors and verify your domain's SPF, DKIM, and DMARC records.
- **Database locked errors.** Confirm only one instance is running against the `/data` volume, such as `--ha=false` on Fly.io or `numReplicas = 1` on Railway.
- **`/setup` returns 404.** At least one user already exists in the database. Sign in at `/login` instead.
