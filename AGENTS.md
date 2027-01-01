# AGENTS.md

## Agent skills

### Issue tracker

Issues are tracked in GitHub Issues for hiranaka99/ZZZ-Fetcher, using the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

The five default triage labels, each named after its role (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: one `GLOSSARY.md` and `docs/adr/` at the repo root. See `docs/agents/domain.md`.

## Zenless Companion compatibility

Fetcher's output is read by [zenless-companion](https://github.com/hiranaka99/zenless-companion), the same owner's web app. They are released separately, so players run any mix of old and new versions. Check the other repo before you change:

- the exported JSON, including `accountData` ([format](docs/reference.md#account-data-in-the-export))
- Live Import: messages, allowed origins, port or protocol ([contract](docs/live-import-contract.md))
- IDs, names or export rules in `assets/`, which come from a pinned optimizer commit ([refresh steps](assets/README.md))
- text or docs that describe what the optimizer does
- `fetcher-capture`, `fetcher-core`, `fetcher-export`, `fetcher-history` or `vendor/pktmon`, which Companion for Windows builds from a pinned commit of this repository ([ADR 0008](docs/adr/0008-keep-fetcher-portable.md)). It keeps working until the pin moves, so a capture or decoding fix or new game data only reaches it once Companion updates the pin and releases

**Where to look:** `C:\Coding\zenless-companion` is a checkout shared by other sessions. Don't edit it or switch its branch. Run `git fetch origin` there and read `origin/master`. If it is missing, use GitHub.

- `libs/zzz/db/src/lib/liveImport/schema.ts` validates Live Import messages. `examples/` beside it holds copies of `contracts/live-import/v1/examples`.
- `libs/zzz/db/src/Database` imports files and stores the data. `apps/zzz-frontend/src/app/liveImport*` is the client.
- `docs/live-import.md` is its guide for players.

**Keep every mix working:**

- Both sides reject unknown fields and message types in Live Import, so adding even an optional one breaks released optimizers. Negotiate it, as `account-data` does in `hello.serverVersion`. Only `account_data.data` may gain fields freely.
- In the JSON, add optional fields only. Don't rename, remove or change the meaning of existing ones.
- The contract here is the source of truth. Change its text, schema, examples and Rust types together, and copy changed examples to the optimizer.

If a change needs work in the optimizer, say so and offer to do it there too. In the final report, say what you checked in the optimizer and which versions work together. Release the side that must accept the new data first, unless older versions already ignore it.

## Checks

Run `cargo xtask check` (or `cargo xtask check -q`) to verify formatting, Clippy with `--all-features`, and workspace tests. On Windows, running `cargo test` directly requires `__COMPAT_LAYER=RunAsInvoker` because `build.rs` embeds a `requireAdministrator` manifest; `cargo xtask check` sets it automatically. See `.github/workflows/check.yml` for the CI jobs.
