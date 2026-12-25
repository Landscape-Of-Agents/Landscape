// The compact summary and every rendering of a report, all generated from its typed facts by fixed
// templates (no model, no free text): at most five lines and 90 words, in the order Changed (or
// Subject), Upstream, Downstream, Risk, Gap, Verify. An empty line is suppressed. A partial analysis
// keeps a line for its most important gap, dropping Downstream and then Upstream to make room. Each
// line carries the evidence ids its statement rests on. The text view, the "Why?" groups, the pull
// request Markdown, and 'crane impact explain' read the same report.
//
// What a line may claim is bounded by its evidence: a field substitution is reported as such, and a
// change to behavior is named only through a reviewed rule, a writer of the new field, or a test.

use super::model::{Finding, Gap, Line, Report, GROUP_PREVIEW};

/** Most lines in the summary */
pub(crate) const MAX_LINES: usize = 5;

/** Most words in the summary (labels included) */
pub(crate) const MAX_WORDS: usize = 90;

/** Gap codes by importance, most important first */
const GAP_ORDER: &[&str] = &[
    "BUDGET_CUTOFF",
    "TIME_CUTOFF",
    "PENDING_FILES",
    "NOT_ANALYZED",
    "PARSE_INCOMPLETE",
    "TOP_LEVEL_CHANGE",
    "UNRESOLVED_RENAME",
    "UNRESOLVED_REFERENCE",
    "RULES_UNAVAILABLE",
    "DYNAMIC_CALL",
    "AMBIGUOUS_CALL",
    "EXTERNAL_EVENT_CONSUMER",
    "DYNAMIC_EVENT",
    "MISSING_SCHEMA",
    "LINKED_TEST_MISSING",
];

/** The last segment of a field path when two paths share a receiver ("ticket.updatedAt" ->
 * "updatedAt"), else the whole path
 * Input
    - value: &str - field path
    - other: &str - the path it is compared with
 * Output
    - String
*/
fn field_name(value: &str, other: &str) -> String {
    match (value.rsplit_once('.'), other.rsplit_once('.')) {
        (Some((left, name)), Some((right, _))) if left == right => name.to_string(),
        _ => value.to_string(),
    }
}

/** Join names in words ("A", "A and B", "A, B and C")
 * Input
    - names: &[String] - names
 * Output
    - String
*/
fn join(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/** Count the words of the summary, labels included
 * Input
    - lines: &[Line] - lines
 * Output
    - usize
*/
pub(crate) fn word_count(lines: &[Line]) -> usize {
    lines
        .iter()
        .map(|line| line.label.split_whitespace().count() + line.text.split_whitespace().count())
        .sum()
}

/** Collect evidence ids, each once, in order
 * Input
    - lists: impl Iterator<Item = &'a Vec<String>> - evidence lists
 * Output
    - Vec<String>
*/
fn ids<'a>(lists: impl Iterator<Item = &'a Vec<String>>) -> Vec<String> {
    let mut found = Vec::new();
    for list in lists {
        for id in list {
            if !found.contains(id) {
                found.push(id.clone());
            }
        }
    }
    found
}

