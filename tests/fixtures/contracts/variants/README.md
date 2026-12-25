Overlays of tests/fixtures/contracts/tickets, each a change a flow contract must catch:

- alternate-route: MER-184, a fast-track route unlocks a level without the SLA check
- bypass-branch: a caller branch returns the write before the SLA check
- ignored-result: the SLA check is called but its false result is ignored
- mismatched-ticket: the SLA check runs on a different ticket than the one unlocked
- wrong-level: the level check runs on a different level than the one unlocked
- dynamic-dispatch: the write is reached through a computed lookup (a coverage gap, not a pass)
- legacy-advisory: a legacy module reaches the write through the guarded handler (advisory ESC-10 only)
