# Flows as a knowledge base

A flow in `.crane/governance.yaml` says where a piece of work starts and which zones it runs
through. The flow knowledge base adds what engineers and agents need to work on it safely:

- the call graph Crane traced from its starting point, reviewed and approved by a person;
- typed context: queries, metrics, latency budgets, files, notes, and links;
- a priority that routes the work to models of the right tag (strong, frontier, light);
- the people designated on it, linked to Jira and Slack;
- tests written for it, with their assumptions and mock data, some required in every release;
- subagents that work on it (and on other flows and zones), within limits only a person changes.

The knowledge is signed in `.crane/flows.json`, which the manifest covers like `bricks.json`.
Agents and the dashboard read it. Only a person on a machine with an admin key changes it.

## Connect files and require reading

Zones set autonomy for an area of code. A Flow carries shared context across
the files and zones involved in a task. Connecting a file to a Flow never
relaxes its Zone rules.

In VS Code, run **Landscape: Connect Files or Attach Required Flow Context**.
Choose an existing flow. Select **Connect files** to add several project files
to its include list in one signed change. Run the same command again and choose
**Text**, **Verified link**, **PDF document** or **Other file**. Review the
material before signing. Only include content suitable for repository history.

For a flow named `checkout`, the equivalent reading commands are

```sh
crane flow context add checkout --kind note --title "Retry rule" --value "Keep the original order key." --required
crane flow context add checkout --kind link --title "Billing guide" --value https://example.org/billing --excerpt "Use the same key on retries." --required
crane flow context add checkout --kind file --title "Payment policy" --file docs/payments.pdf --required --extract
```

The signer verifies a link's content. Crane validates the HTTPS address and
stores the reviewed passage. It never retrieves a changing page in the hook.
For a file, choose a reviewed passage with `--excerpt` or extract all text from
a local UTF-8 document or text-based PDF with `--extract`. Extraction accepts
non-hidden repository files up to 8 MiB and 8 KiB of text. Use an excerpt for
scans, larger readings and other formats. PDF extraction uses Poppler's
`pdftotext`. Set `CRANE_PDFTOTEXT` to its absolute path if the default
installation is unavailable.

Before a hooked write or execution identified as touching this Flow, the
agent must request `crane-request flow checkout`. Crane returns the signed
passages and records retrieval for this session, agent and revision of the
reading list. Retrieval does not prove comprehension or authorize a write.
A new session or changed reading list requires retrieval again. Update the
signed passage when a source changes. Existing optional context stays optional.

In DataSea, open **Engineering → Flows → Context** to request a reviewed
attachment or inspect **Flow activity**. A dashboard request needs local
admin application. The next configured workspace upload carries signed-change
metadata including actor, time, flow definition changes and attachment IDs.
File and link excerpts are omitted from the activity feed. The dashboard
can receive note and URL values, and any passage entered in a dashboard request.
The original binary stays local.

## Tracing a flow

Give Crane a starting point: a function, a method, an RPC handler, or any symbol written as
`SYMBOL`, `Type.SYMBOL`, or `path:SYMBOL`. Crane follows the calls through the repository with
its lexical call-graph index and saves the result as a draft in `.crane/drafts/flows/ID.json`.

```
crane flow trace --from app/pay.py:CheckoutService.submit --flow checkout --description "Pay for an order"
crane flow draft checkout                 # the call tree, what was not followed, the digest
crane flow retrace checkout --reason "send() retries now"   # a new revision
crane flow rewind checkout --to 1         # review an earlier revision again (nothing is deleted)
crane flow approve checkout --reason "reviewed the call graph"
```

- **Deterministic.** The same code gives the same trace and the same digest. A call that matches
  no definition (external or dynamic) or several (ambiguous) is listed as not followed, never
  guessed.
- **Revisions.** A draft keeps every revision (up to 50). Retrace adds one, and rewind makes an
  earlier one current. Each revision shows what changed since the one before.
