# Change impact: what an edit may affect, in five lines

`crane impact` takes an edit, the staged diff, a committed range, a candidate patch, or a symbol.
It answers in at most five lines and 90 words: what changed, who uses it, what it touches, why that
matters, and which test is most likely to catch a mistake. Each line links to its evidence. The
revision and coverage are shown beside the lines. When the analysis is partial, one line names the
most important gap.

The answer is built from typed facts and fixed templates. No language model writes it, and the
same inputs always give the same report. It works offline and needs no `crane init`. It decides
nothing: it does not block a change, grant or remove authority, or mark a test as passed.

## Quick start (MER-184)

The demo is local only: `scripts/demo-impact.sh`. It uses the merchant-support fixture
(`tests/fixtures/impact/merchant`) and compares two patches. One is the innocuous button label of
the ticket card. The other switches `EscalationService.canEscalate` from `createdAt` to
`updatedAt`.

```
git apply tests/fixtures/impact/patches/sla-clock.patch && git add -A
crane impact --staged
```

Actual output (evidence ids shortened):

```
staged faacf418cd → index:83f80345 (staged) · coverage complete · 14 file(s): 1 sql, 13 typescript · 2 hop(s)
Changed     canEscalate now reads updatedAt instead of createdAt.  [ev-1 ev-2]
Upstream    TicketController.escalate and EscalationWorker.run use this decision. 1 more reaches it indirectly.  [ev-3 ev-5]
Downstream  canEscalate now reads Ticket.updatedAt. No direct write appears in this diff.  [ev-1 ev-2]
Risk        Writing updatedAt (TicketStore.touch) now changes this result.  [ev-6 ev-7]
Verify      Run eligibility_uses_creation_time and escalates_at_exact_sla_boundary.
```

The label change, as a committed range:

```
Changed     TicketCard changes a literal only.
Upstream    TicketList renders TicketCard.
Risk        Presentation only: no read, write, call, route or signature changed.
Verify      Run renders_the_escalate_button.
```

The report never claims that a caller broke or that a field was written. The clock change shows
which callers use the decision, which field it now reads (with the base and candidate lines as
evidence), the writer that now influences the result, and the tests that reference the method. It
also says that no write appears in the diff.

## Commands

| Command | What it analyzes |
|---|---|
| `crane impact` | the working tree (including untracked files) against `HEAD` |
| `crane impact --staged` | the index against `HEAD` |
| `crane impact --base REF --head REF` | two commits |
| `crane impact --patch FILE [--base REF]` | a candidate patch, applied in a scratch worktree that is removed afterwards; your checkout is not touched |
| `crane impact --unsaved PATH --content-file FILE` | an editor buffer that has not been saved |
| `crane impact --at PATH:LINE` | the entity at a line, labeled **hypothetical**: nothing changed |
| `crane impact explain ID` | one finding (`f-…`), test (`t-…`), changed entity (`c-…`) or evidence entry (`ev-…`) of the latest report, or of `--report REPORT_ID` |

Options:
- `--why`: show the groups. `--all`: show every entry instead of three per group.
- `--format json`: the full structured report.
- `--report FILE`: write the JSON report. `--markdown FILE`: write the PR report.
- `--hops N` (default 2, at most 6), `--node-budget N` (default 400), `--time-budget MS` (default
  8000).
- `--no-cache`, `--agent`: show an agent's filtered view. `--mode MODE`, `--task ID`,
  `--session ID`, `--request-time NANOS`.

Exit codes:
- 0: the analysis ran. A partial one says so with the `IMPACT_PARTIAL` reason.
- 5: a side cannot be pinned (`REVISION_NOT_FOUND`, `PATCH_DOES_NOT_APPLY`, `NO_ENTITY_AT`), or
  `explain` has no such id.
- 1: a usage error.

Other reason codes: `HYPOTHETICAL`, `NO_SEMANTIC_CHANGE`, and `SUPERSEDED` (a newer request already
finished).

Agents ask through their hook with `crane-request impact [--staged | --at PATH:LINE | --base REF
--head REF]`. While the operator switch is on, agents may also run `crane impact`, `--at`,
`--base/--head` and `explain` directly. `--report`, `--markdown` and `--patch` are writing options,
refused for agents everywhere.

## How it works

1. **Pin both sides.** Each side is a commit, the index, the working tree, an unsaved buffer, or a
   patch applied in a scratch worktree. Its revision and a digest of its tree go into the report.
2. **Index both sides** with the anchor extractors (TypeScript/JavaScript, SQL, and the lexical
   adapter for other languages), using the per-file cache.
3. **Build a graph per side.** Every edge runs consumer → provider and has a type: calls, renders,
   handles, reads, writes, queries, updates, produces, consumes, or tests. An edge is either
   *declared* (an import, the same file or class, a typed receiver such as `x = new Type(`) or
   *inferred* (by name, with the number of other candidates). Tables come from `CREATE TABLE`.
   Events come from `emit`/`on`. JSX `<Component` is a render.
