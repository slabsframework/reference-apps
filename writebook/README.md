# Writebook

A full-stack book publishing example that rebuilds [`basecamp/writebook`](https://github.com/basecamp/writebook) (Ruby on Rails) with [`sogamoso/slabs`](https://github.com/sogamoso/slabs). Every HTTP route lives in a self-contained slab under [`slabs/`](slabs/) with raw SQL, explicit SQLite transactions, and co-located tests.

## Key features

- **First-run setup, invitations, and API tokens:** Bootstrap the account on first run, invite authors with join codes, sign in with cookie sessions, and create Bearer API tokens.
- **Books and access control:** Create and update themed books (`black`, `blue`, `green`, `magenta`, `orange`, `violet`, `white`), toggle public publishing or everyone access, grant per-user reader or editor access, and export whole books to Markdown.
- **Leaves (pages, sections, and pictures):** Author Markdown pages rendered safely with `html::render_markdown`, organize chapters with section dividers, and upload multipart pictures served from `slabs_blobs`.
- **Conflict detection, ordering, and revisions:** Guard page edits with SHA-256 content fingerprints, reorder leaves in O(1) using fractional `position_score` values, trash leaves, record revision snapshots in `edits`, and log activity via `jobs/record_book_activity.rs`.
- **Full-text search:** Query book pages across titles and content with SQLite FTS5 using the `porter` tokenizer (`leaf_search_index`).

## Structure

- **25 slabs** across `auth`, `books`, `leaves`, `search`, `setup`, `uploads`, and `web`.
- **1 background job:** `jobs/record_book_activity.rs`.
- **Schema snapshot:** [`schema.sql`](schema.sql) and [`migrations/`](migrations/).

## Running locally

From the repository root:

```bash
mise exec -- cargo run -p writebook
```

Open `http://127.0.0.1:3000` in your browser to complete first-run setup and publish your first book.

## Deploying to production

See [`.env.example`](.env.example) for all required and optional production environment variables (including optional Litestream S3/R2 backups and `SLABS_METRICS_TOKEN` for `/_slabs/incidents`).

- **Fly.io** (from repo root):
  ```bash
  fly apps create my-writebook
  fly secrets set -a my-writebook SLABS_SECRET_KEY="$(openssl rand -hex 32)"
  fly deploy --config writebook/fly.toml --app my-writebook
  ```
- **Railway:** Create a service from this repo with Root Directory `/`, set Config File to `writebook/railway.toml`, attach a volume at `/data`, and set `SLABS_SECRET_KEY`.
- **Render:** Import the root [`render.yaml`](../render.yaml) Blueprint.
- **Linux VPS:** Copy `writebook/.env.example` to `writebook/.env`, set `SLABS_SECRET_KEY` and `WRITEBOOK_DOMAIN`, and run `docker compose -f deploy/vps/docker-compose.yml --profile writebook up -d --build`.

## Testing

Run every isolated slab test and the end-to-end suite in parallel:

```bash
mise exec -- cargo nextest run -p writebook
```
