<p align="left">
  <a href="https://sogamoso.github.io/slabs-website/">
    <img src="https://raw.githubusercontent.com/sogamoso/slabs/main/assets/slabs-logo.svg" alt="Slabs" height="48" />
  </a>
</p>

# Reference Apps

Four standalone full-stack Rust web applications built on [Slabs](https://github.com/sogamoso/slabs) (`v0.14.1`). Each app lives in its own self-contained directory with its own `Cargo.toml`, `Cargo.lock`, `Dockerfile`, deployment files, `AGENTS.md`, and bundled `.agents/skills/`. Copy any single directory to run or deploy it on its own.

- Homepage: [sogamoso.github.io/slabs-website](https://sogamoso.github.io/slabs-website/)
- Documentation: [sogamoso.github.io/slabs-docs](https://sogamoso.github.io/slabs-docs/)
- Framework source: [sogamoso/slabs](https://github.com/sogamoso/slabs)

## Applications

| App | Domain | Highlights |
| --- | --- | --- |
| [`campfire/`](campfire/) | Group chat (inspired by `basecamp/once-campfire`) | SSE live rooms, WebSockets with 25-second ping keepalive, online presence, FTS5 message search, emoji boosts, streaming file uploads, cache, and webhook bots. |
| [`fizzy/`](fizzy/) | Kanban tracker (inspired by `basecamp/fizzy`) | Passwordless magic links, Bearer API tokens, multi-filter board views, native `<dialog>` card modals with Idiomorph, signed webhooks, audit log, user bug reports (`ctx.incidents`), and an auto-discovered entropy schedule. |
| [`writebook/`](writebook/) | Book publishing (inspired by `basecamp/writebook`) | Safe Markdown pages (`html::render_markdown`), section dividers, streaming picture uploads, SHA-256 fingerprint conflict detection, O(1) fractional ordering, revision history, and FTS5 `porter` search. |
| [`beacon/`](beacon/) | Uptime monitor & status page (Slabs original) | Automatic system light/dark theming (`Theme::System`), SSRF-safe `ctx.http_client()` probes, AES-256-GCM encrypted monitor credentials & heartbeat secrets, timestamped HMAC incoming webhooks with idempotency, signed URLs & cookies, optimistic offline locking (`409`), managed WebSocket war rooms with presence, `email_layout` alerts, resized PNG logos, and scheduled 60s check + 30-day pruning jobs. |

## Run any app

Change into the app directory and run it directly:

```bash
cd campfire
mise install
slabs doctor
slabs check --no-docs --strict-explain
slabs dev
```

Each directory includes `Dockerfile`, `fly.toml`, `railway.toml`, `render.yaml`, `deploy/docker-compose.yml`, and `deploy/Caddyfile` ready to deploy from inside that folder. Read [`CONTRIBUTING.md`](CONTRIBUTING.md) before proposing a new reference app or opening a pull request.

## License and attribution

Each standalone application carries its own license file. Applications inspired by open-source 37signals software match the license of the original application, while original Slabs applications are released under the MIT License:

- Repository root documentation and configuration: MIT License ([`LICENSE`](LICENSE)).
- [`campfire/`](campfire/): MIT License ([`campfire/LICENSE`](campfire/LICENSE)).
- [`writebook/`](writebook/): MIT License ([`writebook/LICENSE`](writebook/LICENSE)).
- [`fizzy/`](fizzy/): O'Saasy License Agreement ([`fizzy/LICENSE.md`](fizzy/LICENSE.md)).
- [`beacon/`](beacon/): MIT License ([`beacon/LICENSE`](beacon/LICENSE)) — original Slabs application.

`campfire`, `fizzy`, and `writebook` are independent, unofficial Rust reference implementations built on Slabs. They are not affiliated with, sponsored by, or endorsed by 37signals, LLC.
