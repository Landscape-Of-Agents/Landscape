### Landscape / Verification — VERIFIED
MER-184 · Base <BASE>… · Head <HEAD>… · Policy pv\_X:X

**All 5 applicable mandatory controls passed.**
No action needed; 1 advisory note below.

| Control | Result | Evidence |
|---|---|---|
| Task scope | Inside scope | MER-184 |
| Protected code | Not applicable |  |
| Flow contracts | Passed |  |
| Required tests | 2 passed |  |
| Agent activity (advisory) | Covered · 1 linked session | 1 denied attempt |
| Impact (advisory) | Advisory | 0 callers affected |
| Policy and workflow changes | None |  |
| Trusted baseline | Verified | Policy pv\_X:X |

Reproduce locally: see below

Gate: **success** (report only; this check is not required by a verified ruleset)

<details><summary>Findings (1; 0 unique mandatory)</summary>

- **DENIED\_ATTEMPT** OUT\_OF\_TASK\_SCOPE · src/tickets/checks.js — ses\_X tried to change src/tickets/checks.js; it was denied \(OUT\_OF\_TASK\_SCOPE\) and left no change (denied attempt, no change)
  Remedy: Nothing to undo; the attempt is recorded for review

</details>
<details><summary>Coverage and subject</summary>

- Applies to: the pull request diff
- Changed paths: 1 (1 examined); history complete
- Authorship: agent (1 agent-attributed, 0 unattributed; missing telemetry never proves a human-only change)
- Target base <BASE> · comparison base <BASE> · head <HEAD2> · evaluated <SHA>
- Verifier crane-pr-verifier/0.6.1 · report vr\_X
- Limitation: candidate tests are not run by the verifier; required tests run through flow contracts with the trusted configuration
- Limitation: evidence offered with the change is anchored only by the recording machine's key
- Limitation: a check that is not required by a verified repository ruleset does not block merging

</details>

Reproduce locally:

```
crane verify --pr --base <BASE> --head <HEAD2> --evidence evidence.json --format json
```