- **Approval.** `approve` adds a new flow to `.crane/governance.yaml`, with a context pack written
  from its trace. Comments and the layout of the rest of the file are kept, and the file must read
  back as the old one plus exactly this flow and pack. It also records the trace in the signed
  knowledge, in the same signed generation as `crane governance sign`. If signing fails, the file
  is put back. `--proposed` adds the flow without enforcing it yet.
- **Drift.** A watcher with the `trace_drift` check retraces the approved trace and raises an
  incident when the call graph no longer matches its digest.

On DataSea, approving needs a code owner of `.crane/governance.yaml` (or a repository admin when
CODEOWNERS does not cover it). Every other knowledge change needs a code owner of
`.crane/flows.json`.

On DataSea, the Trace button is enabled once a flow is selected. It opens a panel from the right with
the call stack beside a waterfall, and the function, RPC, and external calls in it. This is the
static call order, not timing, and "RPC" is read from the names of calls and files: the call graph
is lexical and does not know what a call does at runtime.

## Context, priority, people

```
crane flow context add checkout --kind latency --title "Charge budget" --value 250 --threshold 300
crane flow context add checkout --kind query --title "Failed charges" --value "select ..." --file app/pay.py --lines 40-80
crane flow priority checkout P0 --enforce-model on
crane flow models add --provider claude --model claude-opus-5-5 --tag strong
crane flow models tag claude-sonnet-5-5 frontier       # at most one tag; none takes it away
crane flow routing P2 frontier,light
crane flow person add checkout --name Ana --role owner --github ana --jira PAY-12 --slack U0123
crane flow people suggest checkout        # the Git authors of the flow's files
```

**Context kinds:**

| Kind | For |
|---|---|
| query | a query that answers questions about the flow (SQL, logs, metrics) |
| metric | a value with a unit and a threshold |
| latency | a latency budget, in milliseconds |
| file | a file (and lines) to read first |
| note | a short fact |
| link | a dashboard, a runbook, a document |

Context is guidance: it never authorizes anything. Text that looks like a secret is refused, and
withheld from the dashboard.

**Models and tags:** each model the organization lists has at most one tag: **strong** (the most
capable), **frontier** (capable current models, smaller than the strong ones), or **light** (the
smallest and cheapest). A model without a tag is listed but never chosen. The tags replaced the
earlier tiers. A `flows.json` written with tiers still reads, and its signature stays valid:
frontier is strong, balanced is frontier, and fast is light. The next signed change writes tags.
`--tier` is refused with this mapping.

**Priority and models:** P0 routes to strong; P1 to strong, then frontier; P2 to frontier, then
strong; P3 to light, then frontier. `crane flow routing` changes a priority's tags. Inside a tag,
the organization's order decides, and the asking agent's own provider goes first. With
`--enforce-model on`, a change in the flow from a model outside its tags needs a person (rule
`FLOW_MODEL_ROUTING`). An unknown, untagged, or unreported model counts as outside. The rule only
tightens.

**People:** roles are author, owner, reviewer, and oncall. On an incident, Crane notifies the
people on call, else the owners, else everyone named:

- in Slack, mentioning a member id (`U…`);
- as a comment on the Jira issue that names them (`PAY-12`).

## Tests

An agent writes a test file, then proposes it with what it assumes and the mock data it uses, in
plain words. A person approves it, and can mark it required:

```
crane flow proposals                       # what agents proposed
crane flow proposals approve fpr_… --required
crane flow proposals reject fpr_… --reason "mocks the gateway too loosely"
crane flow test add checkout --file tests/test_pay.py --name "charges once" --description "..." --command "pytest tests/test_pay.py"
crane flow test require checkout charges-once [--off]
crane flow tests run --required            # in CI or a release step: fails while a required test fails
```

`tests run` runs each test's own command, never through a shell, and records the results that the
watchers' `required_tests` check reads. Add `crane flow tests run --required` to your release
workflow so every release checks the required tests.

## Subagents

