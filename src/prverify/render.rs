// Renderings of the canonical report: Markdown (check summary, PR comment, CI job summary), plain
// text (the terminal), and line annotations. They are all made from the same Report, so the CLI,
// the check and the comment cannot disagree. Every dynamic value is treated as hostile: Markdown
// and HTML metacharacters are escaped, control characters dropped, and lengths bounded, so a file
// name or a rule message cannot inject links, images, mentions or markup. The compact reason and
// action come first; details follow in collapsed sections.

use serde_json::{json, Value};

use super::evaluate::short_policy;
use super::model::Report;

/** Longest Markdown a check summary may carry (GitHub's limit is 65535 characters) */
pub(crate) const MAX_SUMMARY: usize = 60_000;

/** Longest single value in a rendering */
const MAX_VALUE: usize = 300;

/** Where links point, when the platform is known
 * Fields
    - web: String - platform web root ("https://github.com")
    - evidence_url: Option<String> - restricted link to the supporting evidence (DataSea)
*/
#[derive(Debug, Clone, Default)]
pub(crate) struct Links {
    pub(crate) web: String,
    pub(crate) evidence_url: Option<String>,
}

/** Escape a value for Markdown and HTML, without control characters, bounded in length
 * Input
    - text: &str - hostile text
 * Output
    - String
*/
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::new();
    for character in text
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_VALUE)
    {
        match character {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '|' | '[' | ']' | '`' | '*' | '_' | '#' | '!' | '\\' | '~' | '(' | ')' => {
                out.push('\\');
                out.push(character);
            }
            '@' => out.push_str("@\u{200b}"),
            _ => out.push(character),
        }
    }
    if text
        .chars()
        .filter(|character| !character.is_control())
        .count()
        > MAX_VALUE
    {
        out.push('…');
    }
    out
}

/** Text for a terminal: control characters dropped, bounded
 * Input
    - text: &str - hostile text
 * Output
    - String
*/
fn plain(text: &str) -> String {
    let kept = text
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_VALUE)
        .collect::<String>();
    if text.chars().count() > MAX_VALUE {
        format!("{kept}…")
    } else {
        kept
    }
}

/** The first characters of a commit and an ellipsis
 * Input
    - commit: &str - commit ID
 * Output
    - String
*/
fn abbrev(commit: &str) -> String {
    format!("{}…", commit.chars().take(4).collect::<String>())
}

/** The verdict as reviewers read it
 * Input
    - verdict: &str - verdict code
 * Output
    - &'static str
*/
pub(crate) fn verdict_label(verdict: &str) -> &'static str {
    match verdict {
        "VERIFIED" => "VERIFIED",
        "NO_APPLICABLE_CONTROLS" => "NO APPLICABLE CONTROLS",
        "EXCEPTION_APPLIED" => "EXCEPTION APPLIED",
        "CHANGES_REQUIRED" => "CHANGES REQUIRED",
        "IN_PROGRESS" => "IN PROGRESS",
        _ => "INCOMPLETE",
    }
}

/** The subject line: task, base, head, policy
 * Input
    - report: &Report - report
 * Output
    - String - unescaped
*/
fn subject_line(report: &Report) -> String {
    let mut parts = Vec::new();
    if let Some(task) = &report.subject.task {
        parts.push(task.clone());
    }
    if let Some(number) = report.subject.pull_request {
        parts.push(format!("PR #{number}"));
    }
    parts.push(format!("Base {}", abbrev(&report.subject.comparison_base)));
    parts.push(format!("Head {}", abbrev(&report.subject.head)));
    parts.push(format!(
        "Policy {}",
        short_policy(&report.subject.policy_version)
    ));
    if report.subject.applies_to == "merge_candidate" {
        parts.push(format!(
            "Merge candidate {}",
            abbrev(&report.subject.evaluated)
        ));
    }
    parts.join(" · ")
}

