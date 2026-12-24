#!/usr/bin/env bash
# Demo of governed agent communication on task MER-184, end to end and local only: no deployment,
# no policy activation on a real repository, no cloud writes, no publishing (uploads are turned off).
#
#   scripts/demo-network.sh            # run it; every step checks its expected outcome
#   KEEP=1 scripts/demo-network.sh     # keep the temporary repository to explore it afterwards
#   CRANE=/path/to/crane scripts/demo-network.sh
#   REPORT=out.json scripts/demo-network.sh   # also save what the upload would carry ('crane network report')
#
# Setup: a temporary bare "remote", a clone holding the merchant-support fixture with its ticket UI
# (tests/fixtures/anchors/merchant and tests/fixtures/network/ui), and an isolated Crane trust
# directory (CRANE_HOME), so nothing touches your own keys or repositories. The review workflow is
# activated in that temporary repository only, signed with the temporary machine key.
# Actions: a broker runs in its own process; the editor changes the ticket UI and asks the idle
# reviewer to inspect the exact patch; the reviewer reads it, is refused an edit by its hook, and
# requests one revision; the editor resubmits; the reviewer passes it with the Flow context it
# fetched; the tester runs the approved suite after the gate opens; the operator inspects the run,
# sees why the reviewer could read but not edit, and pauses the reviewer.
# The agents are driven from this script with their own credentials ('--as NODE'), standing in for
# coding agents behind 'crane agent wrap'; no provider (Claude, Codex, Copilot, Gemini) is called.
# Cleanup: the broker is stopped and the temporary directory removed on exit unless KEEP=1.

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CRANE="${CRANE:-$ROOT/target/debug/crane}"
[ -x "$CRANE" ] || [ -x "$CRANE.exe" ] || { echo "build Crane first: cargo build (or set CRANE)"; exit 2; }
DEMO="$(mktemp -d)"
BROKER_PID=""
cleanup() {
  [ -n "$BROKER_PID" ] && kill "$BROKER_PID" 2>/dev/null && wait "$BROKER_PID" 2>/dev/null || true
  if [ "${KEEP:-0}" = "1" ]; then echo "kept $DEMO"; else rm -rf "$DEMO"; fi
}
trap cleanup EXIT

# An isolated Crane, run as a person (agent markers removed), with uploads and alerts off
export CRANE_HOME="$DEMO/trust" CRANE_ALLOW_LOCAL_REMOTE=1 CRANE_ALERTS_DRY_RUN=1 CRANE_INGEST_URL=off CRANE_OPERATOR_URL=off
unset CLAUDECODE CLAUDE_CODE_ENTRYPOINT CODEX_SANDBOX CODEX_SANDBOX_NETWORK_DISABLED GEMINI_SESSION_ID CRANE_AGENT CRANE_TASK_ID CRANE_NETWORK_NODE CRANE_NETWORK_BROKER CRANE_NETWORK_TOKEN CRANE_NETWORK_TOKEN_FILE
mkdir -p "$CRANE_HOME"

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
# The first value of a JSON field in a command's JSON envelope
field() {
  local name="$1"; shift
  "$CRANE" "$@" --format json | grep -oE "\"$name\": \"?[^\",}]+" | head -1 | sed -E 's/^[^:]+: "?//'
}
# The ticket UI changes and is committed; prints the short revision, writes the patch to $2
change_ui() {
  local label="$1" patch="$2"
  sed -i.bak "s#<button disabled={!eligible}>#<p className=\"sla\">$label</p>\n      <button disabled={!eligible}>#" src/ui/TicketCard.tsx && rm -f src/ui/TicketCard.tsx.bak
  git diff -- src/ui/TicketCard.tsx >"$patch"
  git commit -qam "$label"
  git rev-parse --short HEAD
}
# The reviewer's hook before a tool call (the reviewer is bound to its node)
reviewer_hook() {
  printf '{"session_id":"rev","tool_use_id":"%s","cwd":"%s","tool_name":"%s","tool_input":%s}' "$1" "$WORK" "$2" "$3" \
    | CLAUDECODE=1 CRANE_NETWORK_NODE=reviewer "$CRANE" agent hook --event pre-tool-use --profile claude
}