A subagent has **no type**: what it does is the list of actions it is given, from one catalog
(`crane flow subagent catalog`, with the ceiling and integration each needs). A person creates one
(`crane flow subagent add`, on DataSea, or in Landscape), or an agent asks for one
(`crane-request watch`; a `--type` it still passes is ignored). A new one starts with the
read-only actions; `--config` gives it others.

Crane runs its checks without a model:
- `trace_drift`: a flow's call graph no longer matches the approved trace;
- `required_tests`: a required test failed its last run, or its file is gone;
- `denials`: agents were denied five times or more in a flow in the last hour.

**Flows and zones it works on.** A subagent's targets are any flows and zones of the repository:

- one flow;
- several flows;
- a zone that flows share (it covers every flow that runs through the zone: their checks,
  incidents, and context);
- or a mix.

A flow may have several subagents, and a subagent may **travel**:

```
crane flow subagent add checkout --purpose "watch payments" --targets zone:payments,flow:refunds
crane flow subagent travel wat_… --to flow:search             # also works on search
crane flow subagent travel wat_… --from flow:checkout         # leaves checkout
crane flow subagent travel wat_… --to flow:search --from flow:checkout   # moves
```

**Places.** Each flow and each zone holds at most 3 subagents, pending or active, and at most one
of them created by an agent. A subagent takes a place on every target it has, and a pending
travel holds its new place. The signed limits (`crane flow limit`) can only lower a flow's places,
and an agent session still starts at most 2 subagents. An agent's subagent works on the flow it
asked for. Only a person makes it travel.

**Bounds.** A subagent is constrained by all of its targets:
- its autonomy ceiling is at most the lowest ceiling among them;
- each of its actions needs no more than that ceiling.

A configuration that asks for more fails with every problem listed, and with how to resolve it:
raise the ceilings in `.crane/governance.yaml` (or list the model) first, then configure the
subagent again. Only a person's manual trigger reaches beyond its targets, for that one run, and it
is recorded:

```
crane flow subagent trigger wat_… --reason "incident drill" --beyond zone:ledger
```

When a flow or zone it works on is removed, the subagent leaves it and keeps the rest. It is
terminated only when nothing is left.

**Its model: a ladder.** Crane calls no model. A subagent's model is chosen from the
organization's tagged models (flow/ladder.rs):

1. When it is approved, it starts on **strong**.
2. After `quiet_days` (7 unless set) with no incident on any flow it covers, it steps down one tag:
   frontier, then light, where it stays.
3. An incident on any of its flows sends it straight back to strong, and the quiet days count again
   from the incident.

The model is the first available model of its tag, among the models it may use, in the
organization's order. When none has that tag, the nearest tag is used, the stronger one on a tie.
A person can:

- narrow the models it may use (`models`);
- pin one (`pinned_model`; the ladder keeps moving, so unpinning resumes it);
- change the quiet days (`quiet_days`).

```
crane flow subagent configure wat_… --config '{"models": ["claude-opus-5-5", "claude-haiku-5-5"], "quiet_days": 3}'
```

The model is handed to the agent that works for it:

- `notify_parent` and `propose_code_change` tell the parent session which model to use;
- `crane flow scenarios implement --model` (Landscape passes the flow's active subagent's model)
  gives it to the agent that writes tests.

Each step is kept with why it happened (note `FLOW_SUBAGENT_MODEL`), and `crane flow subagent list`
shows where each ladder stands.

**Configuration.** A subagent has actions, standing context, parameters, integrations, a ceiling,
targets, a branch (pull requests and code changes), and its models. Change it with a JSON object
merged into the current one: fields you give replace theirs, `null` resets one, and parameters merge
key by key.

```
crane flow subagent configure wat_… --config '{"branch": "incident/checkout", "parameters": {"jira_issue": "PAY-12"}}'
```

It has no volatile context of its own: when it runs, the common context of the flows it covers is
its volatile context.

**Approval.** Creating a subagent, changing its configuration, and travelling wait for a person's
approval, in Landscape or with `crane flow subagent approve|reject`. Crane checks the bounds, the
models, and the places again then.