/** The actions a reviewer can take, as safe links; unavailable ones are left out
 * Input
    - report: &Report - report
    - links: &Links - platform roots
 * Output
    - Vec<String> - Markdown links (escaped)
*/
fn actions(report: &Report, links: &Links) -> Vec<String> {
    let mut found = Vec::new();
    let repository = report
        .subject
        .repository
        .as_deref()
        .filter(|name| valid_repository(name));
    let web = links.web.trim_end_matches('/');
    if let (Some(repository), true) = (repository, web.starts_with("https://")) {
        if let Some(item) = report
            .findings
            .iter()
            .find(|item| item.mandatory && item.path.is_some() && item.line.is_some())
        {
            let path = item.path.clone().unwrap_or_default();
            if valid_path(&path) {
                found.push(format!(
                    "[View failing path]({web}/{repository}/blob/{}/{}#L{})",
                    report.subject.head,
                    path,
                    item.line.unwrap_or(1)
                ));
            }
        }
        if let Some(number) = report.subject.pull_request {
            found.push(format!(
                "[Inspect diff]({web}/{repository}/pull/{number}/files)"
            ));
        } else {
            found.push(format!(
                "[Inspect diff]({web}/{repository}/compare/{}...{})",
                report.subject.comparison_base, report.subject.head
            ));
        }
    }
    found.push("Reproduce locally: see below".into());
    if let (Some(repository), Some(number), true) = (
        repository,
        report.subject.pull_request,
        report.verdict == "CHANGES_REQUIRED" || report.verdict == "INCOMPLETE",
    ) {
        if web.starts_with("https://") {
            found.push(format!(
                "[Request review]({web}/{repository}/pull/{number})"
            ));
        }
    }
    if let Some(url) = links
        .evidence_url
        .as_deref()
        .filter(|url| url.starts_with("https://") && !url.contains(['(', ')', ' ', '<', '>']))
    {
        found.push(format!("[Evidence (sign-in required)]({url})"));
    }
    found
}

/** Whether a repository name is a plain "owner/name"
 * Input
    - name: &str - name
 * Output
    - bool
*/
fn valid_repository(name: &str) -> bool {
    let mut parts = name.split('/');
    let ok = |part: Option<&str>| {
        part.is_some_and(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                && part != ".."
                && part != "."
        })
    };
    ok(parts.next()) && ok(parts.next()) && parts.next().is_none()
}

/** Whether a path is safe inside a link (no spaces, parentheses, angle brackets or traversal)
 * Input
    - path: &str - path
 * Output
    - bool
*/
fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && !path.split('/').any(|part| part == ".." || part.is_empty())
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.'))
}

/** The report as Markdown: reason and action first, the control table, then collapsed details
 * Input
    - report: &Report - report
    - links: &Links - platform roots
 * Output
    - String - at most MAX_SUMMARY characters
*/
pub(crate) fn markdown(report: &Report, links: &Links) -> String {
    let mut text = format!(
        "### {} — {}\n{}\n\n**{}**\n{}\n\n| Control | Result | Evidence |\n|---|---|---|\n",
        report.check,
        verdict_label(&report.verdict),
        escape(&subject_line(report)),
        escape(&report.headline),
        escape(&report.action),
    );
    for control in &report.controls {
        text.push_str(&format!(
            "| {}{} | {} | {} |\n",
            escape(&control.title),
            if control.required { "" } else { " (advisory)" },
            escape(&control.result),
            escape(&control.evidence),
        ));
    }
    text.push('\n');
    text.push_str(&actions(report, links).join("  ·  "));
    text.push_str("\n\n");
    text.push_str(&format!(
        "Gate: **{}**{}\n\n",
        report.gate.outcome,
        if report.gate.enforced {
            ""
        } else {
            " (report only; this check is not required by a verified ruleset)"
        }
    ));
    if !report.findings.is_empty() {
        text.push_str(&format!(
            "<details><summary>Findings ({}; {} unique mandatory)</summary>\n\n",
            report.findings.len(),
            report.unique_findings
        ));
        for item in &report.findings {
            let place = match (&item.path, item.line) {
                (Some(path), Some(line)) => format!("{path}:{line}"),
                (Some(path), None) => path.clone(),
                _ => "not line-specific".into(),
            };
            text.push_str(&format!(
                "- **{}** {}{} — {} ({})\n  Remedy: {}\n",
                escape(&item.code),
                item.rule
                    .as_deref()
                    .map(|rule| format!("{} · ", escape(rule)))
                    .unwrap_or_default(),
                escape(&place),
                escape(&item.message),
                match (item.mandatory, item.kind.as_str()) {
                    (_, "denied_attempt") => "denied attempt, no change",
                    (true, "violation") => "violation",
                    (true, "review") => "needs review",
                    (true, _) => "unresolved",
                    _ => "advisory",
                },
                escape(&item.remedy),
            ));
        }
        text.push_str("\n</details>\n");
    }
    if !report.exceptions.is_empty() {
        text.push_str("<details><summary>Exceptions in effect</summary>\n\n");
        for exception in &report.exceptions {
            text.push_str(&format!(
                "- {} · {} · scope {} · expires {} · {}\n",
                escape(&exception.id),
                escape(&exception.rule),
                escape(&exception.scope),
                escape(exception.expires.as_deref().unwrap_or("never")),
                escape(&exception.source)
            ));
        }
        text.push_str("\n</details>\n");
    }
    text.push_str(&format!(
        "<details><summary>Coverage and subject</summary>\n\n- Applies to: {}\n- Changed paths: {} ({} examined); history {}\n",
        if report.subject.applies_to == "merge_candidate" { "the tested merge candidate" } else { "the pull request diff" },
        report.coverage.changed,
        report.coverage.examined,
        escape(&report.coverage.history),
    ));
    for line in report
        .coverage
        .unexamined
        .iter()
        .chain(report.coverage.notes.iter())
    {
        text.push_str(&format!("- {}\n", escape(line)));
    }
    text.push_str(&format!(
        "- Authorship: {} ({} agent-attributed, {} unattributed; missing telemetry never proves a human-only change)\n- Target base {} · comparison base {} · head {} · evaluated {}\n- Verifier {} · report {}\n",
        escape(&report.authorship.state),
        report.authorship.agent_files.len(),
        report.authorship.unattributed.len(),
        escape(&report.subject.target_base),
        escape(&report.subject.comparison_base),
        escape(&report.subject.head),
        escape(&report.subject.evaluated),
        escape(&report.subject.verifier_version),
        escape(&report.id),
    ));
    for limitation in &report.limitations {
        text.push_str(&format!("- Limitation: {}\n", escape(limitation)));
    }
    text.push_str(&format!(
        "\n</details>\n\nReproduce locally:\n\n```\n{}\n```\n",
        report.reproduce.replace('`', "'")
    ));
    if text.chars().count() > MAX_SUMMARY {
        let mut cut = text.chars().take(MAX_SUMMARY - 200).collect::<String>();
        cut.push_str("\n\n…the report was shortened; the full JSON report is in the evidence.\n");
        return cut;
    }
    text
}

