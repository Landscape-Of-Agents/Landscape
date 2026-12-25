// Behavioral evidence: rules checked over the events of authorized runs (the trace the registered
// test adapter records in an isolated copy, or, for a preview only, a trace a person supplies).
// Events are correlated by tenant, run, and subject keys, so evidence never leaks between
// subjects, runs, or tenants. Duplicates (the same event ID) count once, events are ordered by their
// sequence within a run whatever order they arrived in, and events after a run's terminal event are
// reported as late. A run without a terminal event is an incomplete observation window: what it
// shows can still be a violation, but it can never be a pass. A check counts only if it is the most
// recent one for that subject, returned the required value, and no declared state change on the
// subject happened after it.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::model::{Assertion, Call, Contract, Outcome, Step};

/** The terminal event of a run */
pub(crate) const TERMINAL: &str = "run_end";

/** One observed event
 * Fields
    - id: String - event ID (duplicates count once)
    - tenant: String - tenant
    - run: String - run
    - seq: u64 - order within the run
    - at: u64 - time in milliseconds (the run's clock)
    - kind: String - created, check, update, resolve, unlock, run_end, ...
    - name: String - the function that emitted it
    - subject: BTreeMap<String, String> - subject keys (values as text)
    - result: Option<bool> - a check's result
    - values: BTreeMap<String, String> - recorded values (as text)
*/
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Event {
    pub(crate) id: String,
    pub(crate) tenant: String,
    pub(crate) run: String,
    pub(crate) seq: u64,
    pub(crate) at: u64,
    pub(crate) kind: String,
    pub(crate) name: String,
    pub(crate) subject: BTreeMap<String, String>,
    pub(crate) result: Option<bool>,
    pub(crate) values: BTreeMap<String, String>,
}

/** A parsed trace
 * Fields
    - runs: BTreeMap<(String, String), Vec<Event>> - events by (tenant, run), ordered
    - duplicates: usize - events seen more than once
    - malformed: usize - lines that are not events
    - reordered: bool - some events arrived out of order
    - late: BTreeMap<(String, String), usize> - per run, events after its terminal event
    - incomplete: BTreeSet<(String, String)> - runs without a terminal event
*/
#[derive(Debug, Clone, Default)]
pub(crate) struct Trace {
    pub(crate) runs: BTreeMap<(String, String), Vec<Event>>,
    pub(crate) duplicates: usize,
    pub(crate) malformed: usize,
    pub(crate) reordered: bool,
    pub(crate) late: BTreeMap<(String, String), usize>,
    pub(crate) incomplete: BTreeSet<(String, String)>,
}

/** Render a JSON scalar as text
 * Input
    - value: &Value - value
 * Output
    - Option<String>
*/
fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/** Read the scalar entries of an object
 * Input
    - value: &Value - object
 * Output
    - BTreeMap<String, String>
*/
fn map(value: &Value) -> BTreeMap<String, String> {
    value
        .as_object()
        .map(|object| {
            object
                .iter()
                .filter_map(|(key, value)| scalar(value).map(|text| (key.clone(), text)))
                .collect()
        })
        .unwrap_or_default()
}

/** Parse JSON Lines events into runs
 * Input
    - text: &str - one event per line
 * Output
    - Trace
*/
pub(crate) fn parse(text: &str) -> Trace {
    let mut trace = Trace::default();
    let mut seen = BTreeSet::new();
    let mut arrival: BTreeMap<(String, String), Vec<u64>> = BTreeMap::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            trace.malformed += 1;
            continue;
        };
        let (Some(id), Some(run), Some(kind)) = (
            value["event_id"].as_str(),
            value["run"].as_str(),
            value["kind"].as_str(),
        ) else {
            trace.malformed += 1;
            continue;
        };
        let tenant = value["tenant"].as_str().unwrap_or_default().to_string();
        if !seen.insert((tenant.clone(), run.to_string(), id.to_string())) {
            trace.duplicates += 1;
            continue;
        }
        let event = Event {
            id: id.into(),
            tenant: tenant.clone(),
            run: run.into(),
            seq: value["seq"].as_u64().unwrap_or(u64::MAX),
            at: value["at"].as_u64().unwrap_or_default(),
            kind: kind.into(),
            name: value["name"].as_str().unwrap_or(kind).to_string(),
            subject: map(&value["subject"]),
            result: value["result"].as_bool(),
            values: map(&value["values"]),
        };
        let key = (tenant, run.to_string());
        arrival.entry(key.clone()).or_default().push(event.seq);
        trace.runs.entry(key).or_default().push(event);
    }
    for (key, events) in &mut trace.runs {
        events.sort_by(|left, right| {
            (left.seq, left.at, &left.id).cmp(&(right.seq, right.at, &right.id))
        });
        let order = arrival.get(key).cloned().unwrap_or_default();
        if order.windows(2).any(|pair| pair[0] > pair[1]) {
            trace.reordered = true;
        }
        match events.iter().position(|event| event.kind == TERMINAL) {
            None => {
                trace.incomplete.insert(key.clone());
            }
            Some(terminal) => {
                let late = events.len() - terminal - 1;
                if late > 0 {
                    trace.late.insert(key.clone(), late);
                }
            }
        }
    }
    trace
}

