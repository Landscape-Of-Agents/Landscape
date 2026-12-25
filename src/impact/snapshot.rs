// Pinning both sides of a comparison. A side is a commit, the staged index, the working tree, or a
// candidate patch applied in an isolated, temporary worktree (the person's checkout is never
// written). Each side is read as exact file contents (one 'git cat-file --batch' for a commit or the
// index) and named by an exact identity: the commit, or a digest of the contents for anything that
// is not a commit. The changed ranges come from git's own zero-context diff, with renames detected,
// so a moved or renamed file resolves to both its old and its new location.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::anchor::extract;
use crate::platform::git;
use crate::trust::crypto::digest;

use super::model::Side;

/** Largest file read, in bytes (the anchor index's limit) */
const MAX_FILE_BYTES: usize = 1_000_000;

/** One side's contents
 * Fields
    - side: Side - its pinned identity
    - texts: BTreeMap<String, String> - path to content, for files an adapter reads and .sql files
    - all_paths: Vec<String> - every file of the side (for the excluded-language count)
*/
#[derive(Debug, Clone, Default)]
pub(crate) struct Snapshot {
    pub(crate) side: Side,
    pub(crate) texts: BTreeMap<String, String>,
    pub(crate) all_paths: Vec<String>,
}

/** A changed range of lines, both sides (a length of 0 is an insertion or a deletion point)
 * Fields
    - old_start: usize - first base line (1-based; for an insertion, the line after which it goes)
    - old_len: usize - base lines removed
    - new_start: usize - first candidate line
    - new_len: usize - candidate lines added
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Hunk {
    pub(crate) old_start: usize,
    pub(crate) old_len: usize,
    pub(crate) new_start: usize,
    pub(crate) new_len: usize,
}

/** One changed file
 * Fields
    - old_path: Option<String> - base path (None when added)
    - new_path: Option<String> - candidate path (None when deleted)
    - status: String - added, deleted, modified, renamed, or binary
    - hunks: Vec<Hunk> - changed ranges
*/
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileChange {
    pub(crate) old_path: Option<String>,
    pub(crate) new_path: Option<String>,
    pub(crate) status: String,
    pub(crate) hunks: Vec<Hunk>,
}

/** Report whether a path is read into a snapshot: an adapter reads it, or it is SQL (schemas)
 * Input
    - path: &str - repository-relative path
 * Output
    - bool
*/
fn wanted(path: &str) -> bool {
    !path.starts_with(".crane/")
        && (extract::supported(path) || path.to_ascii_lowercase().ends_with(".sql"))
}

/** The tree digest of a side's contents
 * Input
    - texts: &BTreeMap<String, String> - contents
 * Output
    - String of 128 hex characters
*/
pub(crate) fn tree_digest(texts: &BTreeMap<String, String>) -> String {
    let listing = texts
        .iter()
        .map(|(path, text)| format!("{path}\u{1f}{}", extract::source_digest(text)))
        .collect::<Vec<_>>()
        .join("\n");
    digest("impact/tree/v1", &[listing.as_bytes()])
}

