// The evidence registry of one report: every location, rule, test, and path a statement rests on,
// numbered "ev-N" in the order the analysis first cites it (the analysis is deterministic, so the
// numbering is too). The same evidence cited twice keeps one id. Entries name locations and records,
// never code text.

use super::model::{Evidence, Location};

/** Evidence collected while a report is built
 * Fields
    - entries: Vec<Evidence> - entries in citation order
*/
#[derive(Debug, Clone, Default)]
pub(crate) struct Book {
    pub(crate) entries: Vec<Evidence>,
}

impl Book {
    /** Cite evidence, returning its id (an identical entry keeps its first id)
     * Input
        - kind: &str - diff, fact, path, rule, test, selection, gap
        - label: String - what it shows
        - location: Option<Location> - where to open it
        - reference: Option<String> - the record it names
     * Output
        - String - "ev-N"
    */
    pub(crate) fn add(
        &mut self,
        kind: &str,
        label: String,
        location: Option<Location>,
        reference: Option<String>,
    ) -> String {
        if let Some(existing) = self.entries.iter().find(|entry| {
            entry.kind == kind
                && entry.label == label
                && entry.location == location
                && entry.reference == reference
        }) {
            return existing.id.clone();
        }
        let id = format!("ev-{}", self.entries.len() + 1);
        self.entries.push(Evidence {
            id: id.clone(),
            kind: kind.into(),
            label,
            location,
            reference,
        });
        id
    }
}
