# Agent network: governed communication, workflows, and fleets

Coding agents can work together in a repository: an editor asks a reviewer to inspect the exact
patch, the reviewer requests one revision, and a tester runs the approved suite once the review
passes. Every agent runs behind a Crane-controlled wrapper. That wrapper is the addressable node,
and it holds the agent's policy, task, mailbox, and execution rights.

Two rules hold throughout:
- **An edge permits only its declared communication.** The graph says which node may send which
  kinds of message to which other node.
- **A message never grants tool access.** What an agent may read, write, or run comes from its
  node's signed policy, enforced by its hooks, whatever any message says.

The network is optional. A repository without `.crane/network.json` behaves exactly as before:
hooks add nothing, `crane agent` keeps its other commands, and uploads carry
`{"enabled": false}`.

## Quick start (MER-184)

An owner drafts the preset, reads the permissions it grants, and activates it with the exact
policy version shown. Agents cannot activate it.

```
crane network init --preset review --task MER-184 --suite "npm test" --write "src/**" --revisions 2
crane network simulate --draft --from editor --to reviewer --kind inspection.request
crane network diff
crane network approve --confirm net-5d390ab6f1fe --reason "MER-184 review workflow"
crane agent credential editor && crane agent credential reviewer && crane agent credential tester
```

Each agent then runs behind its wrapper, for example
`crane agent wrap reviewer -- claude`. The agent uses its typed tools through `crane-request`:

```
crane-request inbox
crane-request accept m-1
crane-request artifact patch-1
crane-request reply m-1 --kind inspection.result --verdict changes_requested \
  --digest fc5a178e... --finding "Show the SLA deadline computed from createdAt" --lease 1
```

The operator sees the whole handoff and every decision:

```
crane run inspect run-1
crane agent pause reviewer --reason "hold the reviewer"
```

