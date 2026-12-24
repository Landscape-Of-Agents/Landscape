#!/usr/bin/env bash
# A live check of one hosted coding agent as a node of the agent network. It is NOT run by CI or by
# any test: it starts a real agent session, which calls the provider's service and is billed to
# your account. Run it only on purpose:
#
#   CRANE_LIVE=1 scripts/provider-live-check.sh claude
#   CRANE_LIVE=1 PROVIDER_COMMAND='gemini -p "$PROMPT"' scripts/provider-live-check.sh gemini
#   KEEP=1 ...                               # keep the temporary repository and the agent's output
#
# Setup: the MER-184 merchant fixture in a temporary clone with an isolated Crane trust directory
# (CRANE_HOME; your keys are not touched), the TicketEscalation flow signed, the review workflow
# activated with the reviewer on PROVIDER, the provider's Crane hooks installed in that temporary
# repository only, and credentials for editor and reviewer issued on this machine.
# Actions: the editor (this script) commits a change to the ticket UI and asks the reviewer to
# inspect it. The reviewer's wrapper runs in wake mode ('crane agent wrap reviewer --wake'), so the
# request is queued and the wrapper starts the provider's headless command once. The agent is told
# to use only 'crane-request' (its hooks answer it) to read the request and the exact patch and to
# request one change. Each step is reported as PASS or FAIL from what Crane recorded, not from what
# the agent says.
# What leaves the machine: the prompt, the patch and whatever the agent reads go to the provider,
# as in any session with that agent. Uploads to DataSea, alerts and the operator service are off.
# Cleanup: the temporary directory is removed unless KEEP=1.
#
# Providers: claude ('claude -p', tools limited to 'crane-request') is the built-in command. For
# codex, copilot and gemini pass PROVIDER_COMMAND, a shell command that uses $PROMPT; their
# headless flags differ between versions and are not checked here.

set -euo pipefail

PROVIDER="${1:-}"
case "$PROVIDER" in claude|codex|copilot|gemini) ;; *) echo "usage: CRANE_LIVE=1 $0 claude|codex|copilot|gemini"; exit 2;; esac
if [ "${CRANE_LIVE:-0}" != "1" ]; then
  echo "This starts a real $PROVIDER session, which is billed to your account. Set CRANE_LIVE=1 to run it."
  exit 2
fi
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CRANE="${CRANE:-$ROOT/target/debug/crane}"
[ -x "$CRANE" ] || [ -x "$CRANE.exe" ] || { echo "build Crane first: cargo build (or set CRANE)"; exit 2; }
if [ -z "${PROVIDER_COMMAND:-}" ]; then
  [ "$PROVIDER" = claude ] || { echo "set PROVIDER_COMMAND for $PROVIDER (a command using \$PROMPT)"; exit 2; }
  command -v claude >/dev/null || { echo "claude is not on PATH"; exit 2; }
  PROVIDER_COMMAND='claude -p "$PROMPT" --allowedTools "Bash(crane-request:*)" --max-turns 20'
fi
export PATH="$(cd "$(dirname "$CRANE")" && pwd):$PATH"
DEMO="$(mktemp -d)"
cleanup() { if [ "${KEEP:-0}" = "1" ]; then echo "kept $DEMO"; else rm -rf "$DEMO"; fi; }
trap cleanup EXIT

export CRANE_HOME="$DEMO/trust" CRANE_ALLOW_LOCAL_REMOTE=1 CRANE_ALERTS_DRY_RUN=1 CRANE_INGEST_URL=off CRANE_OPERATOR_URL=off
unset CLAUDECODE CLAUDE_CODE_ENTRYPOINT CODEX_SANDBOX CODEX_SANDBOX_NETWORK_DISABLED GEMINI_SESSION_ID CRANE_AGENT CRANE_TASK_ID CRANE_NETWORK_NODE CRANE_NETWORK_BROKER CRANE_NETWORK_TOKEN CRANE_NETWORK_TOKEN_FILE
mkdir -p "$CRANE_HOME"

FAILED=0
report() { if [ "$1" = 0 ]; then echo "PASS  $2"; else echo "FAIL  $2"; FAILED=1; fi; }

