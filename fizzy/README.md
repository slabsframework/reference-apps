# Fizzy

Fizzy rebuilds the Ruby on Rails Kanban issue tracker [`basecamp/fizzy`](https://github.com/basecamp/fizzy) with [Slabs v0.22.1](https://github.com/slabsframework/slabs/releases/tag/v0.22.1). Every HTTP route lives in a self-contained slab under [`slabs/`](slabs/) with raw SQL, explicit SQLite transactions, and co-located tests.

- **Live read-only demo.** [slabs-fizzy.fly.dev](https://slabs-fizzy.fly.dev/) runs a locked example account with `DEMO_MODE=true`. Clone this folder to run a writable instance.

## Capabilities

- **Passwordless and API authentication.** Users sign in with a single-use 6-digit code sent by email. API clients authenticate with SHA-256 Bearer access tokens (`slabs/auth/`).
- **Boards, columns, and live SSE updates.** Create boards and custom columns, filter cards by state, column, tag, assignee, or FTS5 search (`cards_fts`), and stream board updates over Server-Sent Events (`slabs/boards/board_sse.rs`).
- **Card workflows.** Triage cards into columns, mark cards gold, pin cards, postpone cards to "Not Now", close or reopen cards, manage checklist steps, assign users, tag cards, and post comments inside native `<dialog>` modals updated with HTMX and Idiomorph.
- **Activity log, audit trail, and signed webhooks.** Cursor-paginated card event timeline (`slabs/events/list_events.rs`), transactional audit logging (`ctx.audit.record_in_tx`) for cards, boards, access tokens, and webhooks, HTML watcher notification emails (`jobs/notify_card_watchers.rs`), and HMAC-SHA256 signed outbound and inbound webhooks with delivery tracking.
- **Scheduled entropy sweep.** `jobs/auto_postpone_stale_cards.rs` runs hourly via `pub fn schedule() -> ScheduleDef` and uses `ctx.clock` to postpone inactive cards into "Not Now".
- **PWA, bug reports, and typed Hypermedia UX.** Progressive web app manifest and service worker (`slabs/pwa/`), multipart bug reports (`slabs/support/report_bug.rs`), compile-time typed `crate::routes::*` URLs, `SlabForm`/`SlabJson`/`SlabQuery` extractors, progressive-enhancement validation (`Validate::new` with `htmx::form_error_response` and `htmx::form_error_retarget`), and signed flash banners (`htmx::flash_redirect` and `htmx::take_flash`).

## Structure

- **45 slabs** across `auth`, `boards`, `cards`, `events`, `pwa`, `support`, `web`, and `webhooks`, plus shared `html::Page` shells in [`slabs/_layout.rs`](slabs/_layout.rs) and the shared card lifecycle transition core in [`slabs/_card_state.rs`](slabs/_card_state.rs).
- **2 background jobs.** `jobs/auto_postpone_stale_cards.rs` and `jobs/notify_card_watchers.rs`.
- **Workflow verification.** [`tests/formal_card_lifecycle.rs`](tests/formal_card_lifecycle.rs) runs bounded Stateright model checks against `slabs/_card_state.rs::apply` and replays traces against live SQLite across API slabs, HTMX forms, and the entropy job.
- **Schema snapshot.** [`schema.sql`](schema.sql) and [`migrations/`](migrations/).

## Running locally

From inside `fizzy/`:

```bash
slabs dev
```

Open `http://127.0.0.1:3000` in your browser to request a sign-in code. Read the email at `/_slabs/mail` during local development.

## Deploying to production

Fizzy emails 6-digit sign-in codes and disables `/_slabs/mail` in production. Set `SLABS_RESEND_API_KEY` or `SLABS_SMTP_URL`, `SLABS_MAIL_FROM`, `SLABS_PUBLIC_URL`, and `SLABS_SECRET_KEY` before deploying. See [`.env.example`](.env.example) for all options.

- **Fly.io** (from inside `fizzy/`):
  ```bash
  fly apps create my-fizzy
  fly secrets set -a my-fizzy \
    SLABS_SECRET_KEY="$(openssl rand -hex 32)" \
    SLABS_RESEND_API_KEY="re_..." \
    SLABS_MAIL_FROM="Fizzy <noreply@yourdomain.com>"
  fly deploy --app my-fizzy
  ```
- **Railway.** Create a service with Root Directory `fizzy`, set Config File to `railway.toml`, attach a volume at `/data`, and set `SLABS_SECRET_KEY`, `SLABS_PUBLIC_URL`, `SLABS_RESEND_API_KEY` or `SLABS_SMTP_URL`, and `SLABS_MAIL_FROM`.
- **Render.** Deploy from [`render.yaml`](render.yaml) inside this directory and supply `SLABS_PUBLIC_URL`, `SLABS_RESEND_API_KEY`, and `SLABS_MAIL_FROM`.
- **Linux VPS.** Copy `.env.example` to `.env`, fill in secrets and `FIZZY_DOMAIN`, and run `docker compose -f deploy/docker-compose.yml up -d --build`.

## Testing

Run every isolated slab test and the end-to-end suite in parallel:

```bash
slabs check --no-docs --strict-explain
```

## License

O'Saasy License Agreement. See [`LICENSE.md`](LICENSE.md). This is an independent, unofficial Rust reference implementation inspired by `basecamp/fizzy` and is not affiliated with or endorsed by 37signals, LLC.