/** Read blobs by object id in one 'git cat-file --batch' process
 * Input
    - root: &Path - repository
    - wanted: &[(String, String)] - (path, object id) pairs
 * Output
    - Result<BTreeMap<String, String>, String> path to UTF-8 content (binary and oversized blobs
      are skipped)
*/
fn read_blobs(
    root: &Path,
    wanted: &[(String, String)],
) -> Result<BTreeMap<String, String>, String> {
    let mut texts = BTreeMap::new();
    if wanted.is_empty() {
        return Ok(texts);
    }
    let mut child = crate::platform::process::hidden(&mut Command::new("git"))
        .args(["cat-file", "--batch"])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("failed to execute git: {error}"))?;
    let mut stdin = child.stdin.take().ok_or("git cat-file has no input")?;
    let request = wanted
        .iter()
        .map(|(_, id)| format!("{id}\n"))
        .collect::<String>();
    // The request is written on its own thread so a large answer cannot block it
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(request.as_bytes());
    });
    let stdout = child.stdout.take().ok_or("git cat-file has no output")?;
    let mut reader = BufReader::new(stdout);
    for (path, _) in wanted {
        let mut header = String::new();
        reader
            .read_line(&mut header)
            .map_err(|error| error.to_string())?;
        let parts = header.split_whitespace().collect::<Vec<_>>();
        if parts.len() < 3 || parts[1] == "missing" {
            continue;
        }
        let size = parts[2].parse::<usize>().unwrap_or(0);
        let mut content = vec![0; size];
        reader
            .read_exact(&mut content)
            .map_err(|error| error.to_string())?;
        let mut newline = [0u8; 1];
        let _ = reader.read_exact(&mut newline);
        if size <= MAX_FILE_BYTES {
            if let Ok(text) = String::from_utf8(content) {
                texts.insert(path.clone(), text);
            }
        }
    }
    let _ = writer.join();
    let _ = child.wait();
    Ok(texts)
}

/** Resolve a revision to a commit
 * Input
    - root: &Path - repository
    - reference: &str - a ref, a commit, or an expression
 * Output
    - Result<String, String>
    - Error "REVISION_NOT_FOUND: ..." when it does not name a commit here
*/
pub(crate) fn commit_of(root: &Path, reference: &str) -> Result<String, String> {
    git::git_in(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{reference}^{{commit}}"),
        ],
    )
    .map(|commit| commit.trim().to_string())
    .map_err(|_| format!("REVISION_NOT_FOUND: '{reference}' does not name a commit in this repository; fetch it first"))
}

/** The contents of a commit
 * Input
    - root: &Path - repository
    - commit: &str - commit id
    - reference: Option<&str> - the ref it was asked as
 * Output
    - Result<Snapshot, String>
*/
pub(crate) fn of_commit(
    root: &Path,
    commit: &str,
    reference: Option<&str>,
) -> Result<Snapshot, String> {
    let listing = git::git_bytes(Some(root), &["ls-tree", "-r", "-z", "--full-tree", commit])?;
    let mut all_paths = Vec::new();
    let mut blobs = Vec::new();
    for entry in listing
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        let text = String::from_utf8_lossy(entry);
        let Some((meta, path)) = text.split_once('\t') else {
            continue;
        };
        let parts = meta.split_whitespace().collect::<Vec<_>>();
        if parts.len() < 3 || parts[1] != "blob" {
            continue;
        }
        all_paths.push(path.to_string());
        if wanted(path) {
            blobs.push((path.to_string(), parts[2].to_string()));
        }
    }
    let texts = read_blobs(root, &blobs)?;
    Ok(Snapshot {
        side: Side {
            kind: "commit".into(),
            reference: reference.map(String::from),
            revision: commit.to_string(),
            tree: tree_digest(&texts),
            files: texts.keys().filter(|path| extract::supported(path)).count(),
        },
        texts,
        all_paths,
    })
}

/** The contents of the staged index
 * Input
    - root: &Path - repository
 * Output
    - Result<Snapshot, String>
*/
pub(crate) fn of_index(root: &Path) -> Result<Snapshot, String> {
    let listing = git::git_bytes(Some(root), &["ls-files", "-s", "-z"])?;
    let mut all_paths = Vec::new();
    let mut blobs = Vec::new();
    for entry in listing
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        let text = String::from_utf8_lossy(entry);
        let Some((meta, path)) = text.split_once('\t') else {
            continue;
        };
        let parts = meta.split_whitespace().collect::<Vec<_>>();
        // Stage 0 only: a conflicted file has no single staged content
        if parts.len() < 3 || parts[2] != "0" {
            continue;
        }
        all_paths.push(path.to_string());
        if wanted(path) {
            blobs.push((path.to_string(), parts[1].to_string()));
        }
    }
    let texts = read_blobs(root, &blobs)?;
    let tree = tree_digest(&texts);
    Ok(Snapshot {
        side: Side {
            kind: "index".into(),
            reference: None,
            revision: format!("index:{}", &tree[..24]),
            tree,
            files: texts.keys().filter(|path| extract::supported(path)).count(),
        },
        texts,
        all_paths,
    })
}

