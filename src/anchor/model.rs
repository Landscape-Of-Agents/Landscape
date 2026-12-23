// The anchor records. Reviewed meaning lives in .crane/anchors.json, a store the signed manifest
// covers like flows.json: one entry per persistent, opaque anchor id ("a-17"), each with immutable
// versions. A version keeps three things apart:
//
//   binding     - what code it is about: repository, language, entity kind, module, qualified
//                 symbol, enclosing scope, overload, signature, syntax fingerprint, source digest,
//                 linked entities, index revision, analyzer, and a locator (a navigation hint only)
//   intent      - what a person authored: the meaning, owner, flow, zone, tests, and the requested
//                 rule mode (guidance by default; protect and target use the existing selections)
//   facts       - what the analyzer extracted at that revision, each with its lines
//
// Unreviewed suggestions (from an agent or the analyzer) are kept separately and labeled. A version
// exists only once a person reviewed it: its attestation binds the reviewer, the time, the approved
// text, the evidence digest, and the semantic scope to that version, digested and signed by the
// repository's trusted signer. The attestation is never rewritten; a rebind or a new meaning is a
// new version. The carry rule says what may move without a fresh review. Drafts (a new anchor, a
// change, a rebind) are unsigned files in .crane/drafts/anchors/ and grant nothing.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::extract::{EntityKind, Fact, Route, SqlShape};
use crate::trust::crypto::{digest_json, verify_signature, SigningIdentity};

/** Layout version of the anchor store */
pub(crate) const BOOK_FORMAT: &str = "crane-anchors/v1";

/** Layout version of an anchor draft */
pub(crate) const DRAFT_FORMAT: &str = "crane-anchor-draft/v1";

/** Version of the lookup contract every client (CLI, hooks, editor, dashboard) reads */
pub(crate) const CONTRACT: &str = "crane-anchor/v1";

/** Digest and signature domain of a review attestation */
pub(crate) const REVIEW_DOMAIN: &str = "anchor/review/v1";

/** The rule an anchor asks for, in existing rule semantics
 * Variants
    - Guidance - context for agents only; never changes what they may do
    - Protect - a preserve selection over the entity (crane protect)
    - Target - a target selection over the entity (crane target)
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    #[default]
    Guidance,
    Protect,
    Target,
}

impl Mode {
    /** The mode's name
     * Input
        - None (uses self)
     * Output
        - &'static str
    */
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Guidance => "guidance",
            Self::Protect => "protect",
            Self::Target => "target",
        }
    }

    /** Parse a mode by name
     * Input
        - value: &str - name
     * Output
        - Result<Mode, String>
    */
    pub(crate) fn parse(value: &str) -> Result<Self, String> {
        match value {
            "guidance" => Ok(Self::Guidance),
            "protect" | "preserve" => Ok(Self::Protect),
            "target" => Ok(Self::Target),
            other => Err(format!(
                "mode must be guidance, protect, or target, got '{other}'"
            )),
        }
    }
}

/** What may change without a fresh review, as the reviewer approved it
 * Variants
    - Format - formatting only (the syntax fingerprint is unchanged)
    - LineShift - the entity moved within its file (imports inserted above it)
    - FileMove - the identical entity moved to another file (a verified move)
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Carry {
    Format,
    LineShift,
    FileMove,
}

impl Carry {
    /** The carry rule's name
     * Input
        - None (uses self)
     * Output
        - &'static str
    */
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Format => "format",
            Self::LineShift => "line_shift",
            Self::FileMove => "file_move",
        }
    }

    /** Parse a comma-separated list of carry rules
     * Input
        - value: &str - list such as "format,line_shift"
     * Output
        - Result<Vec<Carry>, String>
    */
    pub(crate) fn parse_list(value: &str) -> Result<Vec<Self>, String> {
        let mut rules = value
            .split(',')
            .map(str::trim)
            .filter(|word| !word.is_empty() && *word != "none")
            .map(|word| match word {
                "format" => Ok(Self::Format),
                "line_shift" | "line-shift" => Ok(Self::LineShift),
                "file_move" | "file-move" | "move" => Ok(Self::FileMove),
                other => Err(format!(
                    "carry rules are format, line_shift, file_move, or none; got '{other}'"
                )),
            })
            .collect::<Result<Vec<_>, _>>()?;
        rules.sort();
        rules.dedup();
        Ok(rules)
    }

    /** The default carry rule: formatting and line shifts keep a review; moves to another file do
     * not unless the reviewer allows them
     * Input
        - None
     * Output
        - Vec<Carry>
    */
    pub(crate) fn defaults() -> Vec<Self> {
        vec![Self::Format, Self::LineShift]
    }
}