/** The changed line: what changed in the most important changed entity
 * Input
    - report: &Report - report
 * Output
    - Option<Line>
*/
fn changed_line(report: &Report) -> Option<Line> {
    if report.subject.hypothetical {
        let subject = report.changed.first()?;
        return Some(Line {
            label: "Subject".into(),
            text: format!(
                "{} as written. Hypothetical: no patch, so nothing changed.",
                subject.qualified
            ),
            evidence: ids(subject.details.iter().map(|detail| &detail.evidence)),
        });
    }
    if report.changed.is_empty() {
        return Some(Line {
            label: "Changed".into(),
            text: "No analyzed entity changed.".into(),
            evidence: Vec::new(),
        });
    }
    if !report.semantic_change {
        return Some(Line {
            label: "Changed".into(),
            text: format!(
                "No semantic change detected in analyzed code ({} reformatted).",
                report.changed.len()
            ),
            evidence: ids(report
                .changed
                .iter()
                .flat_map(|changed| changed.details.iter().map(|detail| &detail.evidence))),
        });
    }
    let primary = report
        .changed
        .iter()
        .find(|changed| changed.change != "formatting")?;
    let name = &primary.name;
    let detail = primary
        .details
        .iter()
        .find(|detail| detail.kind != "moved")
        .or(primary.details.first())?;
    let before = detail.before.clone().unwrap_or_default();
    let after = detail.after.clone().unwrap_or_default();
    let mut text = match detail.kind.as_str() {
        "field_substitution" => format!(
            "{name} now reads {} instead of {}.",
            field_name(&after, &before),
            field_name(&before, &after)
        ),
        "parameter_removed" => format!("{name} no longer takes parameter {before}."),
        "parameter_added" => format!("{name} now takes parameter {after}."),
        "renamed" => format!("{before} was renamed to {after}."),
        "removed" => format!("{} was removed.", primary.qualified),
        "added" => format!("{} was added.", primary.qualified),
        "writes_added" => format!("{name} now writes {after}."),
        "writes_removed" => format!("{name} no longer writes {before}."),
        "calls_added" => format!("{name} now calls {after}."),
        "calls_removed" => format!("{name} no longer calls {before}."),
        "reads_added" => format!("{name} now reads {after}."),
        "reads_removed" => format!("{name} no longer reads {before}."),
        "value" => format!("{} has a new value.", primary.qualified),
        "route" => format!("{name} moves from {before} to {after}."),
        "query" => format!("{name} changes its query ({before} to {after})."),
        "signature" => format!("{name} changes its signature."),
        "event_produced" => format!("{name} now emits {after}."),
        "event_consumed" => format!("{name} now consumes {after}."),
        "literal" => format!("{name} changes a literal only."),
        "formatting" => format!("{name} is reformatted only."),
        _ => format!(
            "{name} changes its body; its reads, writes, calls and signature stay the same."
        ),
    };
    let others = report
        .changed
        .iter()
        .filter(|changed| changed.change != "formatting")
        .count()
        .saturating_sub(1);
    if others > 0 {
        text.push_str(&format!(" {others} more changed."));
    }
    Some(Line {
        label: "Changed".into(),
        text,
        evidence: detail.evidence.clone(),
    })
}

/** The upstream line: direct callers and consumers, and how many more reach the change
 * Input
    - report: &Report - report
    - callers: usize - direct callers to name
 * Output
    - Option<Line>
*/
fn upstream_line(report: &Report, callers: usize) -> Option<Line> {
    let target = report
        .changed
        .iter()
        .find(|changed| changed.change != "formatting")?;
    let direct = report
        .upstream
        .iter()
        .filter(|finding| finding.distance == 1)
        .collect::<Vec<_>>();
    let indirect = report
        .upstream
        .iter()
        .filter(|finding| finding.distance > 1)
        .count();
    if direct.is_empty() {
        let interface = target.details.iter().any(|detail| {
            matches!(
                detail.kind.as_str(),
                "parameter_removed" | "parameter_added" | "signature" | "renamed" | "removed"
            )
        });
        return (interface && report.coverage.status == "complete").then(|| Line {
            label: "Upstream".into(),
            text: format!("No caller of {} found in analyzed code.", target.name),
            evidence: Vec::new(),
        });
    }
    let names = direct
        .iter()
        .take(callers)
        .map(|finding| finding.entity.clone())
        .collect::<Vec<_>>();
    let rest = direct.len().saturating_sub(names.len());
    let plural = names.len() > 1 || rest > 0;
    // The verb is the real relation; a boolean result is "this decision"
    let all = |verb: &str| {
        direct
            .iter()
            .all(|finding| finding.relation.contains(&format!(" {verb} ")))
    };
    let decision =
        target.signature.trim_end().ends_with("boolean") || target.signature.contains("): boolean");
    let object = if report.subject.hypothetical || !decision {
        target.name.clone()
    } else {
        "this decision".to_string()
    };
    let verb = if all("renders") {
        if plural {
            "render"
        } else {
            "renders"
        }
    } else if all("is registered with handler") {
        if plural {
            "register"
        } else {
            "registers"
        }
    } else if decision {
        if plural {
            "use"
        } else {
            "uses"
        }
    } else if all("calls") {
        if plural {
            "call"
        } else {
            "calls"
        }
    } else if plural {
        "use"
    } else {
        "uses"
    };
    let mut text = format!("{} {verb} {object}", join(&names));
    if rest > 0 {
        text.push_str(&format!(" (+{rest} more)"));
    }
    text.push('.');
    if indirect > 0 && callers > 1 {
        text.push_str(&format!(
            " {indirect} more {} it indirectly.",
            if indirect == 1 { "reaches" } else { "reach" }
        ));
    }
    Some(Line {
        label: "Upstream".into(),
        text,
        evidence: ids(direct.iter().take(callers).map(|finding| &finding.evidence)),
    })
}