/** The contents of a directory's files as git lists them (tracked and untracked, not ignored)
 * Input
    - root: &Path - worktree top level
 * Output
    - Result<(BTreeMap<String, String>, Vec<String>), String> contents and every path
*/
fn read_directory(root: &Path) -> Result<(BTreeMap<String, String>, Vec<String>), String> {
    let all_paths = git::list_files(root)?;
    let mut texts = BTreeMap::new();
    for path in &all_paths {
        if !wanted(path) {
            continue;
        }
        let full = root.join(path);
        if std::fs::metadata(&full).map_or(0, |meta| meta.len()) as usize > MAX_FILE_BYTES {
            continue;
        }
        if let Some(text) = std::fs::read(&full)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
        {
            texts.insert(path.clone(), text);
        }
    }
    Ok((texts, all_paths))
}

/** The contents of the working tree (staged and unstaged edits, untracked files)
 * Input
    - root: &Path - worktree top level
    - head: Option<&str> - HEAD commit (the identity when nothing differs from it)
    - overlay: Option<(&str, &str)> - an unsaved editor buffer (path, text)
 * Output
    - Result<Snapshot, String>
*/
pub(crate) fn of_worktree(
    root: &Path,
    head: Option<&str>,
    overlay: Option<(&str, &str)>,
) -> Result<Snapshot, String> {
    let (mut texts, mut all_paths) = read_directory(root)?;
    if let Some((path, text)) = overlay {
        texts.insert(path.to_string(), text.to_string());
        if !all_paths.iter().any(|known| known == path) {
            all_paths.push(path.to_string());
        }
    }
    let dirty = overlay.is_some()
        || git::changed_files(root).is_ok_and(|files| files.iter().any(|path| wanted(path)));
    let tree = tree_digest(&texts);
    let revision = match (head, dirty) {
        (Some(head), false) => head.to_string(),
        _ => format!("worktree:{}", &tree[..24]),
    };
    Ok(Snapshot {
        side: Side {
            kind: if overlay.is_some() {
                "unsaved"
            } else {
                "worktree"
            }
            .into(),
            reference: None,
            revision,
            tree,
            files: texts.keys().filter(|path| extract::supported(path)).count(),
        },
        texts,
        all_paths,
    })
}

/** A temporary detached worktree, removed when dropped (the person's checkout is never touched)
 * Fields
    - root: PathBuf - the repository it belongs to
    - path: PathBuf - the worktree
    - parent: PathBuf - its temporary parent directory
*/
struct Scratch {
    root: PathBuf,
    path: PathBuf,
    parent: PathBuf,
}

impl Drop for Scratch {
    /** Remove the worktree and its directory
     * Input
        - None (uses self)
     * Output
        - None
    */
    fn drop(&mut self) {
        let text = self.path.to_string_lossy().into_owned();
        let _ = git::git_in(&self.root, &["worktree", "remove", "--force", &text]);
        let _ = std::fs::remove_dir_all(&self.parent);
        let _ = git::git_in(&self.root, &["worktree", "prune"]);
    }
}

