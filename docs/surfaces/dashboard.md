# Landscape Desktop and the repository service

Landscape Desktop replaces the hosted DataSea page. See the [desktop setup and downloads](../../desktop/README.md). The repository APIs, machine approvals, and operator console continue to use the ingestion service. Existing Crane event stores and signed repository data keep their original locations and formats.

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
