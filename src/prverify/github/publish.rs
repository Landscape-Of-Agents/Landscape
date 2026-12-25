// Publication of a report as the "Landscape / Verification" check run, or, when publication is
// unavailable, as a CI artifact. A check run is bound to one head commit; its external_id is the
// subject key plus attempt, so a publisher that restarts after a partial write finds its own run
// again instead of creating a second one. Annotations go in batches of 50 (the API's limit per
// request); before appending, the run's annotation count is read back, so a batch whose response
// was lost is not appended twice. The conclusion is the gate outcome: success or failure, and
// never neutral or skipped for an unresolved mandatory control. An artifact never counts as
// publication (its state is artifact_only).

use std::path::PathBuf;

use serde_json::{json, Value};

use super::client::{failure, Transport};
use crate::prverify::ledger::Publication;
use crate::prverify::model::{Report, CHECK_NAME};
use crate::prverify::render::{self, Links};

/** Annotations per request (the Checks API's limit) */
pub(crate) const ANNOTATION_BATCH: usize = 50;

/** Something that can authorize requests for an installation */
pub(crate) trait Authorize {
    /** The Authorization header for an installation
     * Input
        - transport: &dyn Transport - API
        - installation: u64 - installation ID
     * Output
        - Result<String, String>
    */
    fn authorization(&self, transport: &dyn Transport, installation: u64)
        -> Result<String, String>;
}

impl Authorize for super::client::Tokens {
    /** See the trait
     * Input
        - transport, installation - as in the trait
     * Output
        - Result<String, String>
    */
    fn authorization(
        &self,
        transport: &dyn Transport,
        installation: u64,
    ) -> Result<String, String> {
        super::client::Tokens::authorization(self, transport, installation)
    }
}

/** Where reports go
 * Variants
    - GitHub - the Checks API
    - Artifact - files in a directory (the CI artifact fallback; not publication)
*/
pub(crate) enum Target<'a> {
    GitHub {
        transport: &'a dyn Transport,
        auth: &'a dyn Authorize,
    },
    Artifact {
        dir: PathBuf,
    },
}

/** Where a check run is published
 * Fields
    - repository: String - "OWNER/NAME"
    - installation: u64 - installation ID
    - head: String - the commit the run is bound to (the PR head, or the merge-group commit)
    - external_id: String - subject key and attempt
*/
#[derive(Debug, Clone)]
pub(crate) struct Place {
    pub(crate) repository: String,
    pub(crate) installation: u64,
    pub(crate) head: String,
    pub(crate) external_id: String,
}

/** The check run's title
 * Input
    - report: &Report - report
    - note: Option<&str> - a shared-head note
 * Output
    - String
*/
pub(crate) fn title(report: &Report, note: Option<&str>) -> String {
    let mut title = format!(
        "{} — {}",
        render::verdict_label(&report.verdict),
        report.headline
    );
    if note.is_some() {
        title = format!("Shared head: {title}");
    }
    title.chars().take(240).collect()
}

/** Find a check run this publisher created for a place (after a restart), paging through the
 * commit's runs
 * Input
    - transport: &dyn Transport - API
    - authorization: &str - header
    - place: &Place - where
 * Output
    - Result<Option<(u64, usize)>, String> - run ID and its annotation count
*/
fn find(
    transport: &dyn Transport,
    authorization: &str,
    place: &Place,
) -> Result<Option<(u64, usize)>, String> {
    let mut path = Some(format!(
        "/repos/{}/commits/{}/check-runs?check_name={}&filter=all&per_page=100",
        place.repository,
        place.head,
        CHECK_NAME.replace(' ', "%20").replace('/', "%2F")
    ));
    let mut pages = 0;
    while let Some(current) = path.take() {
        pages += 1;
        let response = transport.send("GET", &current, authorization, None)?;
        if response.status != 200 {
            return Err(failure(&response, "listing check runs"));
        }
        for run in response.body["check_runs"].as_array().into_iter().flatten() {
            if run["external_id"] == json!(place.external_id) {
                return Ok(run["id"].as_u64().map(|id| {
                    (
                        id,
                        run["output"]["annotations_count"].as_u64().unwrap_or(0) as usize,
                    )
                }));
            }
        }
        if pages < 20 {
            path = response.next;
        }
    }
    Ok(None)
}

/** Publish the in-progress state promptly (creating the run, or finding the one created before)
 * Input
    - target: &Target - where
    - place: &Place - repository, head, external ID
    - publication: &mut Publication - updated with the run ID and state
 * Output
    - Result<(), String> - Error as classified by client::failure
*/
pub(crate) fn begin(
    target: &Target,
    place: &Place,
    publication: &mut Publication,
) -> Result<(), String> {
    let Target::GitHub { transport, auth } = target else {
        publication.state = "artifact_only".into();
        return Ok(());
    };
    publication.tries += 1;
    let authorization = auth.authorization(*transport, place.installation)?;
    if publication.check_run_id.is_none() {
        publication.check_run_id = find(*transport, &authorization, place)?.map(|(id, _)| id);
    }
    if publication.check_run_id.is_none() {
        let body = json!({"name": CHECK_NAME, "head_sha": place.head, "status": "in_progress", "external_id": place.external_id,
            "output": {"title": "Verification in progress", "summary": "Landscape is evaluating this revision with the trusted verifier."}});
        let response = transport.send(
            "POST",
            &format!("/repos/{}/check-runs", place.repository),
            &authorization,
            Some(&body),
        )?;
        if response.status != 201 {
            return Err(failure(&response, "creating the check run"));
        }
        publication.check_run_id = response.body["id"].as_u64();
    }
    publication.state = "in_progress".into();
    publication.last_error = None;
    Ok(())
}

