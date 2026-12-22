#!/usr/bin/env bash
# Fail if tracked files contain an obvious live secret or a real env file.
# Deliberately cheap: this is a guardrail, not a full secret scanner.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
fail=0

# Only *.env.example may be tracked; a real .env belongs in the environment.
while IFS= read -r file; do
  case "$file" in
    *.env.example) ;;
    *)
      echo "tracked env file: $file" >&2
      fail=1
      ;;
  esac
done < <(git ls-files | grep -E '(^|/)\.env($|\.)' || true)

# Common live-key prefixes and private-key headers.
hits="$(git grep -nE -- \
  '(sk_live_[A-Za-z0-9]{10,}|sk-proj-[A-Za-z0-9_-]{20,}|gsk_[A-Za-z0-9]{20,}|lsv2_[A-Za-z0-9]{10,}|AKIA[0-9A-Z]{16}|-----BEGIN (RSA |EC |OPENSSH )?PRIVATE KEY-----)' \
  -- . || true)"
if [ -n "$hits" ]; then
  echo "possible committed secret:" >&2
  echo "$hits" >&2
  fail=1
fi

if [ "$fail" -ne 0 ]; then
  exit 1
fi
echo "no obvious secrets in tracked files"