**Runs.** When a check starts firing, Crane raises one incident on that flow and tells its people
and the parent session. Every active subagent that works on the flow and has actions beyond the
checks then runs them. A person can also run a subagent now (`crane flow subagent trigger`, or
**Run now** on DataSea). Every run is recorded, action by action, with what each service answered
and the model it handed over:

| Action | What it calls |
|---|---|
| `check_metrics` | Datadog monitors tagged `flow:FLOW` and Grafana alerts firing for `flow="FLOW"` (parameters `datadog_monitor_tags`, `grafana_matcher`) |
| `create_meeting` | A Google Meet: a Google Calendar event with a Meet conference (parameter `meeting_minutes`) |
| `page_oncall` | PagerDuty Events v2, Opsgenie alerts, or any webhook, chosen by the connection's URL; one page per incident |
| `open_pull_request` | The pull request of the designated branch into `base_branch` (default `main`); an open one is reported instead |
| `review_edits` | That pull request's files, compared with the traced files of its flows, posted as a comment when allowed |
| `notify_people` | Slack, with the meeting and pull request links of the same run |
| `notify_parent` | The parent session, with the model to use |
| `read_jira_ticket` | The Jira issue in `parameters.jira_issue` |
| `write_rca`, `update_flow_context` | Proposals a person approves |
| `propose_code_change` | A request to the parent agent session to commit the change on the branch, with the model to use (a subagent has no model of its own) |

A subagent written before targets and types reads as working on its flow, and the removed
`activate_incident` action is dropped from it.

In Landscape, a flow's **Subagents** tab lists:

- the organization's models: change a tag, switch a model off, add one, or remove one (signed);
- every subagent working on the flow, with what it works on as chips (× leaves a flow or zone,
  **+ flow or zone…** travels), its model and ladder, and the models it may use, a pin, and its
  quiet days.

Every subagent change waits for **Approve** on the card.

Opening and commenting on pull requests needs the GitHub connection's "What Crane may do" set to
`pull_requests`, with a fine-grained token or the gh CLI.

## Connections

