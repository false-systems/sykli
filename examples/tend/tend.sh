#!/bin/sh
# tend: prove and review the open pull requests of some repositories, each in
# a worktree of its own, and say what each one still needs. It pushes nothing
# and lands nothing. One pass, then it exits: start it by hand or from launchd
# (README.md beside this file).
#
#   tend.sh REPOSITORY...          each a clone with an `origin` on GitHub
#   tend.sh                        the clones listed in $TEND_REPOS_FILE
#
# Exit codes: 0 every open pull request was judged, now or in an earlier
# pass; 4 partial: one was left for the next pass, passed over or could not
# be read, and its line says which; 1 it could not run; 2 wrong usage;
# 75 another pass is running.
set -u

here=$(cd "$(dirname "$0")" && pwd -P)
contract="$here/tend.json"
state="${TEND_STATE_DIR:-${XDG_STATE_HOME:-$HOME/.local/state}/sykli-tend}"
worktrees="${TEND_WORKTREES:-$state/worktrees}"
repos_file="${TEND_REPOS_FILE:-${XDG_CONFIG_HOME:-$HOME/.config}/sykli-tend/repos}"
# How many pull requests one pass proves and reviews. A proof can take a
# quarter of an hour and a review starts an agent, so the default is small.
max="${TEND_MAX:-2}"
drafts="${TEND_DRAFTS:-0}"

say() { printf '%s\n' "$*"; }
fail() { printf 'tend: %s\n' "$*" >&2; exit 1; }

case "$max" in '' | *[!0-9]*) printf 'tend: TEND_MAX is a number\n' >&2; exit 2 ;; esac
for tool in git gh jq sykli toimija; do
  command -v "$tool" >/dev/null 2>&1 || fail "$tool is not on PATH"
done
[ -f "$contract" ] || fail "no contract at $contract"

if [ "$#" -eq 0 ]; then
  [ -f "$repos_file" ] || { printf 'tend: name repositories, or list them in %s\n' "$repos_file" >&2; exit 2; }
  # One absolute path a line; blank lines and lines that start with # are skipped.
  set --
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in '' | '#'*) continue ;; esac
    set -- "$@" "$line"
  done < "$repos_file"
  [ "$#" -gt 0 ] || { printf 'tend: %s names no repository\n' "$repos_file" >&2; exit 2; }
fi

mkdir -p "$state" "$worktrees" || fail "cannot make $state"
# One pass at a time. The lock is a directory holding the pass's process id;
# a lock whose process is gone is taken over.
lock="$state/lock"
if ! mkdir "$lock" 2>/dev/null; then
  holder=$(cat "$lock/pid" 2>/dev/null || true)
  if [ -n "$holder" ] && kill -0 "$holder" 2>/dev/null; then
    say "tend: another pass is running (pid $holder)"
    exit 75
  fi
  rm -rf "$lock" && mkdir "$lock" || fail "cannot take $lock"
fi
echo "$$" > "$lock/pid"
trap 'rm -rf "$lock"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

partial=0
left=$max
report="$state/report.new"
: > "$report"
line() { say "$*"; say "$*" >> "$report"; }

# A branch name as a file name: its letters, digits, dots, dashes and
# underscores, and a digest of the whole name, so that `fix/x` and `fix_x`
# never share a worktree or a judgement.
safe() {
  printf '%s-%s' "$(printf '%s' "$1" | tr -c 'A-Za-z0-9._-' '_')" \
    "$(printf '%s' "$1" | git hash-object --stdin | cut -c1-8)"
}

