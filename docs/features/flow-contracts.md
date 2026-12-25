# Flow contracts: enforceable engineering rules on a Flow path

A code owner picks a Flow, states a property of its path (for example "before `unlockLevel`, the
SLA check must succeed for the same ticket"), and chooses how it is checked. A change that breaks
the property fails the configured gate. Developers and agents see the path that breaks it, the
evidence, and the next step.

Flow contracts are optional. A repository without `.crane/contracts.json` behaves exactly as
before: `crane flow contract verify` answers `NOT_ENABLED`, hooks add nothing, and uploads carry
`{"enabled": false}` in the contracts section.

## Quick start (MER-184)

The fixture is a small ticket service (`tests/fixtures/contracts/tickets`). An owner drafts the
contract, tries it against the current code, reads what approval would change, and approves the
exact policy version shown. Only an admin key signs; agents are refused.

```
crane flow contract add --file tests/fixtures/contracts/escalation.contract   # a draft; no authority
crane flow contract simulate EscalationEligibility --draft --tests            # preview only
crane flow contract diff EscalationEligibility                                # rules, paths, approver, signature
crane flow contract approve EscalationEligibility --confirm cv_cb394783f1468498 --reason "MER-184 rules"
```

A branch then adds a fast-track route that skips the SLA check. The merge gate, run the way CI runs
it, catches it. This is the actual output of `scripts/demo-contracts.sh` (shortened):

```
$ crane flow contract verify --base main --head HEAD --no-tests
[denied] 1 contract(s) at merge on f86c82d133a9: does not pass (VIOLATION)
ESC-02 Required eligibility check missing [VIOLATION static, blocking]
  fastTrackEscalation → unlockLevel(ticketId, level)
  fastTrackEscalation can reach unlockLevel before a successful slaElapsed check (required: slaElapsed(ticket.id) == true).
    src/tickets/routes.js:6 callback at src/tickets/routes.js:6 entry
    src/tickets/routes.js:6 callback at src/tickets/routes.js:6 calls fastTrackEscalation(req.caller, req.params.id, req.body.level)
    src/tickets/handlers.js:20 fastTrackEscalation ownsTicket(req.params.id, req.caller) returned true
    src/tickets/handlers.js:21 fastTrackEscalation isUnresolved(req.params.id) returned true
    src/tickets/handlers.js:22 fastTrackEscalation isNextLevel(req.params.id, req.body.level) returned true
    src/tickets/handlers.js:23 fastTrackEscalation calls unlockLevel(ticketId, level)
  Open fastTrackEscalation · Run EscalationEligibility tests · Inspect contract v1 · Request owner review
ESC-10 Forbidden path to unlockLevel [VIOLATION static, advisory]
  legacyEscalate → unlockLevel
  ...
```

The exit code is 3. ESC-10 (a legacy module that reaches the write through the guarded handler)
is reported beside it as advisory and does not block.

## The rule (synthetic ticket service)

A ticket may unlock its next escalation level only if all of these hold:
- the caller owns it;
- it is unresolved;
- the SLA (240 minutes) has elapsed since creation, and an update cannot reset the clock;
- every check applies to the same ticket and level;
- a repeated request cannot unlock the same level twice.

The business logic lives in the service. The evaluator only knows the contract: calls,
subject keys, events and tests.

## AgentScript

A contract is AgentScript in a `.contract` file. Drafts live in `.crane/drafts/contracts/NAME.contract`
(local, no authority). Signed versions live in `.crane/contracts.json`.

```
contract EscalationEligibility on flow TicketEscalation {
  owner "support-platform";
  scope "src/tickets/**";
  key ticket.id, requested_level;
  protect unlockLevel(ticket.id, requested_level);
  invalidate updateTicket(ticket.id, _), resolveTicket(ticket.id);
  tests node "test";
  rule ESC-02 "eligibility" before unlockLevel require slaElapsed(ticket.id) == true blocking evidence static, trace remediation "Call slaElapsed(ticketId) on this route and return when it is false";
  rule ESC-05 "SLA since creation" elapsed 240m from createTicket to unlockLevel blocking;
  rule ESC-07 "one unlock per level" once unlockLevel per ticket.id, requested_level blocking;
  rule ESC-10 "no legacy writes" forbid unlockLevel from "src/legacy/**" advisory;
  gate merge;
}
```

| Part | Meaning |
|---|---|
| `owner` | who approves changes to the contract |
| `scope` | the files the analysis reads; a call outside them is an external boundary (a gap, never a pass) |
| `key` | what makes two events about the same subject (correlation fields) |
| `protect` | the protected operation and how its arguments map to the keys |
| `invalidate` | state changes that cancel an earlier successful check for the same subject |
| `tests` | the registered test adapter (`node`) and suite path |
| `rule` | a stable ID, a title, an assertion, the severity (`blocking` or `advisory`), the evidence methods, and the remediation shown as the next step |
| `gate` | the stage where blocking rules are enforced: `pre-edit`, `post-edit`, `merge`, `runtime` |

### Templates

| Template | AgentScript | Evidence |
|---|---|---|
| Required check | `before OP require check(keys) == true` | static, trace |
| Forbidden path | `forbid OP from "glob"` | static |
| Allowed transition | `once OP per keys`, or `elapsed 240m from EVENT to OP` | trace |
| Preserve a value | `preserve field` | static, trace |
| Required test | `require_test "name"` | test |
| Owner approval | `approval owner` | approval |

`crane flow contract templates` lists the same six with the fields each asks for.

### What is refused (and why)

The parser and validator report stable codes with the line and a hint. Some codes:
`SYNTAX`, `UNSUPPORTED_EXPRESSION` (comparisons other than `== true|false`, arithmetic or nested
calls in arguments), `UNSUPPORTED_QUANTIFIER` (`forall`, `exists`, `any`, `every`),
`UNITS_MISSING` and `UNITS_INCONSISTENT`, `DUPLICATE_RULE_ID`, `ENDPOINT_MISSING` (a protected or
checked function not defined in scope), `AMBIGUOUS_SYMBOL`, `TYPE_MISMATCH` (an argument count that
does not match the definition), `UNKNOWN_KEY` and `KEY_UNBOUND`, `IMPOSSIBLE_ORDERING`,
`CORRELATION_MISSING`, `CONFLICTING_POLICY` (two contracts on one Flow that disagree),
`UNSUPPORTED_METHOD`, `TRACE_SOURCE_MISSING`, `TESTS_MISSING` and `TEST_MISSING`,
`RUNTIME_DETECT_ONLY`, `STALE_SIGNATURE` and `STALE_SELECTOR` (in `validate --active`).

`crane flow contract fmt` prints the canonical form; formatting is idempotent, and a draft
round-trips through the parser.

## Commands

All take `--format json`. Text and JSON come from one response; codes are stable and results are
in a fixed order.

| Command | What it does |
|---|---|
| `flow contract templates \| list \| status \| show NAME [--version N \| --draft] \| history NAME` | read |
| `flow contract symbols --scope GLOB \| --contract NAME` | the functions a rule can name (the symbol picker) |
| `flow contract add --file PATH \| --text TEXT` | save a draft (no authority) |
| `flow contract compose --json SPEC` | the sentence builder: a JSON spec becomes AgentScript, checked like a draft |
| `flow contract fmt --file PATH [--write]`, `validate [NAME] [--file \| --text \| --active]` | format and check |
| `flow contract diff NAME` | rule changes (marked when one weakens the policy), affected paths, approver, signature status, the version to confirm |
| `flow contract approve NAME --confirm POLICY_VERSION --reason TEXT` | sign the draft as the next version (admin, never an agent) |
| `flow contract simulate [NAME] [--draft] [--tests] [--trace FILE] [--revision REV]` | try against the current code; decides nothing |
| `flow contract verify [NAME] [--stage S] [--base REF] [--head REF] [--tests \| --no-tests] [--report FILE]` | the gate |
| `flow contract explain [RULE] [--request-review --revision REV]` | the last result, marked stale when the code or policy changed |
| `flow contract except NAME RULE --scope GLOB --revision REV --until DATE\|7d --reason TEXT` | a signed, narrow, time-bound exception (admin) |
| `flow contract exceptions`, `exception revoke ID --reason TEXT`, `signoff NAME --revision REV --reason TEXT` | exceptions and owner sign-off |
| `flow contract rollback NAME --to N --reason TEXT`, `retire NAME --reason TEXT` | history (each is a new signed state) |
| `flow contract disable --reason TEXT` | turn the feature off: removes the signed store once no contract is active (admin) |

Exit codes follow the CLI convention: 0 passes or nothing to enforce, 3 a blocking violation
(denied), 5 unresolved (evidence missing or a gap), 4 approval required.

### One result

Each result carries: `rule`, `contract`, `contract_version`, `policy_version`, `flow`, `template`,
`severity`, `enforced`, `stage`, `method`, `outcome`, `revision`, `subject` (the bound keys),
`headline`, `location`, `message`, `witness` (file, line, symbol, note per step), `gap` (code,
message, evidence needed, path), `refs`, `limitations`, `next`, and `actions` (open, run, inspect,
review).

Outcomes: `NOT_APPLICABLE`, `PENDING_EVIDENCE`, `VIOLATION`, `SATISFIED`, `UNRESOLVED`, and
`EXCEPTION_APPLIED` (shown apart from a pass). Aggregation is conservative: any enforced violation
denies; any enforced unresolved or pending result requires approval; a pass needs every enforced
result satisfied or not applicable.

The report (`crane.contract.report/v1`) keeps three things apart:
- **authorization**: ALLOW / REQUIRE_APPROVAL / DENY / QUARANTINE / ERROR;
- **execution** of the evaluation: SUCCESS / FAILURE / PARTIAL / UNKNOWN;
- **assessment**: COMPLIANT / VIOLATION / SUSPICIOUS / UNRESOLVED.

Its subject is versioned: repository ID, revision (or working-tree digest), policy digest, base,
the applied contract versions, and the Flow IDs. `tests/fixtures/contracts/report.json` is the
stable PR report of the demo, with the per-run values replaced by placeholders.

## How each method decides

**Structural (static).** The analyzer reads the JavaScript/TypeScript files in scope with Crane's
own lexer. It walks every path from each entry (callbacks registered at a file's top level, and
functions nothing in scope calls) to the protected call. It inlines helpers with their arguments,
and follows early returns, failure branches, `&&`, `||`, `!`, `=== true|false`, try/catch and
aliases (`const elapsed = slaElapsed(id); if (!elapsed) return`). A check counts only when its
successful result guards the path for the same subject, and an invalidating state change after it
cancels it. The witness is the shortest violating path, with locations. What the analyzer cannot
settle becomes a gap, never a pass: `DYNAMIC_DISPATCH` (a computed call that may reach the
operation), `LOOP`, `SWITCH`, `CALLBACK`, `FINALLY_REACHES_OPERATION`, `RECURSION`, `DEPTH_LIMIT`,
`AMBIGUOUS_CALL`, `PATH_LIMIT`. Each gap names the evidence it needs.

**Behavioral (trace).** The registered suite writes JSONL events while it runs (`CRANE_TRACE_FILE`,
set outside the checked-out copy): `event_id`, `tenant`, `run`, `seq`, `at`, `kind`, `name`,
`subject`, `result`, `values`. The evaluator:
- deduplicates by (tenant, run, event_id) and orders by `seq`;
- correlates by tenant, run, subject keys, level and attempt, so evidence never leaks between
  subjects or runs;
- needs the most recent check for the same subject to have succeeded; a denied check does not
  qualify, and a state change after it invalidates it;
- reports out-of-order, duplicate, late and malformed events, and runs without their terminal
  `run_end` as incomplete windows (never a pass);
- checks `elapsed` against creation (an update cannot reset the clock), and `once` per subject.

**Release (test, approval).** The `node` adapter runs `node --test` in a detached git worktree of
the evaluated revision (or a copy of the working tree), with a cleared environment and a time
limit of 180 seconds. A suite path that is a directory is expanded to its test files by Node's
default patterns (without `node_modules`), so it works on Node 20 and later alike; a directory with
no test files is `NO_TESTS`. A required test that is removed, renamed, filtered out, skipped, failed or
not run is not a pass. When the candidate changes a pinned test file, results the suite could
have decided are `UNRESOLVED` with `refs.reason = TEST_DEFINITION_CHANGED`. Owner approval is a
signed sign-off for the exact revision.

## Decision points

| Stage | What happens |
|---|---|
| Pre-edit | The agent hook explains which contracts cover the files the edit touches and what they require. It never blocks. |
| Post-edit | The agent hook, and VS Code on save, recompute the static rules on the working tree and report what fails with the witness and the next step. |
| Merge | `verify --base main --head HEAD`: a full, independent evaluation, with the base revision's signed contracts. A policy change in the candidate (`policy_changed_in_candidate: true`) is ignored, so it cannot approve itself. |
| Runtime | Detect only: Crane is not a trusted mediator of the running service. |

## Exceptions

An exception is signed by an admin. It is narrow (one contract, one rule, one file glob, one
revision) and time-bound (at most 90 days). It shows as `EXCEPTION_APPLIED`, never as a pass, and
its expiry is rechecked on every evaluation. Refusals: `SCOPE_TOO_BROAD`, `REVISION_REQUIRED`,
`EXPIRY_IN_PAST`, `EXPIRY_TOO_LONG`, `REASON_REQUIRED`. Code comments, agents and pull request text
never create one. At the merge gate, exceptions come from the base revision's signed store.

## Authority

- A draft has no authority. `simulate --draft` is labelled "preview only, no authority".
- `approve`, `except`, `signoff`, `rollback`, `retire` and `disable` go through the signed-state
  path: a person with an admin key. Inside an agent session Crane refuses every command that changes
  anything. An agent can request review (`explain --request-review`) but cannot grant authority.
- `.crane/contracts.json` is covered by the governance manifest (`contracts_digest`). A tampered
  store is refused with `STORE_UNVERIFIED`.
- While the operator switch allows read-only commands, agents may run `flow contract templates`,
  `list`, `status`, `show`, `history`, `symbols`, `validate`, `explain` and `exceptions`.

## Surfaces

- **CLI**: the commands above.
- **VS Code** ([surfaces/vscode.md](../surfaces/vscode.md#flow-contracts)): the last result is
  underlined at the earliest actionable place. The diagnostic expands to the path, condition,
  counterexample or gap. Quick fixes: Open source, Run the contract's tests, Request owner review.
  The Flow Contracts panel authors, tries and publishes.
- **DataSea** ([surfaces/dashboard.md](../surfaces/dashboard.md)): the selected Flow gains
  Contracts and Runs tabs. Each run links to its revision and contract versions, with a path list
  beside the highlighted graph. A run that is not for the current commit and signed policy says so
  in words.

## CI

`.github/workflows/ci.yml` has a "Feature: Flow contracts" check. It runs `cargo test --test
contracts` (with node required), the DataSea contract functions, and `scripts/demo-contracts.sh`,
which compares the PR report with the stable fixture.

A repository that uses Crane can gate pull requests like this (a sample, not part of this repo's
CI):

```yaml
contracts-gate:
  runs-on: ubuntu-latest
  steps:
    - uses: actions/checkout@v4
      with: { fetch-depth: 0 }
    - uses: actions/setup-node@v4
      with: { node-version: 22 }
    - name: Flow contracts (merge gate)
      env:
        CRANE_TRUSTED_PUBLIC_KEYS: ${{ vars.CRANE_TRUSTED_PUBLIC_KEYS }}
      run: crane flow contract verify --base "origin/${{ github.base_ref }}" --head HEAD --tests --report contracts-report.json
```

## Demo

`scripts/demo-contracts.sh` runs 14 checked steps, local only, in a temporary repository with an
isolated trust directory:
1. not enabled;
2. templates;
3. draft;
4. preview (without and with tests);
5. diff;
6. approve;
7. the gate passes on main;
8. the fast-track branch is denied (ESC-02 blocking, ESC-10 advisory);
9. explain;
10. the owner review request;
11. an agent is refused approval;
12. the PR report matches the fixture;
13. a dynamic lookup is an unresolved gap.

`UPDATE=1` rewrites the fixture after review. Without node, the suite steps print NOT RUN.

## Tests

- `cargo test --test contracts`: 14 end-to-end cases through the real binary (CI sets
  `CRANE_REQUIRE_NODE=1`, so a missing node fails instead of printing NOT RUN).
- `node --test tests/dashboard/contracts.test.js` and `node tests/dashboard/contracts.browser.js`
  (headless Chrome, stub server): the DataSea tabs.
- `npm test` in `extensions/foxx`: the panel and helpers. `scripts/editor-e2e-contracts.sh`: real
  VS Code, local only, not in CI.
- Not run: the DataSea service against MongoDB, and any test adapter other than `node`.

## Limits

- The structural analyzer models a JavaScript/TypeScript subset: no template-literal
  interpolation, getters or generated code. Calls resolve by function name within scope.
- Only the `node` test adapter is registered.
- Runtime is detection only.
- A post-edit result in VS Code covers static rules only; trace and test rules need
  `verify --tests`.

## Migration and rollback

- **Enabling**: the first `approve` writes `.crane/contracts.json` and adds `contracts_digest` to the
  governance manifest. Manifests without the field still verify, so repositories that never enable
  contracts are unchanged.
- **Old Crane**: a Crane older than this change cannot verify a manifest that carries
  `contracts_digest`. Checked by hand with Crane 0.5.21 on the demo repository: after `approve` it
  reports `manifest_tampered` and `validate` fails; after `disable` it passes again. Upgrade every
  machine and CI runner before the first approval.
- **Rollback of a contract**: `crane flow contract rollback NAME --to N --reason TEXT` (a new signed
  state that reactivates version N) or `retire NAME --reason TEXT` (enforcement off; `verify`
  answers `NOT_ENABLED` once no contract is active).
- **Rollback of the feature**: retire every contract, then `crane flow contract disable --reason
  TEXT`. It is refused with `CONTRACTS_ACTIVE` while a contract is enforced. It signs a new
  generation without the store: `.crane/contracts.json` is removed, the manifest drops
  `contracts_digest`, and `verify` answers `NOT_ENABLED`. The versions, exceptions and sign-offs stay
  in git history and in `.crane/audit.jsonl`. Commit the result. Deleting `.crane/contracts.json` by
  hand is not a rollback: `validate` fails and `crane governance sign` refuses, because that is what
  tampering looks like. Restore the file with `git checkout .crane/contracts.json`. Covered by
  `removing_the_feature_restores_the_previous_state` in `tests/contracts.rs`.
