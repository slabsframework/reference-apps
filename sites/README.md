# Beacon Probes website

The homepage uses sample data for the checkout outage. The live example and status page links open the Fly app at `beaconprobes.app`.

To build both pages, run these commands at the repository root with Node.js 20 or later.

```sh
npm ci --prefix sites --ignore-scripts
output=$(mktemp -d)
node sites/build.mjs "$output"
python3 -m http.server 8000 --bind 127.0.0.1 --directory "$output"
```

Open [the homepage](http://127.0.0.1:8000/) or [the setup guide](http://127.0.0.1:8000/deploy/). Edit [DEPLOY.md](../beacon/DEPLOY.md) to update the guide. The build copies the static files in `sites/beacon/` and renders the guide as `deploy/index.html`. The Beacon app ships separately.

[Publish Beacon homepage](../.github/workflows/beacon-site.yml) publishes that output to GitHub Pages when `sites/`, `beacon/DEPLOY.md` or the workflow changes on `main`. You can also run the workflow manually on `main`.

## Domain setup

GitHub Pages serves the homepage ([`beacon/`](beacon/)) at `beaconprobes.com`. Fly.io serves the app ([`../beacon/`](../beacon/)) at `beaconprobes.app`.

[DEPLOY.md](../beacon/DEPLOY.md) tells operators to keep the status page apart from the product's DNS, registrar account and renewal. Our hosted instance breaks that rule on purpose. `beaconprobes.app` is a separate domain, but it uses the same Cloudflare account as `beaconprobes.com`. If that Cloudflare account or its DNS fails, the website and the status page go down together. We accept that because the status page reports on the monitored services, not on `beaconprobes.com`. Moving `beaconprobes.app` to another DNS provider would remove the shared failure.

1. Attach `beaconprobes.app` to `slabs-beacon` with [Fly certificates](https://fly.io/docs/networking/custom-domain/). Point its `A` and `AAAA` records at the addresses `fly certs show beaconprobes.app --app slabs-beacon` prints, as DNS only. Wait until the certificate shows `Issued`.
2. Check `https://beaconprobes.app/health/ready`, the public status page and `/login`. Deploy the app with `SLABS_PUBLIC_URL=https://beaconprobes.app`. Check the host in `/sitemap.xml`.
3. Move heartbeat senders, JSON clients, RSS readers, status streams and health checks to `beaconprobes.app`. Users sign in again on the new host.
4. In Cloudflare, proxy `status.beaconprobes.com` and add a redirect rule. It sends every request to `https://beaconprobes.app` with the same path and query string, using status 308. A 308 keeps `POST` requests, so heartbeat pings sent to the old host still arrive. Remove `status.beaconprobes.com` from the Fly certificates once the rule works.
5. In Cloudflare, add a redirect rule for `beaconprobes.com/status` and paths below it. It sends them to `https://beaconprobes.app` with status 308. The rule runs only when the `beaconprobes.com` record is proxied. Set SSL to Full (strict) before you proxy it. [404.html](beacon/404.html) sends `/status` and old app routes to `beaconprobes.app` in the browser when that record is not proxied. We keep `beaconprobes.com` DNS only so GitHub Pages can renew its certificate. Search engines and other clients that skip JavaScript see a 404 at `/status`.

To roll back, set `SLABS_PUBLIC_URL` back to `https://status.beaconprobes.com`, turn off both redirect rules and return `status.beaconprobes.com` to DNS only with its Fly certificate.
