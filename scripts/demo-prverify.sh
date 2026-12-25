#!/usr/bin/env bash
# Demo of PR verification ("Landscape / Verification") on task MER-184, end to end and local only:
# no deployment, no GitHub App installation, no live branch protection, no cloud writes, no
# publishing (the App publishes to a local artifact folder, which never counts as a published check).
#
#   scripts/demo-prverify.sh                 # run it; every step checks its expected outcome
#   KEEP=1 scripts/demo-prverify.sh          # keep the temporary repository and App state
#   CRANE=/path/to/crane scripts/demo-prverify.sh
#   UPDATE=1 scripts/demo-prverify.sh        # rewrite tests/fixtures/prverify/golden/*
#   REQUIRE_NODE=1 scripts/demo-prverify.sh  # fail instead of skipping without node (CI)
#   OUT_DIR=dir scripts/demo-prverify.sh     # keep the reports (JSON, Markdown, status upload)
#
# Setup: a temporary bare "remote" standing in for GitHub, a clone with the synthetic ticket service
# (tests/fixtures/contracts/tickets plus tests/fixtures/prverify), an isolated Crane trust directory
# (CRANE_HOME), and an isolated App state (CRANE_PRVERIFY_STATE). An owner protects the SLA rule
# (selection ELIGIBILITY), signs the TicketEscalation Flow and its contract, and signs a session
# policy. An agent session for MER-184 (scope src/ui/**) changes the button label and is denied
# when it tries the SLA rule. A person then commits the SLA change in the same branch.
# Actions: revision 1 is verified from the CLI (CHANGES REQUIRED: outside the task scope, protected
# code, a failed required test), its report is rendered, attested and verified offline, and a
# tampered copy is caught. The App replays redacted webhook deliveries through the same path as
# live ones: open → duplicate delivery → rerun evaluated but not yet published → force push of the
# corrected revision → the old result arrives last and is kept in history unpublished → the
# corrected revision is VERIFIED → explicit rerun → a second PR sharing the head into another branch
# → a merge-queue candidate → closure; a forged signature and a repository that has not enabled the
# feature are refused. Cleanup: the temporary directory is removed on exit unless KEEP=1.

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CRANE="${CRANE:-$ROOT/target/debug/crane}"
[ -x "$CRANE" ] || [ -x "$CRANE.exe" ] || { echo "build Crane first: cargo build (or set CRANE)"; exit 2; }
DEMO="$(mktemp -d)"
cleanup() { if [ "${KEEP:-0}" = "1" ]; then echo "kept $DEMO"; else rm -rf "$DEMO"; fi; }
trap cleanup EXIT

