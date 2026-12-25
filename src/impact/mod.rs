// Change impact analysis: what an edit, a staged diff, an agent's candidate patch, or a pull request
// changed, which callers may break, which dependencies and data may be affected, and what to verify
// next, as one versioned, evidence-backed result (crane-impact/v1) every client reads:
//
//   crane impact [--staged | --base REF --head REF | --patch FILE | --at PATH:LINE]  the CLI
//   crane-request impact ...                                    agents, through their hooks
//   Landscape → Preview impact                                  the editor (VS Code)
//   the impact section of the machine's upload                  DataSea (Flow detail, Impact tab)
//   crane impact --base --head --markdown FILE                  the pull request report (CI)
//
//   model.rs     the report contract           snapshot.rs  pinning both sides, git's diff
//   graph.rs     typed relationships           delta.rs     changed entities and what changed
//   analyze.rs   walks, findings, tests        summary.rs   the five-line summary and renderings
//   evidence.rs  evidence ids                  store.rs     cache, latest, upload
//
// It reuses the semantic anchors' extractor and per-file cache (anchor/extract, anchor/index), the
// signed anchors, flow contracts, selections, and Flow tests (read only when the signed state
// verifies), and the guard's read decision for hidden code. It decides no authority and runs no
// test: blocking stays with the signed policy, and a suggested test is never shown as passed.
// Everything works offline; no model writes or shortens any text.

pub(crate) mod analyze;
pub(crate) mod delta;
pub(crate) mod evidence;
pub(crate) mod graph;
pub(crate) mod model;
pub(crate) mod snapshot;
pub(crate) mod store;
pub(crate) mod summary;

#[cfg(test)]
mod tests;

use crate::governance::workspace::Workspace;

/** Answer an agent's 'crane-request impact ...' through its hook: the same deterministic summary
 * a person gets, filtered for the agent's access (hidden code appears in no line or count)
 * Input
    - workspace: &Workspace - repository
    - session: &str - the asking session
    - mode: &str - its autonomy mode
    - rest: &[String] - words after 'impact'
 * Output
    - Result<String, String> the answer, or the usage
*/
pub(crate) fn agent_request(
    workspace: &Workspace,
    session: &str,
    mode: &str,
    rest: &[String],
) -> Result<String, String> {
    /** The usage of 'crane-request impact' */
    const USAGE: &str =
        "usage: crane-request impact [--staged | --at PATH:LINE | --base REF --head REF]";
    let words = rest.iter().map(String::as_str).collect::<Vec<_>>();
    let target = match words.as_slice() {
        [] => analyze::Target::Worktree,
        ["--staged"] => analyze::Target::Staged,
        ["--at", at] => {
            let (path, line) = at.rsplit_once(':').ok_or(USAGE)?;
            analyze::Target::At {
                path: path.replace('\\', "/"),
                line: line.parse().map_err(|_| USAGE.to_string())?,
            }
        }
        ["--base", base, "--head", head] | ["--head", head, "--base", base] => {
            analyze::Target::Range {
                base: (*base).to_string(),
                head: (*head).to_string(),
            }
        }
        _ => return Err(USAGE.into()),
    };
    let mut request = analyze::Request::new(target);
    request.agent = true;
    request.mode = mode.to_string();
    request.session = Some(session.to_string());
    request.task = std::env::var("CRANE_TASK_ID").ok();
    let report = analyze::analyze(workspace, &request)?;
    store::publish(workspace, &report);
    let mut text = vec![summary::header(&report)];
    for line in &report.summary {
        text.push(format!("{:<11} {}", line.label, line.text));
    }
    text.push(format!(
        "Report {} ({}). Details: 'crane-request impact' is read-only; nothing here grants access or marks a test as passed.",
        report.id, report.schema
    ));
    Ok(text.join("\n"))
}
