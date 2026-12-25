#!/usr/bin/env bash
# Flow contracts in a real VS Code: prepares a temporary repository and runs
# extensions/foxx/src/e2e/contracts.e2e.ts in an Extension Host with a fresh profile.
#
#   scripts/editor-e2e-contracts.sh            # needs VS Code (or VSCODE_EXECUTABLE) and a built Crane
#   KEEP=1 scripts/editor-e2e-contracts.sh     # keep the temporary repository
#   CRANE=/path/to/crane scripts/editor-e2e-contracts.sh
#
# Setup: the ticket service (tests/fixtures/contracts/tickets) in a temporary clone, an isolated
# Crane trust directory (CRANE_HOME), the TicketEscalation flow signed, EscalationEligibility
# approved on main with the temporary key, and a checked-out branch with the MER-184 fast-track
# route and a legacy entry point, on which the merge gate ran once (its result is what the editor
# shows). Nothing leaves the machine: uploads, alerts and the operator service are off. The window's
# Crane is this build (foxx.cranePath in the repository's workspace settings).

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CRANE="${CRANE:-$ROOT/target/debug/crane}"
[ -x "$CRANE" ] || [ -x "$CRANE.exe" ] || { echo "build Crane first: cargo build (or set CRANE)"; exit 2; }
[ -x "$CRANE.exe" ] && CRANE="$CRANE.exe"
DEMO="$(mktemp -d)"
cleanup() { if [ "${KEEP:-0}" = "1" ]; then echo "kept $DEMO"; else rm -rf "$DEMO"; fi; }
trap cleanup EXIT

export CRANE_HOME="$DEMO/trust" CRANE_ALLOW_LOCAL_REMOTE=1 CRANE_ALERTS_DRY_RUN=1 CRANE_INGEST_URL=off CRANE_OPERATOR_URL=off
unset CLAUDECODE CLAUDE_CODE_ENTRYPOINT CODEX_SANDBOX CODEX_SANDBOX_NETWORK_DISABLED GEMINI_SESSION_ID CRANE_AGENT CRANE_TASK_ID
mkdir -p "$CRANE_HOME"

git init -q --bare -b main "$DEMO/remote.git"
WORK="$DEMO/work"
git init -q -b main "$WORK"
cp -r "$ROOT/tests/fixtures/contracts/tickets/." "$WORK/"
cd "$WORK"
git config user.email demo@example.com && git config user.name Demo && git config core.autocrlf false
git add . && git commit -qm "synthetic ticket service" && git remote add origin "$DEMO/remote.git" && git push -q origin main
"$CRANE" repo --https "$DEMO/remote.git" >/dev/null && "$CRANE" init >/dev/null && "$CRANE" checkpoint baseline >/dev/null
cp "$ROOT/tests/fixtures/contracts/governance.yaml" .crane/governance.yaml
git add . && git commit -qm "the TicketEscalation flow" && "$CRANE" governance sign >/dev/null && git add . && git commit -qm "signed flow"
"$CRANE" flow contract add --file "$ROOT/tests/fixtures/contracts/escalation.contract" >/dev/null
VERSION="$("$CRANE" flow contract diff EscalationEligibility --format json | grep -oE '"policy_version": "[^"]+' | head -1 | sed -E 's/.*"//')"
"$CRANE" flow contract approve EscalationEligibility --confirm "$VERSION" --reason "editor test" >/dev/null
git add . && git commit -qm "approve EscalationEligibility"
git checkout -q -b fast-track
cp -r "$ROOT/tests/fixtures/contracts/variants/alternate-route/." .
cp -r "$ROOT/tests/fixtures/contracts/variants/legacy-advisory/." .
git add . && git commit -qm "fast-track escalation route"
"$CRANE" flow contract verify --base main --head HEAD --no-tests >/dev/null || true
mkdir -p .vscode
CRANE_PATH="$CRANE"
command -v cygpath >/dev/null && CRANE_PATH="$(cygpath -m "$CRANE")"
printf '{ "foxx.cranePath": "%s" }\n' "$CRANE_PATH" >.vscode/settings.json
# The settings file is local to this test; keep it out of the commits the test makes
printf '.vscode/\n' >>.git/info/exclude

cd "$ROOT/extensions/foxx"
[ -d node_modules ] || npm install --no-audit --no-fund >/dev/null
npx tsc -p . >/dev/null
TARGET="$WORK"
command -v cygpath >/dev/null && TARGET="$(cygpath -w "$WORK")"
node out/e2e/launch.js "$TARGET" contracts
