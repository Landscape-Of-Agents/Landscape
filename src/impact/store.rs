// Where impact reports live on the machine, all in the repository's runtime directory (outside the
// repository and outside anything signed):
//
//   impact/cache/KEY.json   reports by cache key: both revisions and trees, the engine, extractor,
//                           and graph versions, the viewer, the bounds, the task, and the policy
//                           digest; a key names one exact input, so nothing is ever invalidated
//   impact/latest.json      the newest analysis by request time: an older request that finishes
//                           last never replaces a newer one
//   impact/recent.json      the last reports kept for the DataSea upload (collect), without code
//
// The upload is the same structured result, with entities of restricted zones removed before
// anything is counted, and no source text (there is none in a report).

use std::path::PathBuf;

use serde_json::{json, Value};

use crate::governance::workspace::Workspace;
use crate::governance::zones::Criticality;
use crate::platform::files::write_atomic;
use crate::trust::crypto::digest;

use super::model::{Report, SCHEMA};

/** Reports kept in the recent list */
const RECENT: usize = 10;

/** Reports kept in the cache before the oldest are removed */
const CACHE_LIMIT: usize = 64;

/** The impact directory of a repository's runtime
 * Input
    - workspace: &Workspace - repository
 * Output
    - Option<PathBuf>
*/
fn directory(workspace: &Workspace) -> Option<PathBuf> {
    workspace
        .trust()
        .ok()
        .map(|trust| trust.runtime().join("impact"))
}

/** The cache key of an analysis
 * Input
    - parts: &[&str] - every input the result depends on
 * Output
    - String of 64 hex characters
*/
pub(crate) fn cache_key(parts: &[&str]) -> String {
    let bytes = parts.iter().map(|part| part.as_bytes()).collect::<Vec<_>>();
    digest("impact/cache/v1", &bytes)[..64].to_string()
}

/** A cached report
 * Input
    - workspace: &Workspace - repository
    - key: &str - cache key
 * Output
    - Option<Report>
*/
pub(crate) fn cached(workspace: &Workspace, key: &str) -> Option<Report> {
    let file = directory(workspace)?
        .join("cache")
        .join(format!("{key}.json"));
    let report: Report = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    (report.schema == SCHEMA).then_some(report)
}

