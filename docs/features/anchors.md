# Semantic anchors: reviewed meaning bound to code

An anchor holds what an engineer wants anyone changing a piece of code to know. It is written once
and reviewed by a person. Agents then receive it while they work. It is bound to the code entity
itself (a method, class, object field, HTTP route, or SQL statement), not to line numbers. When
the code moves, the anchor keeps its identity. When the behavior changes, the review visibly goes
stale.

You do not need AgentScript to add one. The first anchor is one command, or one right-click in
VS Code.

```
crane anchor add --at src/escalation/EscalationService.ts:8 \
  --meaning "Use createdAt for the SLA clock. Updating a ticket must never restart it." \
  --owner "Merchant Support" --flow TicketEscalation --test eligibility_uses_creation_time
crane anchor review a-1 approve --reason "matches the SLA rule"
crane context --at src/escalation/EscalationService.ts:9 --task MER-184
```

```
EscalationService.canEscalate(ticket, now) → boolean  [a-1 v1]
Use createdAt for the SLA clock. Updating a ticket must never restart it.
Reads   policy.sla.minutes · ticket.createdAt · ticket.status
Scope  TicketEscalation / Eligibility  Access  Edit allowed for MER-184
Owner  Merchant Support               Review  Current at 8c12…
Test   eligibility_uses_creation_time  Source  src/escalation/EscalationService.ts:7
```

Anchors are optional. A repository without `.crane/anchors.json` behaves exactly as before:
nothing is indexed, hooks add nothing, and uploads carry an empty queue.

## What is stored, and where

| What | Where | Signed |
|---|---|---|
| Reviewed anchors: identity, immutable versions, attestations, policy links | `.crane/anchors.json` (format `crane-anchors/v1`), covered by the signed manifest like `flows.json` | yes |
| Drafts awaiting review, with their notes | `.crane/drafts/anchors/a-N.json` (format `crane-anchor-draft/v1`) | no |
| Extraction cache (content-addressed per file and analyzer version) | this machine's runtime directory, `anchor-index/` | no (never trusted for meaning or access) |
| Which anchors a session was already sent | runtime `anchor-delivered/` | no |

Source files are never written for guidance. **Protect** and **Target** anchors use the existing
selection rules. After their own policy approval they become ordinary selections, with the usual
markers.

### Identity and binding

Each anchor has a persistent, opaque `anchor_id` (`a-1`, `a-2`, ...) and immutable versions. A
version's binding records:
- the repository, language, kind, module, qualified symbol, enclosing scope, overload index and
  signature;
- a formatter-insensitive syntax fingerprint, a shape fingerprint, and the source digest;
- the locator (path and lines, a navigation hint only);
- the linked entities, the index revision, and the analyzer version.

An endpoint adds its HTTP verb, route and framework. A query adds its dialect, operation, parameter
positions and tables, never literals.

Authored intent (meaning, owner, Flow, Zone, tests, mode) is kept apart from extracted facts and
from suggestions. Each fact carries:
- its origin (`extracted`);
- the revision it was read at;
- an evidence reference to the exact lines;
- a resolution: `RESOLVED`, `PARTIAL` (for example a dynamic SQL table), or `UNRESOLVED`.

### Attestation

Approving meaning signs an attestation (domain `anchor/review/v1`) with the reviewer's admin key.
It covers the reviewer, the time, the approved text, the evidence digest, the semantic scope, and
the binding digest. Any change to the text or scope fails verification. A store that fails
verification (edited by hand, or not covered by the manifest) is never served: lookups and hooks
refuse with `INTEGRITY_FAILED`.

## Resolution: identity, never a name

On every lookup, each anchor is bound against the current code:

1. **Exact.** The same module, kind, qualified name and overload. The comparison then covers:
   - the signature (`SIGNATURE_CHANGED`);
   - the body (`BODY_CHANGED`, or `FORMAT_NOT_CARRIED` when only formatting changed and the
     reviewer did not allow that);
   - the enclosing scope (`SCOPE_CHANGED`) and the linked dependencies (`DEPENDENCY_CHANGED`);
   - the analyzer version (`ANALYZER_CHANGED`).

   A line shift is fine unless the reviewer disallowed it. A copy elsewhere is reported
   (`COPY_EXISTS`) but never takes the identity.
2. **Moved.** Exactly one entity anywhere is identical (same kind, name, signature and
   fingerprint): `RELOCATED`, with reason `VERIFIED_MOVE`. The review stays current only if the
   reviewer allowed file moves (`--carry file_move`). Otherwise it is `MOVE_NOT_CARRIED`, and the
   owner records the move with `crane anchor rebind`.
3. **Ambiguous.** Several identical entities (a split or duplicated body), or overloads that cannot
   be told apart: `AMBIGUOUS`. The anchor is bound to none of them, and its protection stays in
   force.
