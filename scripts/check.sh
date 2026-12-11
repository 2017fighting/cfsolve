#!/usr/bin/env bash
# The repo's check suite. CI (.github/workflows/ci.yml) runs it too; run it
# locally before pushing. actionlint is skipped when it is not on PATH:
#   go install github.com/rhysd/actionlint/cmd/actionlint@v1.7.12
set -euo pipefail
cd "$(dirname "$0")/.."

cargo fmt --check
cargo run --locked --example check_api_docs --features contract
python3 scripts/bump_version.py --verify
python3 scripts/check_links.py

if command -v actionlint >/dev/null 2>&1 && actionlint -version >/dev/null 2>&1; then
  actionlint .github/workflows/*.yml
else
  echo "actionlint unavailable; skipping the workflow lint" >&2
fi