/** Where the entity was when a version was made; a navigation hint, never the identity
 * Fields
    - path: String - file
    - start_line: usize - first line
    - end_line: usize - last line
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Locator {
    pub(crate) path: String,
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
}

/** An entity the anchored one depends on, by identity and fingerprint
 * Fields
    - kind: EntityKind - kind
    - qualified: String - qualified name
    - path: String - file when bound
    - syntax_fingerprint: String - fingerprint when bound (a change makes the review stale)
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Linked {
    pub(crate) kind: EntityKind,
    pub(crate) qualified: String,
    pub(crate) path: String,
    pub(crate) syntax_fingerprint: String,
}

/** What code a version is about
 * Fields
    - repository_id: String - repository identity
    - language: String - language
    - kind: EntityKind - entity kind
    - module: String - module (file without extension)
    - name: String - own name
    - qualified: String - qualified symbol
    - enclosing: Option<String> - enclosing scope
    - overload: u32 - overload position
    - signature: String - declared shape
    - overloads: Vec<String> - overload signatures
    - syntax_fingerprint: String - formatter-insensitive token digest
    - shape_fingerprint: String - the same without its name
    - source_digest: String - exact source digest
    - locator: Locator - navigation hint
    - linked: Vec<Linked> - dependencies by fingerprint
    - route: Option<Route> - HTTP verb and normalized route of an endpoint
    - sql: Option<SqlShape> - dialect, operation, parameter positions, tables of a query
    - index_revision: String - commit, or "worktree:DIGEST" with uncommitted changes
    - analyzer: String - adapter and analyzer version
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Binding {
    pub(crate) repository_id: String,
    pub(crate) language: String,
    pub(crate) kind: EntityKind,
    pub(crate) module: String,
    pub(crate) name: String,
    pub(crate) qualified: String,
    pub(crate) enclosing: Option<String>,
    pub(crate) overload: u32,
    pub(crate) signature: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) overloads: Vec<String>,
    pub(crate) syntax_fingerprint: String,
    pub(crate) shape_fingerprint: String,
    pub(crate) source_digest: String,
    pub(crate) locator: Locator,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) linked: Vec<Linked>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) route: Option<Route>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sql: Option<SqlShape>,
    pub(crate) index_revision: String,
    pub(crate) analyzer: String,
}

/** What a person authored
 * Fields
    - title: String - short name ("Eligibility")
    - meaning: String - what someone changing this should know
    - owner: Option<String> - the owning team or person
    - flow: Option<String> - flow id
    - zone: Option<String> - zone id
    - tests: Vec<String> - tests that cover it, by name
    - mode: Mode - the rule it asks for
    - change_type: Option<String> - for target: the required change kind
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub(crate) struct Intent {
    pub(crate) title: String,
    pub(crate) meaning: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) flow: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) zone: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) tests: Vec<String>,
    #[serde(default)]
    pub(crate) mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) change_type: Option<String>,
}

/** An unreviewed suggestion, kept apart from authored intent and extracted facts
 * Fields
    - text: String - what is suggested
    - by: String - who suggested it ("agent:SESSION" or a person)
    - at: u64 - Unix milliseconds
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Suggestion {
    pub(crate) text: String,
    pub(crate) by: String,
    pub(crate) at: u64,
}

/** A reviewer's signed attestation of one version
 * Fields
    - anchor_id: String - anchor
    - version: u32 - version
    - reviewer: String - who reviewed (Git identity of the signer)
    - reviewer_key: String - public key of the signer
    - reviewed_at: u64 - Unix milliseconds
    - approved_text: String - the meaning as approved
    - evidence_digest: String - digest of the binding fingerprints and extracted facts reviewed
    - scope_digest: String - digest of the semantic scope (flow, zone, mode, carry rule)
    - binding_digest: String - digest of the binding reviewed
    - record_digest: String - digest of every field above
    - signature: String - Ed25519 signature over the record digest
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Attestation {
    pub(crate) anchor_id: String,
    pub(crate) version: u32,
    pub(crate) reviewer: String,
    pub(crate) reviewer_key: String,
    pub(crate) reviewed_at: u64,
    pub(crate) approved_text: String,
    pub(crate) evidence_digest: String,
    pub(crate) scope_digest: String,
    pub(crate) binding_digest: String,
    pub(crate) record_digest: String,
    pub(crate) signature: String,
}

impl Attestation {
    /** The digest of every attested field
     * Input
        - None (uses self)
     * Output
        - String
    */
    fn compute_digest(&self) -> String {
        digest_json(
            REVIEW_DOMAIN,
            &json!({
                "anchor_id": self.anchor_id, "version": self.version, "reviewer": self.reviewer,
                "reviewer_key": self.reviewer_key, "reviewed_at": self.reviewed_at,
                "approved_text": self.approved_text, "evidence_digest": self.evidence_digest,
                "scope_digest": self.scope_digest, "binding_digest": self.binding_digest,
            }),
        )
    }

    /** Digest and sign the attestation
     * Input
        - identity: &SigningIdentity - the repository signer
     * Output
        - None (sets reviewer_key, record_digest, signature)
    */
    pub(crate) fn seal(&mut self, identity: &SigningIdentity) {
        self.reviewer_key = identity.public_hex();
        self.record_digest = self.compute_digest();
        self.signature = identity.sign(REVIEW_DOMAIN, self.record_digest.as_bytes());
    }

    /** Verify the attestation: its digest, its signature, and that its signer is trusted
     * Input
        - trusted: &[String] - trusted signer keys
     * Output
        - Result<(), String>
    */
    pub(crate) fn verify(&self, trusted: &[String]) -> Result<(), String> {
        if self.compute_digest() != self.record_digest {
            return Err(format!(
                "the review of {} v{} was modified after signing",
                self.anchor_id, self.version
            ));
        }
        if !trusted.contains(&self.reviewer_key) {
            return Err(format!(
                "the review of {} v{} was signed by a key that is not a trusted signer",
                self.anchor_id, self.version
            ));
        }
        verify_signature(
            &self.reviewer_key,
            REVIEW_DOMAIN,
            self.record_digest.as_bytes(),
            &self.signature,
        )
        .map_err(|_| {
            format!(
                "the review signature of {} v{} does not verify",
                self.anchor_id, self.version
            )
        })
    }
}

