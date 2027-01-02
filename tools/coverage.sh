#!/usr/bin/env bash
# Coverage of changed lines by the class of each path (ecosystem plan §18.2), from
# tools/repo.toml. The same file in every repo; change it in spodeian-core's shared/ folder.
#
#   bash tools/coverage.sh check               repo.toml has only known keys
#   bash tools/coverage.sh gate <lcov> <base>  lines changed since <base> meet their figure
#   bash tools/coverage.sh judged <base>       "no" if gate would have no figure to meet
#   bash tools/coverage.sh critical <base>     the diff of the critical .rs files changed since <base>
#   bash tools/coverage.sh total <lcov>        no more than a point below repo.toml's coverage
#   bash tools/coverage.sh clean <target>      removes a coverage build folder cargo cannot clean
#
# A hunk whose only change is adding "const" before "fn" needs no test: the run time is the same.
# A line that can't sensibly be tested carries "// no-cover: reason". A changed critical file that
# no test builds (wasm only, a feature off, build.rs) fails unless it says "// no-cover-file: reason"
# or has nothing to run (no function, closure or macro call: re-exports, types, constants).
# shortcut: in a file that is partly built, lines left out of the build are not judged.
set -euo pipefail
toml=tools/repo.toml
# "critical path/prefix" for every entry of [classes]; arrays may run over several lines.
classes() {
  tr -d '\r' <"$toml" | awk '
    { sub(/[ \t]*#.*/, "") }
    /^\[/ { on = ($0 == "[classes]"); next }
    !on { next }
    /=/ { name = $0; sub(/[ \t]*=.*/, "", name); sub(/^[ \t]+/, "", name) }
    { while (match($0, /"[^"]*"/)) { print name, substr($0, RSTART + 1, RLENGTH - 2); $0 = substr($0, RSTART + RLENGTH) } }'
}

# "class file" for each file named on the first column of standard input.
kinds() {
  awk -v classes="$(classes)" '
    BEGIN { n = split(classes, rows, "\n"); for (i = 1; i <= n; i++) { split(rows[i], part, " "); class[part[2]] = part[1] } }
    NF {
      kind = "standard"; best = -1
      for (p in class) if (index($1, p) == 1 && length(p) > best) { best = length(p); kind = class[p] }
      print kind, $1
    }'
}

# "file line" for each changed line that wants a test.
changed_lines() {
    # Test code is not judged, nor are lines with nothing to run, such as a lone attribute.
    git diff -U0 --no-color --no-ext-diff --src-prefix=a/ --dst-prefix=b/ "$1" -- '*.rs' |
      tr -d '\r' | awk '
      # Prints what the hunk added, unless all it did was add "const" to functions.
      function flush() {
        if (consts(now) <= consts(was) || (was now) ~ /\/\/|\/\*|"/ || bare(was) != bare(now)) printf "%s", held
        was = now = held = ""
      }
      function consts(s) { return gsub(/const[ \t]+(unsafe[ \t]+)?fn /, "", s) }
      # Ignores layout, so a signature rustfmt wraps differently still matches. Layout can change
      # what runs beside a comment or inside a string, so flush() judges hunks that hold either.
      function bare(s) {
        gsub(/[ \t]+/, " ", s)
        gsub(/const (unsafe )?fn /, "\001&", s)
        gsub(/\001const /, "", s)
        gsub(/ /, "", s)
        gsub(/,\)/, ")", s)
        return s
      }
      !/^\+/ || /^\+\+\+ / {
        if (/^-/ && !/^--- /) { was = was " " substr($0, 2); next }
        flush()
      }
      /^\+\+\+ / {
        file = substr($0, 7)
        test = file ~ /(^|\/)(tests|benches|examples)\// || file ~ /(^|\/|_)tests?\.rs$/
        next
      }
      /^@@/ { split($3, at, ","); line = substr(at[1], 2) + 0; next }
      /^\+/ {
        now = now " " substr($0, 2)
        if (!test && $0 !~ /\/\/ no-cover: ./ &&
            $0 !~ /^\+[ \t]*($|\/\/|(pub(\([a-z]+\))? )?(use|mod) )/ &&
            $0 !~ /^\+[ \t]*#!?\[[A-Za-z0-9_:]+([ \t]*\(.*\)|[ \t]*=[ \t]*"[^"]*")?\][ \t\r]*$/) held = held file " " line "\n"
        line++
      }
      END { flush() }'
}

case ${1:-} in
  # cargo cannot clean a folder that has lost its tag, and cargo-llvm-cov then counts stale results.
  clean)
    cov=$2/llvm-cov-target
    [ ! -d "$cov" ] || [ -f "$cov/CACHEDIR.TAG" ] || rm -rf "$cov"
    ;;
  check)
    tr -d '\r' <"$toml" | awk '
      { sub(/[ \t]*#.*/, "") }
      /^\[/ {
        table = $0
        if (table != "[classes]" && table != "[[gap]]") { print "unknown table " table; bad = 1 }
        next
      }
      !/=/ || /^[ \t]*["\]]/ { next } # an element of an array, or its end
      {
        key = $0; sub(/[ \t]*=.*/, "", key); sub(/^[ \t]+/, "", key)
        known = table == "" ? " kind live_client_site coverage " : \
          table == "[classes]" ? " critical standard surface experiment " : " check reason review "
        if (!index(known, " " key " ")) { print "unknown key " key " " table; bad = 1 }
      }
      END { exit bad }'
    ;;
  total)
    want=$(tr -d '\r' <"$toml" | sed -nE 's/^coverage *= *([0-9]+).*/\1/p')
    [ -n "$want" ] || exit 0
    awk -F: -v want="$want" '
      /^LF:/ { found += $2 }
      /^LH:/ { hit += $2 }
      END {
        if (!found) { print "the coverage report has no line totals"; exit 1 }
        pct = 100 * hit / found
        printf "total: %.1f%% of lines covered, repo.toml says %d%%\n", pct, want
        exit pct < want - 1
      }' "$2"
    ;;
  judged)
    if kinds <<<"$(changed_lines "$2")" | grep -qE '^(critical|standard) '; then echo yes; else echo no; fi
    ;;
  critical)
    # Read first: a git failure inside <(...) would pass as "nothing changed".
    names=$(git diff --name-only "$2" -- '*.rs')
    files=()
    while read -r kind f; do
      [ "$kind" != critical ] || files+=("$f")
    done < <(tr -d '\r' <<<"$names" | kinds)
    # With no file named, git would show every change.
    [ ${#files[@]} = 0 ] ||
      git diff --no-color --no-ext-diff --src-prefix=a/ --dst-prefix=b/ "$2" -- "${files[@]}"
    ;;
  gate)
    lcov=$2 base=$3
    changed=$(changed_lines "$base")
    [ -n "$changed" ] || exit 0
    awk -v classes="$(classes)" -v root="$(git rev-parse --show-toplevel)" '
      function kind_of(f,   p, best, kind) {
        kind = "standard"; best = -1
        for (p in class) if (index(f, p) == 1 && length(p) > best) { best = length(p); kind = class[p] }
        return kind
      }
      function excused(f,   l, found, read, runs) {
        while ((getline l < f) > 0) {
          read = 1
          if (l ~ /\/\/ no-cover-file: ./) found = 1
          gsub(/"([^"\\]|\\.)*"/, "\"\"", l) # a "//" inside a string is not a comment
          sub(/\/\/.*/, "", l)
          # A function, a closure or a macro call (which can expand to either) is code to run.
          if (l ~ /(^|[^A-Za-z0-9_])fn[ \t<(]|\||[A-Za-z_][A-Za-z0-9_]*![ \t]*[({[]/) runs = 1
        }
        close(f)
        return found || (read && !runs)
      }
      BEGIN {
        n = split(classes, rows, "\n")
        for (i = 1; i <= n; i++) { split(rows[i], part, " "); class[part[2]] = part[1] }
        need["critical"] = 90; need["standard"] = 80
      }
      NR == FNR { # the changed lines
        want[$1, $2] = 1; files[$1] = 1; next
      }
      /^SF:/ {
        path = substr($0, 4); sub(/\r$/, "", path); gsub(/\\/, "/", path); file = ""
        reports++
        for (f in files) if (tolower(path) == tolower(root "/" f) || path == f) file = f
        if (file != "") measured[file] = 1
        next
      }
      /^DA:/ && file != "" {
        split(substr($0, 4), da, ",")
        if (!((file, da[1]) in want)) next
        kind = kind_of(file)
        total[kind]++
        if (da[2] + 0 > 0) hit[kind]++
        else missed[kind] = missed[kind] "  " file ":" da[1] "\n"
      }
      END {
        for (kind in total) {
          if (!(kind in need)) continue
          pct = int(100 * hit[kind] / total[kind])
          printf "%s: %d%% of %d changed lines covered, %d%% needed\n", kind, pct, total[kind], need[kind]
          if (pct < need[kind]) { printf "%s", missed[kind]; bad = 1 }
        }
        if (!reports) { print "the coverage report is empty"; bad = 1 }
        for (f in files) {
          if (f in measured) continue
          print "not measured (no test builds it): " f
          if (kind_of(f) == "critical" && !excused(f)) { print "  critical code must be measured, or say why not"; bad = 1 }
        }
        exit bad
      }' <(printf '%s\n' "$changed") "$lcov"
    ;;
  *) echo "usage: bash tools/coverage.sh check | gate <lcov> <base> | judged <base> | critical <base> | total <lcov> | clean <target>" >&2; exit 2 ;;
esac
