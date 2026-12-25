#!/usr/bin/env bash
# Demo of enforceable flow contracts on task MER-184, end to end and local only: no deployment, no
# policy activation on a real repository, no cloud writes, no publishing (uploads are turned off).
#
#   scripts/demo-contracts.sh               # run it; every step checks its expected outcome
#   KEEP=1 scripts/demo-contracts.sh        # keep the temporary repository to explore it afterwards
#   CRANE=/path/to/crane scripts/demo-contracts.sh
#   UPDATE=1 scripts/demo-contracts.sh      # rewrite tests/fixtures/contracts/report.json
#   REQUIRE_NODE=1 scripts/demo-contracts.sh  # fail instead of skipping the node suite (CI)
#   FLOW_REPORT=out.json scripts/demo-contracts.sh  # also save what the upload would carry for the
#                                                   # Flows page ('crane flow report', after the gate)
#
# Setup: a temporary bare "remote", a clone holding the synthetic ticket service
# (tests/fixtures/contracts/tickets) with its TicketEscalation flow, and an isolated Crane trust
# directory (CRANE_HOME), so nothing touches your own keys or repositories. Commits use fixed names
# and dates. The EscalationEligibility contract (tests/fixtures/contracts/escalation.contract) is
# drafted, tried, diffed and approved in that temporary repository only, with the temporary key.
# Then a branch adds the MER-184 fast-track route that skips the SLA check, plus a legacy entry
# point, and the merge gate runs the way CI runs it ('verify --base main --head HEAD'): ESC-02 is a
# blocking violation with its witness path, ESC-10 an advisory one. The PR report is compared with
# the stable fixture tests/fixtures/contracts/report.json after the values that differ per run (the
# commit IDs, the repository ID, the signed store's digest) are replaced with placeholders.
# The node test suite runs when node is on PATH; without it those steps say NOT RUN.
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
# Fixed authors and dates: the same content gives the same commits up to the signed files
export GIT_AUTHOR_NAME=Demo GIT_AUTHOR_EMAIL=demo@example.com GIT_COMMITTER_NAME=Demo GIT_COMMITTER_EMAIL=demo@example.com
export GIT_AUTHOR_DATE="2026-12-01T09:00:00Z" GIT_COMMITTER_DATE="2026-12-01T09:00:00Z"
mkdir -p "$CRANE_HOME"
NODE=0
command -v node >/dev/null 2>&1 && NODE=1
[ "$NODE" = "1" ] || [ "${REQUIRE_NODE:-0}" != "1" ] || { echo "REQUIRE_NODE=1 but node is not on PATH"; exit 2; }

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
# A step that needs node: run it, or say it was not run
with_node() {
  if [ "$NODE" = "1" ]; then expect "$@"; else STEP=$((STEP + 1)); echo; echo "── $STEP. NOT RUN (node is not on PATH): ${*:4}"; fi
}
# The first value of a JSON field in a command's JSON envelope
field() {
  local name="$1"; shift
  "$CRANE" "$@" --format json | grep -oE "\"$name\": \"?[^\",}]+" | head -1 | sed -E 's/^[^:]+: "?//'
}

echo "Setting up a temporary repository in $DEMO"
git init -q --bare -b main "$DEMO/remote.git"
WORK="$DEMO/work"
git init -q -b main "$WORK"
cp -r "$ROOT/tests/fixtures/contracts/tickets/." "$WORK/"
cd "$WORK"
git config core.autocrlf false
git add . && git commit -qm "synthetic ticket service"
git remote add origin "$DEMO/remote.git" && git push -q origin main
"$CRANE" repo --https "$DEMO/remote.git" >/dev/null
"$CRANE" init >/dev/null
"$CRANE" checkpoint baseline >/dev/null
mkdir -p .crane && cp "$ROOT/tests/fixtures/contracts/governance.yaml" .crane/governance.yaml
git add . && git commit -qm "the TicketEscalation flow"
"$CRANE" governance sign >/dev/null
git add . && git commit -qm "signed flow"