/** The downstream line: data and dependencies the change introduced or removed
 * Input
    - report: &Report - report
 * Output
    - Option<Line>
*/
fn downstream_line(report: &Report) -> Option<Line> {
    let target = report
        .changed
        .iter()
        .find(|changed| changed.change != "formatting")?;
    let reads = target
        .details
        .iter()
        .filter(|detail| matches!(detail.kind.as_str(), "field_substitution" | "reads_added"))
        .filter_map(|detail| detail.after.clone())
        .map(|value| {
            // The resolved field when the graph found one ("Ticket.updatedAt")
            report
                .downstream
                .iter()
                .find(|finding| {
                    finding.distance == 1
                        && finding.kind == "field"
                        && finding
                            .relation
                            .ends_with(&format!("now reads {}", finding.entity))
                        && finding
                            .entity
                            .ends_with(value.rsplit('.').next().unwrap_or_default())
                })
                .map_or(value, |finding| finding.entity.clone())
        })
        .collect::<Vec<_>>();
    let writes = target
        .details
        .iter()
        .filter(|detail| detail.kind == "writes_added")
        .filter_map(|detail| detail.after.clone())
        .collect::<Vec<_>>();
    let stopped = target
        .details
        .iter()
        .filter(|detail| detail.kind == "writes_removed")
        .filter_map(|detail| detail.before.clone())
        .collect::<Vec<_>>();
    let calls = target
        .details
        .iter()
        .filter(|detail| detail.kind == "calls_added")
        .filter_map(|detail| detail.after.clone())
        .collect::<Vec<_>>();
    let events = target
        .details
        .iter()
        .filter(|detail| detail.kind == "event_produced")
        .filter_map(|detail| detail.after.clone())
        .collect::<Vec<_>>();
    let mut sentences = Vec::new();
    if !reads.is_empty() {
        sentences.push(format!("{} now reads {}.", target.name, join(&reads)));
    }
    if !writes.is_empty() {
        sentences.push(format!("It now writes {}.", join(&writes)));
    }
    if !stopped.is_empty() {
        sentences.push(format!("It no longer writes {}.", join(&stopped)));
    }
    if !calls.is_empty() && reads.is_empty() {
        sentences.push(format!(
            "{} now calls {}.",
            target.name,
            join(&calls[..calls.len().min(2)])
        ));
    }
    if !events.is_empty() {
        sentences.push(format!("It now emits {}.", join(&events)));
    }
    if sentences.is_empty() {
        return None;
    }
    if writes.is_empty() && stopped.is_empty() {
        sentences.push("No direct write appears in this diff.".into());
    }
    let evidence = ids(target
        .details
        .iter()
        .filter(|detail| {
            matches!(
                detail.kind.as_str(),
                "field_substitution"
                    | "reads_added"
                    | "writes_added"
                    | "writes_removed"
                    | "calls_added"
                    | "event_produced"
            )
        })
        .map(|detail| &detail.evidence));
    Some(Line {
        label: "Downstream".into(),
        text: sentences.join(" "),
        evidence,
    })
}

