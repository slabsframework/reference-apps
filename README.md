<p align="left">
  <img src="assets/slabs-logo.svg" alt="Slabs logo" width="56" height="56" />
</p>

# Slabs Examples

This Cargo workspace rebuilds three Ruby on Rails applications in Rust using the [`sogamoso/slabs`](https://github.com/sogamoso/slabs) web framework. Each app uses self-contained Transaction Scripts under `slabs/<feature>/<action>.rs`, background jobs under `jobs/`, raw SQLite queries via SQLx, and server-rendered Maud HTML with HTMX, Alpine.js, Basecoat UI, and Tailwind CSS v4.

- **Framework repository:** [`sogamoso/slabs`](https://github.com/sogamoso/slabs)
- **Live documentation site:** [sogamoso.github.io/slabs-docs](https://sogamoso.github.io/slabs-docs/) ([`sogamoso/slabs-docs`](https://github.com/sogamoso/slabs-docs))

## Included apps

| App | Rebuilt from (Ruby on Rails) | Slabs | Jobs | Summary |
| --- | --- | ---: | ---: | --- |
| [`campfire/`](campfire/README.md) | [`basecamp/once-campfire`](https://github.com/basecamp/once-campfire) | 28 | 2 | Group chat with live SSE and WebSocket rooms, FTS5 message search, emoji boosts, file uploads, and webhook bots. |
| [`fizzy/`](fizzy/README.md) | [`basecamp/fizzy`](https://github.com/basecamp/fizzy) | 37 | 2 | Kanban issue tracker with passwordless magic links, Bearer API tokens, multi-filter boards, card modals, signed webhooks, and scheduled entropy sweeps. |
| [`writebook/`](writebook/README.md) | [`basecamp/writebook`](https://github.com/basecamp/writebook) | 25 | 1 | Book publishing app with Markdown pages, section dividers, picture uploads, SHA-256 conflict checks, fractional leaf ordering, edit history, and FTS5 search. |

## Quickstart

Install the pinned toolchain (`rust`, standalone `tailwindcss`, and `cargo-nextest`) with [mise](https://mise.jdx.dev/), then run tests or boot any app locally:

```bash
mise install

# Run all 3 apps' tests in parallel
mise exec -- cargo nextest run --workspace

# Run Campfire on http://127.0.0.1:3000
mise exec -- cargo run -p campfire

# Run Fizzy on http://127.0.0.1:3000
mise exec -- cargo run -p fizzy

# Run Writebook on http://127.0.0.1:3000
mise exec -- cargo run -p writebook
```

Set `PORT` or `DATABASE_URL` in the environment to run multiple apps side by side or persist SQLite data to a custom file path.

## Running checks

Verify formatting across the workspace and all auto-discovered slab and job files, then run Clippy and nextest:

```bash
mise exec -- cargo fmt --all -- --check
mise exec -- rustfmt --edition 2021 --check campfire/slabs/*/*.rs campfire/jobs/*.rs fizzy/slabs/*/*.rs fizzy/jobs/*.rs writebook/slabs/*/*.rs writebook/jobs/*.rs
mise exec -- cargo clippy --workspace --all-targets -- -D warnings
mise exec -- cargo nextest run --workspace
```

## License

MIT. See [`LICENSE`](LICENSE).
