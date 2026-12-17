# Beacon Probes website

The homepage uses sample data for the checkout outage. The live example and status page links open the Fly app.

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

1. Attach `status.beaconprobes.com` to `slabs-beacon` with [Fly certificates](https://fly.io/docs/networking/custom-domain/). Add the DNS records Fly reports for `status`. Keep the apex on Fly until HTTPS works on the subdomain.
2. Check `https://status.beaconprobes.com/health/ready`, the public status page and `/login`. Deploy the app with `SLABS_PUBLIC_URL=https://status.beaconprobes.com`. Check the host in `/sitemap.xml` before moving the apex.
3. Move heartbeat senders, JSON clients, RSS readers, status streams and health checks to the app host. Pages cannot forward POSTs or serve the old API. [404.html](beacon/404.html) forwards known browser routes and preserves signed query strings for old email links. Users sign in again on the new host. [sw.js](beacon/sw.js) retires the old app worker at the apex.
4. Choose GitHub Actions in [Pages settings](https://github.com/slabsframework/reference-apps/settings/pages). Check the published page before assigning `beaconprobes.com` there. GitHub ignores a CNAME file for Actions deployments.
5. Replace the apex web records with [GitHub Pages A and AAAA records](https://docs.github.com/en/pages/configuring-a-custom-domain-for-your-github-pages-site/managing-a-custom-domain-for-your-github-pages-site#configuring-an-apex-domain). Keep mail, verification and subdomain records intact. Enable HTTPS enforcement once GitHub issues the certificate.

To roll back the website, restore the previous apex web records while the apex certificate on Fly remains valid. Keep the app subdomain active for links already sent.
