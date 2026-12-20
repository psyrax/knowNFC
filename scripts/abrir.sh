#!/usr/bin/env bash
set -euo pipefail

repo="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
bin="$repo/target/release/know-nfc"

if [[ ! -x "$bin" ]] || [[ -n "$(find "$repo/src" -type f -newer "$bin" -print -quit)" ]]; then
  if ! command -v cargo >/dev/null && [[ -x "$HOME/.cargo/bin/cargo" ]]; then
    export PATH="$HOME/.cargo/bin:$PATH"
  fi
  if ! command -v cargo >/dev/null; then
    echo "Falta Cargo. Ejecuta: bash \"$repo/scripts/setup-linux.sh\"" >&2
    exit 1
  fi
  (cd -- "$repo" && cargo build --release --target-dir "$repo/target")
fi

exec "$bin" "$@"
