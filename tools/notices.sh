#!/usr/bin/env bash
# Writes the notices of the third-party crates compiled into one shipped artefact, or checks
# that the committed file is current. The same file in every repo (ecosystem plan §11.4).
#
#   bash tools/notices.sh [--check] <crate-dir> <target> <features> <output>
#
# <features> is a comma-separated list, or "default". Run it once per thing that is shipped.
# tools/notices-extra.txt, if there is one, is appended: fonts, data and other material that
# is not a crate. Needs cargo-about at the version below, which decides the exact output.
set -euo pipefail
# Globs and sorting must not follow the machine's locale, or --check fails on another one.
export LC_ALL=C
version=0.9.3
check=0
[ "${1:-}" != --check ] || { check=1; shift; }
[ $# = 4 ] || { echo "usage: bash tools/notices.sh [--check] <crate-dir> <target> <features> <output>" >&2; exit 2; }
dir=$1 target=$2 features=$3 out=$4
tools=$(cd "$(dirname "$0")" && pwd)

[ "$(cargo about --version 2>/dev/null)" = "cargo-about $version" ] ||
  { echo "notices: install cargo-about $version: cargo install cargo-about --version $version --locked --features cli" >&2; exit 1; }

flags=()
[ "$features" = default ] || flags=(--no-default-features --features "$features")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# Everything is fetched first, so cargo-about runs offline: the same files, the same output.
cargo fetch --locked --quiet
cargo about generate --offline --locked --fail -c "$tools/notices.toml" -m "$dir/Cargo.toml" \
  --target "$target" ${flags[@]+"${flags[@]}"} -o "$work/raw" "$tools/notices.hbs"
tr -d '\r' <"$work/raw" >"$work/lf"
{
  grep -v '^@dir ' "$work/lf"
  # Texts cargo-about does not collect: a crate's NOTICE file (Apache-2.0 §4(d)), and the
  # licences beside embedded fonts, such as Hack's in epaint_default_fonts.
  sed -n 's|^@dir ||p' "$work/lf" | tr '\\' '/' | sort | while IFS= read -r manifest; do
    crate=${manifest%/Cargo.toml}
    for file in "$crate"/NOTICE* "$crate"/fonts/*.txt; do
      [ -f "$file" ] || continue
      printf '\n========================================================================\n'
      printf '%s: %s\n' "${crate##*/}" "${file#"$crate"/}"
      printf '========================================================================\n'
      tr -d '\r' <"$file"
    done
  done
  [ ! -f "$tools/notices-extra.txt" ] || tr -d '\r' <"$tools/notices-extra.txt"
} >"$work/notices"

if [ $check = 1 ]; then
  tr -d '\r' <"$out" 2>/dev/null | diff -q - "$work/notices" >/dev/null ||
    { echo "notices: $out is out of date; run: bash tools/notices.sh $dir $target $features $out" >&2; exit 1; }
else
  mkdir -p "$(dirname "$out")"
  cp "$work/notices" "$out"
  echo "notices: wrote $out"
fi