expect 0 "NOT_ENABLED|nothing to enforce" -- "$CRANE" flow contract verify
expect 0 "Required check" -- "$CRANE" flow contract templates
expect 0 "saved" -- "$CRANE" flow contract add --file "$ROOT/tests/fixtures/contracts/escalation.contract"
expect 0 "preview only, no authority" -- "$CRANE" flow contract simulate EscalationEligibility --draft
with_node 0 "preview only, no authority" -- "$CRANE" flow contract simulate EscalationEligibility --draft --tests
expect 0 "To activate: crane flow contract approve EscalationEligibility --confirm cv_" -- "$CRANE" flow contract diff EscalationEligibility
VERSION="$(field policy_version flow contract diff EscalationEligibility)"
expect 0 "EscalationEligibility v1 is active" -- "$CRANE" flow contract approve EscalationEligibility --confirm "$VERSION" --reason "MER-184 escalation rules"
git add . && git commit -qm "approve EscalationEligibility $VERSION"
with_node 0 "passes" -- "$CRANE" flow contract verify --tests

# The candidate: the MER-184 fast-track route without the SLA check, and a legacy entry point
git checkout -q -b fast-track
cp -r "$ROOT/tests/fixtures/contracts/variants/alternate-route/." .
cp -r "$ROOT/tests/fixtures/contracts/variants/legacy-advisory/." .
git add . && git commit -qm "fast-track escalation route"
expect 3 "ESC-02 Required eligibility check missing \[VIOLATION static, blocking\]" -- "$CRANE" flow contract verify --base main --head HEAD --no-tests --report "$DEMO/report.json"
grep -q "ESC-10 Forbidden path to unlockLevel" < <("$CRANE" flow contract verify --base main --head HEAD --no-tests 2>&1) && echo "   ✓ ESC-10 is reported as advisory beside it"
if [ -n "${FLOW_REPORT:-}" ]; then
  "$CRANE" flow report --format json >"$FLOW_REPORT"
  echo "   saved the Flows part of the upload to $FLOW_REPORT"
fi
expect 0 "handlers.js:23 fastTrackEscalation calls unlockLevel" -- "$CRANE" flow contract explain ESC-02
expect 0 "Owner review requested" -- "$CRANE" flow contract explain ESC-02 --request-review
expect 1 "cannot be executed by an AI agent" -- env CLAUDECODE=1 "$CRANE" flow contract approve EscalationEligibility --confirm "$VERSION" --reason "self-approval"

# The PR report against the stable fixture (per-run values replaced)
STEP=$((STEP + 1)); echo; echo "── $STEP. compare the PR report with tests/fixtures/contracts/report.json"
node - "$DEMO/report.json" "$DEMO/normalized.json" <<'EOF' 2>/dev/null || python3 - "$DEMO/report.json" "$DEMO/normalized.json" <<'PY'
const fs = require("fs");
const [input, output] = process.argv.slice(2);
const report = JSON.parse(fs.readFileSync(input, "utf8"));
const revision = report.subject.revision;
let text = JSON.stringify(report, null, 2);
text = text.split(revision).join("<REVISION>").split(revision.slice(0, 12)).join("<REV>");
const value = JSON.parse(text);
value.subject.repository_id = "<REPOSITORY_ID>";
value.subject.policy_digest = "<POLICY_DIGEST>";
fs.writeFileSync(output, JSON.stringify(value, null, 2) + "\n");
EOF
import json, sys
src, dst = sys.argv[1], sys.argv[2]
report = json.load(open(src))
revision = report["subject"]["revision"]
text = json.dumps(report, indent=2, ensure_ascii=False).replace(revision, "<REVISION>").replace(revision[:12], "<REV>")
value = json.loads(text)
value["subject"]["repository_id"] = "<REPOSITORY_ID>"
value["subject"]["policy_digest"] = "<POLICY_DIGEST>"
open(dst, "w").write(json.dumps(value, indent=2, ensure_ascii=False) + "\n")
PY
FIXTURE="$ROOT/tests/fixtures/contracts/report.json"
if [ "${UPDATE:-0}" = "1" ]; then
  cp "$DEMO/normalized.json" "$FIXTURE"; echo "   ✓ wrote $FIXTURE"
elif diff -u "$FIXTURE" "$DEMO/normalized.json" | sed 's/^/   /'; then
  echo "   ✓ the PR report matches the stable fixture"
else
  echo "   ✗ the PR report differs from the stable fixture (UPDATE=1 rewrites it after review)"; exit 1
fi

# A computed lookup that may reach the write: a blocking gap that names the evidence it needs
git checkout -q -b dynamic main
cp -r "$ROOT/tests/fixtures/contracts/variants/dynamic-dispatch/." .
git add . && git commit -qm "mode table"
expect 5 "DYNAMIC_DISPATCH|evidence needed" -- "$CRANE" flow contract verify --base main --head HEAD --no-tests

echo
echo "All $STEP steps behaved as expected."
