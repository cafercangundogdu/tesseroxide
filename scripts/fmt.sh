#!/usr/bin/env bash
# Formats every source file in the repository; with --check it only reports what would change.
#   Rust        cargo fmt (workspace and fuzz/)
#   shell       shfmt, settings in .editorconfig
#   Python      ruff format, default settings
#   C and C++   clang-format, settings in .clang-format
# shfmt, ruff and clang-format run through pipx at the versions below, so only pipx has to be
# installed. CI runs this script with --check.
set -euo pipefail
cd "$(dirname "$0")/.."

SHFMT=shfmt-py==4.2.0
RUFF=ruff==0.17.6
CLANG_FORMAT=clang-format==23.1.5

if [ "${1:-}" = "--check" ]; then
  cargo fmt --all --check
  (cd fuzz && cargo fmt --check)
  git ls-files -z '*.sh' | xargs -0 pipx run --spec "$SHFMT" shfmt -d
  git ls-files -z '*.py' | xargs -0 pipx run --spec "$RUFF" ruff format --check
  git ls-files -z '*.c' '*.cpp' '*.h' | xargs -0 pipx run --spec "$CLANG_FORMAT" clang-format --dry-run --Werror
else
  cargo fmt --all
  (cd fuzz && cargo fmt)
  git ls-files -z '*.sh' | xargs -0 pipx run --spec "$SHFMT" shfmt -w
  git ls-files -z '*.py' | xargs -0 pipx run --spec "$RUFF" ruff format
  git ls-files -z '*.c' '*.cpp' '*.h' | xargs -0 pipx run --spec "$CLANG_FORMAT" clang-format -i
fi
