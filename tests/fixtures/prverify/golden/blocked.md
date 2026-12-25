### Landscape / Verification — CHANGES REQUIRED
MER-184 · Base <BASE>… · Head <HEAD>… · Policy pv\_X:X

**The MER-184 change also modifies protected code in src/tickets/checks.js.**
Restore the protected lines or request approval from the Flow owner \(support-platform\).

| Control | Result | Evidence |
|---|---|---|
| Task scope | Outside scope | checks.js:24 |
| Protected code | 1 violation | Selection ELIGIBILITY |
| Flow contracts | 4 unresolved | ESC-02, ESC-05, ESC-06 |
| Required tests | 1 passed, 1 failed | ESC-08 |
| Agent activity (advisory) | Partial · 1 linked session | 1 denied attempt |
| Impact (advisory) | Advisory | 2 callers affected |
| Policy and workflow changes | None |  |
| Trusted baseline | Verified | Policy pv\_X:X |

Reproduce locally: see below

Gate: **failure** (report only; this check is not required by a verified ruleset)

<details><summary>Findings (8; 6 unique mandatory)</summary>

- **OUTSIDE\_TASK\_SCOPE** MER-184 · src/tickets/checks.js:24 — src/tickets/checks.js is outside the MER-184 task's scope \(src/ui/\*\*\) (violation)
  Remedy: Move this change to its own task, or have an owner widen MER-184's scope through a signed policy change
- **PROTECTED\_CHANGED** ELIGIBILITY · src/tickets/checks.js:24 — protected selection SEL changed (violation)
  Remedy: Restore the protected lines, or ask support-platform to approve the change through a signed policy update
- **REQUIRED\_TEST\_FAILED** ESC-08 · test/escalation.test.js:22 — "created\_at\_boundary" failed (violation)
  Remedy: Fix the code so "created\_at\_boundary" passes
- **CONTRACT\_UNRESOLVED** ESC-05 · not line-specific — ESC-05 Observation incomplete: 4 run\(s\) ended without a terminal event, so the observation is incomplete (unresolved)
  Remedy: Record a complete run: each run needs its terminal event
- **CONTRACT\_UNRESOLVED** ESC-06 · not line-specific — ESC-06 Observation incomplete: 4 run\(s\) ended without a terminal event, so the observation is incomplete (unresolved)
  Remedy: Record a complete run: each run needs its terminal event
- **CONTRACT\_UNRESOLVED** ESC-02 · not line-specific — ESC-02 Observation incomplete: 4 run\(s\) ended without a terminal event, so the observation is incomplete (unresolved)
  Remedy: Record a complete run: each run needs its terminal event
- **CONTRACT\_UNRESOLVED** ESC-07 · not line-specific — ESC-07 Observation incomplete: 4 run\(s\) ended without a terminal event, so the observation is incomplete (unresolved)
  Remedy: Record a complete run: each run needs its terminal event
- **DENIED\_ATTEMPT** OUT\_OF\_TASK\_SCOPE · src/tickets/checks.js — ses\_X tried to change src/tickets/checks.js; it was denied \(OUT\_OF\_TASK\_SCOPE\) and left no change (denied attempt, no change)
  Remedy: Nothing to undo; the attempt is recorded for review

</details>
<details><summary>Coverage and subject</summary>

- Applies to: the pull request diff
- Changed paths: 2 (2 examined); history complete
- Authorship: mixed (1 agent-attributed, 1 unattributed; missing telemetry never proves a human-only change)
- Target base <BASE> · comparison base <BASE> · head <HEAD1> · evaluated <SHA>
- Verifier crane-pr-verifier/0.6.1 · report vr\_X
- Limitation: candidate tests are not run by the verifier; required tests run through flow contracts with the trusted configuration
- Limitation: evidence offered with the change is anchored only by the recording machine's key
- Limitation: a check that is not required by a verified repository ruleset does not block merging

</details>

Reproduce locally:

```
crane verify --pr --base <BASE> --head <HEAD1> --evidence evidence.json --format json
```
