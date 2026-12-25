#!/usr/bin/env bash
# Demo of compact change impact analysis on task MER-184, end to end and local only: no deployment,
# no policy activation on a real repository, no cloud writes, no publishing (uploads are off).
#
#   scripts/demo-impact.sh                  # run it; every step checks its expected outcome
#   KEEP=1 scripts/demo-impact.sh           # keep the temporary repository to explore it afterwards
#   CRANE=/path/to/crane scripts/demo-impact.sh
#   REQUIRE_NODE=1 scripts/demo-impact.sh   # fail instead of skipping the node suite (CI)
#   FLOW_REPORT=out.json scripts/demo-impact.sh   # also save what the upload would carry for the
#                                                 # DataSea Flow page ('crane flow report')
#   MARKDOWN=out.md scripts/demo-impact.sh  # also save the PR report of the clock change
#   UPDATE=1 scripts/demo-impact.sh         # rewrite tests/fixtures/impact/dashboard/flow-report.json
#
# Setup: a temporary bare "remote", a clone holding the synthetic merchant-support service
# (tests/fixtures/impact/merchant), a signed governance file with the TicketEscalation flow and a
# Restricted 'jobs' zone, and an isolated Crane trust directory (CRANE_HOME), so nothing touches
# your own keys or repositories.
# Actions: the clock change (EscalationService.canEscalate reads updatedAt instead of createdAt) as
# a candidate patch evaluated in isolation, then staged, with Why?, explain, the agent's filtered
# view, and the PR report; the innocuous button-label change as a committed range; a formatter-only
# edit; then cold and warm latency (and peak memory where GNU time exists).
# Expected: the summaries equal tests/fixtures/impact/golden/*.txt; the agent's view has no line,
# count, or evidence from the Restricted zone; the label change makes no backend claim; the
# formatting edit makes no risk claim; the checkout is untouched by the candidate patch.
# Cleanup: the temporary directory is removed on exit unless KEEP=1.

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CRANE="${CRANE:-$ROOT/target/debug/crane}"
[ -x "$CRANE" ] || [ -x "$CRANE.exe" ] || { echo "build Crane first: cargo build (or set CRANE)"; exit 2; }
DEMO="$(mktemp -d)"
cleanup() { if [ "${KEEP:-0}" = "1" ]; then echo "kept $DEMO"; else rm -rf "$DEMO"; fi; }
trap cleanup EXIT

# An isolated Crane, run as a person (agent markers removed), with uploads and alerts off
export CRANE_HOME="$DEMO/trust" CRANE_ALLOW_LOCAL_REMOTE=1 CRANE_ALERTS_DRY_RUN=1 CRANE_INGEST_URL=off CRANE_OPERATOR_URL=off
unset CLAUDECODE CLAUDE_CODE_ENTRYPOINT CODEX_SANDBOX CODEX_SANDBOX_NETWORK_DISABLED GEMINI_SESSION_ID CRANE_AGENT CRANE_TASK_ID CRANE_TRUSTED_PUBLIC_KEYS
export GIT_AUTHOR_NAME=Demo GIT_AUTHOR_EMAIL=demo@example.com GIT_COMMITTER_NAME=Demo GIT_COMMITTER_EMAIL=demo@example.com
export GIT_AUTHOR_DATE="2026-12-01T09:00:00Z" GIT_COMMITTER_DATE="2026-12-01T09:00:00Z"
mkdir -p "$CRANE_HOME"
NODE=0
command -v node >/dev/null 2>&1 && NODE=1
[ "$NODE" = "1" ] || [ "${REQUIRE_NODE:-0}" != "1" ] || { echo "REQUIRE_NODE=1 but node is not on PATH"; exit 2; }
PATCHES="$ROOT/tests/fixtures/impact/patches"

STEP=0
# Run a step: expect EXIT_CODE PATTERN -- command...; prints the output and checks both
expect() {
  local code="$1" pattern="$2"; shift 3
  STEP=$((STEP + 1))
  echo
  echo "── $STEP. $*"
  set +e; local output; output="$("$@" 2>&1)"; local actual=$?; set -e
  echo "$output" | sed 's/^/   /'
  if [ "$actual" != "$code" ] || ! grep -qE -- "$pattern" <<<"$output"; then
    echo "   ✗ expected exit $code and /$pattern/, got exit $actual"; exit 1
  fi
  echo "   ✓ exit $actual, matches /$pattern/"
}
# Check that a command's output does not contain a pattern
absent() {
  local pattern="$1"; shift 2
  STEP=$((STEP + 1))
  echo
  echo "── $STEP. $* (must not mention /$pattern/)"
  local output; output="$("$@" 2>&1)"
  if grep -qE -- "$pattern" <<<"$output"; then echo "$output" | sed 's/^/   /'; echo "   ✗ found /$pattern/"; exit 1; fi
  echo "   ✓ absent"
}
# Compare a run's summary lines (evidence ids removed) with a golden file
golden() {
  local name="$1"; shift 2
  STEP=$((STEP + 1))
  echo
  echo "── $STEP. $* (summary equals tests/fixtures/impact/golden/$name.txt)"
  "$@" | grep -E '^(Changed|Upstream|Downstream|Risk|Gap|Verify|Subject) ' | sed -E 's/  \[ev-[^]]*\]$//' > "$DEMO/$name.actual"
  if ! diff -u "$ROOT/tests/fixtures/impact/golden/$name.txt" "$DEMO/$name.actual" | sed 's/^/   /'; then echo "   ✗ the summary differs"; exit 1; fi
  sed 's/^/   /' "$DEMO/$name.actual"
  echo "   ✓ matches"
}

