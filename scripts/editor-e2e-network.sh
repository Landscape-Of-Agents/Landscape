#!/usr/bin/env bash
# The agent network sidebar in a real VS Code: prepares a temporary repository and runs
# extensions/foxx/src/e2e/network.e2e.ts in an Extension Host with a fresh profile.
#
#   scripts/editor-e2e-network.sh             # needs VS Code (or VSCODE_EXECUTABLE) and a built Crane
#   KEEP=1 scripts/editor-e2e-network.sh      # keep the temporary repository
#   CRANE=/path/to/crane scripts/editor-e2e-network.sh
#
# Setup: the MER-184 merchant fixture with its ticket UI in a temporary clone, an isolated Crane
# trust directory (CRANE_HOME), the TicketEscalation flow signed, the review workflow activated,
# credentials for editor and reviewer issued on this machine, and one committed change to the
# ticket UI. Nothing leaves the machine: uploads, alerts and the operator service are off, and no
# coding agent is called. The window's Crane is this build (foxx.cranePath in the repository's
# workspace settings).

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CRANE="${CRANE:-$ROOT/target/debug/crane}"
[ -x "$CRANE" ] || [ -x "$CRANE.exe" ] || { echo "build Crane first: cargo build (or set CRANE)"; exit 2; }
[ -x "$CRANE.exe" ] && CRANE="$CRANE.exe"
DEMO="$(mktemp -d)"
cleanup() { if [ "${KEEP:-0}" = "1" ]; then echo "kept $DEMO"; else rm -rf "$DEMO"; fi; }
trap cleanup EXIT

export CRANE_HOME="$DEMO/trust" CRANE_ALLOW_LOCAL_REMOTE=1 CRANE_ALERTS_DRY_RUN=1 CRANE_INGEST_URL=off CRANE_OPERATOR_URL=off
unset CLAUDECODE CLAUDE_CODE_ENTRYPOINT CODEX_SANDBOX CODEX_SANDBOX_NETWORK_DISABLED GEMINI_SESSION_ID CRANE_AGENT CRANE_TASK_ID CRANE_NETWORK_NODE CRANE_NETWORK_BROKER CRANE_NETWORK_TOKEN CRANE_NETWORK_TOKEN_FILE
mkdir -p "$CRANE_HOME"

git init -q --bare -b main "$DEMO/remote.git"
WORK="$DEMO/work"
git init -q -b main "$WORK"
cp -r "$ROOT/tests/fixtures/anchors/merchant/." "$WORK/"
cp -r "$ROOT/tests/fixtures/network/ui/." "$WORK/"
cd "$WORK"
git config user.email demo@example.com && git config user.name Demo && git config core.autocrlf false
git add . && git commit -qm "merchant app with the ticket UI" && git remote add origin "$DEMO/remote.git" && git push -q origin main
"$CRANE" repo --https "$DEMO/remote.git" >/dev/null && "$CRANE" init >/dev/null && "$CRANE" checkpoint baseline >/dev/null
cp "$ROOT/tests/fixtures/network/governance.yaml" .crane/governance.yaml
git add .crane/governance.yaml && git commit -qm "the TicketEscalation flow" && "$CRANE" governance sign >/dev/null
"$CRANE" network init --preset review --task MER-184 --tenant demo --suite "crane test ." --write "src/**" --revisions 2 >/dev/null
VERSION="$("$CRANE" network diff --format json | grep -oE '"policy_version": "[^"]+' | head -1 | sed -E 's/.*"//')"
"$CRANE" network approve --confirm "$VERSION" --reason "editor test" >/dev/null
for node in editor reviewer; do "$CRANE" agent credential "$node" >/dev/null; done
sed -i.bak 's#<button disabled={!eligible}>#<p className="sla">SLA clock starts when the ticket is created</p>\n      <button disabled={!eligible}>#' src/ui/TicketCard.tsx && rm -f src/ui/TicketCard.tsx.bak
git commit -qam "show when the SLA clock starts"
mkdir -p .vscode
CRANE_PATH="$CRANE"
command -v cygpath >/dev/null && CRANE_PATH="$(cygpath -m "$CRANE")"
printf '{ "foxx.cranePath": "%s", "foxx.networkNode": "editor" }\n' "$CRANE_PATH" >.vscode/settings.json

cd "$ROOT/extensions/foxx"
[ -d node_modules ] || npm install --no-audit --no-fund >/dev/null
npx tsc -p . >/dev/null
TARGET="$WORK"
command -v cygpath >/dev/null && TARGET="$(cygpath -w "$WORK")"
node out/e2e/launch.js "$TARGET" network
