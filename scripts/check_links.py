#!/usr/bin/env python3
"""Fail on a relative Markdown link whose target does not exist.

Catches the class of typo a case-sensitive checkout makes visible but a casual
read does not: `docs/api/api.md` for `docs/api/API.md`. External URLs, pure
`#anchor` links and links that resolve outside the repo are skipped; only
repo-relative targets are checked.

Scanned: README.md, GLOSSARY.md, AGENTS.md and docs/**/*.md. Fenced code blocks
are skipped so a path inside a code sample is never mistaken for a link.
"""
from __future__ import annotations

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent

# `[text](target)`, `![alt](target)` and `[ref]: target`, the two places a
# relative path appears. A title (`"..."`) after the target is tolerated.
INLINE = re.compile(r"\]\(\s*(<[^>]*>|[^)\s]+)(?:\s+\"[^\"]*\")?\s*\)")
REFERENCE = re.compile(r"^\s*\[[^\]]+\]:\s*(\S+)", re.MULTILINE)
SCANNED = ("README.md", "GLOSSARY.md", "AGENTS.md")


def markdown_files() -> list[pathlib.Path]:
    files = [ROOT / name for name in SCANNED]
    files.extend(sorted((ROOT / "docs").rglob("*.md")))
    return [path for path in files if path.is_file()]


def targets(line: str) -> list[str]:
    return INLINE.findall(line) + REFERENCE.findall(line)


def check(path: pathlib.Path) -> list[str]:
    broken: list[str] = []
    in_fence = False
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if line.lstrip().startswith(("```", "~~~")):
            in_fence = not in_fence
            continue
        if in_fence:
            continue
        for raw in targets(line):
            target = raw.strip("<>")
            if not target or target.startswith(("#", "mailto:", "//")) or "://" in target:
                continue
            target = target.split("#", 1)[0].split("?", 1)[0]
            if not target:
                continue  # a pure anchor once the fragment is stripped
            if target.startswith("/"):
                resolved = (ROOT / target[1:]).resolve()
            else:
                resolved = (path.parent / target).resolve()
            if ROOT not in resolved.parents and resolved != ROOT:
                continue  # outside the repo: not ours to validate
            if not resolved.exists():
                broken.append(f"{path.relative_to(ROOT)}:{number}: {target}")
    return broken


def main() -> int:
    failures: list[str] = []
    for path in markdown_files():
        failures.extend(check(path))
    if failures:
        print("\n".join(failures))
        print(f"\n{len(failures)} broken relative link(s)")
        return 1
    print("relative links resolve")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