export CRANE_HOME="$DEMO/trust" CRANE_PRVERIFY_STATE="$DEMO/app" CRANE_ALLOW_LOCAL_REMOTE=1 CRANE_ALERTS_DRY_RUN=1 CRANE_INGEST_URL=off CRANE_OPERATOR_URL=off
unset CLAUDECODE CLAUDE_CODE_ENTRYPOINT CODEX_SANDBOX CODEX_SANDBOX_NETWORK_DISABLED GEMINI_SESSION_ID CRANE_AGENT CRANE_TASK_ID CRANE_SESSION CRANE_TRUSTED_PUBLIC_KEYS
export GIT_AUTHOR_NAME=Demo GIT_AUTHOR_EMAIL=demo@example.com GIT_COMMITTER_NAME=Demo GIT_COMMITTER_EMAIL=demo@example.com
export GIT_AUTHOR_DATE="2026-12-01T09:00:00Z" GIT_COMMITTER_DATE="2026-12-01T09:00:00Z"
mkdir -p "$CRANE_HOME"
PYTHON=python3; "$PYTHON" -c 1 2>/dev/null || PYTHON=python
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
# The agent's hook, as Claude Code calls it: hook EVENT CALL_ID TOOL TOOL_INPUT_JSON
hook() {
  printf '{"session_id":"claude-1","tool_use_id":"%s","cwd":"%s","tool_name":"%s","tool_input":%s,"tool_response":{"success":true}}' "$2" "$NATIVE" "$3" "$4" \
    | CLAUDECODE=1 "$CRANE" agent hook --event "$1" --profile claude
}
edit_json() { printf '{"file_path":"%s","old_string":"%s","new_string":"%s"}' "$NATIVE/$1" "$2" "$3"; }
pending_op() { "$CRANE" session approvals --format json | grep -oE '"op": "op_[0-9a-f]+"' | tail -1 | grep -oE 'op_[0-9a-f]+'; }
# Fill an event template and replay it through the App
event() {
  sed -e "s/{{BASE}}/$BASE/g" -e "s/{{HEAD1}}/$HEAD1/g" -e "s/{{HEAD2}}/${HEAD2:-0000000000000000000000000000000000000000}/g" \
      -e "s/{{RELEASE}}/${RELEASE:-0000000000000000000000000000000000000000}/g" -e "s/{{GROUP}}/${GROUP:-0000000000000000000000000000000000000000}/g" \
      "$ROOT/tests/fixtures/prverify/events/$1" > "$DEMO/events/$1"
  echo "$DEMO/events/$1"
}
# Normalize a report or summary: per-run values replaced with placeholders
normalize() {
  "$PYTHON" - "$1" "$2" "$BASE" "$HEAD1" "${HEAD2:-none}" <<'PY'
import re, sys
src, dst, base, head1, head2 = sys.argv[1:6]
text = open(src, encoding="utf-8").read()
for value, name in ((base, "BASE"), (head1, "HEAD1"), (head2, "HEAD2")):
    if len(value) == 40:
        text = text.replace(value, "<" + name + ">").replace(value[:4] + "…", "<" + name[:4] + ">…")
text = re.sub(r"\b[0-9a-f]{40}\b", "<SHA>", text)
text = re.sub(r"\b(f|sub|vr|ses|cv|pv|sel|op)(\\?)_[0-9a-f]{6,}", lambda m: m.group(1) + m.group(2) + "_X", text)
text = re.sub(r"protected selection [A-Z0-9]{6,}", "protected selection SEL", text)
text = re.sub(r"\bir-[0-9a-f]+", "ir-X", text)
text = re.sub(r"crane-pr-verifier/[0-9][0-9.]*", "crane-pr-verifier/X", text)
text = re.sub(r"sha256-[0-9a-f]+", "sha256-X", text)
text = re.sub(r"(governance|_X):[0-9a-f]{8,}", r"\1:X", text)
text = re.sub(r"\b[0-9a-f]{4}…", "<abbr>…", text)
text = re.sub(r'"(repository_id|evaluated_at|issuer|signature|report_digest)": ("[^"]*"|\d+)', r'"\1": "X"', text)
text = re.sub(r"\b[0-9a-f]{64,}\b", "<KEY>", text)
open(dst, "w", encoding="utf-8", newline="\n").write(text)
PY
}
golden() {
  local name="$1" file="$2" fixture="$ROOT/tests/fixtures/prverify/golden/$1"
  normalize "$file" "$DEMO/$name.normalized"
  STEP=$((STEP + 1)); echo; echo "── $STEP. compare with tests/fixtures/prverify/golden/$name"
  if [ "${UPDATE:-0}" = "1" ]; then cp "$DEMO/$name.normalized" "$fixture"; echo "   ✓ wrote $fixture"
  elif diff -u "$fixture" "$DEMO/$name.normalized" | sed 's/^/   /'; then echo "   ✓ matches the golden file"
  else echo "   ✗ differs from the golden file (UPDATE=1 rewrites it after review)"; exit 1; fi
}

