// Evidence throughout a protected session: one append-only, hash-chained log per repository on
// this machine (the governance audit chain's entry format and digest), outside the repository and
// outside every isolated worker, plus a checkpoint signed with this machine's installation key
// after every append. Verification finds edited, missing, and reordered entries (the chain) and a
// log cut back below a known checkpoint (rollback). Events carry identifiers, digests, paths, and
// reason codes only, redacted before they are written. The anchor is local: someone who controls
// this machine's account can rewrite both the log and the key; the checkpoint head uploaded with
// the status report is the outside reference.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::governance::audit::{self, Entry, GENESIS};
use crate::platform::files::{write_atomic, Lock};
use crate::platform::now_unix;
use crate::trust::crypto::{verify_signature, SigningIdentity};

/** Signature domain of a checkpoint */
const CHECKPOINT_DOMAIN: &str = "protection/checkpoint/v1";

/** Log file inside the protection directory */
pub(crate) const LOG: &str = "evidence.jsonl";

/** Checkpoint file inside the protection directory */
pub(crate) const CHECKPOINT: &str = "evidence-checkpoint.json";

/** How many recent entries are searched for a repeated idempotency key */
const DEDUP_WINDOW: usize = 64;

/** The signed position of the log
 * Fields
    - seq: u64 - last entry covered
    - head: String - its digest
    - at: u64 - Unix seconds
    - public_key: String - the installation key that signed it
    - signature: String - over "seq:head"
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Checkpoint {
    pub(crate) seq: u64,
    pub(crate) head: String,
    pub(crate) at: u64,
    pub(crate) public_key: String,
    pub(crate) signature: String,
}

impl Checkpoint {
    /** The signed message
     * Input
        - seq: u64 - position
        - head: &str - digest
     * Output
        - String
    */
    fn message(seq: u64, head: &str) -> String {
        format!("{seq}:{head}")
    }

    /** Whether the signature holds
     * Input
        - None (uses self)
     * Output
        - bool
    */
    pub(crate) fn valid(&self) -> bool {
        verify_signature(
            &self.public_key,
            CHECKPOINT_DOMAIN,
            Self::message(self.seq, &self.head).as_bytes(),
            &self.signature,
        )
        .is_ok()
    }
}

/** The recorder of one repository's protection evidence
 * Fields
    - dir: PathBuf - the protection directory (trust runtime)
    - key: Option<SigningIdentity> - this machine's installation key (None: checkpoints cannot be
      signed, which verification reports)
*/
pub(crate) struct Recorder {
    pub(crate) dir: PathBuf,
    key: Option<SigningIdentity>,
}

/** The result of verifying a log
 * Fields
    - entries: usize - entries read
    - ok: bool - nothing is wrong
    - findings: Vec<Value> - {code, message}
    - checkpoint: Option<Checkpoint> - the checkpoint found
    - anchored: String - "local" (only this machine's key anchors it)
*/
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Verification {
    pub(crate) entries: usize,
    pub(crate) ok: bool,
    pub(crate) findings: Vec<Value>,
    pub(crate) checkpoint: Option<Checkpoint>,
    pub(crate) anchored: String,
}

