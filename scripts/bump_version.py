#!/usr/bin/env python3
"""Move the crate version and everything that quotes it, from one list.

    scripts/bump_version.py <new-version>   # 0.2.3 -> 0.2.4
    scripts/bump_version.py --verify        # every doc quotes Cargo.toml's version?

`Cargo.toml`, `Cargo.lock` and the six docs in DOCS have to move together, and
this list is the only place that says so: the release step in
`.github/workflows/sync-upstream.yml` calls this script, and the manual release
procedure in `docs/deployment.md` does too, so the two cannot drift.

The rewrite matches whole version tokens only: `0.2.3` moves, but `10.2.3` and
`0.2.30` stay put.
"""
from __future__ import annotations

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent

DOCS = [
    "docs/api/API.md",
    "docs/api/endpoints.md",
    "docs/api/errors-and-backpressure.md",
    "docs/client-guide.md",
    "docs/deploy.md",
    "docs/deployment.md",
]


def token(version: str) -> "re.Pattern[str]":
    """A whole version token: matches `v0.2.3` and `:0.2.3`, not `10.2.3`."""
    return re.compile(r"(?<![\d.])" + re.escape(version) + r"(?![\d.])")


def read(rel: str) -> str:
    return (ROOT / rel).read_text(encoding="utf-8")


def write(rel: str, text: str) -> None:
    (ROOT / rel).write_text(text, encoding="utf-8")


def cargo_version() -> str:
    match = re.search(r'^version = "([^"]+)"$', read("Cargo.toml"), re.MULTILINE)
    if match is None:
        raise SystemExit('Cargo.toml has no `version = "..."` line')
    return match.group(1)


def bump(new: str) -> None:
    old = cargo_version()
    if old == new:
        raise SystemExit(f"already at {new}")

    manifest = read("Cargo.toml")
    if f'version = "{old}"' not in manifest:
        raise SystemExit(f"Cargo.toml has no version {old}")
    write("Cargo.toml", manifest.replace(f'version = "{old}"', f'version = "{new}"', 1))

    lock = read("Cargo.lock")
    block = f'name = "cfsolve"\nversion = "{old}"'
    if block not in lock:
        raise SystemExit(f"Cargo.lock has no cfsolve {old}")
    write("Cargo.lock", lock.replace(block, f'name = "cfsolve"\nversion = "{new}"', 1))

    pattern = token(old)
    moved = 0
    for rel in DOCS:
        text = read(rel)
        if not pattern.search(text):
            raise SystemExit(f"{rel} does not mention {old}")
        text, count = pattern.subn(new, text)
        write(rel, text)
        moved += count
    print(f"{old} -> {new}: Cargo.toml, Cargo.lock, {moved} doc token(s)")


def verify() -> None:
    current = cargo_version()
    pattern = token(current)
    missing = [rel for rel in DOCS if not pattern.search(read(rel))]
    if missing:
        raise SystemExit(
            f"docs do not mention Cargo.toml's version {current}: {', '.join(missing)}"
            f" (run `scripts/bump_version.py {current}`?)"
        )
    print(f"docs mention Cargo.toml's version {current}")


def main(argv: list[str]) -> int:
    if argv == ["--verify"]:
        verify()
        return 0
    if len(argv) == 1 and not argv[0].startswith("-"):
        bump(argv[0])
        return 0
    raise SystemExit(__doc__.strip())


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