echo "── setup in $DEMO"
git init -q --bare -b main "$DEMO/remote.git"
WORK="$DEMO/work"
git init -q -b main "$WORK"
cp -r "$ROOT/tests/fixtures/contracts/tickets/." "$WORK/"
mkdir -p "$WORK/src/ui" "$DEMO/events" && cp "$ROOT/tests/fixtures/prverify/ui/escalateButton.js" "$WORK/src/ui/"
cd "$WORK"
NATIVE="$(cygpath -m "$WORK" 2>/dev/null || echo "$WORK")"
git config core.autocrlf false
git add . && git commit -qm "synthetic ticket service" && git remote add origin "$DEMO/remote.git" && git push -q origin main
"$CRANE" repo --https "$DEMO/remote.git" >/dev/null && "$CRANE" init >/dev/null && "$CRANE" checkpoint baseline >/dev/null
"$CRANE" protect src/tickets/checks.js start-line 21 end-line 26 name ELIGIBILITY context "MER-184: the SLA counts from the ticket's creation" >/dev/null
mkdir -p .crane && cp "$ROOT/tests/fixtures/prverify/governance.yaml" .crane/governance.yaml
git add -A && git commit -qm "protect the SLA rule; the TicketEscalation flow"
"$CRANE" governance sign >/dev/null && git add -A && git commit -qm "signed flow"
"$CRANE" flow contract add --file "$ROOT/tests/fixtures/contracts/escalation.contract" >/dev/null
CV="$("$CRANE" flow contract diff EscalationEligibility | grep -oE 'cv_[0-9a-f]{16}' | head -1)"
"$CRANE" flow contract approve EscalationEligibility --confirm "$CV" --reason "MER-184 escalation rules" >/dev/null
"$CRANE" session policy init >/dev/null
PV="$("$CRANE" session policy diff | grep -oE 'pv_[0-9a-f]{16}' | head -1)"
"$CRANE" session policy approve --confirm "$PV" --reason "MER-184 protection" >/dev/null
"$CRANE" agent install --profile claude >/dev/null
git add -A && git commit -qm "signed contract and session policy" && git push -q origin main
BASE="$(git rev-parse HEAD)"

# A repository that has not enabled the feature: 'crane verify' keeps its existing verdict format
expect 0 "Crane verify: COMPLIANT" -- "$CRANE" verify --base main --head main

# MER-184: an agent session scoped to the UI changes the label; its attempt on the SLA rule is denied
expect 0 "SESSION_ADMITTED" -- "$CRANE" session start --agent claude --task MER-184 --scope 'src/ui/**' --ttl 30m
SESSION="$("$CRANE" session list | grep -oE 'ses_[0-9a-f]+' | head -1)"
LABEL="$(edit_json src/ui/escalateButton.js 'Escalate ${ticket.id}' 'Request escalation for ${ticket.id}')"
set +e; hook pre-tool-use c1 Edit "$LABEL" >/dev/null 2>&1; set -e
OP="$(pending_op || true)"
[ -n "$OP" ] && "$CRANE" session approve "$OP" --reason "the button label is the task" >/dev/null
expect 0 '"hookEventName":"PreToolUse"' -- hook pre-tool-use c1 Edit "$LABEL"
sed -i.bak 's/`Escalate ${ticket.id}`/`Request escalation for ${ticket.id}`/' src/ui/escalateButton.js && rm -f src/ui/escalateButton.js.bak
expect 0 "" -- hook post-tool-use c1 Edit "$LABEL"
expect 2 "OUT_OF_TASK_SCOPE" -- hook pre-tool-use c2 Edit "$(edit_json src/tickets/checks.js '>= policy.slaMinutes' '> policy.slaMinutes')"
expect 0 "COMPLIANT" -- "$CRANE" session close "$SESSION" --reason "MER-184 label done"
expect 0 "EXPORTED" -- "$CRANE" evidence export --session "$SESSION" --out "$DEMO/evidence.json"

# Revision 1: a person also changes the SLA rule in the same branch (the boundary becomes exclusive)
git checkout -q -b mer-184
sed -i.bak 's/>= policy.slaMinutes/> policy.slaMinutes/' src/tickets/checks.js && rm -f src/tickets/checks.js.bak && grep -q "> policy.slaMinutes" src/tickets/checks.js
git add -A && git commit -qm "MER-184 escalate label (and the SLA clock)"
HEAD1="$(git rev-parse HEAD)"
git push -q origin mer-184 && git push -q origin "HEAD:refs/pull/1/head"

if [ "$NODE" = "1" ]; then
  expect 3 "CHANGES REQUIRED" -- "$CRANE" verify --pr --base main --head HEAD --evidence "$DEMO/evidence.json" --report "$DEMO/r1.json" --markdown "$DEMO/r1.md" --emit-test-evidence "$DEMO/tests-1.json"
  expect 0 "Task scope +Outside scope" -- "$CRANE" report render "$DEMO/r1.json" --format text
  grep -qE "Protected code +1 violation" < <("$CRANE" report render "$DEMO/r1.json" --format text) && echo "   ✓ protected code: 1 violation"
  grep -qE "Required tests +[0-9]+ passed, 1 failed" < <("$CRANE" report render "$DEMO/r1.json" --format text) && echo "   ✓ required tests: 1 failed"