4. **Compute the delta.** Changed ranges from `git diff -U0 -M` map to the innermost entity. Pairs
   are matched by identity (aware of renamed files), then by shape (a rename), then by name and
   syntax (a move). Each change gets a kind: renamed, formatting, moved, modified, removed, or
   added. A modification gets typed details: field substitution, reads/writes/calls added or
   removed, parameter removed or added, signature, value, route, query, events, literal, or body.
5. **Walk, bounded.** Up: reverse calls, renders and handles, plus producers of consumed events.
   Down: forward edges, event → consumers, and the writers or readers of a field only for
   *introduced* reads and writes. The walk stops at 2 hops, the node budget, or the deadline. It
   keeps the shortest path and counts alternatives, and a cycle is collapsed and said once. A
   removed or re-signatured entity is also walked in the base graph, so a caller that still passes
   a removed parameter is found.
6. **Rank.** Severity first: breaking, then protected, mutation, interface, behavior, secondary.
   Then distance, declared before inferred, then id.
7. **Recommend checks, in order**: required Flow tests, observed coverage (no source exists yet, so
   none are listed), tests linked by a reviewed rule, tests that reference the changed code, then
   name matches, which are labeled as suggestions. Every test's state is `suggested`. Only a test
   with a registered runner (`crane flow tests run FLOW`) can be run from the editor, by a person.
8. **Filter, then write.** Hidden code is removed before anything is counted or worded. For an
   agent, that is code its read guard denies and Restricted zones. Then the five lines are chosen
   from the fullest wording that fits. Downstream goes first, then Upstream, then Risk, when space
   runs out. A gap line is kept whenever coverage is partial.

Reviewed context joins in when the repository has it (`crane init`, verified signed state):
reviewed rules (anchors) whose cited facts changed, flow contracts in scope, protected and target
selections, and the Flows and Zones of the changed files.

## Coverage gaps

These make coverage **partial**. They are never shown as an empty or clean result:

- `DYNAMIC_CALL`: a computed call (`handlers[kind](…)`).
- `DYNAMIC_EVENT`: an event whose name is computed.
- `EXTERNAL_EVENT_CONSUMER`: a produced event with no consumer in analyzed code.
- `MISSING_SCHEMA`: a queried table no analyzed file declares.
- `PARSE_INCOMPLETE`: a changed file with unbalanced brackets, whose entities may be missing.
- `TOP_LEVEL_CHANGE`: module-level code outside every entity (imports and comments are ignored).
- `UNRESOLVED_RENAME` / `UNRESOLVED_REFERENCE`: a renamed or removed name still used somewhere.
- `AMBIGUOUS_CALL`: a call resolved by a name other entities share.
- `NOT_ANALYZED`: a changed file no adapter reads.
- `PENDING_FILES`: files not indexed before the deadline.
- `BUDGET_CUTOFF` / `TIME_CUTOFF`: the walk stopped early. The message names the flag to raise.
- `RULES_UNAVAILABLE`: `.crane` exists but its signed state does not verify.
- `LINKED_TEST_MISSING`: a reviewed rule links a test that does not exist.

"No semantic change detected in analyzed code" appears only when every changed entity is
formatting only and no relevant gap exists.

## Machine contract (crane-impact/v1)

`crane impact --format json` returns `data` as the report. The fields are:

- `schema`, `id`
- `subject`: kind, hypothetical, repository, policy digest, analyzer, engine and graph versions,
  viewer, task, session, flows, zones, anchors
- `base` and `candidate`: kind, reference, revision, tree digest, file count
- `semantic_change`, `summary` (the lines with their evidence ids)
- `changed`, `upstream`, `downstream`, `contracts`, `tests`
- `coverage`: status, analyzed files, languages, excluded, hops, budgets, visited, truncated, gaps
- `totals`, `evidence`, `requested_at`, `elapsed_ms`, `cache`

The schema is versioned: a reader checks `schema` before using a report.

The cache key covers both revisions and tree digests, the schema, the engine, the analyzer, the
graph version, the target, the viewer and mode, the bounds, and the policy digest. A change to any
of them is a miss. The cache lives on the machine (`CRANE_HOME/repos/<key>/runtime/impact/cache`,
64 entries).

The text view, JSON, the Markdown PR report, the agent's answer, the VS Code panel and DataSea all
read the same structured report. `tests/impact.rs` checks that their lines agree.

## Surfaces

- **CLI**: the commands above. See [surfaces/cli.md](../surfaces/cli.md).
- **VS Code**: Landscape → **Preview Impact of This Symbol / of My Changes / of Staged Changes**,
  from the editor's context menu or the Source Control view. The **Change impact** panel opens
  beside the editor without taking the keyboard. See [surfaces/vscode.md](../surfaces/vscode.md).
