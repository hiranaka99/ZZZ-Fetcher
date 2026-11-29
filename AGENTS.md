# AGENTS.md

## Agent skills

### Issue tracker

Issues are tracked in GitHub Issues for hiranaka99/ZZZ-Fetcher, using the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

The five default triage labels, each named after its role (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: one `GLOSSARY.md` and `docs/adr/` at the repo root. See `docs/agents/domain.md`.

## Checks

Run `cargo xtask check` (or `cargo xtask check -q`) to verify formatting, Clippy with `--all-features`, and workspace tests. On Windows, running `cargo test` directly requires `__COMPAT_LAYER=RunAsInvoker` because `build.rs` embeds a `requireAdministrator` manifest; `cargo xtask check` sets it automatically. See `.github/workflows/check.yml` for the CI jobs.
