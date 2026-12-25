# The dashboard

DataSea, the hosted dashboard ([dashboard.agentslandscape.cloud](https://dashboard.agentslandscape.cloud)),
gathers what each part of the organization knows, section by section. Machines upload signed,
redacted reports to the DataSea service; the dashboard reads them. Enforcement never depends on
it: it all happens on each machine.

## Sign in and visibility

The landing page and the section pages are open to anyone. Flows needs a GitHub sign-in. You see the
repositories GitHub lets you see; there is no separate user administration. Each machine is linked
to a person once (`crane agent link`). Once a machine is linked, Flows shows only what linked
machines reported.

## What is on it

| Area | What you see | Status |
|---|---|---|
| **Landing page** | What DataSea is, every section with its subsections, and how changes reach a machine | exists |
| **Engineering** | Its subsections | exists |
| **Engineering › Flows** | A map of every flow (by priority) and draft above the zones, each flow's trace and draft revisions (approve, retrace, rewind), typed context, priority and the routed model, tests with assumptions and mock data (required ones), designated people, subagents, assigned agents, incidents, and Bricks. Every change is a request a person applies on a machine. See [features/flow-knowledge.md](../features/flow-knowledge.md). The selected flow also has **Contracts** (its signed flow contracts: version, policy version, owner, gate, protected operation, rules with severity and AgentScript, exceptions in force, and the commands a machine runs) and **Runs** (recent verifications, each linked to its revision and contract versions, with each result's outcome in words, a path list beside the highlighted path graph, and an explicit "Not current" line for a run of another commit or policy). See [features/flow-contracts.md](../features/flow-contracts.md) | exists (as last reported by a member's machine); the contract functions are unit-tested against real Crane output (`node --test tests/dashboard/contracts.test.js`); `node tests/dashboard/contracts.browser.js` opens the Contracts and Runs tabs in headless Chrome against a stub server fed by real `crane flow report` output (CI runs it); they were not opened against the live MongoDB-backed service |
| **Engineering › Anchors** | The review queue of reviewed code meaning: search, filters for current, stale, ambiguous, missing, and pending (with counts), each anchor's owner, mode, reasons, and the reviewed and current definitions side by side (kind, name, file, lines, fingerprint: no source code leaves a machine), and the command a person runs on a machine to review it. Read-only. See [features/anchors.md](../features/anchors.md) | exists (as last reported by a member's machine); not exercised against a live service in this change |
| **Engineering › Flows › Impact** | The selected flow's change impact reports, newest first: the five lines with state, revisions, coverage and evidence places; Why? with three entries per group, "N more", and each finding's path from the change outward; and **Compare with** another report (newly affected, no longer affected, severity moved, coverage). Only reports a person asked for are uploaded, Restricted zones removed on the machine. Read-only. See [features/change-impact.md](../features/change-impact.md) | exists (as last reported by a member's machine); unit-tested (`node --test tests/dashboard/impact.test.js`) and opened in headless Chrome against a stub server fed by real `crane flow report` output (`node tests/dashboard/impact.browser.js`, CI runs it); not opened against the live MongoDB-backed service |
| **Engineering › Sessions** | Protected agent sessions of the selected repository from every member's machine, filterable by agent, task, mode, status and outcome, with totals per outcome (prevented, observed, quarantined, applied, failed, unverified). Each row expands into its timeline: policy, intended change, actual delta, evidence and CI verdict, keyed by op IDs. Controls are the commands a person runs on a machine; the page changes nothing. See [features/session-protection.md](../features/session-protection.md) | exists (as last reported by a member's machine); unit-tested (`node --test tests/dashboard/sessions.test.js`) and opened in headless Chrome against a stub server fed by real `crane session report` output (`node tests/dashboard/sessions.browser.js`, CI runs it); not opened against the live MongoDB-backed service |
| **Agents › Network** | The signed agent network as a graph and an equivalent table: node cards (name, role, provider, presence, work state, task, queue depth, last contact), labeled edges, a legend, search, filters, collapsible fleets, and a drawer per node with its permissions, parent, pending messages, decisions, and the controls as the exact admin commands (revocation shows its scope first). A stale heartbeat is shown apart from a pause; positions stay out of the signed topology; a failing draft shows the invalid path. Without a network: **Create review workflow** (draft, message preview, permissions diff, the commands to activate it on a machine). A live snapshot labeled with the upload's time and age (not a live connection): working nodes highlighted, held edges and messages with their release and drop commands, each node's model, session totals, and recommended model; the page re-reads the report every 30 seconds. See [features/agent-network.md](../features/agent-network.md) | exists; page functions unit-tested (`node --test tests/dashboard/*.test.js`); not opened against a live service in this change |
| **Agents › Inbox** | Open messages per recipient with their delivery state, and dead letters with the reason | exists; as above |
| **Agents › Runs** | Each run's ordered handoff, gates, loop counters, and every decision with its reason codes | exists; as above |
| **Product, Sales, Marketing, Finance, Human Resources, Operations, Legal** | The section and its purpose | sections exist; no subsections yet |

The metric pages (activity, agents and sessions, governance, operate, compliance, reports), the
Bricks and Resident agents pages, Dashboard Agents, credit grants, and resident-agent decisions
were removed. Their data was removed from the service too (schema 14). Bricks and resident agents
are still managed on each machine (`crane brick`, `crane resident`) and in Landscape.

## What the dashboard may change

Only narrow, repository-scoped writes:

- linking a machine to a person;
- confirming the owner key;
- the change requests made in Flows.

GitHub decides each one. A signed flow change needs a code owner of the signed file, or a
repository admin when no CODEOWNERS line covers it. A request waits for a person to apply it on a
machine (`crane brick inbox apply` or one click in Landscape), where Crane checks and signs it. The
dashboard cannot sign rules: signing needs an owner or admin key on a machine.

## What the service keeps

The service keeps only what Flows and the machines need:

- repositories with their verified remotes;
- each member's latest repository status;
- how far each stream of a released Crane version arrived;
- approval requests;
- Brick and flow change requests;
- the organization catalog of Bricks.

Events, ledger entries, governance changes, and alerts stay on each machine: current Crane sends
only the repository status (the flows and Bricks Flows shows, and the anchor review queue Anchors
shows: titles, meanings that pass the secret screen, states, reason codes, owners, and each
definition's kind, name, file, lines, and fingerprint; never source code or signatures), and the
agent network Agents shows (topology, presence, open messages, run handoffs, and decisions with
reason codes; never payloads, findings, questions, patches, or credentials). Released Crane versions still upload
those records; the service keeps only how far each arrived, so they are not sent again, and answers
those versions' requests for quarantines, credit grants, and resident-agent decisions with empty
lists.

## Turning uploads off

`CRANE_INGEST_URL=off` keeps everything local. Flows then shows nothing reported by that machine.
Hooks never ask the service anything, so an unreachable service never denies a tool call.

The events machines record follow the specification in [DASHBOARD.md](../../DASHBOARD.md).
