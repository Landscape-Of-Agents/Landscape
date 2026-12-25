# Session protection: six layers of agent enforcement

A person admits an agent for one task, for a limited time, under a policy an owner signed. Crane
then decides every operation the agent attempts, holds anything that needs a person, runs opaque
work in a disposable sandbox when isolation is required, compares what actually changed with what
was approved, and records it all in a tamper-evident chain. An independent verifier, run the way
CI runs it, gives a verdict bound to the exact commit, tree, and policy.

Session protection is optional. A repository without `.crane/protection.json` behaves exactly as
before: `crane session status` answers `NOT_ENABLED`, hooks add nothing, the editor shows no status
item, and uploads carry `{"enabled": false}`.

## Quick start (MER-184)

The demo is local only: `scripts/demo-protection.sh`. It sets up the merchant-support fixture
(`tests/fixtures/anchors/merchant`) with a ticket card component. `EscalationService.canEscalate`,
the eligibility rule, is a preserved selection. The ticket card is the task's target.

```
crane session policy init                                  # a draft; no authority
crane session policy diff                                  # what approval would change, and its version
crane session policy approve --confirm pv_93f7f4df683276d0 --reason "MER-184 protection"
crane session start --agent claude --task MER-184 --scope 'src/tickets/**' --ttl 30m
```

What the agent's hook then answers. This is actual output from the demo, shortened:

```
# a direct edit of the protected method
crane: Crane denied this tool call: the edit would change preserved selection … ;
  OUT_OF_TASK_SCOPE: src/escalation/EscalationService.ts is outside the task's write scope (src/tickets/**)
# the card edit waits for an owner (never the agent's own prompt)
crane: Crane denied this tool call: … OWNER_APPROVAL: the guard requires a person's approval
  Next: an owner approves it: crane session approve op_986e316b72c78c965efe
$ crane session approve op_986e316b72c78c965efe --reason "the ticket card is the task"
[ok] op_986e316b72c78c965efe approved until …; it covers only this exact operation, once
# the same call again is allowed; other arguments are APPROVAL_ARGUMENTS_CHANGED; a replay is APPROVAL_USED
$ crane session close ses_… --reason "MER-184 ticket card done"
[ok] ses_… closed: COMPLIANT
  modified   src/tickets/TicketCard.ts (op_986e316b72c78c965efe)
$ crane verify --base main --head HEAD --evidence evidence.json --require-evidence
Crane verify: COMPLIANT
  base_policy            PASS
  policy_changes         PASS
  protected_selections   PASS
  flow_contracts         NOT_APPLICABLE
  session_evidence       PASS
  task_scope             PASS
```

On Linux with bubblewrap, the demo also runs an isolated worker. Its in-scope change is promoted.
Its edit of `canEscalate` is quarantined before promotion and never reaches the files:

```
$ crane session run ses_… -- sh -c 'sed -i "s/ticket.createdAt/ticket.updatedAt/" src/escalation/EscalationService.ts'
[denied] promotion rejected: the patch is quarantined as q_77e2ad5eb082
  refused    OUT_OF_TASK_SCOPE src/escalation/EscalationService.ts: outside the task's write scope (src/tickets/**)
  inspect    crane session quarantine show q_77e2ad5eb082 --diff
reasons: QUARANTINED, OUT_OF_TASK_SCOPE
```

## Modes

| Mode | What it does | Where |
|---|---|---|
| `observe` | Decides and records every operation, blocks nothing, and marks what it would have stopped (`observed`). | Every OS |
| `enforce` | Blocks before the tool runs (pre-tool hook), then checks the actual delta at close. | Every OS |
| `isolated` | Runs work in a disposable checkout inside a sandbox and promotes only a verified patch. | Linux with bubblewrap and prlimit |

The policy sets a minimum mode (default `enforce`). A session below it is refused with
`MODE_BELOW_MINIMUM`. When isolation is required and unavailable, admission and `session run`
stop with `ISOLATION_UNAVAILABLE` (exit 5) and the remediation. Crane never falls back to a
weaker mode. Protection modes are separate from the autonomy modes (observe, assisted, delegated,
autonomous) of the guard.

## The six layers