tend_one() { # repo name default number branch
  repo=$1 name=$2 default=$3 number=$4 branch=$5
  head=$(git -C "$repo" rev-parse --verify --quiet "refs/remotes/origin/$branch") || {
    line "$name#$number  $branch: origin has no such branch here; not judged"
    partial=1
    return
  }
  base=$(git -C "$repo" rev-parse "refs/remotes/origin/$default")
  key="$state/done/$name/$(safe "$branch")"
  tried="$state/tried/$name/$(safe "$branch")"
  if [ -f "$key" ] && [ "$(sed -n 1p "$key")" = "$head $base" ]; then
    line "$name#$number  $branch: $(sed -n 2p "$key") (as judged before; nothing moved)"
    return
  fi
  # Someone at work on the branch moves it; judge it when they are done.
  if toimija sessions --json 2>/dev/null \
    | jq -e --arg b "$branch" '[.sessions[]?, .elsewhere[]? | select(.branch == $b)] | length > 0' >/dev/null; then
    line "$name#$number  $branch: a session is working on it; passed over"
    partial=1
    return
  fi
  if [ "$left" -le 0 ]; then
    line "$name#$number  $branch: not judged this pass (TEND_MAX=$max)"
    partial=1
    return
  fi

  tree="$worktrees/$name-$(safe "$branch")"
  local_branch="tend/$branch"
  if [ -e "$tree" ]; then
    # The worktree is this script's own. Anything left in it is a pass that
    # was cut short, never work to keep; still, say so instead of removing it.
    if [ -n "$(git -C "$tree" status --porcelain 2>/dev/null)" ]; then
      line "$name#$number  $branch: $tree has uncommitted files; not judged"
      partial=1
      return
    fi
    git -C "$tree" merge --abort 2>/dev/null
    git -C "$tree" checkout -q -B "$local_branch" "$head" || { line "$name#$number  $branch: cannot check out in $tree"; partial=1; return; }
  else
    git -C "$repo" worktree add -q -B "$local_branch" "$tree" "$head" 2>/dev/null \
      || { line "$name#$number  $branch: cannot make a worktree at $tree"; partial=1; return; }
  fi
  # A review is of a commit with nothing beside it, and toimija keeps its
  # session marker in the worktree while the reviewer runs.
  if ! git -C "$tree" check-ignore -q .toimija/sessions/x; then
    line "$name#$number  $branch: .toimija/ is not ignored in $name, so no review can happen; add '/.toimija/*' to its .gitignore"
    partial=1
    return
  fi

  # What would land is the branch with the default branch in it.
  mkdir -p "$tree/.sykli"
  if ! git -C "$tree" merge -q --no-edit "$base" > "$tree/.sykli/tend-merge.log" 2>&1; then
    conflicts=$(git -C "$tree" diff --name-only --diff-filter=U | tr '\n' ' ' | sed 's/ $//')
    if [ -z "$conflicts" ]; then
      # Not a conflict: the merge could not be made at all. Nothing is
      # remembered, so the next pass tries again.
      git -C "$tree" merge --abort 2>/dev/null
      line "$name#$number  $branch: cannot merge $default in; see $tree/.sykli/tend-merge.log"
      partial=1
      return
    fi
    if [ "$conflicts" = "sykli.lock" ]; then
      # Both sides pinned a contract. The lock is derived, so pin again:
      # every contract either side's lock names and the merge still has.
      pins=$( { git -C "$tree" show :2:sykli.lock; git -C "$tree" show :3:sykli.lock; } 2>/dev/null \
        | jq -r '.contracts | keys[]' | sort -u)
      git -C "$tree" checkout -q --theirs sykli.lock
      # One name a line: a contract's name may hold spaces.
      while IFS= read -r pinned; do
        [ -n "$pinned" ] && [ -f "$tree/$pinned" ] || continue
        (cd "$tree" && sykli lock "$pinned" >/dev/null) || { conflicts="sykli.lock (cannot pin $pinned again)"; break; }
      done <<PINS
$pins
PINS
    fi
    if [ "$conflicts" = "sykli.lock" ]; then
      git -C "$tree" add sykli.lock && git -C "$tree" commit -q --no-edit
    else
      git -C "$tree" merge --abort 2>/dev/null
      verdict="conflicts with $default in: $conflicts"
      line "$name#$number  $branch: $verdict"
      mkdir -p "$(dirname "$key")" && printf '%s\n%s\n' "$head $base" "$verdict" > "$key"
      return
    fi
  fi

  # Only a proof and a review count against the pass's limit: the checks
  # above cost nothing.
  left=$((left - 1))
  (cd "$tree" && sykli run "$contract" --json > .sykli/tend.json 2> .sykli/tend.log)
  ran=$?
  row=$(cd "$tree" && sykli status --json 2>/dev/null \
    | jq -c --arg b "$local_branch" '.branches[] | select(.branch == $b)')
  if [ -z "$row" ]; then
    line "$name#$number  $branch: sykli could not say where it stands (run exit $ran); see $tree/.sykli/tend.log"
    partial=1
    # It used one of the pass's turns: the others go first next time.
    mkdir -p "$(dirname "$tried")" && date +%s > "$tried"
    return
  fi
  proof=$(printf '%s' "$row" | jq -r .proof)
  review=$(printf '%s' "$row" | jq -r .review)
  person=$(printf '%s' "$row" | jq -r .land.approval)
  merged=$(git -C "$tree" rev-parse HEAD)
  if [ "$merged" = "$head" ]; then holds="holds $default"; else holds="needs $default merged in (judged as merged, locally)"; fi
  verdict="proof $proof, review $review, person $person; $holds"
  case "$proof $review" in
    "proven fine" | "proven look") ;;
    *) verdict="$verdict; log: $tree/.sykli/tend.log" ;;
  esac
  # Remembered only when it is a judgement: the checks failed, or they
  # passed and a reviewer gave a verdict. Checks that could not run, or a
  # review that did not happen (no reviewer, not signed in, out of time), are
  # tried again next pass.
  case "$proof $review" in
    "failed "* | "proven fine" | "proven look" | "proven blocking")
      line "$name#$number  $branch: $verdict"
      mkdir -p "$(dirname "$key")" && printf '%s\n%s\n' "$head $base" "$verdict" > "$key"
      rm -f "$tried"
      ;;
    *)
      line "$name#$number  $branch: $verdict; not a judgement (run exit $ran), to be tried again"
      partial=1
      # When it was tried, so that the next pass takes the others first.
      mkdir -p "$(dirname "$tried")" && date +%s > "$tried"
      ;;
  esac
}