/** One immutable, reviewed version of an anchor
 * Fields
    - version: u32 - 1, 2, ...
    - change: String - created, updated, or rebound
    - reason: String - why (from the review)
    - binding: Binding - the code
    - intent: Intent - authored meaning
    - facts: Vec<Fact> - extracted facts at binding.index_revision
    - suggestions: Vec<Suggestion> - suggestions that were reviewed with it (labeled)
    - carry: Vec<Carry> - what may move without a fresh review
    - proposed_by: String - who made the draft
    - attestation: Attestation - the signed review
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Version {
    pub(crate) version: u32,
    pub(crate) change: String,
    pub(crate) reason: String,
    pub(crate) binding: Binding,
    pub(crate) intent: Intent,
    #[serde(default)]
    pub(crate) facts: Vec<Fact>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) suggestions: Vec<Suggestion>,
    pub(crate) carry: Vec<Carry>,
    pub(crate) proposed_by: String,
    pub(crate) attestation: Attestation,
}

/** A policy change made for an anchor, approved separately from its meaning
 * Fields
    - version: u32 - the anchor version it was made for
    - mode: Mode - protect or target
    - selection_id: String - the selection created through crane protect or crane target
    - approved_by: String - who approved it
    - approved_at: u64 - Unix milliseconds
    - reason: String - why
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PolicyLink {
    pub(crate) version: u32,
    pub(crate) mode: Mode,
    pub(crate) selection_id: String,
    pub(crate) approved_by: String,
    pub(crate) approved_at: u64,
    pub(crate) reason: String,
}

/** One anchor and its history
 * Fields
    - anchor_id: String - persistent opaque id
    - created_at: u64 - Unix milliseconds of its first version
    - versions: Vec<Version> - versions, oldest first, never rewritten
    - policies: Vec<PolicyLink> - policy changes approved for it
    - retired: Option<Value> - {at, by, reason} once retired (it then guides no one)
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Anchor {
    pub(crate) anchor_id: String,
    pub(crate) created_at: u64,
    pub(crate) versions: Vec<Version>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) policies: Vec<PolicyLink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) retired: Option<Value>,
}

impl Anchor {
    /** The latest version
     * Input
        - None (uses self)
     * Output
        - Option<&Version>
    */
    pub(crate) fn current(&self) -> Option<&Version> {
        self.versions.last()
    }
}

