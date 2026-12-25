// The typed representation of a flow contract: what the AgentScript 'contract' block compiles to,
// and what every evaluator (preview, the CLI, hooks, CI) reads. There is no second policy language
// and no arbitrary expression: each rule is one of the registered assertion types below, over
// declared subject keys and symbols resolved at a known revision.

use serde::{Deserialize, Serialize};

/** A call shape: a symbol and the subject keys (or '_') bound to its positional arguments
 * Fields
    - name: String - function or method name, as written in source
    - args: Vec<String> - per argument, a declared key (such as ticket.id) or "_" for any value
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Call {
    pub(crate) name: String,
    pub(crate) args: Vec<String>,
}

/** How serious a rule is
 * Variants
    - Blocking - a violation or an unresolved result stops the gate
    - Advisory - reported, never blocks
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Severity {
    Blocking,
    Advisory,
}

/** Where a contract is checked
 * Variants
    - PreEdit - before an agent edits a file in scope: explained, never blocks a harmless edit
    - PostEdit - after an edit: recomputed and reported
    - Merge - the pull request gate: a full, independent evaluation
    - Runtime - only detected unless a trusted mediator enforces it (none ships here)
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    PreEdit,
    PostEdit,
    Merge,
    Runtime,
}

impl Stage {
    /** The AgentScript word of the stage
     * Input
        - None (uses self)
     * Output
        - &'static str
    */
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::PreEdit => "pre-edit",
            Self::PostEdit => "post-edit",
            Self::Merge => "merge",
            Self::Runtime => "runtime",
        }
    }

    /** Read a stage word
     * Input
        - word: &str - pre-edit, post-edit, merge, or runtime
     * Output
        - Option<Stage>
    */
    pub(crate) fn parse(word: &str) -> Option<Self> {
        match word {
            "pre-edit" => Some(Self::PreEdit),
            "post-edit" => Some(Self::PostEdit),
            "merge" => Some(Self::Merge),
            "runtime" => Some(Self::Runtime),
            _ => None,
        }
    }
}

/** How a rule's evidence is established
 * Variants
    - Static - modeled paths through the source (structural)
    - Trace - events of authorized runs (behavioral)
    - Test - a required test of the registered adapter (release)
    - Approval - a signed owner sign-off (release)
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Method {
    Static,
    Trace,
    Test,
    Approval,
}

impl Method {
    /** The AgentScript word of the method
     * Input
        - None (uses self)
     * Output
        - &'static str
    */
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Trace => "trace",
            Self::Test => "test",
            Self::Approval => "approval",
        }
    }
}

/** The registered assertion types (the authoring templates)
 * Variants
    - RequiredCheck - before the protected call, a check on the same subject returned the expected
      value (template "Required check")
    - Forbid - the protected call is not reachable from entries in the given files (template
      "Forbidden path")
    - Once - the protected call applies at most once per subject (template "Allowed transition")
    - Elapsed - at least the duration passed between the subject's creation event and the call
    - Preserve - a field keeps the value it was created with (template "Preserve a value")
    - RequireTest - a named test of the registered adapter passes at the evaluated revision
      (template "Required test")
    - Approval - an owner signed off this revision (template "Owner approval")
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Assertion {
    RequiredCheck {
        before: String,
        check: Call,
        expect: bool,
    },
    Forbid {
        target: String,
        from: String,
    },
    Once {
        target: String,
        per: Vec<String>,
    },
    Elapsed {
        from: String,
        to: String,
        millis: u64,
        text: String,
    },
    Preserve {
        field: String,
    },
    RequireTest {
        name: String,
    },
    Approval {
        role: String,
    },
}

impl Assertion {
    /** The template name of the assertion, as the authoring UI shows it
     * Input
        - None (uses self)
     * Output
        - &'static str
    */
    pub(crate) fn template(&self) -> &'static str {
        match self {
            Self::RequiredCheck { .. } => "required_check",
            Self::Forbid { .. } => "forbidden_path",
            Self::Once { .. } | Self::Elapsed { .. } => "allowed_transition",
            Self::Preserve { .. } => "preserve_value",
            Self::RequireTest { .. } => "required_test",
            Self::Approval { .. } => "owner_approval",
        }
    }

    /** The evidence methods the assertion type supports, the first being its default
     * Input
        - None (uses self)
     * Output
        - &'static [Method]
    */
    pub(crate) fn supported(&self) -> &'static [Method] {
        match self {
            Self::RequiredCheck { .. } => &[Method::Static, Method::Trace],
            Self::Forbid { .. } => &[Method::Static],
            Self::Once { .. } | Self::Elapsed { .. } => &[Method::Trace],
            Self::Preserve { .. } => &[Method::Static, Method::Trace],
            Self::RequireTest { .. } => &[Method::Test],
            Self::Approval { .. } => &[Method::Approval],
        }
    }
}