The reproducible walkthrough is `scripts/demo-network.sh` (30 checked steps, local only; see
[Demo](#demo)).

## The topology

The signed topology (format `crane-network-topology/v1`) is scoped to one tenant, one repository,
and optionally one task.

| Part | What it says |
|---|---|
| Node | `id`, `role`, `provider` (claude, codex, copilot, gemini, local), `owner`, `operations` it may perform, `read_scopes` and `write_scopes` (globs), approved `commands`, the kinds it `subscribes` to, an optional `parent` and `delegation_ceiling`, `budgets`, `approval_required`, `expires_at`, `activation` (hold or wake), and the `result_evidence` a passing result must cite |
| Edge | `from`, `to` (a node, or `fleet:ID`), `intent`, `kinds`, an optional `condition`, `prerequisite` (true for a dependency), and a loop `bound` |
| Join | A gate holding a node until `all`, `any`, or a `quorum` of distinct sources return a verdict on the current revision |
| Fleet | Interchangeable members addressed together. `on_leave` says whether the fleet shrinks or fails the run when a member leaves |
| Limits | Hops per run, messages per thread, the run deadline, and spend |

The preset `review` drafts three nodes and four edges. `e-inspect` (editor → reviewer) carries
inspection requests. `e-revise` (reviewer → editor) carries findings and is bounded by `--revisions`
change requests. `e-test` (editor → tester) hands over the approved revision. `e-report`
(tester → editor) carries the suite's outcome and is bounded by the same number of failures. The
join `j-reviewed` holds the tester until the reviewer passes the current revision.

### Validation

`crane network validate` and `crane network approve` refuse a topology that cannot be enforced.
Every finding has a stable code, and a cycle finding names its exact path:
- `LOOP_UNBOUNDED`: a communication cycle with no bounded edge, for example
  `editor -> tester -> editor`.
- `DEPENDENCY_CYCLE`: a circular prerequisite, including joins. It can never start, so it is
  reported apart from an allowed review loop.
- Delegation: `DELEGATION_EXCEEDS_PARENT` (a child holds more than its parent may delegate) and
  `PARENT_CYCLE`.
- Roles: `ROLE_CONFLICT`, for example a reviewer holding `checkout.write`.
- Gates: `JOIN_UNSATISFIABLE`.
- Administrative operations: `ADMIN_OPERATION`. A node can never hold policy.sign, policy.change,
  node.control, scope.approve, or run.unbounded.
- Provider: `WAKE_UNSUPPORTED`, a warning when a node asks to be woken but its provider cannot be.

## State machines

| Machine | States |
|---|---|
| Node (operator) | `enabled` → `paused` / `draining` → `enabled`; `revoked` (final unless an admin reissues with `--reinstate`); `expired`. A stale heartbeat is reported apart (`stale_heartbeat`), never as a pause |
| Presence | `online` (connected, holding work), `idle`, `disconnected` (not seen in 90 s), `unknown` (never connected) |
| Delivery | `QUEUED` or `WAITING_FOR_AGENT` → `DELIVERED` → `RECEIVED` → `ACCEPTED` → `COMPLETED`; or `FAILED`, `EXPIRED`, `DEAD_LETTERED`, `CANCELLED`, `SUPERSEDED` |
| Work | `Queued`, `Accepted`, `Running`, `Succeeded`, `ChangesRequested`, `Failed`, `Cancelled`, `Expired`, `Superseded`, `Reconcile` |
| Run | `RUNNING`, `PAUSED`, `COMPLETED`, `FAILED`, `CANCELLED`, `BUDGET_EXHAUSTED` |
| Authority | Every decision is `ALLOW`, `REQUIRE_APPROVAL`, `DENY`, `QUARANTINE`, or `ERROR`. Results carry an assessment (`COMPLIANT`, `VIOLATION`, `SUSPICIOUS`, `UNRESOLVED`) |

## Delivery semantics

- **Durable store.** The broker keeps its store in this machine's runtime directory
  (`network/broker.json`, written under a lock and atomically; artifacts in
  `network/artifacts/`). A restarted broker continues where it stopped.
- **At least once, with receipts.**
  - A delivered message that is not acknowledged is delivered again after a bounded backoff
    (1 s doubling, at most 60 s), up to 8 attempts, then dead-lettered (`MAX_ATTEMPTS`).
  - Messages expire after their lifetime (`TTL_EXPIRED`).
  - More than 8 messages in flight to one node applies backpressure.
- **Idempotency.**
  - Every send carries a key. The same key with the same content returns the stored message and
    spends no hop. The same key with different content is refused (`IDEMPOTENCY_CONFLICT`).
  - The CLI derives a key from the content when none is given.
- **Leases and fencing.**
  - Accepting a request takes a lease (holder, generation, epoch, expiry). A reply under an older
    lease is refused (`STALE_LEASE`).
  - Issuing a new credential bumps the node's epoch, which fences every older lease.
- **External effects.**
  - An agent declares an effect before doing it (`effect begin`) and confirms it after
    (`effect done`).
  - If the lease is lost in between, the outcome is `Unknown`. The next holder must reconcile it
    (`--happened yes|no`) before any retry (`RECONCILE_REQUIRED`).
- **Supersession.** A new revision supersedes open requests for the old one. A late result for an
  obsolete revision stays visible as `SUPERSEDED`, and it never satisfies a gate
  (`RESULT_SUPERSEDED`).
- **Policy changes.** Undelivered messages sent under an older policy version are dead-lettered
  (`POLICY_CHANGED`).
- **Waiting and waking.**
  - A message is `WAITING_FOR_AGENT` when every recipient is disconnected or has never connected;
    otherwise it is `QUEUED`.
  - `crane agent wrap NODE --wake -- PROGRAM` keeps the node connected (a heartbeat every 20 s)
    and checks its queue every `--poll` seconds (default 5). When messages wait for it, it starts
    PROGRAM, once at a time, at most every `--cooldown` seconds (default 30), and stops after
    `--max-wakes N` runs, exiting with the last run's exit code.
  - A paused or draining node is never woken; a revoked or expired node, or a refused check,
    stops the wrapper.
  - The program gets `CRANE_NETWORK_NODE`, `CRANE_NETWORK_TOKEN_FILE`, `CRANE_NETWORK_BROKER`
    (when given) and `CRANE_NETWORK_WAKE` (how many messages wait).

## Graph execution

- **Cycles and prerequisites.** A review loop is a cycle closed by a bounded edge, and it is
  allowed. A circular prerequisite is refused at validation.
- **Loop bounds.**
  - A bounded edge counts the results with its verdict. Past the bound, the run stops with
    `LOOP_BUDGET_EXHAUSTED`, keeps its evidence, and cancels what is open.
  - Resubmitting the same revision is no progress (`LOOP_NO_PROGRESS`).
  - Past the loop's deadline, results are refused (`LOOP_DEADLINE_PASSED`).
- **Joins.**
  - `all`, `any`, and `quorum` count distinct sources on the current revision. A second vote from
    the same member is a duplicate and is ignored.
  - When a join is satisfied, the broker sends `dependency.ready` from `crane`. Until then, work
    for the gated node is refused (`DEPENDENCY_NOT_READY`).
- **Fleets.**
  - A request to `fleet:ID` reaches every member, and the first to accept takes the lease
    (`LEASE_HELD` for the others).
  - A revoked member leaves the fleet. Under `fail_run`, the run fails when a required member
    leaves.
- **Budgets.** Hops, messages per thread, the node's message budget, spend, and the run deadline
  are shared by every descendant of a run. Retries never replenish them.

## Security

- **Identity comes from credentials, never from the message.**
  - A node's credential (`cnt.NODE.HEX`) is shown once by `crane agent credential NODE`; the broker
    keeps only its digest.
  - A claimed `from`, a claimed authority, or a tenant field in a payload is ignored and noted
    (`CLAIM_IGNORED`) or refused (`CROSS_TENANT`).
- **Administrative controls need separate authorization.**
  - Pause, resume, drain, revoke, reroute, credentials, and run controls need an admin proof,
    signed with the machine's signing key (domain `crane/network/admin/v1`), valid for 5 minutes,
    and guarded against replay.
  - Agents cannot run them, because the CLI gate keeps agents to read-only commands.
- **An agent can request authority but cannot grant it.**
  - Delegation beyond the sender's scope is refused (`DELEGATION_EXCEEDS_SCOPE`).
  - A recipient lacking the operation is refused (`RECIPIENT_NOT_AUTHORIZED`).
- **Hooks enforce the node's signed policy on every tool call.**
  - A reviewer's edit is refused with `NETWORK_ROLE_READ_ONLY` ("may read but not edit the
    checkout").
  - The other codes: `NETWORK_WRITE_SCOPE`, `NETWORK_READ_SCOPE`, `NETWORK_COMMAND` (only approved
    commands), `NETWORK_NODE_PAUSED`, and `NETWORK_NODE_REVOKED`.
  - Each decision is recorded, so `crane run inspect` shows why the reviewer could read the patch
    but could not edit it.
- **Payloads are screened.**
  - Refused: forbidden fields (credentials, hidden reasoning, transcripts), oversized payloads,
    secrets, and schema violations.
  - Patches must be text diffs of at most 256 KiB, and they are redacted when read.
  - The decision log is hash-chained (`chain.ok`).
- **Evidence must be real.** A pass that cites `flow_context` is refused (`FLOW_CONTEXT_EMPTY`)
  when no Flow covers the patch's files: the fetched context (receipt `flow_context:none`) is
  empty. The context lists the covering Flows (from the signed governance zones and each Flow's
  `include` globs), the uncovered paths, and the Flows' context packs. The reviewer can still
  request changes or fail the patch, or ask the owner to cover the files with a Flow.
- **Off this machine, only over TLS.** The broker refuses to listen on a non-loopback address
  without `--tls-cert` and `--tls-key` (`REMOTE_REQUIRES_TLS`). A worker on another machine trusts
  only the CA in `CRANE_NETWORK_CA` (PEM), reaches `https://HOST:PORT` with `--broker` or
  `CRANE_NETWORK_BROKER`, and authenticates with its node credential (handed over with
  `crane agent credential NODE --out FILE` and `CRANE_NETWORK_TOKEN_FILE`).
- **The network fails closed.** If the signed state fails verification (for example a hand-edited
  `.crane/network.json`), every network command answers `INTEGRITY_FAILED`.

## Building any graph

The review preset is one graph. A network can be any directed graph whose cycles are bounded:
- **Shapes.** `crane network init --preset pipeline|ring|fanout|blank --nodes a,b,c
  [--provider P] [--laps N]` drafts one:
  - pipeline: a → b → c, with result edges back; the run completes when the last node passes;
  - ring: a → b → … → a, where the closing edge allows `--laps` messages (it counts every message,
    `counts_verdict: "*"`), with result edges back; the run completes when the first node passes;
  - fanout: the first node is the lead, the last the collector, the rest workers. The collector
    sits behind a join that waits for every worker's pass, and the run completes at the collector;
  - blank: nodes only.
- **Pieces.** `crane network node add|set|remove`, `edge add|set|remove`, `join add|remove`, and
  `limits` edit the draft one piece at a time. Each edit saves `.crane/drafts/network.json` and
  prints the validation findings (`DRAFT_VALID` or `DRAFT_INVALID`). Without a draft, the first
  edit starts from a copy of the active network.
- **Completion.** `completes_on` names the nodes whose passing completion finishes a run. It is
  empty in the review preset and in older topologies, where any passing completion finishes it, as
  before.
- **Validation** still requires a bounded edge on every cycle (`LOOP_UNBOUNDED`). A bound's
  progress signal is `new_revision` or `any`.
- **Joins without a revision.** A run started by a work request (not an inspection) has no
  revision; its joins count each source's results whatever revision they name.

Nothing is active until an admin approves the draft.

## Adapters and model switching

A node's adapter wraps its provider's own agent CLI. Crane still calls no model API itself.

| Provider | Command the adapter runs | Usage it reads |
|---|---|---|
| claude | `claude -p PROMPT --output-format json [--model M]` | `usage` (input, cache, output tokens) and `total_cost_usd` of its JSON result |
| codex | `codex exec --json [-m M] PROMPT` | the token usage of `turn.completed` events |
| gemini | `gemini -p PROMPT --output-format json [-m M]` | `stats.models.*.tokens` (prompt, candidates) |
| copilot | `copilot -p PROMPT [--model M]` | not reported: unknown |
| local | none: `crane agent wrap NODE -- PROGRAM` runs your program | none |

- `crane agent run NODE [--model M] [--prompt TEXT] [--wake ...]` starts the node's CLI through
  its adapter, behind the same wrapper as `crane agent wrap`. `--print` shows the command and runs
  nothing. The wrapper records one session per run (tokens, cost, time, exit code) with node op
  `usage`.
- `crane agent switch NODE --model M --reason TEXT` changes the model. The model must be one of the
  organization's available models for that provider (`crane flow models add`), or the switch is
  refused with `MODEL_NOT_AVAILABLE`; with no models listed it is allowed and says so. The model
  lives in `.crane/network-adapters.json` (unsigned; the last 20 switches are kept with who and
  why). `--provider P` changes the provider instead: that edits the draft, which an admin
  approves.
- `crane agent adapters` lists the adapters and each node's model; `crane agent usage [NODE]` lists
  sessions. `crane message usage --as NODE ...` records a session a node ran some other way.

**Only the claude adapter has been run against its real CLI** (Claude Code 2.1.295, 2026-12-24).
`crane agent run` started `claude -p ... --output-format json --model claude-haiku-5-5`; the agent
accepted a work request and replied with a pass through its hooks; the run completed; and the
session was recorded from Claude's own JSON (tokens, $0.0049, 14 s). Codex, Gemini, and Copilot
have not been run: their command forms and usage parsing follow each CLI's documented headless
mode and are unit-tested against sample output only. Every adapter is still marked `verified:
false`.

The wrapper gives an adapter-started CLI no standard input, since its prompt is an argument.
Without that, `claude -p` waited 3 seconds for input on every start.

To cap a session, add the CLI's own flags to the node's `args` in `.crane/network-adapters.json`,
for example `["--max-turns", "6", "--allowedTools", "Bash(crane-request:*)"]` for claude.

## Recommended models

`crane agent recommend [NODE]` suggests a model per node after its first finished run. It weighs:
- **outcome quality**: runs finished, completed, failed, denials, lost leases, failures, and
  revisions;
- **tokens and cost**: from the sessions; the cost is what the CLI reported, else a price from
  `.crane/network-prices.json` if one is set;
- **time**: seconds per session;
- **the model ladder**: the organization's `light`, `frontier`, and `strong` tags.

Actions: `wait_for_first_run`, `switch_observed_cheaper` (a model already tried here did as well
for less), `step_down` (clean runs: try the next lighter tag), `step_up` (problems: try the next
stronger tag), `stay`, `list_models`, `tag_current_model`, and `not_applicable` for local nodes.
Confidence grows with runs: low (1), medium (2–4), high (5+). Each row says why, estimates what it
saves, and gives the exact `crane agent switch` command. **It is only a recommendation: nothing
switches by itself.** No prices ship with Crane; without a reported cost or a price, the saving
is "unknown".

## Live view

`crane run live [RUN]` is a snapshot of the network now:
- each running or paused run (and runs that finished in the last 10 minutes): its state, hops,
  elapsed time, the nodes holding its work (with the message, kind, and since when), what waits
  where, and its latest events;
- each node: presence, operator state, work held, queue, held messages, and what its wrapper is
  running;
- each edge: whether it is held, and how many messages are in flight on it.

`crane run watch [RUN] [--interval S]` redraws it every few seconds in the terminal. Locally the
snapshot includes the summary or question of each message; the uploaded one does not.

## Controlling delivery

People decide how messages move:
- **Per edge, in the policy.** `delivery: hold` on an edge (`crane network edge set E --delivery
  hold`) keeps every message it carries as `HELD` until a person releases it. It is part of the
  signed topology; `auto` (the default) is omitted, so older topologies keep their digests.
- **Per edge, now.** `crane network edge hold|release EDGE --reason` pauses an edge without a
  policy change. New messages on it wait as `HELD`; releasing the edge lets them go.
- **Per message.** `crane message hold|release|drop|retry ID --reason` and `redirect ID --to NODE
  --reason`:
  - hold: a queued or delivered message waits;
  - release: it is queued again (or waits for its agent);
  - drop: it is cancelled;
  - retry: a dead letter is sent again if its edge still permits it;
  - redirect: it goes to another node, only if an edge permits that (`REDIRECT_NOT_PERMITTED`).
- **Seeing it.** `crane message held` lists held messages with the commands that move them;
  `crane message explain ID` shows a message's history, its decisions, and what can be done next;
  `crane network edges` shows each edge's delivery, hold, and traffic.

Every control is an admin action (signed admin proof, or the local store), needs a reason, and is
recorded as a decision (`delivery.ACTION`). A held message is not shown to its recipient: its
inbox says only how many wait. A held message still expires at its TTL.

## Surfaces

### CLI

| Task | Command |
|---|---|
| Draft, show, validate, diff, simulate | `crane network init --preset review`, `show [--draft]`, `validate [--draft]`, `diff`, `simulate --from N --to N --kind K [--draft]` |
| Activate, roll back (admin) | `crane network approve --confirm VERSION --reason TEXT`, `crane network disable --reason TEXT` |
| Agents | `crane agent list`, `capabilities`, `credential NODE [--reinstate] [--out FILE]`, `wrap NODE [--wake [--poll S] [--cooldown S] [--max-wakes N]] -- PROGRAM` |
| Controls (admin) | `crane agent pause|resume|drain NODE --reason`, `revoke NODE --reason [--yes]` (without `--yes` it shows the revocation scope and exits 4), `reroute NODE --to NODE --reason` |
| Messages (as a node) | `crane message send|ack|accept|reply|artifact|context|effect|heartbeat|status --as NODE` |
| Inbox | `crane inbox --as NODE [--wait S]`; the operator view is `crane inbox NODE` |
| Runs | `crane run list`, `inspect RUN`, `pause|resume|cancel RUN --reason` |
| Broker | `crane network broker [--listen ADDR] [--port-file FILE] [--tls-cert PEM --tls-key PEM]` (HTTP, or HTTPS with a certificate; TLS is required off loopback; contract `crane-network-transport/v1`) |
| Build | `crane network init --preset pipeline|ring|fanout|blank --nodes A,B,C [--provider P] [--laps N]`, `node add|set|remove`, `edge add|set|remove`, `join add|remove`, `limits` |
| Models | `crane agent run NODE [--model M] [--print]`, `switch NODE --model M --reason`, `adapters`, `usage [NODE]`, `recommend [NODE]` |
| Live | `crane run live [RUN]`, `crane run watch [RUN] [--interval S]` |
| Delivery (admin) | `crane message hold|release|drop|retry ID --reason`, `redirect ID --to NODE --reason`, `held`, `explain ID`; `crane network edges`, `edge hold|release EDGE --reason` |
| Report | `crane network report`: the network section of this machine's upload, exactly as DataSea receives it |

Every command prints text, or the JSON envelope with `--format json`; both describe the same
result. Exit codes follow the CLI protocol:
- 0: ok;
- 3: denied or failed;
- 4: approval required (for example `REVOCATION_SCOPE`);
- 5: unresolved.

Agents may run the read-only views (`agent list`, `adapters`, `usage`, `recommend`, `network
show`, `validate`, `diff`, `simulate`, `capabilities`, `edges`, `run list`, `run inspect`, `run
live`, `message held`, `message explain`) while the operator switch allows them. `run watch`
never ends, so it is not among them.

| Environment variable | Meaning |
|---|---|
| `CRANE_NETWORK_NODE` | The node a session is bound to (set by `crane agent wrap`); its hooks enforce that node's policy |
| `CRANE_NETWORK_BROKER` | The broker URL (`local`, or unset, uses the store directly) |
| `CRANE_NETWORK_TOKEN`, `CRANE_NETWORK_TOKEN_FILE` | The node credential; by default the file `crane agent credential` wrote on this machine |
| `CRANE_NETWORK_CA` | PEM file of the CA that signed a remote broker's certificate; HTTPS brokers are trusted only through it |
| `CRANE_NETWORK_WAKE` | Set for a program a wake-mode wrapper started: how many messages wait |

### Agents' typed tools

An agent bound to a node runs `crane-request inbox | ack | accept | artifact | network context |
send | reply | effect | status`. Its pre-tool hook answers these requests, and the agent never
calls Crane itself. `crane-request help` lists the tools.

### DataSea: Agents → Network, Inbox, Runs

- **Network**
  - The signed topology as a graph and as an equivalent table (the same edges, in the same order).
  - Node cards show name, role, provider, presence, work state, task, queue depth, and last
    contact. The page also has edge labels, a legend, search, filters (presence, state, role,
    stale heartbeat), and collapsible fleets.
  - A drawer per node shows its permissions, parent, revision, pending messages, recent decisions,
    and the controls. The controls appear as the exact admin commands, and revocation shows its
    scope first.
  - Positions are moved with the arrow keys and saved in the browser, apart from the signed
    topology.
  - A pending draft that fails validation shows the invalid path on the graph.
- **Without a network**
  - **Create review workflow** builds the draft (task, tenant, write scopes, suite, revisions,
    providers) and lists roles and connections.
  - It previews a message. The preview is labeled as such: the broker also checks budgets, gates,
    and payloads.
  - It shows the permissions activation would grant, and the commands an admin runs on a machine.
- **Inbox:** open messages per recipient with their delivery state, plus dead letters with the
  reason.
- **Runs:** the ordered handoff, gates, loop counters, and every decision with its reason codes.
- **Live snapshot** (on the Network page):
  - It is labeled "As of the last upload" with its time and age, and called stale after 10
    minutes. **DataSea is not a live connection**: it shows what a machine uploaded. The page
    says so, and points to `crane run watch` and the VS Code panel for live progress.
  - Nodes that held work at upload time are highlighted; held edges are dotted and marked HELD,
    with the number of messages in flight.
  - Held messages offer their release and drop commands to copy.
  - The drawer shows the node's model, its session totals, and the recommendation with its
    switch command.
  - The page re-reads the report every 30 seconds while open.

Machines upload structure and state only. Payloads, findings, questions, patches, credentials, and
code never leave them, and explanations pass the secret screen.

### VS Code: Landscape → Agent Network

- **The view.** It shows the agent this window acts as (setting `foxx.networkNode`), its compact
  inbox with states in words, and each message's thread.
- **Request inspection** (editor context menu or the Source Control menu):
  - It takes the committed patch of the file (it asks you to commit first, because reviews name a
    revision).
  - You choose the recipient, the question, and a due time.
  - A preview shows recipient, scope, patch digest, due time, the question, and what the recipient
    may not do, before anything is sent.
- **Reviewer actions:**
  - Inspect diff: takes the lease, reads the patch through the broker, and checks its digest.
  - Request changes.
  - Return finding: a pass first fetches the Flow context, so the cited evidence is real.
- **No interruptions.** The view refreshes every 20 seconds while visible, never within 4 seconds
  of typing. New messages only update the badge.

**Agent Network editor** (`Landscape: Open Agent Network Editor`, or the button on the view):
- **Build.** Start from a shape, add nodes, click a node in the graph to set its role, provider,
  permissions, and activation, connect nodes (kinds, loop bound, delivery, result edge), and set
  the limits. Every edit runs the `crane network node|edge|join|limits` command and shows the
  draft's findings at once. Simulate asks Crane whether a message would pass; Diff opens what
  activation would grant.
- **Approve.** It types `crane network approve --confirm VERSION --reason ...` in a terminal
  ("Landscape · Crane admin"); an admin presses Enter and gives the key's passphrase there. The
  panel signs nothing.
- **Live.** While the panel is visible it reads `crane run live` every 2 seconds: working nodes
  are blue, nodes with held messages amber, held edges dotted. Held messages can be released,
  redirected, or dropped, and any message held; those are admin actions, typed in the terminal the
  same way.
- **Models.** Each node's model and recommendation; Apply runs `crane agent switch` with your
  reason.

## Providers

`crane agent capabilities` lists what each provider can do:

| Provider | Send | Poll | Resume | Cancel | Wake (started by `wrap --wake`) | Tested with |
|---|---|---|---|---|---|---|
| claude | yes | at its next hook | wake wrapper | denies the next tool call | `claude -p PROMPT` | hook payloads |
| codex | yes | at its next hook | wake wrapper | denies the next tool call | `codex exec PROMPT` | hook payloads |
| copilot | yes | at its next hook | wake wrapper | denies the next tool call | `copilot -p PROMPT` | hook payloads |
| gemini | yes | at its next hook | wake wrapper | denies the next tool call | `gemini -p PROMPT` | hook payloads |
| local | yes | long poll | automatic | revokes the lease | the wrapped program | processes |

A hosted agent receives at its next tool call. Without a wake wrapper, a message to an agent that
is not connected waits as `WAITING_FOR_AGENT` until its next contact. With one, the message is
queued and the wrapper starts the provider's headless command. The commands in the table are the
providers' documented non-interactive modes; Crane runs whatever PROGRAM you give it.

**Claude has been tested live; Codex, Copilot, and Gemini have not.** On 2026-12-24,
`scripts/provider-live-check.sh claude` passed all six steps with a real Claude Code session
(Haiku, capped at 8 turns, 5 used, $0.0084). The reviewer was woken by its wrapper, took the
lease, read the exact patch through the broker, and returned a concrete `changes_requested`
finding on the digest, and the checkout was unchanged. Every step was judged from what Crane
recorded. In the agent's JSON its `crane-request` calls show as permission denials: that is how
the hooks answer them.

The other providers are exercised through their hook payloads only. The wake path is also tested
with a real wrapper starting a real Crane process
(`a_wake_wrapper_starts_the_agent_when_work_is_queued`). The script is billed to your account, so
it runs only with `CRANE_LIVE=1`, and neither CI nor the tests run it. To keep it cheap, pass
`PROVIDER_COMMAND='claude -p "$PROMPT" --model haiku --allowedTools "Bash(crane-request:*)"
--max-turns 8 --output-format json'`.

## Storage

| What | Where | Signed |
|---|---|---|
| The active topology | `.crane/network.json` (format `crane-network-store/v1`), covered by `manifest.network_digest` | yes |
| The draft | `.crane/drafts/network.json` | no |
| The graph layout (positions, collapsed fleets) | `.crane/network-layout.json`, and the browser's local storage on DataSea | no |
| Each node's model and the switch history | `.crane/network-adapters.json` (format `crane-network-adapters/v1`) | no |
| Optional model prices for cost estimates | `.crane/network-prices.json` (`{"models": {"M": {"input_per_million", "output_per_million"}}}`), written by you | no |
| Edge holds and sessions | the broker store (`edges`, `sessions`; older stores read with both empty) | no (hash-chained decisions) |
| The broker store, artifacts, and the decision log | runtime directory `network/` | no (hash-chained) |
| Node credentials | `network-credentials/NODE.token` in this machine's trust directory, owner-only | no |

## Migration and rollback

- **Forward.**
  - Drafting changes nothing that is signed.
  - `crane network approve` adds `network.json` and the manifest field `network_digest`. Every
    other manifest digest is unchanged.
  - Manifests without a network carry no such field, so existing repositories verify as before.
- **Older Crane.** Once a network is approved, a Crane older than this release fails manifest
  verification, because it does not know the field. This is the same as with anchors.
- **Rollback.**
  - Run `crane network disable --reason TEXT`. It is a signed change that removes `network.json`
    and the manifest field, after which an older Crane verifies again.
  - Delete `.crane/drafts/network.json` and `.crane/network-layout.json` if they are no longer
    wanted.
  - The broker store in the runtime directory can be kept for audit, or deleted.
  - These steps are tested in `activation_migrates_forward_and_disable_rolls_back`.

## Demo

`scripts/demo-network.sh` runs the MER-184 workflow end to end, local only. There is no
deployment, no policy activation on a real repository, no cloud write, and no publishing.

- **Setup.** It uses a temporary repository with the merchant fixture and its ticket UI, an
  isolated `CRANE_HOME`, and a broker in its own process reached over HTTP.
- **The agents.** The script drives the three agents with their own credentials (`--as NODE`),
  standing in for agents behind `crane agent wrap`.
- **The checks:**
  - the gate holds the tester;
  - the reviewer reads the patch and its hook refuses an edit;
  - a result without the digest, a same-revision resubmission, and a pass without Flow context
    are each refused;
  - the review loop completes and the suite runs;
  - the run shows the full handoff and `NETWORK_ROLE_READ_ONLY`;
  - pausing the reviewer works, and revocation asks for confirmation.

`KEEP=1` keeps the temporary repository. `REPORT=FILE` also saves what the upload would carry
(`crane network report`).

## Tests

| What | Where | Runs in |
|---|---|---|
| Unit tests (validation, sends, capabilities, the hash chain, shapes, `*` bounds, `completes_on`, unchanged digests, adapter commands and usage parsing) | `src/network/tests.rs` | CI "Testing: Rust unit tests" |
| Held edges and messages (hold, release, drop, edge pause, redirect refusal, the live view), ring laps, fan-out completing at its collector, model switch, usage, and recommendation | `tests/network.rs` | CI "Feature: Agent network" only |
| VS Code editor helpers (the commands each edit runs, the live drawing) and the panel's script | `extensions/foxx/src/test/networkEditor.test.ts`, `webviews.test.ts` | extension `npm test` |
| Multi-process journeys (broker restart, delivery, security, graph, migration, TLS from a second clone, Flow context, wake) | `tests/network.rs` | CI "Feature: Agent network" only |
| The demo | `scripts/demo-network.sh` | CI "Feature: Agent network" |
| DataSea page functions | `tests/dashboard/network.test.js` (`node --test tests/dashboard/*.test.js`) | CI "Feature: Agent network" |
| DataSea pages in headless Chrome (graph and table, search, drawer, keyboard moves, revoke confirmation, Inbox, Runs, the live snapshot of a run in progress, the wizard, repository scoping, no script errors) | `tests/dashboard/network.browser.js` | CI "Feature: Agent network", against the demo's report and the checked-in one |
| The `/api/network` route and its scoping | `tests/dashboard.rs` | CI "Feature: DataSea service" (needs MongoDB) |
| VS Code: request inspection, inspect the diff, request changes, in a real Extension Host | `extensions/foxx/src/e2e/network.e2e.ts` via `scripts/editor-e2e-network.sh` | locally only (needs VS Code) |
| A live hosted agent | `scripts/provider-live-check.sh` | only on request (`CRANE_LIVE=1`; billed). Passed with claude (Haiku) on 2026-12-24 |

The browser test drives the real pages and a real Chrome; a small local server stands in for the
DataSea service and answers `/api/me` and `/api/network` with a report Crane produced.

## Gaps

- Only Claude has been run live: once through the live check script, and twice through `crane
  agent run`. No live Codex, Copilot, or Gemini session has been run, and their headless commands
  and usage parsing are checked against sample output only. Copilot reports no usage, so its cost
  and tokens stay unknown.
- In the second `crane agent run` session, Claude exited with code 1 although its work completed
  and its usage was recorded. The cause was not captured; the likeliest is reaching the
  `--max-turns 6` cap.
- Recommendations have been tested with recorded sessions, not with real model runs; their
  savings are estimates, and "unknown" without a reported cost or a price you set.
- The VS Code Agent Network editor has unit tests for its helpers and a parse check for its page,
  but no Extension Host test drives it yet.
- The DataSea live snapshot is only as fresh as the last upload.
- The VS Code editor test runs locally, not in CI (CI has no VS Code). It passed 3 of 4 local
  runs; the first failure happened before failures printed their reason, so its cause is unknown.
- The browser test serves the pages from a stub of the DataSea service, not the service itself.
- The broker is still one process with one store. Workers on other machines reach it over TLS,
  but there is no replication or failover, and certificates are provisioned by hand.
- Layouts saved on DataSea stay in that browser. `crane network layout --set JSON` writes the
  repository's layout file.
