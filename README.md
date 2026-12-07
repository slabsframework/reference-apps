<p align="left">
  <a href="https://slabsframework.github.io/slabs/">
    <img src="https://raw.githubusercontent.com/slabsframework/slabs/main/assets/slabs-logo.svg" alt="Slabs" height="48" />
  </a>
</p>

# Reference Apps

Four standalone full-stack Rust web applications built on [Slabs](https://github.com/slabsframework/slabs) (`v0.15.2`). Each app lives in its own self-contained directory with its own `Cargo.toml`, `Cargo.lock`, `Dockerfile`, deployment files, `AGENTS.md`, and bundled `.agents/skills/`. Copy any single directory to run or deploy it on its own.

- Homepage: [slabsframework.github.io/slabs](https://slabsframework.github.io/slabs/)
- Documentation: [slabsframework.github.io/slabs/docs](https://slabsframework.github.io/slabs/docs/)
- Framework source: [slabsframework/slabs](https://github.com/slabsframework/slabs)

## Applications

| App | Domain | Live Demo | Highlights |
| --- | --- | --- | --- |
| [`beacon/`](beacon/) | Uptime monitor & status page | [slabs-beacon.fly.dev](https://slabs-beacon.fly.dev/) | Signed-cookie Light/Dark/System theming, live SSE probe terminal, SSRF-safe `ctx.http_client()` probes, AES-256-GCM encrypted monitor credentials & heartbeat secrets, timestamped HMAC incoming webhooks with idempotency, signed URLs & cookies, optimistic offline locking (`409`), managed WebSocket war rooms with presence, `email_layout` alerts, resized PNG logos, and scheduled 60s check + 30-day pruning jobs. |
| [`campfire/`](campfire/) | Group chat | [slabs-campfire.fly.dev](https://slabs-campfire.fly.dev/) *(read-only demo)* | SSE live rooms, WebSockets with 25-second ping keepalive & online presence, FTS5 message search, emoji boosts, streaming file uploads, `email_layout` notifications, audit log, user bug reports (`ctx.incidents`), cache, and webhook bots. |
| [`fizzy/`](fizzy/) | Kanban tracker | [slabs-fizzy.fly.dev](https://slabs-fizzy.fly.dev/) *(read-only demo)* | Passwordless magic links, Bearer API tokens, multi-filter board views, native `<dialog>` card modals with Idiomorph, signed webhooks, audit log, user bug reports (`ctx.incidents`), and an auto-discovered entropy schedule. |
| [`writebook/`](writebook/) | Book publishing | [slabs-writebook.fly.dev](https://slabs-writebook.fly.dev/) *(read-only demo)* | Safe Markdown pages (`html::render_markdown`), section dividers, streaming picture uploads, SHA-256 fingerprint conflict detection, O(1) fractional ordering, revision history, and FTS5 `porter` search. |

## Run any app

Change into the app directory and run it directly:

```bash
cd beacon
mise install
slabs doctor
slabs check --no-docs --strict-explain
slabs dev
```

Each directory includes `Dockerfile`, `fly.toml`, `railway.toml`, `render.yaml`, `deploy/docker-compose.yml`, and `deploy/Caddyfile` ready to deploy from inside that folder. Read [`CONTRIBUTING.md`](CONTRIBUTING.md) before proposing a new reference app or opening a pull request.

## License and attribution

Each standalone application carries its own license file:

- Repository root documentation and configuration: MIT License ([`LICENSE`](LICENSE)).
- `beacon/`: MIT License ([`beacon/LICENSE`](beacon/LICENSE)).
- `campfire/`: MIT License ([`campfire/LICENSE`](campfire/LICENSE)).
- `fizzy/`: O'Saasy License Agreement ([`fizzy/LICENSE.md`](fizzy/LICENSE.md)).
- `writebook/`: MIT License ([`writebook/LICENSE`](writebook/LICENSE)).

`campfire`, `fizzy`, and `writebook` are inspired by open-source 37signals software and match the license of the original application. They're independent, unofficial Rust reference implementations built on Slabs. Not affiliated with, sponsored by, or endorsed by 37signals, LLC.