/** One rule of a contract
 * Fields
    - id: String - stable rule identifier (such as ESC-02), unique in the repository
    - title: String - a short plain-language name
    - assertion: Assertion - what must hold
    - severity: Severity - blocking or advisory
    - evidence: Vec<Method> - how it is established (defaults to the assertion's first method)
    - remediation: String - the smallest next step when it fails ("" for the default)
    - line: usize - 1-based line of the rule in the source (not serialized, so formatting never changes a digest)
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Rule {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) assertion: Assertion,
    pub(crate) severity: Severity,
    pub(crate) evidence: Vec<Method>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) remediation: String,
    #[serde(skip)]
    pub(crate) line: usize,
}

/** The registered test adapter of a contract (only registered adapters run; no free command)
 * Fields
    - adapter: String - "node" (node --test, TAP output) is the only registered adapter
    - path: String - the test directory or file, relative to the repository root
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Tests {
    pub(crate) adapter: String,
    pub(crate) path: String,
}

/** A compiled flow contract
 * Fields
    - name: String - stable contract identifier
    - flow: String - the flow of .crane/governance.yaml it protects
    - owner: String - owning team or person ("" when not given)
    - scope: Vec<String> - repository globs of the analyzed source
    - keys: Vec<String> - the subject keys that correlate evidence (such as ticket.id)
    - protect: Call - the protected operation and the keys bound to its arguments
    - invalidate: Vec<Call> - state changes that invalidate an earlier check on the same subject
    - rules: Vec<Rule> - rules, in source order
    - tests: Option<Tests> - the registered test adapter, when the contract requires tests or traces
    - gate: Stage - the stage that enforces blocking rules
    - line: usize - 1-based line of the contract header (not serialized)
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Contract {
    pub(crate) name: String,
    pub(crate) flow: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) owner: String,
    pub(crate) scope: Vec<String>,
    pub(crate) keys: Vec<String>,
    pub(crate) protect: Call,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) invalidate: Vec<Call>,
    pub(crate) rules: Vec<Rule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tests: Option<Tests>,
    pub(crate) gate: Stage,
    #[serde(skip)]
    pub(crate) line: usize,
}

/** A finding of the parser or the validator
 * Fields
    - code: String - stable reason code (such as DUPLICATE_RULE_ID)
    - severity: String - "error" (not enforceable) or "warning"
    - line: usize - 1-based line (0 when it is not about one line)
    - column: usize - 1-based column (0 when unknown)
    - message: String - what is wrong, in plain language
    - hint: String - how to fix it
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Diagnostic {
    pub(crate) code: String,
    pub(crate) severity: String,
    pub(crate) line: usize,
    pub(crate) column: usize,
    pub(crate) message: String,
    pub(crate) hint: String,
}

impl Diagnostic {
    /** An error: the contract is not enforceable until it is fixed
     * Input
        - code: &str - reason code
        - line: usize - line
        - column: usize - column
        - message: impl Into<String> - message
        - hint: impl Into<String> - fix
     * Output
        - Diagnostic
    */
    pub(crate) fn error(
        code: &str,
        line: usize,
        column: usize,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            severity: "error".into(),
            line,
            column,
            message: message.into(),
            hint: hint.into(),
        }
    }

    /** A warning: enforceable, but worth a look
     * Input
        - code: &str - reason code
        - line: usize - line
        - message: impl Into<String> - message
        - hint: impl Into<String> - fix
     * Output
        - Diagnostic
    */
    pub(crate) fn warning(
        code: &str,
        line: usize,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            severity: "warning".into(),
            line,
            column: 0,
            message: message.into(),
            hint: hint.into(),
        }
    }
}

/** The outcome of one rule by one method
 * Variants
    - NotApplicable - nothing in the evaluated change reaches the rule's subject
    - PendingEvidence - evidence is expected later at this stage (such as a test not run yet)
    - Violation - the property does not hold; a witness shows where
    - Satisfied - the property holds for everything modeled
    - Unresolved - it could not be established (a gap, missing or stale evidence)
    - ExceptionApplied - a violation or gap covered by a signed, unexpired exception (never a pass)
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum Outcome {
    NotApplicable,
    PendingEvidence,
    Violation,
    Satisfied,
    Unresolved,
    ExceptionApplied,
}

impl Outcome {
    /** How bad the outcome is, for conservative aggregation (higher is worse)
     * Input
        - None (uses self)
     * Output
        - u8
    */
    pub(crate) fn rank(self) -> u8 {
        match self {
            Self::NotApplicable => 0,
            Self::Satisfied => 1,
            Self::ExceptionApplied => 2,
            Self::PendingEvidence => 3,
            Self::Unresolved => 4,
            Self::Violation => 5,
        }
    }

    /** The serialized name
     * Input
        - None (uses self)
     * Output
        - &'static str
    */
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::NotApplicable => "NOT_APPLICABLE",
            Self::PendingEvidence => "PENDING_EVIDENCE",
            Self::Violation => "VIOLATION",
            Self::Satisfied => "SATISFIED",
            Self::Unresolved => "UNRESOLVED",
            Self::ExceptionApplied => "EXCEPTION_APPLIED",
        }
    }
}

/** One step of a witness path
 * Fields
    - file: String - repository path
    - line: usize - 1-based line
    - symbol: String - the function the step is in
    - note: String - what happens there (such as "calls unlockLevel(ticketId, level)")
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Step {
    pub(crate) file: String,
    pub(crate) line: usize,
    pub(crate) symbol: String,
    pub(crate) note: String,
}