| Layer | What it does | Negative case that is tested |
|---|---|---|
| 1. Session administration | Admission (human only, task required, within the policy's agents, effects, scopes, network, TTL, and budget), status, renew, pause, resume, revoke, expiry, close. Leases are signed with the machine key and carry a monotonic generation. Resuming or revoking takes a new generation, so an approval or worker grant from before stops working. Every decision re-evaluates the lease against the current signed policy. | Expired session, paused, revoked, tampered lease (`LEASE_TAMPERED`), stale approval generation |
| 2. Pre-tool evaluation | Every tool call becomes a typed operation (`op_…`, from session, generation, tool, argument digest, and the files' current digests). The capability table decides by effect. Unknown tools are denied (or need an owner, per policy). Opaque shell commands (operators, interpreters, downloads) are isolated or denied. A command string is never treated as proof of safe execution. Approvals go through `crane session approve OP` and are bound to the exact operation, single use, and expiring. | Unknown tool, conflicting zone and target (the narrower task scope wins), changed approval arguments, replay, opaque command |
| 3. Sandboxed execution | Linux: `prlimit` (CPU, address space, processes, open files, no core) around `bwrap` (user, PID, IPC, UTS, and cgroup namespaces; no network unless the policy allows it; read-only system; private `/tmp`; read-only `.git`; cleared environment; dies with Crane). It works in a disposable clone and stops on wall-clock limit, revocation, pause, or expiry. `crane doctor` proves each control on an inert fixture and records it for 24 hours. A rejected promotion (`QUARANTINED`) is reported apart from a prevented write (`WORKER_FAILED`). | Sandbox unavailable (Windows, or bubblewrap missing), prohibited write to `.git`, a background child after the worker ends, revocation during execution |
| 4. Post-execution verification | Before and after are compared against the lease's baseline, covering untracked files, renames, modes, symlinks, and binary content. The person's own earlier edits are left out unless they changed again. Each change is attributed to an approved operation, a command, or none. Promotion rechecks under a lock that the person's checkout still matches the worker's start (`BASELINE_CHANGED`), then `git apply --check` and apply, then a readback. Crane never hard-resets the user's repository. Missing post-tool callbacks leave the outcome unknown (`UNRESOLVED`), never assumed. Quarantine offers View diff, Discard isolated changes, and Request review. | Missing callback (UNRESOLVED, exit 5), concurrent human edit (SUSPICIOUS, exit 4), a paused worker's old patch |
| 5. Independent CI verifier | `crane verify --base REF --head REF [--evidence FILE] [--require-evidence]`. The policy comes from the merge base, so a candidate cannot authorize itself. Checks: base policy, policy and verifier changes (REVIEW), protected selections (marker-bounded text compared with the base), flow contracts at merge, session evidence (chain, checkpoint, closed and compliant, after-digests equal to the head's blobs), and task scope. The verdict is deterministic JSON bound to repository, base, merge base, head, tree, policy digest, and verifier version. It needs only git: no GitHub. | Altered candidate policy (SUSPICIOUS), stale CI evidence (UNRESOLVED), missing evidence when required, changed protected method (VIOLATION) |
| 6. Evidence | Structured events keyed by session, generation, and op ID (`evidence.jsonl` in the machine's runtime directory), redacted before they are written, hash-chained, and dedup-keyed. A checkpoint signed by the installation key sits outside the repository and the worker. `crane evidence verify` finds missing, edited, and reordered entries, a broken chain, a missing, invalid, or foreign checkpoint, and rollback. When evidence is mandatory and the recorder fails, admission and protected writes stop (`EVIDENCE_UNAVAILABLE`). An operation that ran without being recorded is marked for reconciliation and never retried. | Missing checkpoint, edited entry, rollback, recorder outage |

## Commands

```
crane session start --agent AGENT --task TASK [--mode observe|enforce|isolated] [--ttl 2h] [--operations N]
      [--effects read,write,execute] [--scope GLOB,GLOB] [--network HOST,HOST]
crane session status [ID] | list | capabilities | report
crane session renew ID --ttl 2h --reason TEXT | pause ID --reason TEXT | resume ID --reason TEXT
crane session revoke ID --reason TEXT | close ID --reason TEXT | reconcile ID
crane session approvals | approve OP --reason TEXT | deny OP --reason TEXT
crane session run ID [--expose DIR,DIR] [--no-promote] -- COMMAND ...   (isolated; Linux)
crane session promote ID
crane session quarantine [list] | show QID [--diff] | discard QID --reason TEXT | review QID --reason TEXT
crane session policy init [--force] | show | diff | approve --confirm VERSION --reason TEXT [--reactivate]
crane session policy retire --reason TEXT | disable --reason TEXT
crane session bench [--runs N]
crane doctor
crane verify --base REF --head REF [--evidence FILE,FILE] [--require-evidence] [--report FILE] [--markdown FILE]
crane evidence verify [--file BUNDLE] | show [--session ID] | export --session ID [--out FILE]
```

Exit codes follow the CLI: 0 ok, 3 denied or failed (VIOLATION), 4 needs a person's review
(SUSPICIOUS, an approval), 5 unresolved (UNRESOLVED, isolation or evidence unavailable). `crane
session current` and `crane session .` keep their earlier meaning (observed hook sessions). With
the operator switch on, agents may run only the read-only ones: `session status|list|capabilities|
approvals|report`, `session quarantine list|show`, `session policy show|diff`, and `evidence
verify|show`.

## Authority

- Only a person admits, renews, pauses, resumes, revokes, closes, approves, denies, promotes, and
  changes quarantine. Agents are refused at the CLI gate whatever they claim.
- The policy is signed into the governance manifest (`protection_digest`) with the admin key. The
  owner approves the exact version shown by `policy diff` (`CONFIRMATION_MISMATCH` otherwise).
- A retired version does not come back silently. Approving it again needs `--reactivate`.
- An agent can request authority (the hook names the `op_…` an owner may approve) but cannot grant
  it. Code comments, agent output, and pull request descriptions are data, never exemptions.
- The worker holds no signing material. The trust directory (keys, leases, evidence) is hidden from
  the sandbox, and `.git` is read-only there.
- Approvals are bound to session, generation, input digest, prestate digest, and policy version.
  They are used once and expire (policy `approval_minutes`, default 15).

## Trust model and excluded threats

Trusted: the person at the machine, the signed governance state, the Crane binary, the kernel's
namespaces and rlimits, and git.

Not defended against:
- A process with the person's own privileges that edits files outside every agent hook. It is
  detected at close (SUSPICIOUS), not prevented.
- An agent host that drops its hook configuration. The session then shows as not observed.
- A compromised kernel or bubblewrap.
- Network exfiltration in enforce mode: only the hook's network check applies there. In isolated
  mode the network is unshared unless allowed.
- Evidence anchored only by the recording machine's key. An attacker holding that key can forge
  local history. CI evidence is labeled "anchored locally".

In enforce mode, only the hook's decision stands between the agent and the files. That is an
in-process policy check, not OS enforcement, and Crane never calls it OS enforcement.

## Coverage by OS and adapter

| | Linux | macOS | Windows |
|---|---|---|---|
| observe, enforce | yes | yes (not run) | yes |
| isolated | yes (bubblewrap, prlimit, unprivileged user namespaces; tested with bubblewrap 0.11.1 on Ubuntu 26.04 under WSL and 0.12.0 on Debian in a container) | no: `ISOLATION_UNAVAILABLE` | no: `ISOLATION_UNAVAILABLE` |

| Adapter | Pre-tool blocking | Post-tool events | Limits | Exercised |
|---|---|---|---|---|
| Claude Code | PreToolUse exit 2 / deny, every tool including MCP | PostToolUse (success only) | a failed tool sends no PostToolUse, so its outcome stays UNKNOWN until reconciled | hook payloads in tests; Claude Code 2.1.295 is installed here but no live session ran for this feature |
| Codex | PreToolUse, PermissionRequest | PostToolUse | edits arrive as apply_patch text | hook payloads in tests; not installed |
| Copilot CLI | preToolUse deny | postToolUse, postToolUseFailure | no tool-call ID in every payload | hook payloads in tests; not installed |
| Gemini CLI | BeforeTool deny | AfterTool | no failure flag | hook payloads in tests; not installed |

`crane session capabilities` prints this table with the installed version of each provider and
whether its hooks are registered.

## Surfaces

- **CLI**: everything above. `crane session status` prints the six-row coverage table with a reason
  and a fix per row, and blocked actions grouped by rule.
- **VS Code**: a status item (`enforce · claude · MER-184 · 27m`) for repositories that enabled the
  feature. Clicking it opens **Session protection**:
  - the six rows;
  - blocked actions, each answering "What was attempted?", "Which rule applied?", and "What can I
    do next?";
  - approvals: Approve once and Deny type the exact command into a terminal, and the person presses
    Enter;
  - quarantine: View diff, Discard isolated changes, Request review;
  - Pause, Resume, and Revoke, which run Crane after asking for the reason.

  New blocked actions are announced once per rule and tool.
- **DataSea**: Engineering → **Sessions**. Every member machine's sessions can be filtered by agent,
  task, mode, status, and outcome. Each row expands into its timeline: policy, intended change,
  actual delta, evidence, and CI result, keyed by the same op IDs. Outcomes are named prevented,
  observed, quarantined, applied, failed, or unverified. The page changes nothing. Controls are
  commands a person runs on a machine, which require a human and record the actor and the reason.
  Uploads carry structure only: no worktree path, baseline, free-text reasons, command text, or
  code.

## Timings

`crane session bench --runs 30` times each part on its own. It makes no network call. Measured
2026-12-25 with a release build on Ubuntu 26.04 under WSL 2, during the demo's last step:

| Part | p50 | p95 |
|---|---|---|
| guard pre-check (rule matching only) | 0.002 ms | 0.007 ms |
| protection pre-check (lease and policy signatures, integrity, decision) | 0.73 ms | 1.27 ms |
| sandbox startup (bubblewrap plus prlimit, 20 runs) | 100.7 ms | 101.1 ms |

A debug build on Windows took about 60 to 76 ms for the protection pre-check. Most of that time
went to signature checks and the manifest integrity check, which are kept on purpose. The CI job
writes the same table to its summary on every run.

## CI

The **Feature: Session protection** job (`.github/workflows/ci.yml`):
- installs bubblewrap and allows unprivileged user namespaces on its runner;
- runs `cargo test --test protection` with `CRANE_REQUIRE_SANDBOX=1`, so the sandbox tests must
  run;
- runs the demo with `REQUIRE_SANDBOX=1`;
- writes the verdict's Markdown and the pre-check timings to the job summary;
- drives the DataSea Sessions page in headless Chrome against the demo's report and the
  checked-in fixture.

Use the verifier in any CI the same way:

```
crane verify --base "$BASE" --head "$HEAD" --evidence evidence.json --require-evidence --markdown verdict.md
```

## Tests

- `cargo test --test protection`: 14 cases through the real binary. Two need real isolation; they
  print `NOT RUN` without bubblewrap and fail when `CRANE_REQUIRE_SANDBOX=1`.
- Unit tests in `src/protection/tests.rs` (modes, globs, opaque commands, policy problems, the
  evidence chain).
- `node --test tests/dashboard/sessions.test.js` and `node tests/dashboard/sessions.browser.js`
  (headless Chrome, stub server): the DataSea page, against a report from a real Linux run.
- `npm test` in `extensions/foxx`: the status item, explanations, grouping, and the panel's script.

## Limits

- Isolation is Linux only. Inside a worker the agent's own hooks are not installed: every change is
  verified at promotion instead.
- Enforce mode cannot stop a process that bypasses the agent's hooks. It detects the change at
  close.
- The verifier compares protected selections by their marker-bounded text. A protected method
  without markers is checked only through flow contracts.
- Evidence checkpoints are signed by the machine key, not by an external anchor service.
- The DataSea service routes were not run against MongoDB on this machine.

## Migration and rollback

- **Enabling**: the first `policy approve` writes `.crane/protection.json` and adds
  `protection_digest` to the governance manifest. Manifests without the field still verify, so
  repositories that never enable it are unchanged.
- **Old Crane**: a Crane older than this change cannot verify a manifest that carries
  `protection_digest` (the same rule as `contracts_digest`). Upgrade every machine and CI runner
  before the first approval. Checked with Crane 0.5.21: `crane validate` passes before the first
  approval, fails while a policy is active, and passes again after retire and disable.
- **Rollback of a policy change**: approve the earlier draft again (a new version), or retire the
  policy. While retired, protected changes stop (`POLICY_RETIRED`) until an owner approves a version.
- **Rollback of the feature**: `crane session policy retire --reason TEXT`, then `crane session
  policy disable --reason TEXT`. Disable is refused with `POLICY_ACTIVE` while a version is active.
  It signs a new generation without the store: `.crane/protection.json` is removed, the manifest
  drops `protection_digest`, and every surface shows `NOT_ENABLED`. Commit the result. Leases,
  evidence, and verdicts stay in the machine's runtime directory
  (`CRANE_HOME/repos/<key>/runtime/protection`). Delete that directory to remove them. Covered by
  `the_policy_is_signed_retired_and_disabled_by_owners` in `tests/protection.rs`.
