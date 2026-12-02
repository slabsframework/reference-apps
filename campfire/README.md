# Campfire

A full-stack group chat example that rebuilds [`basecamp/once-campfire`](https://github.com/basecamp/once-campfire) (Ruby on Rails) with [`sogamoso/slabs`](https://github.com/sogamoso/slabs). Every HTTP route lives in a self-contained slab under [`slabs/`](slabs/) with raw SQL, explicit SQLite transactions, and co-located tests.

## Key features

- **First-run setup and accounts:** Account creation with join codes, email/password sign-up and sign-in, cookie sessions, and a `send_welcome_email` background job.
- **Rooms and memberships:** Open, closed, and direct rooms with per-room memberships and notification preferences (`everything`, `mentions`, `nothing`).
- **Live messaging:** Post messages over JSON or HTMX forms, stream live updates over Server-Sent Events (`slabs/realtime/room_sse.rs`) and WebSockets (`slabs/realtime/room_ws.rs`), and parse `@mentions` in the `notify_mentions` background job.
- **Emoji boosts and file uploads:** Toggle per-message emoji reactions and attach uploaded files backed by `slabs_blobs`.
- **Full-text search and bots:** Search room history through SQLite FTS5 (`messages_fts`) and create token-authenticated webhook bots that post into rooms.

## Structure

- **28 slabs** across `auth`, `bots`, `messages`, `realtime`, `rooms`, `setup`, `uploads`, and `web`.
- **2 background jobs:** `jobs/notify_mentions.rs` and `jobs/send_welcome_email.rs`.
- **Schema snapshot:** [`schema.sql`](schema.sql) and [`migrations/`](migrations/).

## Running locally

From the repository root:

```bash
mise exec -- cargo run -p campfire
```

Open `http://127.0.0.1:3000` in your browser to complete first-run setup and create rooms.

## Testing

Run every isolated slab test and the end-to-end suite in parallel:

```bash
mise exec -- cargo nextest run -p campfire
```
