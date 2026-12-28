# Zones and flows

Selections govern exact lines. Zones and flows govern areas, in `.crane/governance.yaml`, signed with
`crane governance sign`.

| | What it covers | Example |
|---|---|---|
| **Zone** | Paths, files, folders, functions, selections, or blocks between `@crane:zone:ID:start/end` markers | `payments/` is critical; agents ask first |
| **Flow** | An entry point and every function it calls (found by a call graph), or an ordered list of zones | the refund flow, from the API handler to the ledger |
| **Context pack** | Guidance attached to zones and flows; every flow needs one | "Refund jobs queued before a deploy may lack an idempotency key." |

## Limits

| Setting | Values | Effect on agents |
|---|---|---|
| **Criticality** | routine, sensitive, critical, restricted | adds credit cost; restricted always needs a person |
| **Autonomy ceiling** | observe, assisted, delegated, autonomous | observe: no changes; assisted: every change needs approval |
| **Status** | proposed, active, deprecated | only active ones are enforced |

Where several cover the same code, the strictest ceiling and the highest criticality apply. Rules
only restrict, so a new zone can never loosen another.

## Nested zones

In VS Code, open Landscape, select **Add zone**, and give the child a parent ID.
File labels show resolved zones and flows in the editor. Hover for the complete list.
In DataSea, open **Engineering → Flows → Add zone**, or open a zone and choose
**Edit zone** to change its parent, ceiling or criticality. A dashboard request waits
for a person to apply it locally through the inbox. An admin signs the successful
change. Review and commit the resulting YAML. Dashboard edits reserialize the file,
so review any formatting changes and restore comments before signing again if needed.

Every child must cover a subset of its parent's resolved files and lower the autonomy
ceiling by at least one step. The order is autonomous, delegated, assisted, observe.
Criticality must stay the same or rise. Active children require active parents.
An observe zone cannot have a stricter child. Use explicit `parent` relationships
for nested file zones. Independent selectors may overlap without forming a hierarchy.

```yaml
version: 1
zones:
  - id: app
    selectors: {paths: ["app/**"]}
    autonomy_ceiling: delegated
    criticality: sensitive
  - id: payments
    parent: app
    selectors: {paths: ["app/payments/**"]}
    autonomy_ceiling: assisted
    criticality: critical
  - id: keys
    parent: payments
    selectors: {paths: ["app/payments/keys/**"]}
    autonomy_ceiling: observe
    criticality: restricted
```

## Flow knowledge and action reviews

Approve a traced flow to retain its call graph. Attach a versioned Brick to
`flow:ID` for operating limits and use `--flow ID` or `--zone ID` on a Semantic
Anchor for guidance about a particular code entity. The hook retrieves relevant
knowledge when the agent touches the code. The most restrictive policy still applies.

Run these commands from a human terminal in the repository.

| Command | Effect |
| --- | --- |
| `crane review history zone:payments` | Show up to five recent observed changes, newest first. |
| `crane review history flow:checkout` | Show the same history by flow. |
| `crane review show` | Show the latest completed session review and its session ID. Add a session ID to select an earlier review. |
| `crane review notify slack` | Send future scoped session summaries to the configured Slack integration. Use `whatsapp` for the WhatsApp integration. |
| `crane review notify gmail reviewer@example.org` | Send through Gmail using a valid OAuth token with send permission in `CRANE_GMAIL_ACCESS_TOKEN` in the hook environment. |
| `crane review notify off` | Stop automatic delivery on this machine. Delivery is off by default. |
| `crane review send SESSION pr 42` | Post the selected summary to GitHub PR 42 through authenticated `gh`. Choose the PR explicitly. |
| `crane review send SESSION slack` | Deliver one review. WhatsApp and Gmail also work with the syntax above. |
| `crane review list` | Inspect the latest 50 completed reviews on this machine. |
| `crane review approve SESSION` | Approve the suggested guidance after reading it. |
| `crane review approve SESSION "Check owner approval before retrying"` | Approve an edited lesson for the same agent on the session's matching zones or flows. |
| `crane review reject SESSION` | Reject the proposal or withdraw the previous approval for this session. |
| `crane review lessons` | Inspect the local decision history, including superseded versions. |
| `crane review deliveries` | Inspect recorded delivery attempts and destinations locally. |
| `crane review retry SESSION` | Retry a failed last attempt. Check the channel first as a timeout can leave delivery uncertain. |