impl Recorder {
    /** Open the recorder of a protection directory
     * Input
        - dir: &Path - protection directory
     * Output
        - Recorder
    */
    pub(crate) fn open(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
            key: crate::trust::installation_key().ok(),
        }
    }

    /** Append one event, chained to the last one, and sign the new checkpoint. An event whose
     * key was already recorded recently is not written twice (a retried hook)
     * Input
        - actor: &str - who (a person, an agent, ci)
        - kind: &str - requested, decided, approved, dispatched, observed, quarantined, promoted,
          assessed, closed, admitted, renewed, paused, resumed, revoked, expired, ...
        - detail: Value - identifiers, digests, paths, reason codes (redacted here)
     * Output
        - Result<Entry, String> - Error "EVIDENCE_UNAVAILABLE: ..." when it cannot be made durable
    */
    pub(crate) fn record(
        &self,
        actor: &str,
        kind: &str,
        mut detail: Value,
    ) -> Result<Entry, String> {
        let unavailable = |error: String| {
            format!("EVIDENCE_UNAVAILABLE: the evidence log could not be written ({error})")
        };
        crate::telemetry::events::redact_value(&mut detail);
        fs::create_dir_all(&self.dir).map_err(|error| unavailable(error.to_string()))?;
        let _lock = Lock::acquire(&self.dir.join("evidence.lock")).map_err(unavailable)?;
        let path = self.dir.join(LOG);
        let entries = read(&path).map_err(unavailable)?;
        if let Some(key) = detail.get("key").and_then(Value::as_str) {
            if let Some(found) = entries
                .iter()
                .rev()
                .take(DEDUP_WINDOW)
                .find(|entry| entry.detail.get("key").and_then(Value::as_str) == Some(key))
            {
                return Ok(found.clone());
            }
        }
        let last = entries.last();
        let mut entry = Entry {
            seq: last.map_or(1, |entry| entry.seq + 1),
            at: now_unix(),
            actor: actor.into(),
            action: kind.into(),
            detail,
            previous: last.map_or_else(|| GENESIS.to_string(), |entry| entry.digest.clone()),
            digest: String::new(),
        };
        entry.digest = audit::entry_digest(&entry);
        let line = serde_json::to_string(&entry).map_err(|error| unavailable(error.to_string()))?;
        crate::platform::files::append_line(&path, &line).map_err(unavailable)?;
        if let Some(key) = &self.key {
            let checkpoint = Checkpoint {
                seq: entry.seq,
                head: entry.digest.clone(),
                at: entry.at,
                public_key: key.public_hex(),
                signature: key.sign(
                    CHECKPOINT_DOMAIN,
                    Checkpoint::message(entry.seq, &entry.digest).as_bytes(),
                ),
            };
            let text = serde_json::to_string_pretty(&checkpoint)
                .map_err(|error| unavailable(error.to_string()))?;
            write_atomic(&self.dir.join(CHECKPOINT), text.as_bytes()).map_err(unavailable)?;
        }
        Ok(entry)
    }

    /** Every entry, in order
     * Input
        - None (uses self)
     * Output
        - Result<Vec<Entry>, String>
    */
    pub(crate) fn entries(&self) -> Result<Vec<Entry>, String> {
        read(&self.dir.join(LOG))
    }

    /** The entries of one session (by its correlation ID)
     * Input
        - session: &str - ses_...
     * Output
        - Result<Vec<Entry>, String>
    */
    pub(crate) fn session(&self, session: &str) -> Result<Vec<Entry>, String> {
        Ok(self
            .entries()?
            .into_iter()
            .filter(|entry| entry.detail.get("session").and_then(Value::as_str) == Some(session))
            .collect())
    }

    /** The checkpoint, if there is one
     * Input
        - None (uses self)
     * Output
        - Option<Checkpoint>
    */
    pub(crate) fn checkpoint(&self) -> Option<Checkpoint> {
        fs::read_to_string(self.dir.join(CHECKPOINT))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
    }

    /** Verify the log against its chain and its checkpoint
     * Input
        - None (uses self)
     * Output
        - Verification
    */
    pub(crate) fn verify(&self) -> Verification {
        let expected_key = self.key.as_ref().map(SigningIdentity::public_hex);
        match self.entries() {
            Ok(entries) => verify_entries(&entries, self.checkpoint(), expected_key.as_deref()),
            Err(error) => Verification {
                entries: 0,
                ok: false,
                findings: vec![json!({"code": "LOG_UNREADABLE", "message": error})],
                checkpoint: self.checkpoint(),
                anchored: "local".into(),
            },
        }
    }
}

