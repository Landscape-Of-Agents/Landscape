// Local history of PR verification reports, for the status upload that feeds DataSea's verification
// view: every 'crane verify --pr' run on this machine, and the App ledger's records for this
// repository when the App runs here. Reports are redacted when they are made (restricted paths and
// secrets), so the upload carries nothing the report did not already hide. Kept under the
// repository's runtime directory, at most MAX_REPORTS files.

use std::path::PathBuf;

use serde_json::{json, Value};

use super::model::Report;
use crate::governance::workspace::Workspace;

/** Reports kept on this machine per repository */
const MAX_REPORTS: usize = 50;

/** Reports included in an upload */
const MAX_UPLOADED: usize = 20;

/** The directory of saved reports
 * Input
    - workspace: &Workspace - repository
 * Output
    - Result<PathBuf, String>
*/
fn dir(workspace: &Workspace) -> Result<PathBuf, String> {
    Ok(workspace.trust()?.runtime().join("prverify"))
}

/** Save a report (the oldest are removed beyond MAX_REPORTS)
 * Input
    - workspace: &Workspace - repository
    - report: &Report - report
 * Output
    - Result<(), String>
*/
pub(crate) fn save(workspace: &Workspace, report: &Report) -> Result<(), String> {
    let dir = dir(workspace)?;
    std::fs::create_dir_all(&dir).map_err(crate::platform::io_error)?;
    let path = dir.join(format!(
        "{:012}-{}-{}.json",
        report.evaluated_at,
        report.subject.key(),
        report.subject.attempt
    ));
    crate::platform::files::write_atomic(
        &path,
        serde_json::to_string(report)
            .map_err(|error| error.to_string())?
            .as_bytes(),
    )?;
    let mut files = std::fs::read_dir(&dir)
        .map_err(crate::platform::io_error)?
        .flatten()
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    files.sort();
    while files.len() > MAX_REPORTS {
        let _ = std::fs::remove_file(files.remove(0));
    }
    Ok(())
}

/** The saved reports, newest first
 * Input
    - workspace: &Workspace - repository
 * Output
    - Vec<Report>
*/
pub(crate) fn reports(workspace: &Workspace) -> Vec<Report> {
    let Ok(dir) = dir(workspace) else {
        return Vec::new();
    };
    let mut files = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    files.sort();
    files.reverse();
    files
        .iter()
        .filter_map(|path| std::fs::read(path).ok())
        .filter_map(|bytes| serde_json::from_slice(&bytes).ok())
        .collect()
}

/** The verification section of the status upload
 * Input
    - workspace: &Workspace - repository
 * Output
    - Value - {schema, reports, runs}; reports are the newest MAX_UPLOADED, runs summarize all
*/
pub(crate) fn collect(workspace: &Workspace) -> Value {
    let reports = reports(workspace);
    let runs = reports.iter().map(|report| json!({
        "id": report.id, "subject": report.subject.key(), "pull_request": report.subject.pull_request, "repository": report.subject.repository,
        "head": report.subject.head, "base": report.subject.comparison_base, "attempt": report.subject.attempt, "applies_to": report.subject.applies_to,
        "verdict": report.verdict, "gate": report.gate.outcome, "enforced": report.gate.enforced, "evaluated_at": report.evaluated_at,
        "findings": report.findings.iter().map(|item| json!({"id": item.id, "code": item.code, "rule": item.rule, "control": item.control, "mandatory": item.mandatory, "kind": item.kind})).collect::<Vec<_>>(),
        "coverage": {"changed": report.coverage.changed, "examined": report.coverage.examined, "history": report.coverage.history},
    })).collect::<Vec<_>>();
    json!({"schema": "crane.prverify.status/v1", "runs": runs, "reports": reports.into_iter().take(MAX_UPLOADED).collect::<Vec<_>>()})
}
