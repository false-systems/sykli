#!/bin/sh
# Check the receipt against the tree and contract that produced it, and
# translate sykli's staged exit codes into GitHub annotations. This script
# never exits non-zero itself: it records the code so the summary and the
# receipt artifact are still produced, and the action's gate step decides.
set -eu

binary=${SYKLI_BINARY:?SYKLI_BINARY is required}
contract=${SYKLI_CONTRACT:?SYKLI_CONTRACT is required}
receipt=${SYKLI_RECEIPT:?SYKLI_RECEIPT is required}
# The commit whose tree the receipt must be a run of; 'none' skips that check.
commit=${SYKLI_COMMIT:-HEAD}
output=${GITHUB_OUTPUT:-/dev/null}
summary=${GITHUB_STEP_SUMMARY:-/dev/null}

if [ ! -s "$receipt" ]; then
  echo "code=2" >>"$output"
  echo "::error title=sykli verify::no receipt to verify — the run produced none"
  exit 0
fi

set +e
# The live check first: `run` hashes the tree before its tasks execute, so
# only this sees a task that left a file behind. Then the commit check, which
# reads nothing from the checkout: is this receipt evidence for that commit?
result=$("$binary" verify "$receipt" --contract "$contract" --json)
code=$?
stage=checkout
if [ "$code" = 0 ] && [ "$commit" != none ]; then
  result=$("$binary" verify "$receipt" --contract "$contract" --commit "$commit" --json)
  code=$?
  stage=commit
fi
set -e
echo "code=$code" >>"$output"

printf '%s\n' "$result"
# Read the stage, never infer partial coverage from a legacy exit 4.
reason=$(printf '%s' "$result" | jq -r '.stage // "unknown"' 2>/dev/null || echo unknown)

# GitHub's default pull-request checkout is a merge commit whose second
# parent is the head; name that case exactly.
merge_checkout=false
if [ "$stage" = commit ] && [ "$code" = 3 ]; then
  head=$(git rev-parse --verify --quiet "$commit^{commit}" 2>/dev/null || true)
  second=$(git rev-parse --verify --quiet "HEAD^2" 2>/dev/null || true)
  if [ -n "$head" ] && [ "$head" = "$second" ]; then
    merge_checkout=true
  fi
fi

# Exit-code policy. Sykli's verify codes are stages: checks run in
# order and the first failing stage decides. This block is the only place the
# Action interprets them for a CI consumer — every non-zero code withholds the
# gate, and the hint names the action that clears it.
case "$code:$reason" in
  0:*)
    title="verified"
    hint="the receipt matches this tree and contract"
    level=notice
    ;;
  1:*)
    title="the work failed"
    hint="a task failed or its evidence is incomplete; see the task table below"
    level=error
    ;;
  2:*)
    title="cannot verify"
    hint="the receipt, contract, or git state is unreadable, or commit $commit is not in this checkout — this is a broken gate, not a failed one"
    level=error
    ;;
  3:commit|3:tree|3:inputs|3:"contract inputs"|3:submodules)
    title="receipt is stale"
    if [ "$merge_checkout" = true ]; then
      hint="this job checked out GitHub's merge commit, not the pull request head $commit: set actions/checkout's ref to github.event.pull_request.head.sha"
    elif [ "$stage" = commit ]; then
      hint="the receipt is not a run of commit $commit's tree: check out that commit and run the graph there"
    else
      hint="the tree or declared inputs changed after the run; a task most likely wrote a file that is neither gitignored nor declared as an output"
    fi
    level=error
    ;;
  4:selection)
    title="partial"
    hint="run the full gate before landing"
    level=error
    ;;
  3:contract|3:"contract lock"|3:lock|4:contract|4:"contract lock"|4:lock)
    title="contract drifted"
    hint="the contract no longer matches sykli.lock; run 'sykli lock' and commit the result"
    level=error
    ;;
  *)
    title="unexpected verify code $code"
    hint="this sykli binary reported a code this Action does not know"
    level=error
    ;;
esac

echo "::${level} title=sykli verify::${title} — ${hint}"
{
  echo "### sykli verify"
  echo
  echo "\`exit $code\` — **${title}**. ${hint}"
  echo
} >>"$summary"
