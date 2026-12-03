# Fizzy

A full-stack Kanban issue tracker example that rebuilds [`basecamp/fizzy`](https://github.com/basecamp/fizzy) (Ruby on Rails) with [`sogamoso/slabs`](https://github.com/sogamoso/slabs). Every HTTP route lives in a self-contained slab under [`slabs/`](slabs/) with raw SQL, explicit SQLite transactions, and co-located tests.

## Key features

- **Passwordless and API authentication:** Request and consume single-use 6-character magic links (`slabs/auth/`) and mint SHA-256 Bearer access tokens for API clients.
- **Boards, columns, and live SSE updates:** Create boards and custom columns, filter cards by state, column, tag, assignee, or FTS5 search (`cards_fts`), and broadcast board changes over Server-Sent Events (`slabs/boards/board_sse.rs`).
- **Card workflows:** Triage cards into columns, mark cards gold, pin cards, postpone to "Not Now", close or reopen cards, manage checklist steps, assign users, tag cards, and comment inside native `<dialog>` modals updated with HTMX and Idiomorph.
- **Activity log and signed webhooks:** Record card events, queue watcher notifications (`jobs/notify_card_watchers.rs`), and dispatch HMAC-SHA256 signed outbound webhooks with delivery tracking.
- **Scheduled entropy sweep:** Run `jobs/auto_postpone_stale_cards.rs` on an hourly schedule in `src/lib.rs` to automatically postpone inactive cards.

## Structure

- **37 slabs** across `auth`, `boards`, `cards`, `events`, `web`, and `webhooks`.
- **2 background jobs:** `jobs/auto_postpone_stale_cards.rs` and `jobs/notify_card_watchers.rs`.
- **Schema snapshot:** [`schema.sql`](schema.sql) and [`migrations/`](migrations/).

## Running locally

From the repository root:

```bash
mise exec -- cargo run -p fizzy
```

Open `http://127.0.0.1:3000` in your browser to request a magic link and start tracking boards and cards. Inspect outgoing magic link emails at `/_slabs/mail` during local development.

## Deploying to production

Fizzy signs users in with passwordless magic links and disables `/_slabs/mail` in production. Set `SLABS_RESEND_API_KEY` (or `SLABS_SMTP_URL`) and `SLABS_MAIL_FROM` alongside `SLABS_SECRET_KEY` before deploying. See [`.env.example`](.env.example) for all options.

- **Fly.io** (from repo root):
  ```bash
  fly apps create my-fizzy
  fly secrets set -a my-fizzy \
    SLABS_SECRET_KEY="$(openssl rand -hex 32)" \
    SLABS_RESEND_API_KEY="re_..." \
    SLABS_MAIL_FROM="Fizzy <noreply@yourdomain.com>"
  fly deploy --config fizzy/fly.toml --app my-fizzy
  ```
- **Railway:** Create a service from this repo with Root Directory `/`, set Config File to `fizzy/railway.toml`, attach a volume at `/data`, and set `SLABS_SECRET_KEY`, `SLABS_RESEND_API_KEY` (or `SLABS_SMTP_URL`), and `SLABS_MAIL_FROM`.
- **Render:** Import the root [`render.yaml`](../render.yaml) Blueprint and supply `SLABS_RESEND_API_KEY` and `SLABS_MAIL_FROM`.
- **Linux VPS:** Copy `fizzy/.env.example` to `fizzy/.env`, fill in secrets and `FIZZY_DOMAIN`, and run `docker compose -f deploy/vps/docker-compose.yml --profile fizzy up -d --build`.

## Testing

Run every isolated slab test and the end-to-end suite in parallel:

```bash
mise exec -- cargo nextest run -p fizzy
```