/** The risk line: up to two established reasons, never more than the evidence shows
 * Input
    - report: &Report - report
    - sentences: usize - reasons to keep (1 or 2)
 * Output
    - Option<Line>
*/
fn risk_line(report: &Report, sentences: usize) -> Option<Line> {
    if !report.semantic_change || report.subject.hypothetical {
        let rules = report
            .contracts
            .iter()
            .filter(|finding| finding.kind == "anchor" || finding.kind == "contract")
            .take(1)
            .collect::<Vec<_>>();
        if report.subject.hypothetical && !rules.is_empty() {
            return Some(Line {
                label: "Risk".into(),
                text: format!("A change here meets {}.", rules[0].entity),
                evidence: rules[0].evidence.clone(),
            });
        }
        return None;
    }
    let target = report
        .changed
        .iter()
        .find(|changed| changed.change != "formatting")?;
    let mut reasons: Vec<(String, Vec<String>)> = Vec::new();
    for finding in report
        .upstream
        .iter()
        .filter(|finding| finding.severity == "breaking")
        .take(1)
    {
        reasons.push((
            format!("Compatibility break: {}.", finding.severity_reason),
            finding.evidence.clone(),
        ));
    }
    let unresolved = report
        .coverage
        .gaps
        .iter()
        .filter(|gap| gap.code == "UNRESOLVED_RENAME" || gap.code == "UNRESOLVED_REFERENCE")
        .count();
    if unresolved > 0 {
        reasons.push((
            format!(
                "{unresolved} reference(s) still name the old {}; the binding is unresolved.",
                if target.change == "renamed" {
                    "name"
                } else {
                    "entity"
                }
            ),
            Vec::new(),
        ));
    }
    if let Some(writer) = report.downstream.iter().find(|finding| {
        finding.distance >= 2
            && finding.relation.contains(", which ")
            && finding.relation.contains(" now reads")
    }) {
        let field = writer
            .path
            .get(1)
            .map_or_else(String::new, |step| step.entity.clone());
        let field_short = field.rsplit('.').next().unwrap_or(&field).to_string();
        reasons.push((
            format!(
                "Writing {field_short} ({}) now changes this result.",
                writer.entity
            ),
            writer.evidence.clone(),
        ));
    }
    for finding in report
        .contracts
        .iter()
        .filter(|finding| finding.severity == "protected")
    {
        let text = match finding.kind.as_str() {
            "anchor" => {
                let title = finding
                    .relation
                    .split('\u{201c}')
                    .nth(1)
                    .and_then(|rest| rest.split('\u{201d}').next())
                    .unwrap_or("reviewed rule");
                format!(
                    "The \u{201c}{title}\u{201d} rule ({}) is affected.",
                    finding.entity.trim_start_matches("anchor ")
                )
            }
            "contract" => format!("Flow {} protects this code.", finding.entity),
            _ => format!(
                "{} covers it.",
                finding.entity.replace("selection", "Protected selection")
            ),
        };
        reasons.push((text, finding.evidence.clone()));
    }
    let substitution = target
        .details
        .iter()
        .any(|detail| detail.kind == "field_substitution");
    if reasons.is_empty() {
        let fallback = if substitution {
            "Only a field substitution is established; no rule or test ties it to behavior."
        } else if target.details.iter().all(|detail| detail.kind == "literal") {
            "Presentation only: no read, write, call, route or signature changed."
        } else if target.details.iter().all(|detail| detail.kind == "body") {
            "Behavior may change without any interface change."
        } else if target.public
            && target
                .details
                .iter()
                .any(|detail| detail.kind.starts_with("parameter") || detail.kind == "signature")
        {
            "A public interface changed; callers must be checked."
        } else {
            return None;
        };
        reasons.push((
            fallback.to_string(),
            ids(target.details.iter().map(|detail| &detail.evidence)),
        ));
    }
    let kept = reasons.into_iter().take(sentences).collect::<Vec<_>>();
    Some(Line {
        label: "Risk".into(),
        text: kept
            .iter()
            .map(|(text, _)| text.clone())
            .collect::<Vec<_>>()
            .join(" "),
        evidence: ids(kept.iter().map(|(_, evidence)| evidence)),
    })
}

