# Writebook

Writebook rebuilds the book publishing app [`basecamp/writebook`](https://github.com/basecamp/writebook) with [Slabs v0.22.1](https://github.com/slabsframework/slabs/releases/tag/v0.22.1). Every HTTP route lives in a self-contained slab under [`slabs/`](slabs/) with raw SQL, explicit SQLite transactions, and co-located tests.

- **Live read-only demo.** [slabs-writebook.fly.dev](https://slabs-writebook.fly.dev/) runs a locked example account with `DEMO_MODE=true`. Clone this repository to run a writable instance.
- **Source and contributions.** Development happens in [`slabsframework/reference-apps`](https://github.com/slabsframework/reference-apps/tree/main/writebook). Open issues and pull requests there.

## Key features

- **First-run setup, invitations, and API tokens.** Bootstrap the account on first run, invite authors with join codes, sign in with cookie sessions, and create Bearer API tokens.
- **Books and access control.** Create and update books in seven themes: `black`, `blue`, `green`, `magenta`, `orange`, `violet`, and `white`. Toggle public publishing or everyone access, grant per-user reader or editor access, and export whole books to Markdown.
- **Pages, sections, and pictures.** Author Markdown pages rendered safely with `html::render_markdown`, organize chapters with section dividers, and upload multipart pictures served from `slabs_blobs`.
- **Conflict detection, ordering, revisions, and audit logs.** Guard page edits and leaf deletion with SHA-256 content fingerprints through `expected_fingerprint` or `If-Match`. Skip duplicate `edits` rows and FTS5 rewrites on no-op saves. Reorder leaves in O(1) with fractional `position_score` values and rebalance inside the transaction if midpoint precision runs out. Record revision snapshots in `edits`, write transactional audit entries with `ctx.audit.record_in_tx`, and refresh cached book activity in `jobs/record_book_activity.rs`. Stateright and live SQLite conformance tests in [`tests/formal_leaf_ordering.rs`](tests/formal_leaf_ordering.rs) verify pure leaf transitions in [`slabs/leaves/_state.rs`](slabs/leaves/_state.rs).
- **Search engine discovery.** Published books and their pages carry a canonical link, Open Graph tags, and `Book` and `Chapter` JSON-LD. `/sitemap.xml` lists only published content and `/robots.txt` points crawlers to it. Drafts, member-only books, and every other page are `noindex`. Set `SLABS_PUBLIC_URL` so canonical URLs and the sitemap use your domain.
- **Full-text search.** Search book titles and content through the `leaf_search_index` SQLite FTS5 table with the `porter` tokenizer.
- **Progressive HTML and incident inbox.** Handlers render pages with typed reverse routes in `crate::routes::*`, inline validation via `htmx::form_error_retarget` and `field_error`, and signed one-shot banners via `htmx::flash_redirect` and `take_flash`. Signed-in users can file bug reports with scoped `bug_report` attachments recorded in `ctx.incidents`.

## Structure

- **32 slabs.** Slabs cover `auth`, `books`, `leaves`, `pwa`, `search`, `seo`, `setup`, `support`, `uploads`, and `web`. They share `html::Page` shells in [`slabs/_layout.rs`](slabs/_layout.rs).
- **1 background job.** `jobs/record_book_activity.rs` refreshes cached book activity.
- **Schema snapshot.** The schema lives in [`schema.sql`](schema.sql) and [`migrations/`](migrations/).

## Running locally

Run this command inside `writebook/`:

```bash
slabs dev
```

Open `http://127.0.0.1:3000` in your browser to complete first-run setup and publish your first book.

## Deploying to production

See [`.env.example`](.env.example) for required and optional production environment variables, including Litestream S3 or R2 backups and `SLABS_METRICS_TOKEN` for `/_slabs/incidents`.

- **Fly.io.** Run these commands inside `writebook/`:
  ```bash
  fly apps create my-writebook
  fly secrets set -a my-writebook SLABS_SECRET_KEY="$(openssl rand -hex 32)"
  fly deploy --app my-writebook
  ```
- **Railway.** Create a service with Root Directory `writebook`, set Config File to `railway.toml`, attach a volume at `/data`, and set `SLABS_SECRET_KEY` and `SLABS_PUBLIC_URL`.
- **Render.** Deploy from [`render.yaml`](render.yaml) inside this directory, and set `SLABS_PUBLIC_URL` to the service URL.
- **Linux VPS.** Copy `.env.example` to `.env`, set `SLABS_SECRET_KEY` and `WRITEBOOK_DOMAIN`, and run `docker compose -f deploy/docker-compose.yml up -d --build`. Compose derives `SLABS_PUBLIC_URL` from `WRITEBOOK_DOMAIN`.

## Testing

Run every isolated slab test and the end-to-end suite in parallel:

```bash
slabs check --no-docs --strict-explain
```

## License

MIT License. See [`LICENSE`](LICENSE). This is an independent, unofficial Rust reference implementation inspired by `basecamp/writebook` and is not affiliated with or endorsed by 37signals, LLC.