4. **Unresolved.** Nothing matches: `UNRESOLVED`. Same-named entities are listed as candidates for
   a person, never chosen.

The reviewer chooses what may change without a fresh review (`--carry`, default
`format,line_shift`):

| Carry rule | Covers |
|---|---|
| `format` | Formatter-only changes: whitespace, semicolons, trailing commas, quote style, comments |
| `line_shift` | The entity moved within its file (for example, imports were inserted above it) |
| `file_move` | The identical entity moved to another file |

Anything else (signature, dependencies, scope, meaning) needs revalidation. A stale index never
serves old facts. Facts always come from the code as it is now, or the anchor shows `STALE` or
`UNRESOLVED`. A file not indexed before the deadline is reported as `INDEX_INCOMPLETE`.

## Review and policy

`crane anchor add` saves a draft and shows:
- the breadcrumb of entities (smallest first; `--scope N|KIND` picks a wider one);
- the exact lines, and the AgentScript preview;
- the diff against the reviewed version, and the policy consequence.

A person then decides:

```
crane anchor diff a-1                                  # the diff, with both definitions side by side
crane anchor review a-1 approve --reason TEXT [--evidence DIGEST]
crane anchor review a-1 approve-policy --reason TEXT   # Protect or Target, separately
crane anchor review a-1 request-changes --reason TEXT
crane anchor review a-1 reject --reason TEXT
crane anchor rebind a-1 --to PATH:LINE --reason TEXT   # the owner approves it with review approve
crane anchor retire a-1 --reason TEXT
```

- Reviews need a person and an admin key. Agents can suggest (`crane-request anchor suggest`) but
  cannot review, and an agent's suggestion can never be approved by that agent (`SELF_APPROVAL`).
- An approval is refused, exit 3 with a stable code, when:
  - the code changed since the draft was made (`STALE_DRAFT`);
  - the draft came from an unsaved buffer (`PREVIEW_NOT_SIGNABLE`);
  - the reviewer saw other evidence than the draft now has (`EVIDENCE_MISMATCH`);
  - another version was approved in between (`CONFLICT`).
- Approving meaning never changes what anyone may edit. A note never widens edit access.
  **Guidance** only informs. **Protect** and **Target** take effect only after
  `approve-policy`, which requires a current, resolved anchor.
- Nested scopes: a lookup shows the most specific anchor and the enclosing anchors' contracts. A
  target cannot remove an inherited protection: `approve-policy` refuses it with
  `INHERITED_PROTECTION_WINS`, and the lookup shows the conflict with the rule IDs.
- Guidance, permission to modify, and an obligation to change are three separate fields:
  `meaning`, `access`, and `obligation`.

## Lookups: one read-only resolver

The CLI (`crane anchor show`, `crane context`), the hooks, the editor and `crane-request` all use
the same resolver. Nothing goes to the cloud. A lookup returns one versioned object (contract
`crane-anchor/v1`):

```json
{
  "anchor_id": "a-1", "version": 1, "revision": "8c12…",
  "binding": "RESOLVED", "review": "CURRENT", "freshness": "FRESH",
  "meaning": "Use createdAt for the SLA clock. …", "meaning_origin": "authored, reviewed",
  "facts": [{"kind": "reads", "value": "ticket.createdAt", "origin": "extracted", "revision": "8c12…", "evidence_ref": "span-2", "resolution": "RESOLVED"}],
  "scope": {"flow_id": "TicketEscalation", "zone_id": null, "task_id": "MER-184", "session_id": null},
  "access": {"read": true, "edit": false, "decision": "DENY", "rule_id": "selection:E80OUOCY", "rules": ["PRESERVED_SELECTION"]},
  "obligation": null, "restrictions": [ … ], "conflicts": [ … ], "policy": {"mode": "guidance", "state": "NONE"},
  "changed_since_review": null, "uses": {"items": [ … ], "hidden": 0}, "more": ["test-1", "uses-2"],
  "subject": {"repository_id": "…", "policy_digest": "…", "registry_generation": 3, "task_id": "MER-184", …},
  "text": "the compact card", "budget": {"tokens": 300, "used": 103, "method": "estimate: characters / 4, rounded up", "truncated": false}
}
```

- **Access is derived at request time** from the same guard the hooks use (`crane scope`), never
  cached. Revoking a selection or re-signing the rules takes effect on the next lookup.
- **Exit codes:** 0 for current; 5 for `STALE` or `UNRESOLVED`; 1 when the place cannot be found.
  The text and JSON outputs describe the same result.
- **Redaction:** a low-privilege session (an agent in observe mode, or in a Restricted zone) does
  not see table names, query shapes, literal values, or test descriptions. The lookup says how many
  facts were hidden. Paths in files the session cannot read are left out of "where used".