/** Keep a report in the cache (best effort; the oldest entries are removed past the limit)
 * Input
    - workspace: &Workspace - repository
    - key: &str - cache key
    - report: &Report - report
 * Output
    - None
*/
pub(crate) fn save_cached(workspace: &Workspace, key: &str, report: &Report) {
    let Some(directory) = directory(workspace).map(|directory| directory.join("cache")) else {
        return;
    };
    if std::fs::create_dir_all(&directory).is_err() {
        return;
    }
    if let Ok(bytes) = serde_json::to_vec(report) {
        let _ = write_atomic(&directory.join(format!("{key}.json")), &bytes);
    }
    let mut entries = std::fs::read_dir(&directory)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if entries.len() > CACHE_LIMIT {
        entries.sort();
        for (_, path) in entries.iter().take(entries.len() - CACHE_LIMIT) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/** Record a report as the latest unless a newer request already finished; also keep it in the
 * recent list for the upload
 * Input
    - workspace: &Workspace - repository
    - report: &Report - report
 * Output
    - bool - true when it became the latest, false when a newer analysis supersedes it
*/
pub(crate) fn publish(workspace: &Workspace, report: &Report) -> bool {
    let Some(directory) = directory(workspace) else {
        return true;
    };
    if std::fs::create_dir_all(&directory).is_err() {
        return true;
    }
    let latest_file = directory.join("latest.json");
    if let Some(existing) = std::fs::read(&latest_file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Report>(&bytes).ok())
    {
        if existing.requested_at > report.requested_at {
            return false;
        }
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(report) {
        let _ = write_atomic(&latest_file, &bytes);
    }
    let recent_file = directory.join("recent.json");
    let mut recent = std::fs::read(&recent_file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<Report>>(&bytes).ok())
        .unwrap_or_default();
    recent.retain(|other| other.id != report.id);
    recent.insert(0, report.clone());
    recent.truncate(RECENT);
    if let Ok(bytes) = serde_json::to_vec(&recent) {
        let _ = write_atomic(&recent_file, &bytes);
    }
    true
}

/** The latest report of this machine
 * Input
    - workspace: &Workspace - repository
 * Output
    - Option<Report>
*/
pub(crate) fn latest(workspace: &Workspace) -> Option<Report> {
    let file = directory(workspace)?.join("latest.json");
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/** A report from the recent list (or the latest) by id
 * Input
    - workspace: &Workspace - repository
    - id: &str - report id
 * Output
    - Option<Report>
*/
pub(crate) fn by_id(workspace: &Workspace, id: &str) -> Option<Report> {
    let file = directory(workspace)?.join("recent.json");
    let recent: Vec<Report> = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    recent.into_iter().find(|report| report.id == id)
}

/** Remove what lies in a restricted zone from a report (for anything that leaves the machine)
 * Input
    - report: &mut Report - report
    - restricted: &dyn Fn(&str) -> bool - whether a path is in a restricted zone
 * Output
    - None
*/
pub(crate) fn redact(report: &mut Report, restricted: &dyn Fn(&str) -> bool) {
    let hidden = |location: &Option<super::model::Location>| {
        location
            .as_ref()
            .is_some_and(|location| restricted(&location.path))
    };
    report
        .changed
        .retain(|changed| !hidden(&changed.new) && !hidden(&changed.old));
    for list in [
        &mut report.upstream,
        &mut report.downstream,
        &mut report.contracts,
    ] {
        list.retain(|finding| {
            !hidden(&finding.location) && !finding.path.iter().any(|step| hidden(&step.location))
        });
    }
    report.tests.retain(|test| !hidden(&test.location));
    report.coverage.gaps.retain(|gap| !hidden(&gap.location));
    report
        .evidence
        .retain(|evidence| !hidden(&evidence.location));
    let removed_any = report.totals.changed != report.changed.len()
        || report.totals.upstream != report.upstream.len()
        || report.totals.downstream != report.downstream.len()
        || report.totals.contracts != report.contracts.len()
        || report.totals.tests != report.tests.len();
    report.totals.changed = report.changed.len();
    report.totals.upstream = report.upstream.len();
    report.totals.downstream = report.downstream.len();
    report.totals.contracts = report.contracts.len();
    report.totals.tests = report.tests.len();
    report.totals.gaps = report
        .coverage
        .gaps
        .iter()
        .filter(|gap| gap.relevant)
        .count();
    if removed_any {
        // The summary is regenerated from what is left, so no line names what was removed
        report.summary = super::summary::lines(report);
    }
}

/** The impact part of this machine's upload: its recent reports, restricted zones removed
 * Input
    - workspace: &Workspace - repository
 * Output
    - Value {schema, reports}
*/
pub(crate) fn collect(workspace: &Workspace) -> Value {
    let reports = directory(workspace)
        .and_then(|directory| std::fs::read(directory.join("recent.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<Vec<Report>>(&bytes).ok())
        .unwrap_or_default();
    let boundary = crate::scope::Boundary::load(workspace.clone()).ok();
    let restricted = |path: &str| {
        boundary.as_ref().is_some_and(|boundary| {
            boundary
                .enforcement
                .limits
                .get(path)
                .is_some_and(|limit| limit.criticality >= Criticality::Restricted)
        })
    };
    let reports = reports
        .into_iter()
        .filter(|report| report.subject.viewer == "person")
        .map(|mut report| {
            redact(&mut report, &restricted);
            report.subject.worktree = String::new();
            report.base.reference = report
                .base
                .reference
                .filter(|reference| !reference.contains('/') && !reference.contains('\\'));
            report.candidate.reference = report
                .candidate
                .reference
                .filter(|reference| !reference.contains('/') && !reference.contains('\\'));
            serde_json::to_value(&report).unwrap_or(Value::Null)
        })
        .collect::<Vec<_>>();
    json!({"schema": SCHEMA, "reports": reports})
}
