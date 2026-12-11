# AGENTS.md

Project instructions for agents working in this repo.

## Agent skills

### Issue tracker

Local markdown: specs and issues live as files under `.scratch/<feature-slug>/`. See `docs/agents/issue-tracker.md`.

### Triage labels

Default role strings, recorded in each issue file's `Status:` line. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: root `GLOSSARY.md` plus `docs/adr/`. See `docs/agents/domain.md`.

### Releases and upstream sync

How an image is released and how the daily upstream sync works: `docs/deployment.md`
(§镜像, §上游同步与自动发版). The per-release record — image digests and post-release
smoke — is `.scratch/release-image/map.md`. Cut a release with
`scripts/bump_version.py <version>` (Cargo.toml, Cargo.lock and the six docs that quote
the version, from one list), then tag `v<version>`; `release.yml` rejects a tag that is
not character-identical to Cargo.toml's version. Resolving an upstream sync merge by
hand: commit as `merge upstream master: <upstream-short> "<subject>"`; `git merge
--no-edit` in a worktree writes the worktree's branch name instead, so amend it.