- **Unsaved buffers:** `--buffer FILE` (the editor passes this) makes a preview (`freshness:
  PREVIEW`). It is never signed and never used by CI.
- **Caches** hold only extraction. Entries are keyed by analyzer version, path and content digest,
  so another worktree, branch or unsaved buffer with different content never reuses them. Each
  index is built from its own worktree's files. Meaning, policy, access and the viewer are never
  cached: they are read and decided per request.

## What agents receive

Before a tool call that reads or writes a file with an anchor, the hook injects the card, budgeted
to 300 tokens (`CRANE_ANCHOR_BUDGET`, estimated as characters / 4 and labeled as an estimate). The
rules:
- **Restrictions survive truncation.** Access, restriction, conflict, obligation and binding lines
  are always kept, and a marker says the text was cut.
- **Deduplicated per session.** It is keyed by anchor version, policy version, review state and
  binding. An unchanged anchor is referenced in one line the second time.
- **Denied calls get no context.** A denied call carries only a minimal reason and an allowed next
  step, for example: "a-1 (EscalationService.canEscalate…) is read only here (selection:E80OUOCY).
  Next: read it with 'crane-request anchor a-1', or ask Merchant Support."
- **Comments never become policy.** Comment text in code is skipped by the analyzer; it is never a
  fact or a rule.
- **Asking.** An agent asks with `crane-request anchor TARGET` (an id, `path:Symbol`, or
  `PATH:LINE`) and suggests with `crane-request anchor suggest TARGET --meaning TEXT`. The hook
  answers both, and nothing runs. A name used in two modules is refused as ambiguous, with the
  qualified names to choose from.

## Analyzer

The analyzer is `anchor-analyzer/1`: TypeScript and JavaScript, with Express routes and PostgreSQL.
It extracts:
- functions, methods (with overloads), classes, interfaces and type aliases;
- object literals and their nested fields (`policy.sla.minutes`), declarations and properties;
- Express routes (`app` or a router, `VERB('/path', …handlers)`, `:id` normalized to `{id}`);
- parameterized SQL in strings, templates and concatenations, and in `.sql` files (statements named
  by `-- name:`). A query composed at run time is `PARTIAL`, with its uncertainty stated;
- `it`/`test` cases inside `describe`.

It indexes declarations, references, reads and writes (with shadowing handled by scope), calls,
route handlers, tests, and the Zone and Flow of each anchor. Other languages get functions and
classes through Crane's existing lexical definitions, without facts.

## Measured

`crane anchor bench --at PATH:LINE` times a cold lookup (empty cache) and two warm ones, and
compares the context with the whole file. These are measurements on one Windows 11 machine with a
release build, on 2026-12-23.

| Repository | Cold | Warm | Context | Whole file |
|---|---|---|---|---|
| MER-184 fixture (8 files) | 300 ms (148 ms indexing) | 262–279 ms (115 ms indexing) | 400 chars (~100 tokens) | 542 chars (~136 tokens) |
| Landscape's own TypeScript (25 files, 11,829 lines) | 479 ms (359 ms indexing) | 278–290 ms (130 ms indexing) | 1,161 chars (~291 tokens) | 99,756 chars (~24,939 tokens) |

Most of the warm time goes to Git process launches (listing files, `HEAD`, and changed files) and
to the guard's per-file checks, not to parsing. Token counts are estimates (characters / 4), not a
tokenizer's count.

## Migration and rollback

- **Enabling** is additive. The manifest gains an optional `anchors_digest` field, written only
  once a first anchor is approved. Existing manifests, selections, IDs, readers and exit codes are
  unchanged.
- **An older Crane fails verification once a first anchor is approved.** The manifest head is
  computed over every manifest field, and an older Crane drops the unknown `anchors_digest`. It
  then reports the manifest as not verifying, so agent changes are denied (fail closed), as with
  `bricks_digest` and `flows_digest` before it. Update Crane on every machine of the repository
  before approving its first anchor. Until then the field is omitted, and manifests are unchanged.
  This follows from the code (`Manifest::compute_head`). It was not run against an older binary.
- **Rollback:** remove `.crane/anchors.json` and `.crane/drafts/anchors/`, then re-sign with
  `crane governance sign`. Selections created by `approve-policy` are ordinary selections; remove
  them with `crane selection remove ID --reason TEXT` if they should go too.

## Limits

- Anchors are not parsed as AgentScript statements. The `anchor … on method …` block is a preview
  of the binding; the store is `.crane/anchors.json`.
- Only TypeScript and JavaScript (Express, PostgreSQL) get facts. Other languages bind functions and
  classes lexically, without reads, writes, routes or SQL.
- "Where used" is lexical: a different entity with the same name can appear (the lookup says so).
- DataSea shows the queue as the last reporting machine saw it. Reviews happen on a machine.
