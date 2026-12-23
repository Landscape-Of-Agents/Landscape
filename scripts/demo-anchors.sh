#!/usr/bin/env bash
# Demo of semantic anchors on task MER-184, end to end and local only: no deployment, no policy
# activation on a real repository, no cloud writes, no publishing (uploads are turned off).
#
#   scripts/demo-anchors.sh            # run it; every step checks its expected outcome
#   KEEP=1 scripts/demo-anchors.sh     # keep the temporary repository to explore it afterwards
#   CRANE=/path/to/crane scripts/demo-anchors.sh
#
# Setup: a temporary bare "remote", a clone holding the merchant-support fixture
# (tests/fixtures/anchors/merchant), and an isolated Crane trust directory (CRANE_HOME), so nothing
# touches your own keys or repositories.
# Actions: an engineer attaches meaning to EscalationService.canEscalate, a reviewer approves it, an
# agent (through its hook) asks about the method and is told the meaning, fields, owner, test, and
# whether it may edit; the method moves and its identity survives; a behavior change makes the
# review stale; approving a stale draft is refused; an agent cannot review.
# Cleanup: the temporary directory is removed on exit unless KEEP=1.

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CRANE="${CRANE:-$ROOT/target/debug/crane}"
[ -x "$CRANE" ] || [ -x "$CRANE.exe" ] || { echo "build Crane first: cargo build (or set CRANE)"; exit 2; }
DEMO="$(mktemp -d)"
if [ "${KEEP:-0}" = "1" ]; then echo "keeping $DEMO"; else trap 'rm -rf "$DEMO"' EXIT; fi

# An isolated Crane, run as a person (agent markers removed), with uploads and alerts off
export CRANE_HOME="$DEMO/trust" CRANE_ALLOW_LOCAL_REMOTE=1 CRANE_ALERTS_DRY_RUN=1 CRANE_INGEST_URL=off CRANE_OPERATOR_URL=off
unset CLAUDECODE CLAUDE_CODE_ENTRYPOINT CODEX_SANDBOX CODEX_SANDBOX_NETWORK_DISABLED GEMINI_SESSION_ID CRANE_AGENT CRANE_TASK_ID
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
# The key fields of a lookup's JSON (the whole object is printed with --format json)
fields() {
  "$CRANE" "$@" --format json | grep -E '^ {4}"(anchor_id|binding|review|meaning|owner|contract)"|^ {6}"(edit|read|flow_id|task_id|decision)"'
}
# The agent's hook before a Bash tool call (the agent runs 'crane-request', which Crane answers)
ask() {
  printf '{"session_id":"%s","tool_use_id":"%s","cwd":"%s","tool_name":"Bash","tool_input":{"command":"%s"}}' "$1" "$2" "$WORK" "$3" \
    | CLAUDECODE=1 "$CRANE" agent hook --event pre-tool-use --profile claude
}

echo "── setup in $DEMO"
git init -q --bare -b main "$DEMO/remote.git"
WORK="$DEMO/work"
git init -q -b main "$WORK"
cp -r "$ROOT/tests/fixtures/anchors/merchant/." "$WORK/"
cd "$WORK"
git config user.email demo@example.com && git config user.name Demo && git config core.autocrlf false
git add . && git commit -qm "merchant app" && git remote add origin "$DEMO/remote.git" && git push -q origin main
"$CRANE" repo --https "$DEMO/remote.git" >/dev/null && "$CRANE" init >/dev/null && "$CRANE" checkpoint baseline >/dev/null
SERVICE=src/escalation/EscalationService.ts
MEANING="Use createdAt for the SLA clock. Updating a ticket must never restart it."

expect 0 "method EscalationService.canEscalate .*nothing saved" -- \
  "$CRANE" anchor add --at "$SERVICE:8" --meaning "$MEANING" --dry-run
expect 0 "drafted a-1" -- \
  "$CRANE" anchor add --at "$SERVICE:8" --title Eligibility --meaning "$MEANING" --owner "Merchant Support" --flow TicketEscalation --test eligibility_uses_creation_time
expect 0 "^$" -- git status --porcelain -- "$SERVICE"
expect 1 "AI agent" -- env CLAUDECODE=1 "$CRANE" anchor review a-1 approve --reason "agents cannot review"
expect 0 "approved a-1 v1" -- "$CRANE" anchor review a-1 approve --reason "matches the SLA rule"
expect 2 "Use createdAt.*" -- ask s2 c1 "crane-request anchor a-1"
expect 0 "Reads   policy.sla.minutes · ticket.createdAt · ticket.status" -- "$CRANE" context --at "$SERVICE:9" --task MER-184
expect 0 '"review": "CURRENT"' -- fields context --at "$SERVICE:9" --task MER-184 --agent

# The engineer moves the method's file; the identity survives and the owner records the move
mkdir -p src/escalation/core
git mv "$SERVICE" src/escalation/core/EscalationService.ts
sed -i.bak 's#"\./types"#"../types"#; s#"\./policy"#"../policy"#' src/escalation/core/EscalationService.ts && rm -f src/escalation/core/EscalationService.ts.bak
MOVED=src/escalation/core/EscalationService.ts
expect 5 "VERIFIED_MOVE, MOVE_NOT_CARRIED" -- "$CRANE" anchor show a-1
expect 4 "REBIND_NEEDS_REVIEW" -- "$CRANE" anchor rebind a-1 --to "$MOVED:8" --reason "moved into core"
expect 0 "approved a-1 v2" -- "$CRANE" anchor review a-1 approve --reason "verified move"
expect 0 "a-1 is current" -- "$CRANE" anchor show a-1

# A later behavior change makes the review visibly stale
sed -i.bak 's/now - ticket.createdAt/now - ticket.updatedAt/' "$MOVED" && rm -f "$MOVED.bak"
expect 5 "Stale \(BODY_CHANGED\)" -- "$CRANE" anchor show a-1
expect 5 "Changed since review  - reads ticket.createdAt · \+ reads ticket.updatedAt" -- "$CRANE" anchor show a-1

# A draft made now, then the code changes again: approving it is refused
expect 0 "drafted a-1" -- "$CRANE" anchor add --id a-1 --at "$MOVED:8" --meaning "Uses updatedAt now."
sed -i.bak 's/"closed"/"done"/' "$MOVED" && rm -f "$MOVED.bak"
expect 3 "STALE_DRAFT" -- "$CRANE" anchor review a-1 approve --reason "too late"
expect 0 "stale" -- "$CRANE" anchor list
expect 0 "context: .* vs full file" -- "$CRANE" anchor bench --at "$MOVED:9"

echo
echo "All $STEP steps matched. Nothing left this machine; cleanup ${KEEP:+skipped (KEEP=1)}${KEEP:-removes $DEMO}."