/** Publish a finished report: the conclusion, the summary, then the annotations in batches; the
 * publication is saved after every batch so a restart resumes where it stopped
 * Input
    - target: &Target - where
    - place: &Place - repository, head, external ID
    - report: &Report - report
    - links: &Links - link roots
    - note: Option<&str> - a shared-head note placed above the summary
    - conclusion: &str - success, failure, timed_out, cancelled
    - publication: &mut Publication - updated
    - save: &mut dyn FnMut(&Publication) - persists the publication
 * Output
    - Result<(), String>
*/
#[allow(clippy::too_many_arguments)]
pub(crate) fn complete(
    target: &Target,
    place: &Place,
    report: &Report,
    links: &Links,
    note: Option<&str>,
    conclusion: &str,
    publication: &mut Publication,
    save: &mut dyn FnMut(&Publication),
) -> Result<(), String> {
    let summary = match note {
        Some(note) => format!(
            "> {}\n\n{}",
            render::escape(note),
            render::markdown(report, links)
        ),
        None => render::markdown(report, links),
    };
    let annotations = render::annotations(report);
    let title = title(report, note);
    match target {
        Target::Artifact { dir } => {
            let folder = dir.join(format!(
                "{}-{}",
                report.subject.key(),
                report.subject.attempt
            ));
            std::fs::create_dir_all(&folder).map_err(crate::platform::io_error)?;
            let payload = json!({"name": CHECK_NAME, "head_sha": place.head, "external_id": place.external_id, "status": "completed", "conclusion": conclusion,
                "output": {"title": title, "summary": summary, "annotations": annotations}});
            crate::platform::files::write_atomic(
                &folder.join("check-run.json"),
                serde_json::to_string_pretty(&payload)
                    .unwrap_or_default()
                    .as_bytes(),
            )?;
            crate::platform::files::write_atomic(&folder.join("summary.md"), summary.as_bytes())?;
            crate::platform::files::write_atomic(
                &folder.join("report.json"),
                serde_json::to_string_pretty(report)
                    .unwrap_or_default()
                    .as_bytes(),
            )?;
            publication.state = "artifact_only".into();
            publication.last_error = Some(
                "ARTIFACT_ONLY: written as a CI artifact; this is not a published check".into(),
            );
            save(publication);
            Ok(())
        }
        Target::GitHub { transport, auth } => {
            publication.tries += 1;
            let authorization = auth.authorization(*transport, place.installation)?;
            let found = find(*transport, &authorization, place)?;
            if publication.check_run_id.is_none() {
                publication.check_run_id = found.map(|(id, _)| id);
            }
            if let Some((_, count)) = found {
                publication.annotations_sent = publication.annotations_sent.max(count);
            }
            let id = match publication.check_run_id {
                Some(id) => id,
                None => {
                    begin(target, place, publication)?;
                    publication.check_run_id.ok_or("REJECTED: no check run")?
                }
            };
            let path = format!("/repos/{}/check-runs/{id}", place.repository);
            let mut first = true;
            loop {
                let start = publication.annotations_sent.min(annotations.len());
                let batch =
                    annotations[start..(start + ANNOTATION_BATCH).min(annotations.len())].to_vec();
                if !first && batch.is_empty() {
                    break;
                }
                let mut body =
                    json!({"output": {"title": title, "summary": summary, "annotations": batch}});
                if first {
                    body["status"] = json!("completed");
                    body["conclusion"] = json!(conclusion);
                    if let Some(url) = links
                        .evidence_url
                        .as_deref()
                        .filter(|url| url.starts_with("https://"))
                    {
                        body["details_url"] = json!(url);
                    }
                }
                let response = transport.send("PATCH", &path, &authorization, Some(&body))?;
                if response.status != 200 {
                    let error = failure(&response, "updating the check run");
                    publication.last_error = Some(error.clone());
                    save(publication);
                    return Err(error);
                }
                publication.annotations_sent = start + batch.len();
                save(publication);
                first = false;
                if publication.annotations_sent >= annotations.len() {
                    break;
                }
            }
            publication.state = "published".into();
            publication.last_error = None;
            save(publication);
            Ok(())
        }
    }
}

/** Finish a check run that no longer applies (its head was superseded, or its PR closed)
 * Input
    - target: &Target - where
    - place: &Place - repository and installation
    - publication: &mut Publication - with the run ID
    - reason: &str - why
 * Output
    - Result<(), String>
*/
pub(crate) fn cancel(
    target: &Target,
    place: &Place,
    publication: &mut Publication,
    reason: &str,
) -> Result<(), String> {
    let (Target::GitHub { transport, auth }, Some(id)) = (target, publication.check_run_id) else {
        publication.state = "superseded".into();
        return Ok(());
    };
    let authorization = auth.authorization(*transport, place.installation)?;
    let body: Value = json!({"status": "completed", "conclusion": "cancelled", "output": {"title": "Superseded", "summary": render::escape(reason)}});
    let response = transport.send(
        "PATCH",
        &format!("/repos/{}/check-runs/{id}", place.repository),
        &authorization,
        Some(&body),
    )?;
    if response.status != 200 {
        return Err(failure(&response, "cancelling the check run"));
    }
    publication.state = "superseded".into();
    Ok(())
}
