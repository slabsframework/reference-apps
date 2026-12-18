<p align="left">
  <a href="https://slabsframework.github.io/slabs/">
    <img src="https://raw.githubusercontent.com/slabsframework/slabs/main/assets/slabs-logo.svg" alt="Slabs" height="48" />
  </a>
</p>

# Reference apps

These four Rust web applications use [Slabs v0.22.1](https://github.com/slabsframework/slabs/releases/tag/v0.22.1). Each app includes its own `Cargo.toml`, `Cargo.lock`, `Dockerfile`, deployment files, `AGENTS.md`, and bundled `.agents/skills/`. Clone a single app from its standalone mirror repository, or copy its directory from this repository, to run or deploy it on its own.

- **Homepage.** [slabsframework.github.io/slabs](https://slabsframework.github.io/slabs/)
- **Documentation.** [slabsframework.github.io/slabs/docs](https://slabsframework.github.io/slabs/docs/)
- **Framework source.** [slabsframework/slabs](https://github.com/slabsframework/slabs)

## Applications

| App | Domain | Standalone repo | Live demo | Highlights |
| --- | --- | --- | --- | --- |
| [`beacon/`](beacon/) | Uptime monitor and status page | [`slabsframework/beacon`](https://github.com/slabsframework/beacon) | [status.beaconprobes.com](https://status.beaconprobes.com/) | Single-tenant status page at `/` with 30-day uptime rollups and `/services/{slug}` history pages. Runs HTTP, SMTP, MCP, and `/ping/{token}` checks with SSRF protection, confirmation retries, and 5-minute recovery debounce. Includes multi-service incidents, signed inbox updates, scheduled maintenance, live SSE logs, RSS and Statuspage JSON feeds, alert emails, signed webhooks, and bug reports. |
| [`campfire/`](campfire/) | Group chat | [`slabsframework/campfire`](https://github.com/slabsframework/campfire) | [slabs-campfire.fly.dev](https://slabs-campfire.fly.dev/), read-only demo | Live SSE rooms, WebSocket presence with 25-second ping keepalive, and FTS5 message search. Includes emoji reactions, streaming file uploads, webhook bots, email notifications, audit logs, and bug reports. |
| [`fizzy/`](fizzy/) | Kanban tracker | [`slabsframework/fizzy`](https://github.com/slabsframework/fizzy) | [slabs-fizzy.fly.dev](https://slabs-fizzy.fly.dev/), read-only demo | Passwordless 6-digit email codes, Bearer API tokens, and multi-filter board views. Uses native `<dialog>` modals with Idiomorph, signed webhooks, audit logs, bug reports, and an hourly stale-card sweep. |
| [`writebook/`](writebook/) | Book publishing | [`slabsframework/writebook`](https://github.com/slabsframework/writebook) | [slabs-writebook.fly.dev](https://slabs-writebook.fly.dev/), read-only demo | Safe Markdown rendering via `html::render_markdown`, section dividers, and streaming picture uploads. Includes SHA-256 conflict checks, O(1) fractional leaf ordering, revision history, and FTS5 `porter` search. |

[Beacon's homepage](https://beaconprobes.com/) lives in [`sites/beacon/`](sites/beacon/). [GitHub Pages](sites/README.md) publishes it separately. The app's Docker image and Cargo package include only files under `beacon/`.

## Run any app

Clone a single app from its read-only mirror repository, or change into its directory inside this checkout:

```bash
git clone https://github.com/slabsframework/beacon.git
cd beacon
mise install
slabs doctor
slabs check --no-docs --strict-explain
slabs dev
```

GitHub Actions updates each standalone mirror after CI passes on `main`. Open issues and pull requests in `slabsframework/reference-apps`.

Each directory includes `Dockerfile`, `fly.toml`, `railway.toml`, `render.yaml`, `deploy/docker-compose.yml`, and `deploy/Caddyfile` so you can deploy from inside that folder. Read [`beacon/DEPLOY.md`](beacon/DEPLOY.md) for a step-by-step production deployment guide covering Fly.io, Docker Compose and Caddy, Railway, Render, email DNS records, and Litestream backups. Read [`CONTRIBUTING.md`](CONTRIBUTING.md) before proposing a new reference app or opening a pull request.

## License and attribution

Each standalone application carries its own license file:

- Root documentation and configuration use the MIT License in [`LICENSE`](LICENSE).
- `beacon/` uses the MIT License in [`beacon/LICENSE`](beacon/LICENSE).
- `campfire/` uses the MIT License in [`campfire/LICENSE`](campfire/LICENSE).
- `fizzy/` uses the O'Saasy License Agreement in [`fizzy/LICENSE.md`](fizzy/LICENSE.md).
- `writebook/` uses the MIT License in [`writebook/LICENSE`](writebook/LICENSE).

`campfire`, `fizzy`, and `writebook` are inspired by open-source 37signals software and match the license of the original application. They are independent, unofficial Rust reference implementations built on Slabs. They are not affiliated with, sponsored by, or endorsed by 37signals, LLC.