The services subagents use are connected per machine: Slack, Jira, GitHub, Datadog, Grafana,
Google Meet, and on-call paging. Connect one on DataSea (Flows → Connections, **Connect…** beside
an action, or People's connection pills), or on the machine:

```
crane integrate grafana --settings '{"url": "https://grafana.acme.com"}'
crane integrate grafana --secrets-stdin      # reads {"token": "…"} from standard input
crane integrate --status
```

**Every address is checked before it is kept.** It must be a full https URL (http only for
localhost) and must answer as a service does: 2xx or 3xx, or the 401, 403, or 405 an API gives
without credentials. No answer, a 404, or a 5xx is refused, and nothing is saved.
- **DataSea** checks each address when you press **Check** and again before it sends the request. It
  refuses private and internal addresses for itself, so it cannot reach inside its own network:
  those are checked by the machine instead.
- **The machine** checks the addresses again, from its own network, before it keeps them.
- **Subagent parameters:** the same applies to addresses in a subagent's configuration.

**Credentials never reach DataSea.** DataSea sends only the non-secret settings. When Landscape
applies the request, it asks for the missing credentials in password boxes and gives them to Crane
on standard input. Without Landscape, run `crane integrate NAME --secrets-stdin`.
`crane integrate --status` and DataSea show what is still missing, never the values.

**Removal.** When a flow or one of a subagent's zones is removed from governance, the subagent is
terminated. Landscape asks for a confirmation that the removal is permanent, then runs
`crane flow subagent prune`, which every background sync also runs.

`crane flow watch …` still works and manages the same subagents.

## Test scenarios

`crane flow scenarios generate ID` writes test scenarios for a flow by fixed rules (no model), from:
- its starting points: smoke tests, and mocked tests whose mocks come from the approved call graph;
- its zones: an end-to-end integration test;
- its context: latency as performance tests, metrics as regression tests, queries and links as
  integration tests, files as regression tests, notes as contract tests;
- its Bricks: negative tests that the forbidden action is blocked;
- critical zones (contract tests) and a strict ceiling.

A person reviews them, edits URLs, parameters, JSON bodies, and expectations, accepts each one (or
all of them), and saves them to `.crane/scenarios/ID.json` (`crane flow scenarios save ID --file
PATH`). Generating again keeps the saved edits. `crane flow scenarios show ID --text` prints them as
text. In Landscape, click a flow on the graph: the drawer under it shows the scenarios as a
searchable carousel with Save, Download .txt, and **Write accepted tests → PR**.

### From accepted scenarios to a pull request

`crane flow scenarios implement ID` (Landscape's **Write accepted tests → PR**) has an agent write
the accepted scenarios as tests. Crane still calls no model: it runs the person's coding agent
without a window, and only a person can start it.

1. It takes the accepted scenarios not written yet (`--ids` picks some). Agent-action scenarios
   (the Brick and ceiling negatives) are left out, because Crane's own rules check them
   (`crane brick test --call`), not code.
2. It refuses when `.crane` has uncommitted changes besides `scenarios/` (the agent must work under
   the same signed state), or when HEAD has commits the base branch on `origin` lacks (the pull
   request would carry them).
3. It makes a linked worktree **outside** the repository, on a new branch `crane/tests/ID-<time>`
   from HEAD. The person's checkout is never touched. The agent's hooks are checked there and
   installed when missing, so Crane governs each edit as in any session.
4. The agent gets its task on standard input: the flow, its context and existing tests, the
   scenarios, and the rules: follow the repository's test framework, mark each test with
   `crane-scenario: <id>`, change only test files, use placeholders rather than invented values or
   secrets, run the tests, and don't commit. Built-in commands: `claude -p --permission-mode
   acceptEdits --allowedTools Read,Edit,Write,Glob,Grep,Bash` and `codex exec --full-auto -`.
   For Copilot, Gemini, or anything else, give `--command LINE` (Landscape: the *Test Agent
   Command* setting). The default time limit is 30 minutes (`--timeout`).
5. What changed is checked: only test files may be added or changed. That means files in test
   folders, or files named as tests (`test_*.py`, `*_test.go`, `*.test.ts`, `*Test.java`, …). It
   never includes `.crane`, agent settings, or `.github`, and nothing may be deleted. Anything
   else stops the run with nothing committed, and the worktree is kept for the person to inspect.
6. Crane commits the test files with the updated scenarios file, pushes the branch, and opens the
   pull request into the base (`--base`, default the current branch) through the GitHub
   integration (`pull_requests` feature). Without one it reports the branch as pushed and claims no
   pull request. `--no-push` and `--no-pull-request` stop earlier.
7. Each written scenario records `implementation` (agent, branch, commit, files, pull request,
   status) in the person's `.crane/scenarios/ID.json`. Landscape shows such cards as written, with
   a link to the pull request, and doesn't write them again.

Tests are tied to scenarios by the marker. When the agent marks none, every scenario of the run is
recorded with all files. Crane checks *where* the agent wrote, not *what* the tests assert: the
pull request is for a person to review.

## How agents ask: `crane-request`

Agents may run no Crane command. Instead, an agent runs `crane-request …` as a shell command. The
hook answers it and stops the command: nothing runs, and it counts as neither a denial nor a
bypass. The request must be one command. Pipes, chaining, redirection, and substitution make it
malformed.

```
crane-request flows
crane-request flow checkout                 # its context, people, tests, routed model, incidents
crane-request route --flow checkout
crane-request trace --from app/pay.py:submit --flow checkout
crane-request test --flow checkout --file tests/test_pay.py --name "charges once" --description "..." --assumptions "the gateway answers; amounts in cents" --mock "order 42 for 1000 cents"
crane-request context --flow checkout --kind metric --title "Error rate" --value 0.2
crane-request watch --flow checkout --type monitor --purpose "watch the charge path"
crane-request incident --flow checkout --summary "charges doubled after the deploy"
```

With each tool call that touches a flow, agents also receive a short form of its knowledge:

- the priority and routed model (and whether their own model is allowed);
- the designated people;
- up to eight context items;
- the required tests.

## On DataSea: the Flows section

The Flows section (Build → Flows) reads the repository's flow knowledge, not events, so it has no
time range or event filters. It has three parts:

1. **The map,** in columns from left to right:
   - flows by priority, then drafts;
   - each stage of zones;
   - zones in no flow.

   Each flow's path is drawn from the flow through its zones. A node shows only its name, a
   priority stripe, a red dot for incidents, and an agent badge when a subagent or an assigned agent
   monitors it. Drag to pan, scroll to zoom, or use the controls: zoom in and out, fit, reset to
   100%, zoom to the selection, clear. Selecting a node fills it with the accent color, tints the
   zones and lines along its path, fades the rest, and zooms to them. Escape or a click on the
   background clears the selection.
2. **The inspector,** under the map. Filter chips choose what it shows; clicking an item opens it
   in the smaller detail pane beside the list.
   - **With nothing selected:** model routing, limits, Connections (each service subagents use,
     whether it is connected, and Connect…), proposals, incidents, and requests.
   - **For a flow:** the chips are Overview (priority and model), Zones, Context, Tests, Agents
     (subagents and assigned agents), Trace, People, Proposals, and Bricks.
     - **Trace** shows the whole flow, from its first call to its last: the call stack (function
       names, indented by depth) on the left and the waterfall (one bar per call, spanning the calls
       under it) on the right. Click a call for where it is, its callers, and its calls. It is the
       static call order, not timing.
     - Approval keeps the approved call graph in `.crane/traces/ID.json`. A flow approved before
       graphs were kept shows its functions again once it is retraced and approved.
     - **People** shows whether Slack, Jira, GitHub, and WhatsApp are connected on the reporting
       machine, and whether each person can be reached through them.
   - **For a zone:** Overview, the flows through it, assigned agents, and Bricks.
3. **Subagents.** Each subagent is a small tile with the flows and zones it works on and its
   model, filtered by all, active, waiting, firing, or working on the selected flow. Its info
   button opens:
   - its properties, actions (and whether each one's integration is connected), parameters, and
     context;
   - its model ladder: the model now, the models it may use, the pin, quiet days, and latest steps;
   - Crane's governance: its bounds, places, what it inherited, approval, and manual triggers;
   - its latest runs;
   - a JSON configuration editor. The JSON is merged and checked against the flow's bounds (a pop-up
     lists every problem and how to resolve it), and every address in it is checked, before the
     change is requested;
   - **Connect…** beside an action whose service is not connected, and **Run now** for an active
     subagent.

   With a flow selected, **Add subagent** asks what it is for, and any other flows and zones it
   works on. Landscape approves every creation and change, including travel.

Every change on DataSea is a request. A person applies it on a machine, with
`crane brick inbox apply` or one click in Landscape. Signed changes need the code owners of the
signed file. Drafts and watchers need write access.

## Limits today

| Gap | Status |
|---|---|
| Tracing is lexical (names, not types): dynamic dispatch and calls through interfaces are listed as not followed | by design |
| A subagent is Crane-run with no model; Crane cannot tell a Claude Code subagent apart from its parent session, so subagents an agent spawns itself share the parent's rules | partial |
| The calls to Datadog, Grafana, Google Calendar, PagerDuty, Opsgenie, and GitHub follow their public APIs but were not run against live accounts when they were written | to verify |
| A GitHub App cannot open pull requests from Crane yet (a fine-grained token or the gh CLI can) | to build |
| Watchers, incidents, and test results are per machine (the dashboard shows the reporting machine's) | partial |
| Metric and latency context is stated, not measured; no connector reads live values yet | to build |
| Landscape's graph shows a flow's test scenarios and subagents (click a flow); the rest of the flow knowledge is on DataSea | partial |