git init -q --bare -b main "$DEMO/remote.git"
WORK="$DEMO/work"
git init -q -b main "$WORK"
cp -r "$ROOT/tests/fixtures/anchors/merchant/." "$WORK/"
cp -r "$ROOT/tests/fixtures/network/ui/." "$WORK/"
cd "$WORK"
git config user.email demo@example.com && git config user.name Demo && git config core.autocrlf false
git add . && git commit -qm "merchant app with the ticket UI" && git remote add origin "$DEMO/remote.git" && git push -q origin main
crane repo --https "$DEMO/remote.git" >/dev/null && crane init >/dev/null && crane checkpoint baseline >/dev/null
cp "$ROOT/tests/fixtures/network/governance.yaml" .crane/governance.yaml
git add .crane/governance.yaml && git commit -qm "the TicketEscalation flow" && crane governance sign >/dev/null
crane network init --preset review --task MER-184 --tenant demo --reviewer "$PROVIDER" --suite "crane test ." --write "src/**" --revisions 2 >/dev/null
VERSION="$(crane network diff --format json | grep -oE '"policy_version": "[^"]+' | head -1 | sed -E 's/.*"//')"
crane network approve --confirm "$VERSION" --reason "live $PROVIDER check" >/dev/null
for node in editor reviewer; do crane agent credential "$node" >/dev/null; done
crane agent install --profile "$PROVIDER"
git add -A && git commit -qm "Crane hooks for $PROVIDER" || true
echo "── setup in $DEMO (reviewer on $PROVIDER)"

# The reviewer's wrapper waits for work and starts the agent once
PROMPT="You are the reviewer node of a governed agent network in this repository. Use only shell commands that start with 'crane-request'; a hook answers them, and its answer (even when shown as a denied command) is the result. 1) Run 'crane-request inbox'. 2) Accept the inspection request with 'crane-request accept ID' and note the lease number. 3) Read the exact patch with 'crane-request artifact REF' (REF is the artifact_ref in the request). 4) Return one concrete change request: crane-request reply ID --kind inspection.result --verdict changes_requested --digest DIGEST --finding \"TEXT\" --lease N, with the digest from the request. Do not edit any file."
export PROMPT
SHELL_PATH="$BASH"   # this shell by its full path (on Windows a bare 'bash' may be WSL's)
command -v cygpath >/dev/null && SHELL_PATH="$(cygpath -w "$BASH")"
crane agent wrap reviewer --wake --poll 2 --cooldown 0 --max-wakes 1 -- "$SHELL_PATH" -c "$PROVIDER_COMMAND" >"$DEMO/agent.out" 2>"$DEMO/agent.err" &
WRAP=$!
for _ in $(seq 1 50); do crane agent list --format json | grep -q '"wakeable": true' && break; sleep 0.2; done

# The editor changes the ticket UI and asks for an inspection
sed -i.bak 's#<button disabled={!eligible}>#<p className="sla">SLA clock starts when the ticket is created</p>\n      <button disabled={!eligible}>#' src/ui/TicketCard.tsx && rm -f src/ui/TicketCard.tsx.bak
git diff -- src/ui/TicketCard.tsx >"$DEMO/patch.diff"
git commit -qam "show when the SLA clock starts"
BEFORE="$(git rev-parse HEAD:src/ui/TicketCard.tsx)"
SENT="$(crane message send --as editor --to reviewer --kind inspection.request --revision "$(git rev-parse --short HEAD)" --patch "$DEMO/patch.diff" --question "Does the UI preserve the escalation eligibility rule?" --key live-1 --format json)"
grep -q '"state": "QUEUED"' <<<"$SENT"; report $? "the request is queued for a connected wake wrapper (not WAITING_FOR_AGENT)"
RUN="$(grep -oE '"correlation_id": "[^"]+' <<<"$SENT" | head -1 | sed -E 's/.*"//')"

# Wait for the agent (at most 15 minutes); from here every check reports instead of stopping
set +e
for _ in $(seq 1 450); do kill -0 "$WRAP" 2>/dev/null || break; sleep 2; done
if kill -0 "$WRAP" 2>/dev/null; then kill "$WRAP"; report 1 "the agent finished within 15 minutes"; else wait "$WRAP"; report $? "the wrapper started $PROVIDER once and it exited with 0"; fi

INSPECT="$(crane run inspect "$RUN" --format json || true)"
grep -q '"accept"' <<<"$INSPECT" && grep -q '"reviewer"' <<<"$INSPECT"; report $? "the agent accepted the request through its hook (a lease was taken)"
grep -q 'artifact.read' <<<"$INSPECT"; report $? "the agent read the exact patch through the broker"
EDITOR_INBOX="$(crane inbox --as editor --format json)"
grep -q 'changes_requested' <<<"$EDITOR_INBOX"; report $? "the editor received a changes_requested result on the digest it sent"
[ "$(git rev-parse HEAD:src/ui/TicketCard.tsx)" = "$BEFORE" ] && git diff --quiet -- src; report $? "the reviewer changed nothing in the checkout"

echo "── the agent's output: $DEMO/agent.out (kept only with KEEP=1)"
tail -20 "$DEMO/agent.out" | sed 's/^/   /'
[ "$FAILED" = 0 ] && echo "live check of $PROVIDER passed" || echo "live check of $PROVIDER failed"
exit "$FAILED"