/** A candidate patch applied to a commit in an isolated, temporary worktree: its contents and the
 * changes git reports there (nothing is applied to the person's checkout)
 * Input
    - root: &Path - repository
    - base: &str - the commit the patch applies to
    - patch: &Path - a unified diff
 * Output
    - Result<(Snapshot, Vec<FileChange>), String>
    - Error "PATCH_DOES_NOT_APPLY: ..." when git cannot apply it cleanly
*/
pub(crate) fn of_patch(
    root: &Path,
    base: &str,
    patch: &Path,
) -> Result<(Snapshot, Vec<FileChange>), String> {
    let patch_text = std::fs::read(patch)
        .map_err(|error| format!("could not read the patch {}: {error}", patch.display()))?;
    let parent = std::env::temp_dir().join(format!(
        "crane-impact-{}-{}",
        std::process::id(),
        crate::platform::now_millis()
    ));
    std::fs::create_dir_all(&parent).map_err(|error| error.to_string())?;
    let scratch = Scratch {
        root: root.to_path_buf(),
        path: parent.join("tree"),
        parent: parent.clone(),
    };
    let target = scratch.path.to_string_lossy().into_owned();
    git::git_in(
        root,
        &["worktree", "add", "--detach", "--quiet", &target, base],
    )?;
    let copy = parent.join("candidate.patch");
    std::fs::write(&copy, &patch_text).map_err(|error| error.to_string())?;
    let copy_text = copy.to_string_lossy().into_owned();
    git::git_in(&scratch.path, &["apply", "--check", &copy_text])
        .map_err(|error| format!("PATCH_DOES_NOT_APPLY: {error}"))?;
    git::git_in(&scratch.path, &["apply", &copy_text])
        .map_err(|error| format!("PATCH_DOES_NOT_APPLY: {error}"))?;
    git::git_in(&scratch.path, &["add", "-A"])?;
    let changes = diff(&scratch.path, &["--cached"])?;
    let (texts, all_paths) = read_directory(&scratch.path)?;
    let tree = tree_digest(&texts);
    let snapshot = Snapshot {
        side: Side {
            kind: "patch".into(),
            reference: Some(patch.to_string_lossy().into_owned()),
            revision: format!("patch:{}", &tree[..24]),
            tree,
            files: texts.keys().filter(|path| extract::supported(path)).count(),
        },
        texts,
        all_paths,
    };
    drop(scratch);
    Ok((snapshot, changes))
}

/** Strip git's quoting and the a/ or b/ prefix from a diff header path
 * Input
    - raw: &str - the path as the header writes it
 * Output
    - Option<String>, None for /dev/null
*/
fn header_path(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw == "/dev/null" {
        return None;
    }
    let unquoted = raw
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(raw);
    Some(
        unquoted
            .strip_prefix("a/")
            .or_else(|| unquoted.strip_prefix("b/"))
            .unwrap_or(unquoted)
            .to_string(),
    )
}

/** Parse a hunk header's range ("12,3" or "12")
 * Input
    - range: &str - without its sign
 * Output
    - (usize, usize) start and length
*/
fn range(range: &str) -> (usize, usize) {
    match range.split_once(',') {
        Some((start, len)) => (start.parse().unwrap_or(0), len.parse().unwrap_or(0)),
        None => (range.parse().unwrap_or(0), 1),
    }
}

/** Parse git's zero-context diff output
 * Input
    - text: &str - 'git diff -U0 -M' output
 * Output
    - Vec<FileChange>
*/
pub(crate) fn parse_diff(text: &str) -> Vec<FileChange> {
    let mut changes: Vec<FileChange> = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            changes.push(FileChange {
                old_path: None,
                new_path: None,
                status: "modified".into(),
                hunks: Vec::new(),
            });
            // Both paths from the header, overwritten by ---/+++ or rename lines when present
            if let Some(split) = rest.find(" b/") {
                let current = changes.last_mut().unwrap_or_else(|| unreachable!());
                current.old_path = header_path(&rest[..split]);
                current.new_path = header_path(&rest[split + 1..]);
            }
            continue;
        }
        let Some(current) = changes.last_mut() else {
            continue;
        };
        if let Some(path) = line.strip_prefix("rename from ") {
            current.old_path = Some(path.trim().to_string());
            current.status = "renamed".into();
        } else if let Some(path) = line.strip_prefix("rename to ") {
            current.new_path = Some(path.trim().to_string());
            current.status = "renamed".into();
        } else if line.starts_with("new file mode") {
            current.status = "added".into();
        } else if line.starts_with("deleted file mode") {
            current.status = "deleted".into();
        } else if line.starts_with("Binary files") {
            current.status = "binary".into();
        } else if let Some(path) = line.strip_prefix("--- ") {
            current.old_path = header_path(path);
        } else if let Some(path) = line.strip_prefix("+++ ") {
            current.new_path = header_path(path);
        } else if let Some(header) = line.strip_prefix("@@ -") {
            let mut parts = header.split_whitespace();
            let old = parts.next().map(range).unwrap_or((0, 0));
            let new = parts
                .next()
                .and_then(|part| part.strip_prefix('+'))
                .map(range)
                .unwrap_or((0, 0));
            current.hunks.push(Hunk {
                old_start: old.0,
                old_len: old.1,
                new_start: new.0,
                new_len: new.1,
            });
        }
    }
    for change in &mut changes {
        if change.old_path.is_none() {
            change.status = "added".into();
        } else if change.new_path.is_none() {
            change.status = "deleted".into();
        }
    }
    changes
}

