# Writebook

Writebook rebuilds the book publishing app [`basecamp/writebook`](https://github.com/basecamp/writebook) with [Slabs v0.22.0](https://github.com/slabsframework/slabs/releases/tag/v0.22.0). Every HTTP route lives in a self-contained slab under [`slabs/`](slabs/) with raw SQL, explicit SQLite transactions, and co-located tests.

- **Live read-only demo:** [slabs-writebook.fly.dev](https://slabs-writebook.fly.dev/), running a locked example account with `DEMO_MODE=true`. Clone this folder to run a writable instance.

## Key features

- **First-run setup, invitations, and API tokens:** Bootstrap the account on first run, invite authors with join codes, sign in with cookie sessions, and create Bearer API tokens.
- **Books and access control:** Create and update themed books (`black`, `blue`, `green`, `magenta`, `orange`, `violet`, `white`), toggle public publishing or everyone access, grant per-user reader or editor access, and export whole books to Markdown.
- **Leaves (pages, sections, and pictures):** Author Markdown pages rendered safely with `html::render_markdown`, organize chapters with section dividers, and upload multipart pictures served from `slabs_blobs`.
- **Conflict detection, ordering, revisions, and audit logs:** Guard page edits and leaf deletion with SHA-256 content fingerprints through `expected_fingerprint` or `If-Match`. Skip duplicate `edits` rows and FTS5 rewrites on no-op saves. Reorder leaves in O(1) with fractional `position_score` values and rebalance inside the transaction if midpoint precision runs out. Record revision snapshots in `edits`, write transactional audit entries with `ctx.audit.record_in_tx`, and refresh cached book activity in `jobs/record_book_activity.rs`. Pure leaf transitions live in [`slabs/leaves/_state.rs`](slabs/leaves/_state.rs) and are checked by Stateright and live SQLite conformance tests in [`tests/formal_leaf_ordering.rs`](tests/formal_leaf_ordering.rs).
- **Search engine discovery:** Published books and their pages carry a canonical link, Open Graph tags, and `Book` and `Chapter` JSON-LD. `/sitemap.xml` lists only published content and `/robots.txt` points crawlers to it. Drafts, member-only books, and every other page are `noindex`. Set `SLABS_PUBLIC_URL` so canonical URLs and the sitemap use your domain.
- **Full-text search:** Query book pages across titles and content with SQLite FTS5 using the `porter` tokenizer (`leaf_search_index`).
- **Progressive HTML and incident inbox:** Render pages with typed reverse routes (`crate::routes::*`), `htmx::form_error_retarget` and `field_error` inline validation, signed one-shot `htmx::flash_redirect` and `take_flash` banners, and user bug reports with scoped `bug_report` attachments recorded in `ctx.incidents`.

## Structure

- **32 slabs** across `auth`, `books`, `leaves`, `pwa`, `search`, `seo`, `setup`, `support`, `uploads`, and `web`, plus shared `html::Page` shells in [`slabs/_layout.rs`](slabs/_layout.rs).
- **1 background job:** `jobs/record_book_activity.rs`.
- **Schema snapshot:** [`schema.sql`](schema.sql) and [`migrations/`](migrations/).

## Running locally

From inside `writebook/`:

```bash
slabs dev
```

Open `http://127.0.0.1:3000` in your browser to complete first-run setup and publish your first book.

## Deploying to production

See [`.env.example`](.env.example) for all required and optional production environment variables (including optional Litestream S3/R2 backups and `SLABS_METRICS_TOKEN` for `/_slabs/incidents`).

- **Fly.io** (from inside `writebook/`):
  ```bash
  fly apps create my-writebook
  fly secrets set -a my-writebook SLABS_SECRET_KEY="$(openssl rand -hex 32)"
  fly deploy --app my-writebook
  ```
- **Railway:** Create a service with Root Directory `writebook`, set Config File to `railway.toml`, attach a volume at `/data`, and set `SLABS_SECRET_KEY` and `SLABS_PUBLIC_URL`.
- **Render:** Deploy from [`render.yaml`](render.yaml) inside this directory, and set `SLABS_PUBLIC_URL` to the service URL.
- **Linux VPS:** Copy `.env.example` to `.env`, set `SLABS_SECRET_KEY` and `WRITEBOOK_DOMAIN` (Compose derives `SLABS_PUBLIC_URL` from it), and run `docker compose -f deploy/docker-compose.yml up -d --build`.

## Testing

Run every isolated slab test and the end-to-end suite in parallel:

```bash
slabs check --no-docs --strict-explain
```

## License

MIT License. See [`LICENSE`](LICENSE). This is an independent, unofficial Rust reference implementation inspired by `basecamp/writebook` and is not affiliated with or endorsed by 37signals, LLC.