echo "── setup in $DEMO"
git init -q --bare -b main "$DEMO/remote.git"
WORK="$DEMO/work"
git init -q -b main "$WORK"
cp -r "$ROOT/tests/fixtures/anchors/merchant/." "$WORK/"
cp -r "$ROOT/tests/fixtures/network/ui/." "$WORK/"
cd "$WORK"
git config user.email demo@example.com && git config user.name Demo && git config core.autocrlf false
git add . && git commit -qm "merchant app with the ticket UI" && git remote add origin "$DEMO/remote.git" && git push -q origin main
"$CRANE" repo --https "$DEMO/remote.git" >/dev/null && "$CRANE" init >/dev/null && "$CRANE" checkpoint baseline >/dev/null
# The ticket UI belongs to the TicketEscalation flow, whose context the reviewer fetches
cp "$ROOT/tests/fixtures/network/governance.yaml" .crane/governance.yaml
git add .crane/governance.yaml && git commit -qm "the TicketEscalation flow" && "$CRANE" governance sign >/dev/null

# Before the feature is enabled, nothing changes
expect 0 "not enabled" -- "$CRANE" network show

# The owner drafts the preset, simulates a message, reviews the permissions diff, and activates it
expect 0 "draft" -- "$CRANE" network init --preset review --task MER-184 --tenant demo --suite "crane test ." --write "src/**" --revisions 2
expect 0 "EDGE_PERMITS" -- "$CRANE" network simulate --draft --from editor --to reviewer --kind inspection.request
expect 3 "OPERATION_NOT_ALLOWED" -- "$CRANE" network simulate --draft --from reviewer --to tester --kind work.request
expect 0 "\+ node reviewer" -- "$CRANE" network diff
VERSION="$(field policy_version network diff)"
expect 3 "CONFIRMATION_MISMATCH" -- "$CRANE" network approve --confirm net-000000000000 --reason "wrong version"
expect 0 "$VERSION" -- "$CRANE" network approve --confirm "$VERSION" --reason "MER-184 review workflow"
for node in editor reviewer tester; do "$CRANE" agent credential "$node" >/dev/null; done
expect 0 "reviewer .*unknown" -- "$CRANE" agent list

# The broker runs in its own process; every agent call below goes over HTTP
"$CRANE" network broker --listen 127.0.0.1:0 --port-file "$DEMO/broker.url" >"$DEMO/broker.log" 2>&1 &
BROKER_PID=$!
for _ in $(seq 1 100); do [ -s "$DEMO/broker.url" ] && break; sleep 0.1; done
URL="$(cat "$DEMO/broker.url")"
echo "── broker at $URL (pid $BROKER_PID)"

# 1. The editor changes the ticket UI and asks the idle reviewer to inspect the exact patch
REV1="$(change_ui "SLA clock starts when the ticket is created" "$DEMO/patch-1.diff")"
expect 0 "WAITING_FOR_AGENT" -- "$CRANE" message send --as editor --to reviewer --kind inspection.request --revision "$REV1" --patch "$DEMO/patch-1.diff" --question "Does the UI preserve the escalation eligibility rule?" --key mer184-1 --broker "$URL"
REQ1="$(field message_id message send --as editor --to reviewer --kind inspection.request --revision "$REV1" --patch "$DEMO/patch-1.diff" --question "Does the UI preserve the escalation eligibility rule?" --key mer184-1 --broker "$URL")"
RUN="$(field correlation_id message send --as editor --to reviewer --kind inspection.request --revision "$REV1" --patch "$DEMO/patch-1.diff" --question "Does the UI preserve the escalation eligibility rule?" --key mer184-1 --broker "$URL")"
DIGEST1="$(field digest message send --as editor --to reviewer --kind inspection.request --revision "$REV1" --patch "$DEMO/patch-1.diff" --question "Does the UI preserve the escalation eligibility rule?" --key mer184-1 --broker "$URL")"
expect 3 "DEPENDENCY_NOT_READY" -- "$CRANE" message send --as editor --to tester --kind work.request --run "$RUN" --revision "$REV1" --summary "run the suite" --broker "$URL"

# 2. The reviewer picks it up, reads the patch, and is refused an edit by its hook
expect 0 "$REQ1 inspection.request editor -> reviewer" -- "$CRANE" inbox --as reviewer --broker "$URL"
LEASE="$(field generation message accept "$REQ1" --as reviewer --broker "$URL")"
expect 0 "SLA clock starts" -- "$CRANE" message artifact patch-1 --as reviewer --broker "$URL"
expect 2 "may read but not edit the checkout" -- reviewer_hook e1 Edit "{\"file_path\":\"$WORK/src/ui/TicketCard.tsx\",\"old_string\":\"Escalate\",\"new_string\":\"Escalate now\"}"