/** The report as terminal text, in the same order as the Markdown
 * Input
    - report: &Report - report
 * Output
    - String
*/
pub(crate) fn text(report: &Report) -> String {
    let mut out = format!(
        "{:<48} {}\n{}\n\n{}\n{}\n\n",
        report.check,
        verdict_label(&report.verdict),
        plain(&subject_line(report)),
        plain(&report.headline),
        plain(&report.action)
    );
    out.push_str(&format!(
        "{:<30}{:<22}{}\n",
        "Control", "Result", "Evidence"
    ));
    for control in &report.controls {
        out.push_str(&format!(
            "{:<30}{:<22}{}\n",
            plain(&format!(
                "{}{}",
                control.title,
                if control.required { "" } else { " (advisory)" }
            )),
            plain(&control.result),
            plain(&control.evidence)
        ));
    }
    out.push_str(&format!(
        "\nGate: {}{}\n",
        report.gate.outcome,
        if report.gate.enforced {
            ""
        } else {
            " (report only)"
        }
    ));
    for item in &report.findings {
        let place = match (&item.path, item.line) {
            (Some(path), Some(line)) => format!("{path}:{line}"),
            (Some(path), None) => path.clone(),
            _ => "-".into(),
        };
        out.push_str(&format!(
            "  {} {} {}: {}\n    remedy: {}\n",
            if item.mandatory { "●" } else { "○" },
            plain(&item.code),
            plain(&place),
            plain(&item.message),
            plain(&item.remedy)
        ));
    }
    for line in report
        .coverage
        .unexamined
        .iter()
        .chain(report.coverage.notes.iter())
    {
        out.push_str(&format!("  coverage: {}\n", plain(line)));
    }
    out.push_str(&format!("\nReproduce: {}\n", plain(&report.reproduce)));
    out
}

/** Line annotations: the most actionable affected line first; deleted, binary and non-line
 * findings stay in the summary
 * Input
    - report: &Report - report
 * Output
    - Vec<Value> - {path, start_line, end_line, annotation_level, title, message}
*/
pub(crate) fn annotations(report: &Report) -> Vec<Value> {
    report
        .findings
        .iter()
        .filter(|item| item.path.is_some() && item.line.is_some())
        .filter(|item| report.changes.iter().any(|change| Some(&change.path) == item.path.as_ref() && change.kind == "text" && change.status != "deleted"))
        .map(|item| {
            let level = match (item.mandatory, item.kind.as_str()) {
                (true, "violation") => "failure",
                (true, _) => "warning",
                _ => "notice",
            };
            let title = match &item.rule {
                Some(rule) => format!("{} · {}", rule, item.code),
                None => item.code.clone(),
            };
            json!({
                "path": item.path, "start_line": item.line, "end_line": item.line, "annotation_level": level,
                "title": plain(&title), "message": format!("{}\nRemedy: {}", plain(&item.message), plain(&item.remedy)),
            })
        })
        .collect()
}