echo "Setting up a temporary repository in $DEMO"
git init -q --bare -b main "$DEMO/remote.git"
WORK="$DEMO/work"
git init -q -b main "$WORK"
cp -r "$ROOT/tests/fixtures/impact/merchant/." "$WORK/"
cd "$WORK"
git config core.autocrlf false
git add . && git commit -qm "merchant support service"
git remote add origin "$DEMO/remote.git" && git push -q origin main
"$CRANE" repo --https "$DEMO/remote.git" >/dev/null
"$CRANE" init >/dev/null
cp "$ROOT/tests/fixtures/impact/governance.yaml" .crane/governance.yaml
"$CRANE" governance sign >/dev/null
"$CRANE" checkpoint baseline >/dev/null
git add . && git commit -qm "governance: TicketEscalation flow, restricted jobs"

# 1. The clock change as a candidate patch: analyzed in a scratch worktree, the checkout untouched
golden sla-clock -- "$CRANE" impact --patch "$PATCHES/sla-clock.patch"
expect 0 "^$" -- git status --porcelain
# 2. The same change staged, with the groups and the PR report
git apply "$PATCHES/sla-clock.patch" && git add -A
golden sla-clock -- "$CRANE" impact --staged
expect 0 "Callers and consumers \(3\)" -- "$CRANE" impact --staged --why
FINDING="$("$CRANE" impact --staged --why | grep -oE 'f-[0-9a-f]{12}' | head -1)"
expect 0 "is called by TicketController.escalate at src/http/TicketController.ts:9" -- "$CRANE" impact explain "$FINDING"
expect 0 "### Change impact" -- sh -c "\"$CRANE\" impact --staged --markdown \"$DEMO/pr.md\" >/dev/null && cat \"$DEMO/pr.md\""
[ -z "${MARKDOWN:-}" ] || cp "$DEMO/pr.md" "$MARKDOWN"
# 3. The agent's view: the Restricted jobs zone is absent from lines, counts, and evidence
absent "EscalationWorker|src/jobs/" -- "$CRANE" impact --staged --agent --why --format json
git commit -qm "MER-184: SLA clock follows updatedAt"
# 4. The innocuous label change, committed: presentation only, no backend claim
git apply "$PATCHES/ui-label.patch" && git commit -qam "MER-184: relabel the escalate button"
golden ui-label -- "$CRANE" impact --base HEAD~1 --head HEAD
absent "EscalationService|TicketStore|Writing" -- "$CRANE" impact --base HEAD~1 --head HEAD
# 5. A formatter-only edit: no semantic change, no risk claim
sed -i.bak 's/^      <span/        <span/' src/ui/TicketCard.tsx && rm -f src/ui/TicketCard.tsx.bak
expect 0 "No semantic change detected in analyzed code" -- "$CRANE" impact --no-cache
absent "^Risk" -- "$CRANE" impact --no-cache
git checkout -q -- src/ui/TicketCard.tsx
# 6. Latency: cold (no cache) and warm (cached) on the staged clock change, and peak memory where
#    GNU time exists (printed, not asserted: machines differ)
git reset -q --soft HEAD~2 && git restore -q --staged . && git checkout -q -- src/ui && git add -A
STEP=$((STEP + 1)); echo; echo "── $STEP. latency and memory"
start=$(date +%s%N); "$CRANE" impact --staged --no-cache >/dev/null; cold=$(( ($(date +%s%N) - start) / 1000000 ))
"$CRANE" impact --staged >/dev/null
start=$(date +%s%N); "$CRANE" impact --staged >/dev/null; warm=$(( ($(date +%s%N) - start) / 1000000 ))
echo "   cold ${cold} ms · warm ${warm} ms (merchant fixture, $(git ls-files | wc -l | tr -d ' ') files)"
if [ -x /usr/bin/time ] && /usr/bin/time -v true >/dev/null 2>&1; then
  /usr/bin/time -v "$CRANE" impact --staged --no-cache 2>&1 >/dev/null | grep -E "Maximum resident" | sed 's/^\s*/   peak memory (cold): /'
else
  echo "   peak memory: NOT MEASURED (GNU time is not available here)"
fi
# 7. What the upload carries for the DataSea Flow page (a person's reports, Restricted removed)
"$CRANE" flow report --format json > "$DEMO/flow-report.json"
absent "EscalationWorker|src/jobs/" -- cat "$DEMO/flow-report.json"
[ -z "${FLOW_REPORT:-}" ] || cp "$DEMO/flow-report.json" "$FLOW_REPORT"
[ "${UPDATE:-0}" != "1" ] || cp "$DEMO/flow-report.json" "$ROOT/tests/fixtures/impact/dashboard/flow-report.json"
# 8. The DataSea functions on this upload
if [ "$NODE" = "1" ]; then
  expect 0 "# fail 0" -- env FLOW_REPORT="$DEMO/flow-report.json" node --test --test-reporter=tap "$ROOT/tests/dashboard/impact.test.js"
else
  STEP=$((STEP + 1)); echo; echo "── $STEP. NOT RUN (node is not on PATH): the DataSea impact functions"
fi

echo
echo "Demo complete: $STEP steps passed."