# 3. The reviewer requests one revision; the editor resubmits a new patch
expect 3 "RESULT_DIGEST_MISSING" -- "$CRANE" message reply "$REQ1" --as reviewer --kind inspection.result --verdict changes_requested --finding "Show the SLA deadline" --lease "$LEASE" --broker "$URL"
expect 0 "changes_requested" -- "$CRANE" message reply "$REQ1" --as reviewer --kind inspection.result --verdict changes_requested --digest "$DIGEST1" --finding "Show the SLA deadline computed from createdAt" --lease "$LEASE" --broker "$URL"
expect 0 "inspection.result reviewer -> editor" -- "$CRANE" inbox --as editor --broker "$URL"
expect 3 "LOOP_NO_PROGRESS" -- "$CRANE" message send --as editor --to reviewer --kind inspection.request --run "$RUN" --revision "$REV1" --patch "$DEMO/patch-1.diff" --key mer184-1b --broker "$URL"
REV2="$(change_ui "SLA deadline = createdAt + policy minutes" "$DEMO/patch-2.diff")"
SEND2=(message send --as editor --to reviewer --kind inspection.request --run "$RUN" --revision "$REV2" --patch "$DEMO/patch-2.diff" --question "Does the UI preserve the escalation eligibility rule?" --key mer184-2 --broker "$URL")
expect 0 "Sent m-[0-9]+ inspection.request editor -> reviewer" -- "$CRANE" "${SEND2[@]}"
REQ2="$(field message_id "${SEND2[@]}")"
DIGEST2="$(field digest "${SEND2[@]}")"

# 4. The reviewer passes revision 2, citing the Flow context it fetched through the broker
"$CRANE" inbox --as reviewer --broker "$URL" >/dev/null
LEASE="$(field generation message accept "$REQ2" --as reviewer --broker "$URL")"
"$CRANE" message artifact patch-2 --as reviewer --broker "$URL" >/dev/null
expect 3 "RESULT_EVIDENCE_MISSING" -- "$CRANE" message reply "$REQ2" --as reviewer --kind inspection.result --verdict pass --digest "$DIGEST2" --evidence flow_context --lease "$LEASE" --broker "$URL"
expect 0 "never computes eligibility itself" -- "$CRANE" message context "$REQ2" --as reviewer --broker "$URL"
expect 0 "pass" -- "$CRANE" message reply "$REQ2" --as reviewer --kind inspection.result --verdict pass --digest "$DIGEST2" --evidence flow_context --lease "$LEASE" --broker "$URL"

# 5. The gate opens; the tester runs the approved suite on the reviewed revision
WORK_SEND=(message send --as editor --to tester --kind work.request --run "$RUN" --revision "$REV2" --artifact patch-2 --summary "Run the approved suite on the reviewed revision" --key mer184-test --broker "$URL")
expect 0 "work.request editor -> tester" -- "$CRANE" "${WORK_SEND[@]}"
WORK_ID="$(field message_id "${WORK_SEND[@]}")"
expect 0 "dependency.ready" -- "$CRANE" inbox --as tester --broker "$URL"
LEASE="$(field generation message accept "$WORK_ID" --as tester --broker "$URL")"
"$CRANE" message effect "$WORK_ID" begin suite --as tester --lease "$LEASE" --broker "$URL" >/dev/null
set +e; "$CRANE" test . >"$DEMO/suite.log" 2>&1; EXIT=$?; set -e
"$CRANE" message effect "$WORK_ID" done suite --as tester --lease "$LEASE" --evidence "exit $EXIT" --broker "$URL" >/dev/null
expect 0 "pass" -- "$CRANE" message reply "$WORK_ID" --as tester --kind completion --command "crane test ." --exit-code "$EXIT" --evidence suite --lease "$LEASE" --broker "$URL"

# 6. The operator sees the complete handoff, why the reviewer could read but not edit, and pauses it
expect 0 "COMPLETED" -- "$CRANE" run inspect "$RUN"
expect 0 "NETWORK_ROLE_READ_ONLY" -- "$CRANE" run inspect "$RUN"
expect 0 "artifact.read" -- "$CRANE" run inspect "$RUN"
expect 0 "paused" -- "$CRANE" agent pause reviewer --reason "demo: hold the reviewer"
expect 0 "reviewer .*paused" -- "$CRANE" agent list
expect 4 "REVOCATION_SCOPE" -- "$CRANE" agent revoke reviewer --reason "demo: show the scope first"

# What DataSea would receive about this network (structure and state; no payloads or code)
if [ -n "${REPORT:-}" ]; then "$CRANE" network report --json >"$REPORT"; echo "saved the network report to $REPORT"; fi

echo
echo "All $STEP steps matched. Nothing left this machine; cleanup ${KEEP:+skipped (KEEP=1)}${KEEP:-stops the broker and removes $DEMO}."
