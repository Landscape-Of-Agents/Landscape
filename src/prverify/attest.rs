// The signed attestation of a report. It binds the verifier's key to the report's full digest and
// to the immutable evaluation data (subject, verdict, gate), never to publication state, which
// changes later and lives in the ledger. An exported bundle ({report, attestation}) verifies offline
// against a list of trusted public keys: the digest is recomputed, the report's content ID is
// recomputed, and the Ed25519 signature is checked with Crane's existing signature format.

use serde_json::{json, Value};

use super::model::Report;
use crate::trust::crypto::{canonical_json, digest_json, verify_signature, SigningIdentity};

/** Schema of an attestation */
pub(crate) const ATTESTATION_SCHEMA: &str = "crane.prverify.attestation/v1";

/** Signature domain of an attestation */
const DOMAIN: &str = "crane.prverify.attestation";

/** The digest of a report as persisted
 * Input
    - report: &Report - report
 * Output
    - String
*/
pub(crate) fn report_digest(report: &Report) -> String {
    digest_json(
        "crane.prverify.report.full",
        &serde_json::to_value(report).unwrap_or_default(),
    )
}

/** Sign a report
 * Input
    - report: &Report - report
    - identity: &SigningIdentity - the verifier's key
 * Output
    - Value - the attestation
*/
pub(crate) fn attest(report: &Report, identity: &SigningIdentity) -> Value {
    let mut statement = json!({
        "schema": ATTESTATION_SCHEMA,
        "report_id": report.id,
        "report_digest": report_digest(report),
        "subject_key": report.subject.key(),
        "subject": report.subject,
        "verdict": report.verdict,
        "gate": report.gate.outcome,
        "evaluated_at": report.evaluated_at,
        "issuer": identity.public_hex(),
    });
    let signature = identity.sign(DOMAIN, canonical_json(&statement).as_bytes());
    statement["signature"] = json!(signature);
    statement
}

/** Verify an attestation against a report and trusted keys
 * Input
    - report: &Report - report
    - attestation: &Value - attestation
    - trusted: &[String] - trusted public keys (hex)
 * Output
    - Result<String, String> - the issuer key; Error names what failed
*/
pub(crate) fn verify(
    report: &Report,
    attestation: &Value,
    trusted: &[String],
) -> Result<String, String> {
    if attestation["schema"] != ATTESTATION_SCHEMA {
        return Err("ATTESTATION_MALFORMED: unknown schema".into());
    }
    let issuer = attestation["issuer"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !trusted.iter().any(|key| key.eq_ignore_ascii_case(&issuer)) {
        return Err("ATTESTATION_UNTRUSTED: the issuer is not a trusted key".into());
    }
    let mut statement = attestation.clone();
    let signature = statement["signature"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if let Some(object) = statement.as_object_mut() {
        object.remove("signature");
    }
    verify_signature(
        &issuer,
        DOMAIN,
        canonical_json(&statement).as_bytes(),
        &signature,
    )
    .map_err(|_| "ATTESTATION_SIGNATURE_INVALID: the signature does not verify".to_string())?;
    if attestation["report_digest"] != json!(report_digest(report)) {
        return Err("REPORT_ALTERED: the report does not match the attested digest".into());
    }
    if report.id != report.content_id() || attestation["report_id"] != json!(report.id) {
        return Err("REPORT_ALTERED: the report's content does not match its ID".into());
    }
    if attestation["subject_key"] != json!(report.subject.key())
        || attestation["verdict"] != json!(report.verdict)
    {
        return Err("REPORT_ALTERED: the subject or verdict differs from the attestation".into());
    }
    Ok(issuer)
}
