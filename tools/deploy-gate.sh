#!/usr/bin/env bash
# Only a checked commit deploys (ecosystem plan §9.4). Every deploy workflow runs this before its
# first deploy step; `xtask deploy` applies the same rule itself. The same file in every repo.
#
#   bash tools/deploy-gate.sh <commit> production|preview
#
# production needs a `local-ci` success status (the full run), preview `local-ci` or
# `local-ci-quick`. Failing that on the commit, a parent with the same tree counts, so the merge
# release.sh makes on main passes, unless the commit itself failed. Unreadable statuses refuse.
set -eu
die() { echo "deploy refused: $*" >&2; exit 1; }
usage() { echo "usage: bash tools/deploy-gate.sh <commit> production|preview" >&2; exit 2; }
[ $# = 2 ] || usage
case $2 in
  production) accepted=local-ci ;;
  preview) accepted="local-ci local-ci-quick" ;;
  *) usage ;;
esac
commit=$(git rev-parse --verify -q "$1^{commit}") || die "no commit $1"
# success, failure or none, from the newest status of each accepted context (listed first).
verdict() {
  local out
  out=$(gh api "repos/{owner}/{repo}/commits/$1/statuses?per_page=100" --jq '.[] | [.context, .state] | @tsv') ||
    die "the statuses of $1 cannot be read"
  printf '%s\n' "$out" | tr -d '\r' | awk -F '\t' -v accepted="$accepted" '
    BEGIN { split(accepted, names, " "); for (i in names) want[names[i]] = 1 }
    ($1 in want) && !seen[$1]++ {
      if ($2 == "success") passed = 1
      else if ($2 == "failure" || $2 == "error") failed = 1
    }
    END { print passed ? "success" : failed ? "failure" : "none" }'
}
own=$(verdict "$commit")
case $own in
  success) echo "deploy gate: $commit passed"; exit 0 ;;
  failure) die "the checks of $commit failed" ;;
esac
tree=$(git rev-parse "$commit^{tree}")
for parent in $(git rev-list --parents -n 1 "$commit" | cut -s -d ' ' -f 2-); do
  [ "$(git rev-parse "$parent^{tree}")" = "$tree" ] || continue
  found=$(verdict "$parent")
  if [ "$found" = success ]; then
    echo "deploy gate: $commit has the tree of $parent, which passed"
    exit 0
  fi
done
die "$commit has no passing ${accepted// / or } status (push it, then run tools/local-ci.sh)"
