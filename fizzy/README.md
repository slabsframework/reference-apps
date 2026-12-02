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

## Testing

Run every isolated slab test and the end-to-end suite in parallel:

```bash
mise exec -- cargo nextest run -p fizzy
```