/** The behavioral result of one rule
 * Fields
    - outcome: Outcome - outcome
    - message: String - what was observed
    - witness: Vec<Step> - the events that show a violation (file "trace:RUN", line = sequence)
    - observed: usize - operations observed
    - limitations: Vec<String> - incomplete windows, late events, duplicates
*/
#[derive(Debug, Clone)]
pub(crate) struct Finding {
    pub(crate) outcome: Outcome,
    pub(crate) message: String,
    pub(crate) witness: Vec<Step>,
    pub(crate) observed: usize,
    pub(crate) limitations: Vec<String>,
}

/** Report whether an event's subject matches the keys a call binds, for the subject of an operation
 * Input
    - call: &Call - the call shape (its key arguments)
    - event: &Event - the event to test
    - subject: &BTreeMap<String, String> - the operation's subject
 * Output
    - bool
*/
fn correlates(call: &Call, event: &Event, subject: &BTreeMap<String, String>) -> bool {
    call.args
        .iter()
        .filter(|arg| arg.as_str() != "_")
        .all(|key| match (event.subject.get(key), subject.get(key)) {
            (Some(left), Some(right)) => left == right,
            _ => false,
        })
}

/** A witness step for an event
 * Input
    - event: &Event - event
    - note: String - what it shows
 * Output
    - Step
*/
fn step(event: &Event, note: String) -> Step {
    Step {
        file: format!("trace:{}/{}", event.tenant, event.run),
        line: usize::try_from(event.seq).unwrap_or(usize::MAX),
        symbol: event.name.clone(),
        note,
    }
}