/** The most important relevant gap
 * Input
    - report: &Report - report
 * Output
    - Option<&Gap>
*/
pub(crate) fn top_gap(report: &Report) -> Option<&Gap> {
    report
        .coverage
        .gaps
        .iter()
        .filter(|gap| gap.relevant)
        .min_by_key(|gap| {
            GAP_ORDER
                .iter()
                .position(|code| *code == gap.code)
                .unwrap_or(GAP_ORDER.len())
        })
}

/** The gap line of a partial analysis
 * Input
    - report: &Report - report
    - limit: usize - words of the message to keep
 * Output
    - Option<Line>
*/
fn gap_line(report: &Report, limit: usize) -> Option<Line> {
    let gap = top_gap(report)?;
    let more = report
        .coverage
        .gaps
        .iter()
        .filter(|other| other.relevant)
        .count()
        - 1;
    let words = gap.message.split_whitespace().collect::<Vec<_>>();
    let mut text = words[..words.len().min(limit)].join(" ");
    if words.len() > limit {
        text.push('…');
    }
    let first = text
        .chars()
        .next()
        .map(|character| character.to_uppercase().to_string())
        .unwrap_or_default();
    text = format!("{first}{}", text.chars().skip(1).collect::<String>());
    if !text.ends_with('.') && !text.ends_with('…') {
        text.push('.');
    }
    if more > 0 {
        text.push_str(&format!(" (+{more} more)"));
    }
    Some(Line {
        label: "Gap".into(),
        text,
        evidence: Vec::new(),
    })
}

/** The verify line: the strongest recommended tests
 * Input
    - report: &Report - report
    - count: usize - tests to name
 * Output
    - Option<Line>
*/
fn verify_line(report: &Report, count: usize) -> Option<Line> {
    if !report.semantic_change {
        return None;
    }
    let linked = report
        .tests
        .iter()
        .filter(|test| test.source != "suggestion")
        .collect::<Vec<_>>();
    if linked.is_empty() {
        if let Some(guess) = report.tests.first() {
            return Some(Line {
                label: "Verify".into(),
                text: format!(
                    "No test references the change; {} matches by name only.",
                    guess.name
                ),
                evidence: guess.evidence.clone(),
            });
        }
        let target = report
            .changed
            .iter()
            .find(|changed| changed.change != "formatting")?;
        return Some(Line {
            label: "Verify".into(),
            text: format!("No test references {}; add one.", target.name),
            evidence: Vec::new(),
        });
    }
    let names = linked
        .iter()
        .take(count)
        .map(|test| test.name.clone())
        .collect::<Vec<_>>();
    Some(Line {
        label: "Verify".into(),
        text: format!("Run {}.", join(&names)),
        evidence: ids(linked.iter().take(count).map(|test| &test.evidence)),
    })
}

