# Fizzy

Fizzy rebuilds the Ruby on Rails Kanban issue tracker [`basecamp/fizzy`](https://github.com/basecamp/fizzy) with [Slabs v0.22.2](https://github.com/slabsframework/slabs/releases/tag/v0.22.2). Every HTTP route lives in a self-contained slab under [`slabs/`](slabs/) with raw SQL, explicit SQLite transactions, and co-located tests.

- **Live read-only demo.** [slabs-fizzy.fly.dev](https://slabs-fizzy.fly.dev/) runs a locked example account with `DEMO_MODE=true`. Clone this repository to run a writable instance.
- **Source and contributions.** Development happens in [`slabsframework/reference-apps`](https://github.com/slabsframework/reference-apps/tree/main/fizzy). Open issues and pull requests there.

## Capabilities

- **Passwordless and API authentication.** Users sign in with a single-use 6-digit code sent by email. API clients authenticate with SHA-256 Bearer access tokens implemented in `slabs/auth/`.
- **Boards, columns, and live SSE updates.** Teams create boards and custom columns, and filter cards by state, column, tag, assignee, or the `cards_fts` FTS5 index. `slabs/boards/board_sse.rs` streams board updates over Server-Sent Events.
- **Card workflows.** Users triage cards into columns, mark cards gold, pin cards, postpone cards to "Not Now", and close or reopen cards. Inside native `<dialog>` modals updated with HTMX and Idiomorph, they also manage checklist steps, assign users, tag cards, and post comments.
- **Activity log, audit trail, and signed webhooks.** `slabs/events/list_events.rs` serves a cursor-paginated card event timeline, and `ctx.audit.record_in_tx` logs transactional audit entries for cards, boards, access tokens, and webhooks. `jobs/notify_card_watchers.rs` sends HTML watcher notification emails, and Fizzy delivers HMAC-SHA256 signed outbound and inbound webhooks with delivery tracking.
- **Scheduled entropy sweep.** `jobs/auto_postpone_stale_cards.rs` runs hourly through `pub fn schedule() -> ScheduleDef` and uses `ctx.clock` to postpone inactive cards into "Not Now".
- **PWA, bug reports, and typed Hypermedia UX.** `slabs/pwa/` serves the web app manifest and service worker, and `slabs/support/report_bug.rs` accepts multipart bug reports. Handlers use compile-time typed `crate::routes::*` URLs, `SlabForm`, `SlabJson`, and `SlabQuery` extractors, progressive-enhancement validation with `Validate::new`, `htmx::form_error_response`, and `htmx::form_error_retarget`, and signed flash banners with `htmx::flash_redirect` and `htmx::take_flash`.

## Structure

- **45 slabs.** Slabs cover `auth`, `boards`, `cards`, `events`, `pwa`, `support`, `web`, and `webhooks`. They share `html::Page` shells in [`slabs/_layout.rs`](slabs/_layout.rs) and the card lifecycle transition rules in [`slabs/_card_state.rs`](slabs/_card_state.rs).
- **2 background jobs.** `jobs/auto_postpone_stale_cards.rs` postpones inactive cards and `jobs/notify_card_watchers.rs` emails card watchers.
- **Workflow verification.** [`tests/formal_card_lifecycle.rs`](tests/formal_card_lifecycle.rs) runs bounded Stateright model checks against `slabs/_card_state.rs::apply` and replays traces against live SQLite across API slabs, HTMX forms, and the entropy job.
- **Schema snapshot.** The schema lives in [`schema.sql`](schema.sql) and [`migrations/`](migrations/).

## Running locally

Run this command inside `fizzy/`:

```bash
slabs dev
```

Open `http://127.0.0.1:3000` in your browser to request a sign-in code. Read the email at `/_slabs/mail` during local development.

## Deploying to production

Fizzy emails 6-digit sign-in codes and disables `/_slabs/mail` in production. Set `SLABS_RESEND_API_KEY` or `SLABS_SMTP_URL`, `SLABS_MAIL_FROM`, `SLABS_PUBLIC_URL`, and `SLABS_SECRET_KEY` before deploying. See [`.env.example`](.env.example) for all options.

- **Fly.io.** Run these commands inside `fizzy/`:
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
