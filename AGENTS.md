# AGENTS.md

This repository contains four standalone full-stack reference applications built on [Slabs](https://github.com/slabsframework/slabs): `beacon/`, `campfire/`, `fizzy/`, and `writebook/`. Each app directory also carries its own `AGENTS.md` and bundled `.agents/skills/`.

## Framework parity rules

Follow [`.agents/skills/upgrade-reference-apps/SKILL.md`](.agents/skills/upgrade-reference-apps/SKILL.md) when upgrading all four apps to a new Slabs release.

1. **Always track the latest Slabs release.** On every new `slabsframework/slabs` release to crates.io, upgrade `slabs-framework` and `slabs-build` in `beacon/`, `campfire/`, `fizzy/`, and `writebook/`, sync `.agents/skills/` via `slabs skills sync` and `clippy.toml` guardrails, and update version references in each app's `README.md` and root `README.md`.
2. **Adopt applicable new framework features.** Do not just bump `Cargo.toml` versions: review the release changelog and update each app's slabs, jobs, layouts, and tests to use applicable new framework capabilities and idioms.
3. **Keep apps self-contained.** Never add a root Cargo workspace or shared crate across apps. Every directory must build, test, and deploy independently.
4. **Verify every modified app before committing:**

```bash
cd <app>
slabs doctor
slabs fmt --check
slabs check --no-docs --strict-explain
slabs verify ui # pass --env DEMO_MODE=true for campfire, fizzy, writebook
```

5. **Keep homepage counts in sync.** If slab or job counts change in any reference app, update the `#examples` section in `slabsframework/slabs` (`site/index.html`).
6. **Canonical links:** Homepage is `https://slabsframework.github.io/slabs/` and documentation is `https://slabsframework.github.io/slabs/docs/`.

## Public-facing copy rules

1. **Always run public-facing text through `/unslop`.** Before committing any change that adds or edits UI copy, landing pages, button labels, empty states, error messages, emails, or READMEs, read and apply [`.agents/skills/unslop/SKILL.md`](.agents/skills/unslop/SKILL.md).
2. **Keep product copy concrete and free of jargon.** State what the app does with concrete numbers or behavior, write one idea per sentence in active voice, and omit internal implementation details that do not matter to users.