/** The compact summary of a report
 * Input
    - report: &Report - report
 * Output
    - Vec<Line> - at most MAX_LINES lines and MAX_WORDS words
*/
pub(crate) fn lines(report: &Report) -> Vec<Line> {
    // From the fullest wording to the tersest; the first that fits is used
    let settings = [(2, 2, 2, 16), (2, 1, 2, 12), (1, 1, 1, 10), (1, 1, 1, 6)];
    let mut chosen = Vec::new();
    for (callers, risks, tests, gap_words) in settings {
        let gap = (report.coverage.status == "partial")
            .then(|| gap_line(report, gap_words))
            .flatten();
        let mut lines = [
            changed_line(report),
            upstream_line(report, callers),
            downstream_line(report),
            risk_line(report, risks),
            gap,
            verify_line(report, tests),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        for label in ["Downstream", "Upstream", "Risk"] {
            if lines.len() > MAX_LINES {
                lines.retain(|line| line.label != label);
            }
        }
        lines.truncate(MAX_LINES);
        chosen = lines;
        if word_count(&chosen) <= MAX_WORDS {
            return chosen;
        }
    }
    // Last resort: cut each line to an equal share of the words
    let share = MAX_WORDS / chosen.len().max(1);
    for line in &mut chosen {
        let budget = share
            .saturating_sub(line.label.split_whitespace().count())
            .max(1);
        let words = line.text.split_whitespace().collect::<Vec<_>>();
        if words.len() > budget {
            line.text = format!("{}…", words[..budget].join(" "));
        }
    }
    chosen
}

/** The revision and coverage line shown beside the summary
 * Input
    - report: &Report - report
 * Output
    - String
*/
pub(crate) fn header(report: &Report) -> String {
    let short = |revision: &str| {
        if let Some((kind, digest)) = revision.split_once(':') {
            format!("{kind}:{}", &digest[..digest.len().min(8)])
        } else {
            revision[..revision.len().min(10)].to_string()
        }
    };
    let languages = report
        .coverage
        .languages
        .iter()
        .map(|(language, count)| format!("{count} {language}"))
        .collect::<Vec<_>>()
        .join(", ");
    let state = match report.candidate.kind.as_str() {
        "index" => "staged",
        "worktree" => "uncommitted",
        "unsaved" => "unsaved",
        "patch" => "candidate patch",
        "hypothetical" => "hypothetical",
        _ => "committed",
    };
    format!(
        "{} {} → {} ({state}) · coverage {} · {} file(s): {} · {} hop(s)",
        report.subject.kind,
        short(&report.base.revision),
        short(&report.candidate.revision),
        report.coverage.status,
        report.coverage.analyzed_files,
        if languages.is_empty() {
            "none".into()
        } else {
            languages
        },
        report.coverage.hops
    )
}

/** One finding as a row of the "Why?" view
 * Input
    - finding: &Finding - finding
 * Output
    - String
*/
pub(crate) fn row(finding: &Finding) -> String {
    let distance = if finding.distance == 0 {
        "governs".to_string()
    } else if finding.distance == 1 {
        "direct".to_string()
    } else {
        format!("{} hops", finding.distance)
    };
    let location = finding
        .location
        .as_ref()
        .map(|location| format!(" · {}:{}", location.path, location.start_line))
        .unwrap_or_default();
    let alternatives = if finding.alternatives > 0 {
        format!(" · {} other path(s)", finding.alternatives)
    } else {
        String::new()
    };
    format!(
        "{} · {} · {} · {}{location}{alternatives}  [{}]",
        finding.relation, distance, finding.certainty, finding.severity, finding.id
    )
}

/** The "Why?" groups as text: three entries per group and the remainder count
 * Input
    - report: &Report - report
    - all: bool - every entry instead of three
 * Output
    - Vec<String>
*/
pub(crate) fn why(report: &Report, all: bool) -> Vec<String> {
    let mut out = Vec::new();
    let limit = if all { usize::MAX } else { GROUP_PREVIEW };
    for (title, findings) in [
        ("Callers and consumers", &report.upstream),
        ("Dependencies and effects", &report.downstream),
    ] {
        out.push(format!("{title} ({})", findings.len()));
        for finding in findings.iter().take(limit) {
            out.push(format!("  {}", row(finding)));
        }
        if findings.len() > limit {
            out.push(format!("  … {} more (--all)", findings.len() - limit));
        }
    }
    out.push(format!(
        "Contracts and tests ({})",
        report.contracts.len() + report.tests.len()
    ));
    for finding in report.contracts.iter().take(limit) {
        out.push(format!("  {}", row(finding)));
    }
    for test in report.tests.iter().take(limit) {
        let location = test
            .location
            .as_ref()
            .map(|location| format!(" · {}:{}", location.path, location.start_line))
            .unwrap_or_default();
        out.push(format!(
            "  test {} · {} · {} · not run{location}  [{}]",
            test.name,
            test.source.replace('_', " "),
            test.reason,
            test.id
        ));
    }
    let hidden_rows =
        report.contracts.len().saturating_sub(limit) + report.tests.len().saturating_sub(limit);
    if hidden_rows > 0 {
        out.push(format!("  … {hidden_rows} more (--all)"));
    }
    let relevant = report
        .coverage
        .gaps
        .iter()
        .filter(|gap| gap.relevant)
        .collect::<Vec<_>>();
    out.push(format!("Coverage gaps ({})", relevant.len()));
    for gap in relevant.iter().take(limit) {
        out.push(format!("  {} · {}", gap.code, gap.message));
    }
    if relevant.len() > limit {
        out.push(format!("  … {} more (--all)", relevant.len() - limit));
    }
    out
}

/** The pull request report in Markdown, from the same structured result
 * Input
    - report: &Report - report
 * Output
    - String
*/
pub(crate) fn markdown(report: &Report) -> String {
    let mut out = String::new();
    out.push_str("### Change impact\n\n");
    out.push_str(&format!("`{}`\n\n", header(report)));
    out.push_str("| | |\n|---|---|\n");
    for line in &report.summary {
        let evidence = if line.evidence.is_empty() {
            String::new()
        } else {
            format!(" <sub>{}</sub>", line.evidence.join(" "))
        };
        out.push_str(&format!(
            "| **{}** | {}{evidence} |\n",
            line.label,
            line.text.replace('|', "\\|")
        ));
    }
    out.push_str("\n<details><summary>Why?</summary>\n\n");
    for (title, findings) in [
        ("Callers and consumers", &report.upstream),
        ("Dependencies and effects", &report.downstream),
        ("Contracts and rules", &report.contracts),
    ] {
        out.push_str(&format!("**{title}** ({})\n\n", findings.len()));
        for finding in findings.iter().take(GROUP_PREVIEW) {
            out.push_str(&format!("- {}\n", row(finding).replace('|', "\\|")));
        }
        if findings.len() > GROUP_PREVIEW {
            out.push_str(&format!(
                "- … {} more in the JSON report\n",
                findings.len() - GROUP_PREVIEW
            ));
        }
        out.push('\n');
    }
    out.push_str(&format!(
        "**Suggested tests** ({}; none has run)\n\n",
        report.tests.len()
    ));
    for test in report.tests.iter().take(GROUP_PREVIEW) {
        out.push_str(&format!(
            "- `{}` · {} · {}\n",
            test.name,
            test.source.replace('_', " "),
            test.reason
        ));
    }
    let gaps = report
        .coverage
        .gaps
        .iter()
        .filter(|gap| gap.relevant)
        .collect::<Vec<_>>();
    out.push_str(&format!("\n**Coverage gaps** ({})\n\n", gaps.len()));
    for gap in gaps.iter().take(GROUP_PREVIEW) {
        out.push_str(&format!("- {} · {}\n", gap.code, gap.message));
    }
    out.push_str(&format!("\n</details>\n\n<sub>{} · {} · report {} · decides nothing; blocking stays with the signed policy</sub>\n", report.schema, report.subject.engine, report.id));
    out
}

/** Explain one finding, test, or evidence entry of a report
 * Input
    - report: &Report - report
    - id: &str - f-…, t-…, c-…, or ev-…
 * Output
    - Option<Vec<String>>
*/
pub(crate) fn explain(report: &Report, id: &str) -> Option<Vec<String>> {
    let evidence_lines = |ids: &[String]| {
        ids.iter()
            .filter_map(|id| report.evidence_of(id))
            .map(|evidence| {
                let location = evidence
                    .location
                    .as_ref()
                    .map(|location| {
                        format!(
                            " · {} {}:{}",
                            location.side, location.path, location.start_line
                        )
                    })
                    .unwrap_or_default();
                let reference = evidence
                    .reference
                    .as_ref()
                    .map(|reference| format!(" · {reference}"))
                    .unwrap_or_default();
                format!(
                    "  {} {} · {}{location}{reference}",
                    evidence.id, evidence.kind, evidence.label
                )
            })
            .collect::<Vec<_>>()
    };
    if let Some(finding) = report.findings().find(|finding| finding.id == id) {
        let mut out = vec![
            format!("{} ({})", finding.relation, finding.id),
            format!(
                "direction {} · distance {} · certainty {} · severity {}",
                finding.direction, finding.distance, finding.certainty, finding.severity
            ),
            format!("why: {}", finding.severity_reason),
        ];
        if !finding.path.is_empty() {
            // The path is stored from the affected entity to the change; each step's relation and
            // place describe the edge to the step after it. Shown from the change outward.
            out.push("path (from the change):".into());
            let steps = finding.path.iter().rev().collect::<Vec<_>>();
            for (index, step) in steps.iter().enumerate() {
                if index == 0 {
                    out.push(format!("  {}: the change", step.entity));
                } else {
                    let previous = steps[index - 1];
                    let at = previous
                        .location
                        .as_ref()
                        .map(|location| format!(" at {}:{}", location.path, location.start_line))
                        .unwrap_or_default();
                    out.push(format!(
                        "  {} {}{at}",
                        if previous.relation.is_empty() {
                            "reaches"
                        } else {
                            previous.relation.as_str()
                        },
                        step.entity
                    ));
                }
            }
        }
        if finding.alternatives > 0 {
            out.push(format!(
                "{} other path(s) reach it; the shortest is shown",
                finding.alternatives
            ));
        }
        for gap in &finding.gaps {
            out.push(format!("unresolved: {gap}"));
        }
        out.push("evidence:".into());
        out.extend(evidence_lines(&finding.evidence));
        return Some(out);
    }
    if let Some(test) = report.tests.iter().find(|test| test.id == id) {
        let mut out = vec![
            format!("test {} ({})", test.name, test.id),
            format!(
                "source {} · state {} (a recommendation; it has not run)",
                test.source, test.state
            ),
            format!("why: {}", test.reason),
            test.runner.as_ref().map_or_else(
                || {
                    "runner: none registered; run it with the project's own test command"
                        .to_string()
                },
                |runner| format!("runner: {runner}"),
            ),
            "evidence:".into(),
        ];
        out.extend(evidence_lines(&test.evidence));
        return Some(out);
    }
    if let Some(changed) = report.changed.iter().find(|changed| changed.id == id) {
        let mut out = vec![format!(
            "{} {} ({})",
            changed.qualified, changed.change, changed.id
        )];
        for detail in &changed.details {
            out.push(format!(
                "  {}{}{}",
                detail.kind,
                detail
                    .before
                    .as_ref()
                    .map(|value| format!(" from {value}"))
                    .unwrap_or_default(),
                detail
                    .after
                    .as_ref()
                    .map(|value| format!(" to {value}"))
                    .unwrap_or_default()
            ));
            out.extend(evidence_lines(&detail.evidence));
        }
        return Some(out);
    }
    report
        .evidence_of(id)
        .map(|_| evidence_lines(&[id.to_string()]))
}
