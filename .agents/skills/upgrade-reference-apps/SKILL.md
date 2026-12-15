---
name: upgrade-reference-apps
description: Upgrade all four standalone Slabs reference apps (beacon, campfire, fizzy, writebook) in parallel to a target Slabs release, adopting new framework idioms and verifying each app end to end. Use when upgrading reference-apps to a new Slabs version, syncing apps after a slabs release, or auditing framework parity across beacon, campfire, fizzy, and writebook.
---

# Upgrade Slabs reference apps

Bring `beacon/`, `campfire/`, `fizzy/`, and `writebook/` onto a target Slabs release in parallel while keeping every app self-contained and verified.

## Steps

1. **Read the release diff first.** Inspect the target release in `slabsframework/slabs` (`CHANGELOG.md` and release commits since the version in root `README.md`). Write a short checklist of breaking changes, new framework APIs to adopt, app-local helpers now superseded, and `clippy.toml` or env-var changes.
2. **Fan out four parallel workers.** Launch one subagent per app (`beacon/`, `campfire/`, `fizzy/`, `writebook/`). Give each worker the target version and the Step 1 checklist, and restrict each worker to its own directory so edits never collide.
3. **Run the per-app upgrade checklist (each worker):**
   1. Bump `slabs-framework` and `slabs-build` in `<app>/Cargo.toml` and refresh `<app>/Cargo.lock`.
   2. Run `slabs skills sync` inside `<app>/` and sync `clippy.toml` guardrails.
   3. Adopt applicable new framework idioms from Step 1 and delete superseded app-local helpers. Never create a root Cargo workspace or shared crate across apps.
      - When replacing workflow tests, classify the failure mode first. Webhook retries and competing writers stay on Rung 3 even inside one transaction. Map each removed property and reachable outcome to a named replacement. Keep production-backed Stateright exploration, SQLite conformance, and existing race tests together. Update any required CI test names in the same change.
   4. Update version references in `<app>/README.md`, `<app>/AGENTS.md`, `.env.example`, `fly.toml`, and `railway.toml` where affected.
   5. Run `slabs db migrate` if a migration was added so `<app>/schema.sql` stays current.
   6. Verify inside `<app>/` and confirm every command passes:
      ```bash
      slabs doctor
      slabs fmt --check
      slabs check --no-docs --strict-explain
      cargo test
      slabs verify ui # pass --env DEMO_MODE=true for campfire, fizzy, writebook
      ```
   7. Note any bug or invariant discovered during the upgrade that may belong upstream in `slabsframework/slabs`.
4. **Finish root and cross-repo sync (parent agent).**
   - Update the Slabs version in root `README.md`.
   - Run any added or edited public-facing copy through `.agents/skills/unslop/SKILL.md`.
   - If slab or job counts changed in any app, update or flag the `#examples` counts in `slabsframework/slabs` (`site/index.html`).
   - Review removed workflow tests against each worker’s replacement list. Report gaps in the release summary even if the remaining suite passes.
   - Collect any upstream candidates against the scope gate in `slabsframework/slabs` `AGENTS.md`.
5. **Report results.** Return a four-row table (`beacon`, `campfire`, `fizzy`, `writebook`) with adopted idioms, verification results, and any upstream follow-ups.

## Completion criterion

All four apps build and pass `slabs doctor`, `slabs fmt --check`, `slabs check --no-docs --strict-explain`, `cargo test`, and `slabs verify ui`, root `README.md` matches the target version, and any `site/index.html` count drift or upstream candidates are explicitly reported.
