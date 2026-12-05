# CLAUDE.md — Sara Sync server

Guidance for Claude Code (and other agents) working in this repository.

The sync server of Sara Browser: one Rust binary (`sara-sync-server`) with SQLite. The browser
([sara-os-org/sara-browser](https://github.com/sara-os-org/sara-browser)) pins this repository by
commit. SaraOS ships it as the package `sara-sync-server`
([sara-os-org/saraos](https://github.com/sara-os-org/saraos), `packages/sara-sync-server/`).

## Change what users see, change the docs

A PR that adds a feature or changes behaviour, a command, a setting or the admin website updates
the docs in the same PR, and a saraos PR when the SaraOS docs cover it. Refactoring, build and CI
PRs need no docs.

- **This repository: the README, in four languages.** `README.md` (English, the default),
  `README.ko.md`, `README.ja.md` and `README.zh.md` change together and keep the same sections in
  the same order. Write for the person running a server: by case, in steps, short.
- **sara-os.com: the SaraOS docs.** `website/docs/<en|ko|ja|zh>/browser.html` in saraos explains
  running a sync server on SaraOS (install, HTTPS, admin website). Open that saraos PR together
  with this one, link the two PRs and merge it after this one is released to SaraOS. Follow the
  writing rules in saraos's `CLAUDE.md` (only behaviour that has shipped, names exactly as the
  program prints them, no "not yet" lines).

## Release notes

- **GitHub release** (people who install with `install.sh`): the "Release" button writes the
  notes from the titles of the PRs merged since the last tag (`--generate-notes`). Write each PR
  title as one plain line about what changed for someone running the server.
- **sara-os.com/releases/sara-sync-server/** (SaraOS users): written in saraos when it promotes
  the `sara-sync-server` package to stable, in `website/releases/<lang>/sara-sync-server.html`
  (four languages), from the user-visible PRs merged here between the tags. No CHANGELOG here.
- A release that can't be undone, such as a database schema change (0.2.0's schema can't be
  opened by 0.1.0), says so in its notes.

## Checks

```sh
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo fmt --all --check
```

CI runs these on stable Rust. Releases go through the "Release" button only
(`.github/workflows/release.yml`); don't change the version in a PR.