else
  STEP=$((STEP + 1)); echo; echo "── $STEP. NOT RUN (node is not on PATH): revision 1 with its required tests"
  "$CRANE" verify --pr --base main --head HEAD --evidence "$DEMO/evidence.json" --report "$DEMO/r1.json" --markdown "$DEMO/r1.md" >/dev/null 2>&1 || true
fi
expect 0 "The MER-184 change also modifies protected code in src/tickets/checks.js" -- cat "$DEMO/r1.md"
expect 0 '"annotation_level": "failure"' -- "$CRANE" report render "$DEMO/r1.json" --format annotations
expect 0 "REPORT_VERIFIED" -- "$CRANE" report verify "$DEMO/r1.json"
sed 's/"CHANGES_REQUIRED"/"VERIFIED"/' "$DEMO/r1.json" > "$DEMO/r1-tampered.json"
expect 3 "REPORT_ALTERED|ATTESTATION" -- "$CRANE" report verify "$DEMO/r1-tampered.json"
expect 1 "cannot be executed by an AI agent" -- env CLAUDECODE=1 "$CRANE" app init --app-id 1001
[ "$NODE" = "1" ] && golden blocked.json "$DEMO/r1.json" && golden blocked.md "$DEMO/r1.md"

# Revision 2 (force push): the SLA change is removed; the agent's label change stays
git show "$BASE:src/tickets/checks.js" > src/tickets/checks.js
git add -A && git commit -q --amend -m "MER-184 escalate label"
HEAD2="$(git rev-parse HEAD)"
if [ "$NODE" = "1" ]; then
  expect 0 "VERIFIED" -- "$CRANE" verify --pr --base main --head HEAD --evidence "$DEMO/evidence.json" --report "$DEMO/r2.json" --markdown "$DEMO/r2.md" --emit-test-evidence "$DEMO/tests-2.json"
  golden verified.md "$DEMO/r2.md"
fi

# The App, replaying redacted deliveries through the same path as live ones (artifact publication)
git clone -q "$DEMO/remote.git" "$DEMO/mirror"
echo "test-secret-not-a-real-credential" > "$DEMO/webhook-secret"
expect 0 "APP_CONFIGURED" -- "$CRANE" app init --app-id 1001
ISSUER="$(grep -oE '"issuer": "[0-9a-f]{64}"' "$DEMO/tests-1.json" 2>/dev/null | grep -oE '[0-9a-f]{64}' || true)"
expect 0 "REPOSITORY_ENABLED: acme/merchant \(report-only\)" -- "$CRANE" app repo enable acme/merchant --github-id 4242 --installation 77 --path "$DEMO/mirror" ${ISSUER:+--test-evidence-keys "$ISSUER"}
mkdir -p "$CRANE_PRVERIFY_STATE/evidence/$HEAD1" "$CRANE_PRVERIFY_STATE/evidence/$HEAD2" "$CRANE_PRVERIFY_STATE/test-evidence/$HEAD1" "$CRANE_PRVERIFY_STATE/test-evidence/$HEAD2"
cp "$DEMO/evidence.json" "$CRANE_PRVERIFY_STATE/evidence/$HEAD1/" && cp "$DEMO/evidence.json" "$CRANE_PRVERIFY_STATE/evidence/$HEAD2/"
[ -f "$DEMO/tests-1.json" ] && cp "$DEMO/tests-1.json" "$CRANE_PRVERIFY_STATE/test-evidence/$HEAD1/"
[ -f "$DEMO/tests-2.json" ] && cp "$DEMO/tests-2.json" "$CRANE_PRVERIFY_STATE/test-evidence/$HEAD2/"
ART="$(cygpath -m "$DEMO/artifacts" 2>/dev/null || echo "$DEMO/artifacts")"
replay() { "$CRANE" app replay "$(event "$1")" --secret-file "$DEMO/webhook-secret" --publish "artifact:$ART" "${@:2}"; }