# First every repository's open pull requests, then the judging, oldest
# attempt first and never tried before all, across the repositories: a pull
# request whose review cannot happen (the reviewer is not signed in, say)
# must not use up every pass's allowance while the others, in this
# repository or the next, wait.
tab=$(printf '\t')
queue="$state/queue.new"
: > "$queue"
for repo in "$@"; do
  top=$(git -C "$repo" rev-parse --path-format=absolute --show-toplevel 2>/dev/null) || {
    line "$repo: not a git repository; passed over"
    partial=1
    continue
  }
  name=$(basename "$top")
  if ! git -C "$top" fetch -q origin 2>/dev/null; then
    line "$name: cannot fetch origin; passed over"
    partial=1
    continue
  fi
  default=$(git -C "$top" symbolic-ref -q --short refs/remotes/origin/HEAD 2>/dev/null | sed 's|^origin/||')
  [ -n "$default" ] || default=main
  pulls=$(cd "$top" && gh pr list --state open --limit 100 --json number,headRefName,isDraft,isCrossRepository 2>/dev/null) || {
    line "$name: cannot list pull requests (gh); passed over"
    partial=1
    continue
  }
  # gh was asked for at most 100. That many back means there may be more.
  if [ "$(printf '%s' "$pulls" | jq length)" -ge 100 ]; then
    line "$name: 100 or more open pull requests; only the first 100 were looked at"
    partial=1
  fi
  if [ "$drafts" = 1 ]; then pick='.'; else pick='select(.isDraft | not)'; fi
  list=$(printf '%s' "$pulls" | jq -r ".[] | select(.isCrossRepository | not) | $pick | \"\(.number) \(.headRefName)\"")
  if [ -z "$list" ]; then
    line "$name: no open pull request to judge"
    continue
  fi
  while read -r number branch; do
    [ -n "$number" ] || continue
    when=$(cat "$state/tried/$name/$(safe "$branch")" 2>/dev/null || echo 0)
    printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$when" "$top" "$name" "$default" "$number" "$branch" >> "$queue"
  done <<EOF
$list
EOF
done

# Read the queue on another descriptor: the loop must change this shell's
# counters, and the commands inside must not eat the queue from stdin.
sort -t "$tab" -k1,1n -k3,3 -k5,5n "$queue" > "$queue.sorted" \
  || fail "cannot order the queue in $state; nothing was judged"
while IFS="$tab" read -r when top name default number branch <&3; do
  [ -n "$number" ] || continue
  cd "$top" || continue
  tend_one "$top" "$name" "$default" "$number" "$branch" < /dev/null
done 3< "$queue.sorted"
rm -f "$queue" "$queue.sorted"

mv "$report" "$state/report"
[ "$partial" -eq 0 ] || exit 4