- **DataSea**: the **Impact** tab of a Flow's detail on Engineering › Flows. It shows the reports
  that touch the flow, the five lines with state and coverage, Why? with paths, and a comparison of
  two revisions. See [surfaces/dashboard.md](../surfaces/dashboard.md).
- **PR report**: `--markdown FILE` writes a table of the lines, a collapsible Why? with three
  entries per group, the suggested tests ("none has run"), and the gaps. CI writes the demo's report
  to the job summary.

Uploads carry only reports a person asked for. Restricted zones are removed on the machine, the
lines are regenerated, the machine's path is dropped, and so are references that look like paths.

## Measurements

Measured on this machine (Windows, debug build, merchant fixture with 22 files):

| Run | Latency | Peak working set |
|---|---|---|
| Cold (empty extractor cache), `--staged --no-cache` | 1487 ms | ≥ 14.8 MB |
| Warm extractor cache, `--no-cache` (demo step 12) | 554–624 ms | n/a |
| Cached report, `--staged` | 424–652 ms | ≥ 10.7 MB |

The peak working set was sampled every 5 ms, so it is a lower bound. Most of the warm time is git
and process start. The CI job measures the release build on Linux, with peak memory from GNU time,
and writes both to its job summary. Those numbers were not available when this was written.

## CI

The **Feature: Change impact** job (`.github/workflows/ci.yml`):
- runs the engine's acceptance unit tests (`cargo test --bins -- impact::`) and the agents'
  read-only patterns;
- runs `cargo test --test impact`;
- runs the DataSea functions' node tests;
- runs the demo with the release binary and writes the PR report and the measurements to the job
  summary;
- drives the DataSea Impact tab in headless Chrome, against the demo's upload and against the
  checked-in fixture;
- runs the editor helpers' tests.

It is deterministic and offline: no provider, no network.

## Tests

- `src/impact/tests.rs`, 17 unit tests through the same pipeline as the CLI, on in-memory files:
  - goldens of both demo patches, with field-level evidence and no claimed write;
  - a removed parameter as a breaking caller, also through the base graph;
  - an unresolved rename;
  - formatting only;
  - a diamond (one entity, two paths) and a cycle that terminates;
  - computed call, external event consumer, missing schema, partial parse, a module-level change,
    and a budget cutoff;
  - a read that is not a mutation, and a write that is;
  - tests staying recommendations, a hypothetical query, redaction, determinism, and the
    5-line/90-word limit.
- `tests/impact.rs`, 8 cases through the binary:
  - staged, range and isolated-patch goldens, plus cache hit and latency;
  - hypothetical query and explain;
  - CLI/JSON/Markdown/agent/upload agreement;
  - an agent and the upload without a Restricted zone;
  - supersede;
  - a repository without Crane;
  - unknown revision, bad patch, no entity.
- `node --test tests/dashboard/impact.test.js` and `node tests/dashboard/impact.browser.js`.
- `npm test` in `extensions/foxx` (`src/test/impact.test.ts`: arguments, supersede and cancel,
  labels, groups, paths, copy text, runners, the panel session).

## Limits

- No language model shortens or rewords anything. The project has no supported provider for it,
  so the deterministic templates are the only wording.
- There is no observed-coverage source yet, so that tier of recommendations is always empty.
- Name resolution is heuristic outside declared imports and typed receivers. Such edges are marked
  `inferred` with their alternatives, and ambiguous calls become a gap.
- Only TypeScript/JavaScript and SQL get typed facts. Other languages are lexical, and a
  non-adapter file is a `NOT_ANALYZED` gap.
- The VS Code panel was tested through its helpers, its session and its page script. It was not
  run in a real VS Code window. **Back to the diff** uses the Git extension's `git.openChange`.
- The DataSea tab was opened in headless Chrome against a stub server fed by real upload output.
  It was not opened against the live MongoDB-backed service.

## Migration and rollback

- **No stored state changes.** Reports and the cache live in the machine's runtime directory
  (`CRANE_HOME/repos/<key>/runtime/impact`). Nothing is added to `.crane` or the signed manifest,
  and repositories that never run `crane impact` are unchanged.
- **Uploads** gain an `impact` section (`{schema, reports}`). An older DataSea ignores it, and the
  Flow page shows "update Crane on that machine" when a machine sends none.
- **Editor**: the commands are new. `runCrane` gained an optional abort signal, and
  `Workbench.show` an optional `preserveFocus`. Existing callers are unchanged.
- **Rollback**: remove the `impact` lines from `src/main.rs`, `src/cli/mod.rs`, `src/flow/agent.rs`,
  `src/trust/agent_commands.rs`, `src/foxx/status.rs` and `src/cli/flow.rs`. Then delete
  `CRANE_HOME/repos/<key>/runtime/impact` on each machine. Nothing else needs migrating.
