// The anchor part of the repository status a machine reports to the DataSea dashboard
// (foxx::status): the review queue, structure only. Each row names the anchor, its review and
// binding states with reason codes, its owner, Flow, Zone, and mode, and the reviewed and current
// definitions as kind, qualified name, path, and lines. Source code and signatures stay on the
// machine; titles and meanings that look like they hold a secret are withheld, and long ones cut.
// A repository without anchors reports an empty queue without indexing anything.

use serde_json::{json, Value};

use super::context;
use super::draft;
use super::model::Book;
use crate::governance::state::State;
use crate::governance::workspace::Workspace;

/** Longest meaning or title the dashboard receives (bytes) */
const TEXT_LIMIT: usize = 2 * 1024;

/** Indexing deadline of a report (milliseconds); files not indexed by then are reported pending */
const DEADLINE_MS: u64 = 4000;

/** A text as the dashboard receives it
 * Input
    - text: &str - text
 * Output
    - Value - the text, or null with withheld true when it looks like a secret
*/
fn shared(text: &str) -> Value {
    if crate::telemetry::redact::redact(text).1 > 0 {
        return json!({"text": null, "withheld": true});
    }
    let mut end = text.len().min(TEXT_LIMIT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    json!({"text": &text[..end], "withheld": false, "truncated": end < text.len()})
}

/** One side of a row (reviewed or now) without its signature or fingerprint
 * Input
    - side: &Value - side from the queue
 * Output
    - Value
*/
fn structural(side: &Value) -> Value {
    if side.is_null() {
        return Value::Null;
    }
    json!({"kind": side["kind"], "qualified": side["qualified"], "path": side["path"], "line": side["line"], "end_line": side["end_line"], "fingerprint": side["fingerprint"]})
}

/** Collect the anchor queue of a repository for the dashboard
 * Input
    - workspace: &Workspace - repository
 * Output
    - Value {contract, enabled, revision, counts, rows} or {error}
*/
pub(crate) fn collect(workspace: &Workspace) -> Value {
    let state = match State::load(workspace) {
        Ok(state) => state,
        Err(error) => return json!({"error": error}),
    };
    let book = Book::of(&state).ok();
    let (drafts, _) = draft::all(workspace);
    if matches!(&book, Some(book) if book.anchors.is_empty()) && drafts.is_empty() {
        return json!({"contract": super::model::CONTRACT, "enabled": false, "rows": [], "counts": {}});
    }
    let (_, book, drafts, index) = match context::open(workspace, None, DEADLINE_MS) {
        Ok(opened) => opened,
        Err(error) => return json!({"error": error}),
    };
    let mut counts = std::collections::BTreeMap::<String, usize>::new();
    let rows = context::queue(&book, &drafts, &index)
        .into_iter()
        .map(|row| {
            *counts.entry(row["status"].as_str().unwrap_or_default().to_string()).or_default() += 1;
            let meaning = book
                .anchors
                .get(row["anchor_id"].as_str().unwrap_or_default())
                .and_then(|anchor| anchor.current())
                .map(|version| version.intent.meaning.clone())
                .or_else(|| drafts.iter().find(|draft| draft.anchor_id == row["anchor_id"]).map(|draft| draft.intent.meaning.clone()))
                .unwrap_or_default();
            json!({
                "anchor_id": row["anchor_id"], "version": row["version"],
                "title": shared(row["title"].as_str().unwrap_or_default()), "meaning": shared(&meaning),
                "status": row["status"], "binding": row["binding"], "review": row["review"],
                "owner": row["owner"], "flow": row["flow"], "zone": row["zone"], "mode": row["mode"],
                "reviewer": row["reviewer"], "reviewed_at": row["reviewed_at"], "proposed_by": row["proposed_by"],
                "reasons": row["reasons"].as_array().into_iter().flatten().map(|reason| json!({"code": reason["code"], "message": shared(reason["message"].as_str().unwrap_or_default())["text"]})).collect::<Vec<_>>(),
                "reviewed": structural(&row["reviewed"]), "now": structural(&row["now"]),
                "candidates": row["candidates"].as_array().into_iter().flatten().map(structural).collect::<Vec<_>>(),
                "pending_draft": row["pending_draft"],
            })
        })
        .collect::<Vec<_>>();
    json!({
        "contract": super::model::CONTRACT, "enabled": true, "revision": index.revision, "pending_files": index.pending.len(),
        "counts": counts, "rows": rows,
    })
}