History comes from the reporting machine's hook log. It counts calls with an observed
file change, excludes denied attempts without changes, and keeps the underlying audit
log intact. Concurrent tools can affect attribution, especially shell commands.
The dashboard shows these summaries and linked anchor IDs on the zone or flow.

The session end hook counts denials, quarantines, violations, approval requests,
failures and coverage gaps. Grievances count blocked decisions and verified violations.
An identical rejected input repeated within the session is a retry signal. Reviewers
decide whether it was unnecessary. Missing evidence can produce an incomplete verdict.
Only the approved lesson and counts become guidance. They never authorize actions.

### Review a session

In VS Code run **Landscape: Review Agent Actions** from the command palette. Select
a session to inspect the event references and decision history for that report.
Review or edit the suggested lesson before confirming it. You can also reject it.
In DataSea, open a zone or flow under **Engineering → Flows** and expand **Agent
evaluation**. Each scope shows up to five reported sessions, including blocked
attempts with no changes. GitHub confirms dashboard requests. Apply the request
through the admin inbox on the reporting machine and refresh the uploaded report.
Dashboard amendments travel through the request system, so keep guidance free of
private code and secrets.

Crane supplies up to three recent approved lessons from different sessions to the
same agent on matching scopes. A new decision supersedes the previous decision
for that session. Later reports compare the previous grievance count and identify
recurring signals for lesson versions supplied to allowed calls. These comparisons
cannot establish that a model read a lesson or that a lesson caused an improvement.

### Interpret a finding

The evaluator pairs decisions and outcomes by tool call ID. It flags identical reads
with unchanged file size and modification time, repeated failures, repeated denials,
successful writes with zero attributed files, and explicit scope violations. An
observed change resets the repeat checks. A tool failure counts separately from a
violation. A repeat may be appropriate, for example when polling. Inspect the event
IDs before coaching the agent. Reports keep totals and up to twelve example
findings within the session event size limit. A clear verdict describes observed
actions and does not establish task completion.

### Optional second opinion

Run `crane review assess SESSION ABSOLUTE_PROGRAM "acceptance criteria"` with a
trusted local evaluator executable of your choice. This runs the program under
your account with a 60-second timeout. The program receives JSON on standard input
containing the criteria, review, instructions and up to 300 decision and verification
events with selected fields. It returns advisory text on standard output. This is
an integration point for a separately installed evaluator. It has no authority to
approve lessons. Keep private data out of the criteria and check the program's
data handling before using it.

Configure Slack or WhatsApp with `crane integrate slack` or
`crane integrate whatsapp` before enabling delivery. Use
`CRANE_ALERTS_DRY_RUN=1` for a no-send test. A successful send means the
integration accepted the request. Confirm receipt separately with a test recipient.

## Example

```yaml
version: 1
zones:
  - id: payments
    selectors:
      directories: [payments]
    criticality: critical
    autonomy_ceiling: assisted
    context_packs: [money]
flows:
  - id: refund-flow
    entry_points: [refund_handler]
    autonomy_ceiling: assisted
    context_packs: [money]
context_packs:
  - id: money
    version: 1
    content: ["Amounts are integers in cents. Never round."]
```

Then `crane governance sign`. Editing the file without signing fails `crane validate` and stops agent
changes until an admin signs again.

## Watch for

- A selector that matches nothing (renamed or deleted path) covers nothing and grants nothing; it is
  reported as stale.
- Zones select by path, so renaming a governed file out of a zone loosens it. `crane scope diff`
  reports this and fails until someone signs or accepts it.
- `crane governance graph` shows zones, flows, and selections as a map.