/** Verify entries against the chain and a checkpoint
 * Input
    - entries: &[Entry] - the log in order
    - checkpoint: Option<Checkpoint> - the last signed position
    - expected_key: Option<&str> - the key that must have signed it (None: any valid signature)
 * Output
    - Verification
*/
pub(crate) fn verify_entries(
    entries: &[Entry],
    checkpoint: Option<Checkpoint>,
    expected_key: Option<&str>,
) -> Verification {
    let mut findings = Vec::new();
    let mut previous = GENESIS.to_string();
    for (index, entry) in entries.iter().enumerate() {
        let position = index as u64 + 1;
        if entry.seq != position {
            findings.push(json!({"code": if entry.seq > position { "ENTRY_MISSING" } else { "ENTRY_REORDERED" },
                "message": format!("entry {} is at position {position}: an entry was removed or moved", entry.seq)}));
            break;
        }
        if entry.previous != previous {
            findings.push(json!({"code": "CHAIN_BROKEN", "message": format!("entry {} does not chain to the entry before it", entry.seq)}));
            break;
        }
        if audit::entry_digest(entry) != entry.digest {
            findings.push(json!({"code": "ENTRY_EDITED", "message": format!("entry {} was changed after it was written", entry.seq)}));
            break;
        }
        previous = entry.digest.clone();
    }
    match &checkpoint {
        None if !entries.is_empty() => findings.push(json!({"code": "CHECKPOINT_MISSING",
            "message": "the log has no signed checkpoint, so a cut-back log could not be detected"})),
        None => {}
        Some(checkpoint) => {
            if !checkpoint.valid() {
                findings.push(json!({"code": "CHECKPOINT_INVALID", "message": "the checkpoint's signature does not verify"}));
            } else if expected_key.is_some_and(|key| key != checkpoint.public_key) {
                findings.push(json!({"code": "CHECKPOINT_FOREIGN", "message": "the checkpoint was signed by another machine's key"}));
            }
            if checkpoint.seq > entries.len() as u64 {
                findings.push(json!({"code": "ROLLBACK", "message": format!("the checkpoint covers {} entries but the log has {}: entries were removed from the end", checkpoint.seq, entries.len())}));
            } else if checkpoint.seq > 0 && entries[(checkpoint.seq - 1) as usize].digest != checkpoint.head {
                findings.push(json!({"code": "CHECKPOINT_MISMATCH", "message": format!("entry {} is not the one the checkpoint signed", checkpoint.seq)}));
            }
        }
    }
    Verification {
        entries: entries.len(),
        ok: findings.is_empty(),
        findings,
        checkpoint,
        anchored: "local".into(),
    }
}

/** Read a log file (missing: empty)
 * Input
    - path: &Path - evidence.jsonl
 * Output
    - Result<Vec<Entry>, String>
*/
fn read(path: &Path) -> Result<Vec<Entry>, String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .enumerate()
        .map(|(index, line)| {
            serde_json::from_str(line)
                .map_err(|error| format!("{} line {}: {error}", path.display(), index + 1))
        })
        .collect()
}

/** A portable evidence bundle of one session for the CI verifier: every entry up to the
 * checkpoint (so the chain can be recomputed) and the checkpoint
 * Input
    - recorder: &Recorder - recorder
    - session: &str - ses_...
 * Output
    - Result<Value, String>
*/
pub(crate) fn export(recorder: &Recorder, session: &str) -> Result<Value, String> {
    let entries = recorder.entries()?;
    let checkpoint = recorder.checkpoint();
    let covered = checkpoint
        .as_ref()
        .map_or(0, |checkpoint| checkpoint.seq as usize)
        .min(entries.len());
    let session_entries = entries[..covered]
        .iter()
        .filter(|entry| entry.detail.get("session").and_then(Value::as_str) == Some(session))
        .count();
    if session_entries == 0 {
        return Err(format!(
            "NO_EVIDENCE: no checkpointed evidence of {session} on this machine"
        ));
    }
    Ok(json!({
        "schema": "crane.protection.evidence/v1",
        "session": session,
        "entries": &entries[..covered],
        "checkpoint": checkpoint,
        "anchored": "local",
    }))
}
