<p align="left">
  <a href="https://slabsframework.github.io/slabs/">
    <img src="https://raw.githubusercontent.com/slabsframework/slabs/main/assets/slabs-logo.svg" alt="Slabs" height="48" />
  </a>
</p>

# Reference Apps

These four Rust web applications use [Slabs v0.21.5](https://github.com/slabsframework/slabs/releases/tag/v0.21.5). Each app includes its own `Cargo.toml`, `Cargo.lock`, `Dockerfile`, deployment files, `AGENTS.md`, and bundled `.agents/skills/`. Copy any app directory to run or deploy it independently.

- Homepage: [slabsframework.github.io/slabs](https://slabsframework.github.io/slabs/)
- Documentation: [slabsframework.github.io/slabs/docs](https://slabsframework.github.io/slabs/docs/)
- Framework source: [slabsframework/slabs](https://github.com/slabsframework/slabs)

## Applications

| App | Domain | Live Demo | Highlights |
| --- | --- | --- | --- |
| [`beacon/`](beacon/) | Uptime monitor & status page | [beaconprobes.com](https://beaconprobes.com/) | Single-tenant status page at `/`, 30-day daily uptime rollups and `/services/{slug}` history pages, `/feed.rss` and Statuspage `/api/v2/` JSON, passwordless 6-digit email codes and `/join` invite link, HTTP, SMTP, and MCP probes with SSRF protection, failure response snippets, confirmation retries, 5-minute recovery debounce, `/ping/{token}` cron heartbeats, auto-advancing service-scoped maintenance, multi-service incident timelines with past-incident suggestions and signed inbox response links, browser-local timestamps, live SSE check log, calm `email_layout` outage and recovery alerts, signed outgoing webhooks, resized PNG logos, user bug reports (`ctx.incidents`), and asymmetric 24h/30d check pruning. |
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
