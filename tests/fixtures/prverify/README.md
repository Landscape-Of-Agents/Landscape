# PR verification fixtures (MER-184)

Used by `scripts/demo-prverify.sh`, `tests/prverify.rs` and the DataSea and VS Code tests.

- The repository is the synthetic ticket service of `tests/fixtures/contracts/tickets` (its signed
  `EscalationEligibility` contract and node tests) plus `ui/escalateButton.js` and this
  `governance.yaml` (the `TicketEscalation` Flow, owned by `support-platform`, and the restricted
  `jobs` Zone).
- `events/` holds redacted GitHub webhook deliveries with placeholders (`{{BASE}}`, `{{HEAD1}}`,
  `{{HEAD2}}`, `{{GROUP}}`) that the demo fills in. No real repository, installation, account or
  credential appears in them; the webhook secret used to sign them is a test value.
- `golden/` holds the normalized reports (per-run values such as commits, keys and IDs replaced);
  `UPDATE=1 scripts/demo-prverify.sh` rewrites them after review.
# Test-only fixtures

`test-only-rsa-2048.der.b64` is an RSA key (PKCS#1 DER, base64) generated for the unit test of the
GitHub App JWT. It belongs to no App, account or installation and is not a credential; it is kept
without PEM armor so secret scanners do not report a test key as a leaked one.