/** Run git's zero-context diff with rename detection
 * Input
    - root: &Path - repository
    - args: &[&str] - what to compare ("--cached", "HEAD", or two commits)
 * Output
    - Result<Vec<FileChange>, String>
*/
pub(crate) fn diff(root: &Path, args: &[&str]) -> Result<Vec<FileChange>, String> {
    let mut full = vec![
        "-c",
        "core.quotepath=off",
        "diff",
        "-U0",
        "-M",
        "--no-color",
        "--no-ext-diff",
    ];
    full.extend_from_slice(args);
    let output = git::git_bytes(Some(root), &full)?;
    Ok(parse_diff(&String::from_utf8_lossy(&output)))
}

/** The untracked files of a worktree, as added files (git diff does not list them)
 * Input
    - root: &Path - worktree
    - texts: &BTreeMap<String, String> - the worktree's contents (for their line counts)
 * Output
    - Vec<FileChange>
*/
pub(crate) fn untracked(root: &Path, texts: &BTreeMap<String, String>) -> Vec<FileChange> {
    let listing = git::git_bytes(
        Some(root),
        &["ls-files", "-z", "--others", "--exclude-standard"],
    )
    .unwrap_or_default();
    listing
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| String::from_utf8_lossy(entry).into_owned())
        .filter(|path| wanted(path))
        .map(|path| {
            let lines = texts.get(&path).map_or(0, |text| text.lines().count());
            FileChange {
                old_path: None,
                new_path: Some(path),
                status: "added".into(),
                hunks: vec![Hunk {
                    old_start: 0,
                    old_len: 0,
                    new_start: 1,
                    new_len: lines,
                }],
            }
        })
        .collect()
}

/** The changes between the base text and an unsaved buffer of one file, as one hunk spanning the
 * first to the last differing line (the buffer has no git object to diff)
 * Input
    - path: &str - file
    - before: Option<&str> - base content
    - after: &str - buffer content
 * Output
    - Option<FileChange>, None when nothing differs
*/
pub(crate) fn buffer_change(path: &str, before: Option<&str>, after: &str) -> Option<FileChange> {
    let Some(before) = before else {
        return Some(FileChange {
            old_path: None,
            new_path: Some(path.into()),
            status: "added".into(),
            hunks: vec![Hunk {
                old_start: 0,
                old_len: 0,
                new_start: 1,
                new_len: after.lines().count(),
            }],
        });
    };
    let old = before.lines().collect::<Vec<_>>();
    let new = after.lines().collect::<Vec<_>>();
    let prefix = old
        .iter()
        .zip(new.iter())
        .take_while(|(left, right)| left == right)
        .count();
    if prefix == old.len() && prefix == new.len() {
        return None;
    }
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(left, right)| left == right)
        .count();
    Some(FileChange {
        old_path: Some(path.into()),
        new_path: Some(path.into()),
        status: "modified".into(),
        hunks: vec![Hunk {
            old_start: prefix + 1,
            old_len: old.len() - prefix - suffix,
            new_start: prefix + 1,
            new_len: new.len() - prefix - suffix,
        }],
    })
}