/** Describe a subject
 * Input
    - subject: &BTreeMap<String, String> - keys
 * Output
    - String
*/
fn describe(subject: &BTreeMap<String, String>) -> String {
    subject
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/** Evaluate one rule over a trace
 * Input
    - contract: &Contract - the contract (its operation and state changes)
    - assertion: &Assertion - the rule's assertion
    - trace: &Trace - parsed events
 * Output
    - Finding
*/
pub(crate) fn evaluate(contract: &Contract, assertion: &Assertion, trace: &Trace) -> Finding {
    let mut violations: Vec<(String, Vec<Step>)> = Vec::new();
    let mut unresolved: Vec<String> = Vec::new();
    let mut observed = 0;
    let op = &contract.protect.name;
    let op_subject = |event: &Event| {
        contract
            .protect
            .args
            .iter()
            .filter(|key| key.as_str() != "_")
            .filter_map(|key| {
                event
                    .subject
                    .get(key)
                    .map(|value| (key.clone(), value.clone()))
            })
            .collect::<BTreeMap<_, _>>()
    };
    for (key, events) in &trace.runs {
        let label = format!("{}/{}", key.0, key.1);
        match assertion {
            Assertion::RequiredCheck { check, expect, .. } => {
                for (index, event) in events.iter().enumerate() {
                    if event.name != *op || event.kind == "check" {
                        continue;
                    }
                    observed += 1;
                    let subject = op_subject(event);
                    // The most recent check of this subject, and whether a state change came after it
                    let mut latest: Option<&Event> = None;
                    let mut changed_after: Option<&Event> = None;
                    for earlier in &events[..index] {
                        if earlier.kind == "check"
                            && earlier.name == check.name
                            && correlates(check, earlier, &subject)
                        {
                            latest = Some(earlier);
                            changed_after = None;
                        } else if contract.invalidate.iter().any(|call| {
                            call.name == earlier.name && correlates(call, earlier, &subject)
                        }) && latest.is_some()
                        {
                            changed_after = Some(earlier);
                        }
                    }
                    let mut witness = vec![step(event, format!("{op} for {}", describe(&subject)))];
                    let reason = match (latest, changed_after) {
                        (None, _) => Some(format!("in run {label}, {op} for {} happened with no {} check on the same subject before it", describe(&subject), check.name)),
                        (Some(found), Some(change)) => {
                            witness.insert(0, step(found, format!("{} returned {:?}", check.name, found.result)));
                            witness.insert(1, step(change, format!("{} changed the subject after the check", change.name)));
                            Some(format!("in run {label}, {} changed {} after the {} check, so the check no longer counts", change.name, describe(&subject), check.name))
                        }
                        (Some(found), None) if found.result != Some(*expect) => {
                            witness.insert(0, step(found, format!("{} returned {:?}", check.name, found.result)));
                            Some(format!("in run {label}, the most recent {} check for {} returned {:?}, not {expect}", check.name, describe(&subject), found.result))
                        }
                        _ => None,
                    };
                    if let Some(reason) = reason {
                        violations.push((reason, witness));
                    }
                }
            }
            Assertion::Once { target, per } => {
                let mut applied: BTreeMap<Vec<String>, &Event> = BTreeMap::new();
                for event in events
                    .iter()
                    .filter(|event| event.name == *target && event.kind != "check")
                {
                    observed += 1;
                    let values = per
                        .iter()
                        .map(|key| event.subject.get(key).cloned().unwrap_or_default())
                        .collect::<Vec<_>>();
                    if let Some(first) = applied.get(&values) {
                        violations.push((
                            format!(
                                "in run {label}, {target} applied twice for {}",
                                per.iter()
                                    .zip(&values)
                                    .map(|(key, value)| format!("{key}={value}"))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                            vec![
                                step(first, format!("first {target}")),
                                step(event, format!("{target} again")),
                            ],
                        ));
                    } else {
                        applied.insert(values, event);
                    }
                }
            }
            Assertion::Elapsed {
                from,
                to,
                millis,
                text,
            } => {
                for (index, event) in events.iter().enumerate() {
                    if event.name != *to || event.kind == "check" {
                        continue;
                    }
                    observed += 1;
                    let subject = op_subject(event);
                    let start = events[..index].iter().rev().find(|earlier| {
                        earlier.name == *from
                            && earlier.subject.iter().all(|(key, value)| {
                                subject.get(key).is_none_or(|other| other == value)
                            })
                            && !earlier.subject.is_empty()
                    });
                    match start {
                        None => unresolved.push(format!("in run {label}, no {from} event for {} was observed, so the time since it cannot be established", describe(&subject))),
                        Some(start) if event.at.saturating_sub(start.at) < *millis => violations.push((
                            format!("in run {label}, {to} for {} came {} ms after {from}, less than {text}", describe(&subject), event.at.saturating_sub(start.at)),
                            vec![step(start, format!("{from} at {}", start.at)), step(event, format!("{to} at {}", event.at))],
                        )),
                        Some(_) => {}
                    }
                }
            }
            Assertion::Preserve { field } => {
                let primary = contract.keys.first().cloned().unwrap_or_default();
                let mut first: BTreeMap<String, &Event> = BTreeMap::new();
                for event in events
                    .iter()
                    .filter(|event| event.values.contains_key(field))
                {
                    observed += 1;
                    let subject = event.subject.get(&primary).cloned().unwrap_or_default();
                    match first.get(&subject) {
                        None => {
                            first.insert(subject, event);
                        }
                        Some(original) if original.values.get(field) != event.values.get(field) => violations.push((
                            format!("in run {label}, {field} of {primary}={subject} changed from {} to {}", original.values[field], event.values[field]),
                            vec![step(original, format!("{field} = {}", original.values[field])), step(event, format!("{field} = {}", event.values[field]))],
                        )),
                        Some(_) => {}
                    }
                }
            }
            _ => {}
        }
    }
    let mut limitations = Vec::new();
    if trace.duplicates > 0 {
        limitations.push(format!(
            "{} duplicate event(s) counted once",
            trace.duplicates
        ));
    }
    if trace.malformed > 0 {
        limitations.push(format!(
            "{} line(s) of the trace are not events and were ignored",
            trace.malformed
        ));
    }
    if trace.reordered {
        limitations.push("events arrived out of order and were ordered by their sequence".into());
    }
    for (key, count) in &trace.late {
        limitations.push(format!(
            "run {}/{} has {count} event(s) after its terminal event (late)",
            key.0, key.1
        ));
    }
    for key in &trace.incomplete {
        limitations.push(format!(
            "run {}/{} has no terminal event: its observation window is incomplete",
            key.0, key.1
        ));
    }
    violations.sort_by(|left, right| (left.1.len(), &left.0).cmp(&(right.1.len(), &right.0)));
    if let Some((message, witness)) = violations.first() {
        let more = violations.len() - 1;
        return Finding {
            outcome: Outcome::Violation,
            message: if more > 0 {
                format!("{message} (and {more} more)")
            } else {
                message.clone()
            },
            witness: witness.clone(),
            observed,
            limitations,
        };
    }
    if let Some(reason) = unresolved.first() {
        return Finding {
            outcome: Outcome::Unresolved,
            message: reason.clone(),
            witness: Vec::new(),
            observed,
            limitations,
        };
    }
    if !trace.incomplete.is_empty() {
        return Finding {
            outcome: Outcome::Unresolved,
            message: format!(
                "{} run(s) ended without a terminal event, so the observation is incomplete",
                trace.incomplete.len()
            ),
            witness: Vec::new(),
            observed,
            limitations,
        };
    }
    if observed == 0 {
        return Finding {
            outcome: Outcome::NotApplicable,
            message: "no event the rule applies to was observed".into(),
            witness: Vec::new(),
            observed,
            limitations,
        };
    }
    Finding {
        outcome: Outcome::Satisfied,
        message: format!(
            "held for {observed} observed event(s) in {} run(s)",
            trace.runs.len()
        ),
        witness: Vec::new(),
        observed,
        limitations,
    }
}
