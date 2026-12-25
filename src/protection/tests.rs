// Unit tests of session protection's pure parts: modes, globs, opaque commands, policy checks, and
// the evidence chain. The end-to-end paths run through the real binary in tests/protection.rs.

use super::evidence::verify_entries;
use super::hook::opaque;
use super::model::{covers, in_scope, intersect_globs, Mode, Policy};

/** Modes are ordered observe < enforce < isolated, so a minimum can be compared
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn modes_are_ordered() {
    assert!(Mode::Observe < Mode::Enforce && Mode::Enforce < Mode::Isolated);
    assert_eq!(Mode::parse("isolated").unwrap(), Mode::Isolated);
    assert!(Mode::parse("sandbox")
        .unwrap_err()
        .starts_with("MODE_UNKNOWN"));
}

/** Glob intersection keeps the narrower glob and drops what only one side covers
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn scopes_intersect_to_the_narrower() {
    let wide = vec!["**".to_string()];
    let task = vec!["docs/**".to_string(), "src/tickets/**".to_string()];
    assert_eq!(intersect_globs(&wide, &task), task);
    assert_eq!(
        intersect_globs(&task, &["src/**".to_string()]),
        vec!["src/tickets/**".to_string()]
    );
    assert!(covers("src/**", "src/tickets/Card.ts"));
    assert!(!covers("src/tickets/**", "src/**"));
    assert!(in_scope(&task, "src/tickets/Card.ts"));
    assert!(!in_scope(&task, "src/escalation/policy.ts"));
}

/** Compound and interpreter commands are opaque; one plain command is not
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn opaque_commands_are_recognized() {
    for command in [
        "npm test && rm -rf x",
        "cat a | sh",
        "bash -c 'echo hi'",
        "python script.py",
        "echo $(id)",
        "ls > out",
        "eval x",
        "./build.sh",
        "FOO=1 make",
    ] {
        assert!(opaque(command), "{command}");
    }
    for command in ["npm test", "git status", "ls -la src"] {
        assert!(!opaque(command), "{command}");
    }
}

/** The default policy is valid and invalid values are named
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn policy_problems_are_named() {
    assert!(Policy::default().problems().is_empty());
    let mut policy = Policy::default();
    policy.agents.push("robot".into());
    policy.max_minutes = 0;
    policy.isolation.network = true;
    let problems = policy.problems().join(" ");
    assert!(
        problems.contains("AGENT_UNKNOWN")
            && problems.contains("MAX_MINUTES_INVALID")
            && problems.contains("ISOLATION_NETWORK_UNLISTED"),
        "{problems}"
    );
}

/** The evidence chain finds edited, missing, and reordered entries, and a cut-back log against its
 * checkpoint
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn evidence_chain_detects_tampering() {
    use crate::governance::audit::{entry_digest, Entry, GENESIS};
    let mut entries: Vec<Entry> = Vec::new();
    for seq in 1..=3u64 {
        let mut entry = Entry {
            seq,
            at: seq,
            actor: "t".into(),
            action: "operation.decided".into(),
            detail: serde_json::json!({"session": "ses_x", "n": seq}),
            previous: entries
                .last()
                .map_or_else(|| GENESIS.to_string(), |entry: &Entry| entry.digest.clone()),
            digest: String::new(),
        };
        entry.digest = entry_digest(&entry);
        entries.push(entry);
    }
    let key = crate::trust::crypto::SigningIdentity::generate().unwrap();
    let checkpoint = |seq: u64, head: &str| super::evidence::Checkpoint {
        seq,
        head: head.into(),
        at: 0,
        public_key: key.public_hex(),
        signature: key.sign(
            "protection/checkpoint/v1",
            format!("{seq}:{head}").as_bytes(),
        ),
    };
    let good = checkpoint(3, &entries[2].digest);
    assert!(verify_entries(&entries, Some(good.clone()), Some(&key.public_hex())).ok);
    let codes = |result: super::evidence::Verification| {
        result
            .findings
            .iter()
            .map(|item| item["code"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let mut edited = entries.clone();
    edited[1].detail = serde_json::json!({"session": "ses_x", "n": 99});
    assert_eq!(
        codes(verify_entries(&edited, Some(good.clone()), None)),
        ["ENTRY_EDITED"]
    );
    let missing = vec![entries[0].clone(), entries[2].clone()];
    assert!(codes(verify_entries(&missing, Some(good.clone()), None))
        .contains(&"ENTRY_MISSING".to_string()));
    let cut = entries[..2].to_vec();
    assert_eq!(
        codes(verify_entries(&cut, Some(good.clone()), None)),
        ["ROLLBACK"]
    );
    assert_eq!(
        codes(verify_entries(&entries, None, None)),
        ["CHECKPOINT_MISSING"]
    );
    let mut forged = good;
    forged.signature = key.sign("protection/checkpoint/v1", b"0:x");
    assert!(codes(verify_entries(&entries, Some(forged), None))
        .contains(&"CHECKPOINT_INVALID".to_string()));
}
