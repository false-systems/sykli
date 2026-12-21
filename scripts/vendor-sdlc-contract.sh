#!/bin/sh
# Vendor the canonical SDLC contract from a false-brain checkout, or verify
# the local copy against its pin. This is the only writer of vendor/sdlc.v1/.
# Usage: scripts/vendor-sdlc-contract.sh <false-brain-checkout> <commit>
#        scripts/vendor-sdlc-contract.sh --check
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
out="$root/vendor/sdlc.v1"
pin="$root/vendor/sdlc.v1.contract"

hash_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d' ' -f1
  else
    shasum -a 256 "$1" | cut -d' ' -f1
  fi
}

files='sdlc.v1.json sdlc.v1.md sdlc.v1.vectors.json vectors.rs'
source_path() {
  case "$1" in
    vectors.rs) printf '%s' 'agent-tooling/contracts/sdlc.v1.vectors.rs' ;;
    *) printf 'agent-tooling/contracts/%s' "$1" ;;
  esac
}

check() {
  [ -f "$pin" ] || { echo "missing $pin" >&2; exit 1; }
  [ "$(sed -n '1p' "$pin")" = 'source: false-systems/false-brain' ] || {
    echo 'wrong contract source' >&2; exit 1;
  }
  sed -n '2p' "$pin" | grep -E '^commit: [0-9a-f]{40}$' >/dev/null || {
    echo 'wrong contract commit' >&2; exit 1;
  }
  expected=''
  while IFS= read -r line; do
    case "$line" in
      'sha256: '*)
        digest=${line#sha256: }
        expected_name=${digest#* }
        expected_digest=${digest%% *}
        file="$out/$expected_name"
        [ -f "$file" ] || { echo "missing $file" >&2; exit 1; }
        actual=$(hash_file "$file")
        [ "$actual" = "$expected_digest" ] || {
          echo "digest mismatch: $expected_name" >&2; exit 1;
        }
        expected="$expected $expected_name"
        ;;
    esac
  done < "$pin"
  for name in $files; do
    case " $expected " in
      *" $name "*) ;;
      *) echo "pin does not cover $name" >&2; exit 1 ;;
    esac
  done
  actual=$(find "$out" -maxdepth 1 -type f -exec basename {} \; | sort | tr '\n' ' ')
  for name in $actual; do
    case " $expected " in
      *" $name "*) ;;
      *) echo "unpinned vendored file: $name" >&2; exit 1 ;;
    esac
  done
  if find "$out" -maxdepth 1 -type l | grep . >/dev/null; then
    echo 'vendored files must not be symlinks' >&2; exit 1
  fi
  echo 'sdlc.v1 vendor pin verified'
}

if [ "${1:-}" = '--check' ]; then
  [ "$#" -eq 1 ] || { echo 'usage: scripts/vendor-sdlc-contract.sh --check' >&2; exit 2; }
  check
  exit 0
fi

[ "$#" -eq 2 ] || {
  echo 'usage: scripts/vendor-sdlc-contract.sh <false-brain-checkout> <commit>' >&2
  exit 2
}
source=$1
commit=$(git -C "$source" rev-parse --verify "$2^{commit}")
mkdir -p "$out"
{
  printf 'source: false-systems/false-brain\ncommit: %s\n' "$commit"
  for name in $files; do
    path=$(source_path "$name")
    git -C "$source" show "$commit:$path" > "$out/$name"
    printf 'sha256: %s %s\n' "$(hash_file "$out/$name")" "$name"
  done
} > "$pin.tmp"
mv "$pin.tmp" "$pin"
check