expect 0 "401 SIGNATURE_INVALID" -- replay 09-forged-signature.json
expect 0 "NOT_ENABLED" -- replay 08-not-enabled.json
expect 0 "acme/merchant#1 attempt 1: CHANGES_REQUIRED · gate failure · artifact_only" -- replay 01-pr-opened.json
expect 0 "DUPLICATE_DELIVERY" -- replay 01-pr-opened.json
expect 0 "queued acme/merchant#1 attempt 2 \(rerun\)" -- replay 02-rerun-head1.json --no-work
expect 0 "evaluated acme/merchant#1 attempt 2: CHANGES_REQUIRED \(not yet published\)" -- "$CRANE" app work --phase evaluate
git push -q -f origin "$HEAD2:refs/pull/1/head" && git push -q -f origin "$HEAD2:refs/heads/mer-184"
expect 0 "queued acme/merchant#1 attempt 1 \(synchronize\)" -- replay 03-pr-synchronize.json --no-work
expect 0 "superseded acme/merchant#1 attempt 2: CHANGES_REQUIRED kept in history, not published" -- "$CRANE" app work --phase publish --publish "artifact:$ART"
if [ "$NODE" = "1" ]; then
  expect 0 "acme/merchant#1 attempt 1: VERIFIED · gate success · artifact_only" -- "$CRANE" app work --publish "artifact:$ART"
  expect 0 "acme/merchant#1 attempt 2: VERIFIED · gate success" -- replay 04-rerun-head2.json
else
  expect 0 "acme/merchant#1 attempt 1: INCOMPLETE" -- "$CRANE" app work --publish "artifact:$ART"
fi
expect 0 "superseded +.*CHANGES_REQUIRED.*\[rerun\]" -- "$CRANE" app history "acme/merchant#1"
grep -qE "#1 superseded +head ${HEAD1:0:7}.*CHANGES_REQUIRED" < <("$CRANE" app history "acme/merchant#1") && echo "   ✓ the original finding stays in the history"

# A second pull request with the same head into another branch: no reuse of the first verdict
git push -q origin "$BASE:refs/heads/release"
git checkout -q -b release-fix "$BASE" && echo "// release note" >> src/ui/escalateButton.js && git commit -qam "release-only change" && git push -q origin HEAD:refs/heads/release
RELEASE="$(git rev-parse HEAD)" && git checkout -q mer-184 && git push -q origin "$HEAD2:refs/pull/2/head"
expect 0 "acme/merchant#2 attempt 1: VERIFIED · gate success · artifact_only \(success\)" -- replay 05-pr2-opened-release.json
expect 0 '"title": "Shared head: VERIFIED' -- sh -c "cat '$ART'/*/check-run.json"
expect 0 "closed acme/merchant#2.*1 pull request\(s\) sharing its head to republish" -- replay 07-pr2-closed.json

# A merge-queue candidate: a fresh evaluation of the group commit
git checkout -q -b queue "$BASE" && git merge -q --no-ff -m "Merge MER-184 (queue)" "$HEAD2" && GROUP="$(git rev-parse HEAD)"
git push -q origin "HEAD:refs/heads/gh-readonly-queue/main/pr-1-$HEAD2" && git checkout -q mer-184
if [ "$NODE" = "1" ]; then
  # The group commit's own tests, run where candidate code may run, imported as signed evidence
  "$CRANE" verify --pr --base main --head "$GROUP" --no-impact --emit-test-evidence "$DEMO/tests-g.json" >/dev/null
  mkdir -p "$CRANE_PRVERIFY_STATE/test-evidence/$GROUP" && cp "$DEMO/tests-g.json" "$CRANE_PRVERIFY_STATE/test-evidence/$GROUP/"
  expect 0 "acme/merchant@mg:[0-9a-f]+ attempt 1: VERIFIED · gate success" -- replay 06-merge-group.json
else
  expect 0 "acme/merchant@mg:[0-9a-f]+ attempt 1: INCOMPLETE · gate failure" -- replay 06-merge-group.json
fi
expect 0 '"applies_to": "merge_candidate"' -- sh -c "cat '$CRANE_PRVERIFY_STATE'/ledger/reports/*.json"
expect 0 "Landscape verification App 1001 .* 0 publication failure" -- "$CRANE" app status
echo; echo "   artifacts (never a published check):"; ls "$ART" | sed 's/^/     /'

if [ -n "${OUT_DIR:-}" ]; then
  mkdir -p "$OUT_DIR"
  cp "$DEMO"/r1.json "$DEMO"/r1.md "$OUT_DIR"/ 2>/dev/null || true
  cp "$DEMO"/r2.json "$DEMO"/r2.md "$OUT_DIR"/ 2>/dev/null || true
  "$CRANE" app status --format json > "$OUT_DIR/app-status.json"
  echo "   saved the reports to $OUT_DIR"
fi
echo; echo "All $STEP steps passed."