/** The signed store, .crane/anchors.json
 * Fields
    - format: String - BOOK_FORMAT
    - next_id: u64 - the next anchor number
    - anchors: BTreeMap<String, Anchor> - anchors by id
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Book {
    pub(crate) format: String,
    pub(crate) next_id: u64,
    pub(crate) anchors: std::collections::BTreeMap<String, Anchor>,
}

impl Default for Book {
    /** An empty store
     * Input
        - None
     * Output
        - Book
    */
    fn default() -> Self {
        Self {
            format: BOOK_FORMAT.into(),
            next_id: 1,
            anchors: std::collections::BTreeMap::new(),
        }
    }
}

impl Book {
    /** Read the store from the governance state (empty when there is none)
     * Input
        - state: &crate::governance::state::State - state
     * Output
        - Result<Book, String>
        - Error if the store is malformed or of an unknown layout
    */
    pub(crate) fn of(state: &crate::governance::state::State) -> Result<Self, String> {
        match &state.anchors {
            None => Ok(Self::default()),
            Some(value) => {
                let book: Self = serde_json::from_value(value.clone())
                    .map_err(|error| format!(".crane/anchors.json is malformed ({error})"))?;
                if book.format != BOOK_FORMAT {
                    return Err(format!(".crane/anchors.json has layout {}, this Crane reads {BOOK_FORMAT}; update Crane", book.format));
                }
                Ok(book)
            }
        }
    }

    /** The store as JSON
     * Input
        - None (uses self)
     * Output
        - Value
    */
    pub(crate) fn value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /** Anchors in numeric id order (a-2 before a-10)
     * Input
        - None (uses self)
     * Output
        - Vec<&Anchor>
    */
    pub(crate) fn ordered(&self) -> Vec<&Anchor> {
        let mut anchors = self.anchors.values().collect::<Vec<_>>();
        anchors.sort_by_key(|anchor| id_number(&anchor.anchor_id));
        anchors
    }
}

/** The number of an anchor id, for ordering
 * Input
    - id: &str - "a-17"
 * Output
    - (u64, String) number (max when malformed) and the id
*/
pub(crate) fn id_number(id: &str) -> (u64, String) {
    (
        id.strip_prefix("a-")
            .and_then(|number| number.parse().ok())
            .unwrap_or(u64::MAX),
        id.to_string(),
    )
}

/** Report whether a text is an anchor id
 * Input
    - text: &str - candidate
 * Output
    - bool
*/
pub(crate) fn is_anchor_id(text: &str) -> bool {
    text.strip_prefix("a-").is_some_and(|number| {
        !number.is_empty() && number.chars().all(|character| character.is_ascii_digit())
    })
}

/** What a draft proposes
 * Variants
    - Create - a new anchor
    - Update - a new meaning or scope for an existing anchor
    - Rebind - an existing anchor bound to other code
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Purpose {
    Create,
    Update,
    Rebind,
}

/** Where a draft stands
 * Variants
    - Pending - awaiting review
    - ChangesRequested - a reviewer asked for changes
    - Rejected - a reviewer rejected it (kept for the record)
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DraftStatus {
    Pending,
    ChangesRequested,
    Rejected,
}

/** A reviewer's note on a draft
 * Fields
    - by: String - reviewer
    - at: u64 - Unix milliseconds
    - decision: String - request_changes, reject, approve, or approve_policy
    - reason: String - why
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Note {
    pub(crate) by: String,
    pub(crate) at: u64,
    pub(crate) decision: String,
    pub(crate) reason: String,
}

/** An unsigned draft in .crane/drafts/anchors/ID.json; it grants nothing
 * Fields
    - format: String - DRAFT_FORMAT
    - anchor_id: String - the anchor it creates or changes
    - purpose: Purpose - create, update, or rebind
    - base_version: Option<u32> - the version it changes
    - revision: u32 - draft revision (each edit adds one)
    - proposed_by: String - person, or "agent:SESSION"
    - proposed_at: u64 - Unix milliseconds
    - binding: Binding - proposed binding
    - intent: Intent - proposed meaning
    - facts: Vec<Fact> - facts extracted for it
    - suggestions: Vec<Suggestion> - unreviewed suggestions
    - carry: Vec<Carry> - proposed carry rule
    - requested_policy: Option<Mode> - a protect or target rule asked for (approved separately)
    - status: DraftStatus - pending, changes requested, or rejected
    - notes: Vec<Note> - review notes
    - preview: bool - made from an unsaved editor buffer; cannot be approved until saved
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Draft {
    pub(crate) format: String,
    pub(crate) anchor_id: String,
    pub(crate) purpose: Purpose,
    pub(crate) base_version: Option<u32>,
    pub(crate) revision: u32,
    pub(crate) proposed_by: String,
    pub(crate) proposed_at: u64,
    pub(crate) binding: Binding,
    pub(crate) intent: Intent,
    #[serde(default)]
    pub(crate) facts: Vec<Fact>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) suggestions: Vec<Suggestion>,
    pub(crate) carry: Vec<Carry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) requested_policy: Option<Mode>,
    pub(crate) status: DraftStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) notes: Vec<Note>,
    #[serde(default)]
    pub(crate) preview: bool,
}

/** The evidence digest of a binding and its facts: what a reviewer saw
 * Input
    - binding: &Binding - binding
    - facts: &[Fact] - extracted facts
 * Output
    - String
*/
pub(crate) fn evidence_digest(binding: &Binding, facts: &[Fact]) -> String {
    let mut values = facts
        .iter()
        .map(|fact| json!([fact.kind, fact.value, fact.resolution]))
        .collect::<Vec<_>>();
    values.sort_by_key(|value| value.to_string());
    digest_json(
        "anchor/evidence/v1",
        &json!({
            "qualified": binding.qualified, "kind": binding.kind, "signature": binding.signature,
            "syntax": binding.syntax_fingerprint, "linked": binding.linked, "facts": values,
        }),
    )
}

/** The digest of a version's semantic scope
 * Input
    - intent: &Intent - authored intent
    - carry: &[Carry] - carry rule
 * Output
    - String
*/
pub(crate) fn scope_digest(intent: &Intent, carry: &[Carry]) -> String {
    digest_json(
        "anchor/scope/v1",
        &json!({"flow": intent.flow, "zone": intent.zone, "mode": intent.mode, "change_type": intent.change_type, "carry": carry}),
    )
}

/** The digest of a binding
 * Input
    - binding: &Binding - binding
 * Output
    - String
*/
pub(crate) fn binding_digest(binding: &Binding) -> String {
    digest_json(
        "anchor/binding/v1",
        &serde_json::to_value(binding).unwrap_or(Value::Null),
    )
}
