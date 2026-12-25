// The repository index anchors are resolved against: every file an adapter reads, extracted into
// entities and references. Extraction results are cached in the repository's runtime directory
// (outside .crane and outside anything signed), one entry per file, keyed by the analyzer version,
// the path, and the digest of the exact content. A key therefore names one exact input: an edit, a
// save, a move, or a branch switch changes the key and the entry is simply not found, so nothing
// needs to be invalidated and two worktrees can never read each other's results. Only extraction
// is cached: meaning, policy, and access are read from the signed state and decided on every
// request, so a revoked rule or another checkout's meaning can never be served from the cache.
//
// An unsaved editor buffer can be overlaid on one file; the index is then marked preview, and a
// preview result can never be signed or used by CI. A deadline bounds indexing: files not reached
// in time are listed, and anything bound to them is reported STALE, never from older facts.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use super::extract::{self, Entity, Extraction, Span, ANALYZER_VERSION};
use crate::governance::workspace::Workspace;
use crate::platform::files::write_atomic;
use crate::platform::git;
use crate::trust::crypto::digest;

/** Largest file the index reads, in bytes */
pub(crate) const MAX_FILE_BYTES: u64 = 1_000_000;

/** An unsaved editor buffer overlaid on one file
 * Fields
    - path: String - repository-relative path
    - text: String - the buffer's content
*/
#[derive(Debug, Clone)]
pub(crate) struct Overlay {
    pub(crate) path: String,
    pub(crate) text: String,
}

/** The index of one worktree at one moment
 * Fields
    - revision: String - HEAD commit, or "worktree:DIGEST" when files differ from it
    - head: Option<String> - HEAD commit
    - entities: Vec<Entity> - every entity
    - references: Vec<(String, Span)> - identifiers used as members, calls, or constructors
    - files: BTreeMap<String, String> - indexed files and their content digests
    - texts: BTreeMap<String, String> - indexed file contents (never persisted)
    - pending: Vec<String> - files not indexed before the deadline
    - preview: bool - an unsaved buffer is overlaid
    - cache_hits: usize - files read from the cache
    - cache_misses: usize - files extracted now
    - elapsed_ms: u128 - time taken
*/
#[derive(Debug, Clone, Default)]
pub(crate) struct Index {
    pub(crate) revision: String,
    pub(crate) head: Option<String>,
    pub(crate) entities: Vec<Entity>,
    pub(crate) references: Vec<(String, Span)>,
    pub(crate) files: BTreeMap<String, String>,
    pub(crate) texts: BTreeMap<String, String>,
    pub(crate) pending: Vec<String>,
    pub(crate) preview: bool,
    pub(crate) cache_hits: usize,
    pub(crate) cache_misses: usize,
    pub(crate) elapsed_ms: u128,
}

/** A cached extraction
 * Fields
    - analyzer: String - analyzer version
    - path: String - file
    - content: String - content digest
    - extraction: Extraction - result
*/
#[derive(Debug, Serialize, Deserialize)]
struct Cached {
    analyzer: String,
    path: String,
    content: String,
    extraction: Extraction,
}

/** The cache key of one file's extraction
 * Input
    - path: &str - file
    - content: &str - content digest
 * Output
    - String
*/
fn cache_key(path: &str, content: &str) -> String {
    digest(
        "anchor/index/cache/v1",
        &[
            ANALYZER_VERSION.as_bytes(),
            path.as_bytes(),
            content.as_bytes(),
        ],
    )[..48]
        .to_string()
}

/** Extract one file, through the cache when a directory is given
 * Input
    - cache: Option<&Path> - cache directory
    - path: &str - file
    - text: &str - content
    - content: &str - content digest
 * Output
    - (Option<Extraction>, bool) the extraction (None when no adapter reads the file) and whether
      it came from the cache
*/
fn extract_cached(
    cache: Option<&Path>,
    path: &str,
    text: &str,
    content: &str,
) -> (Option<Extraction>, bool) {
    let file = cache.map(|directory| directory.join(format!("{}.json", cache_key(path, content))));
    if let Some(file) = &file {
        if let Some(cached) = fs::read(file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Cached>(&bytes).ok())
            .filter(|cached| {
                cached.analyzer == ANALYZER_VERSION
                    && cached.path == path
                    && cached.content == content
            })
        {
            return (Some(cached.extraction), true);
        }
    }
    let extraction = extract::extract(path, text);
    if let (Some(file), Some(extraction)) = (&file, &extraction) {
        if let Ok(bytes) = serde_json::to_vec(&Cached {
            analyzer: ANALYZER_VERSION.into(),
            path: path.into(),
            content: content.into(),
            extraction: extraction.clone(),
        }) {
            let _ = fs::create_dir_all(file.parent().unwrap_or(Path::new(".")));
            let _ = write_atomic(file, &bytes);
        }
    }
    (extraction, false)
}

/** The cache directory of a repository's anchor index
 * Input
    - workspace: &Workspace - repository
 * Output
    - Option<PathBuf>, None when the trust directory is unavailable
*/
pub(crate) fn cache_directory(workspace: &Workspace) -> Option<PathBuf> {
    workspace
        .trust()
        .ok()
        .map(|trust| trust.runtime().join("anchor-index"))
}

/** Build the index of a worktree
 * Input
    - root: &Path - worktree top level
    - cache: Option<&Path> - cache directory (None: no cache)
    - overlay: Option<&Overlay> - an unsaved buffer
    - deadline: Option<Instant> - stop extracting uncached files after this
 * Output
    - Result<Index, String>
    - Error if Git cannot list the files
*/
pub(crate) fn build(
    root: &Path,
    cache: Option<&Path>,
    overlay: Option<&Overlay>,
    deadline: Option<Instant>,
) -> Result<Index, String> {
    let started = Instant::now();
    let mut index = Index {
        preview: overlay.is_some(),
        ..Index::default()
    };
    let mut paths = git::list_files(root)?
        .into_iter()
        .filter(|path| extract::supported(path) && !path.starts_with(".crane/"))
        .collect::<Vec<_>>();
    if let Some(overlay) = overlay {
        if !paths.contains(&overlay.path) && extract::supported(&overlay.path) {
            paths.push(overlay.path.clone());
            paths.sort();
        }
    }
    let mut changed = false;
    for path in paths {
        let text = match overlay.filter(|overlay| overlay.path == path) {
            Some(overlay) => overlay.text.clone(),
            None => {
                let full = root.join(&path);
                if fs::metadata(&full).map(|meta| meta.len()).unwrap_or(0) > MAX_FILE_BYTES {
                    continue;
                }
                match fs::read(&full)
                    .ok()
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                {
                    Some(text) => text,
                    None => continue,
                }
            }
        };
        let content = extract::source_digest(&text);
        let cached_only = deadline.is_some_and(|deadline| Instant::now() > deadline);
        let (extraction, hit) = if cached_only {
            // Past the deadline only cached results are used; the rest is listed as pending
            let file = cache
                .map(|directory| directory.join(format!("{}.json", cache_key(&path, &content))));
            match file
                .and_then(|file| fs::read(file).ok())
                .and_then(|bytes| serde_json::from_slice::<Cached>(&bytes).ok())
            {
                Some(cached) if cached.content == content && cached.path == path => {
                    (Some(cached.extraction), true)
                }
                _ => {
                    index.pending.push(path.clone());
                    continue;
                }
            }
        } else {
            extract_cached(cache, &path, &text, &content)
        };
        if hit {
            index.cache_hits += 1;
        } else {
            index.cache_misses += 1;
        }
        if let Some(extraction) = extraction {
            index.entities.extend(extraction.entities);
            index.references.extend(extraction.references);
        }
        index.files.insert(path.clone(), content);
        index.texts.insert(path, text);
    }
    index.head = git::head(root).ok();
    // The revision is the commit when nothing indexed differs from it, otherwise a digest of the
    // indexed contents (so a result always names the exact code it was computed from)
    if let Ok(dirty) = git::changed_files(root) {
        changed = dirty.iter().any(|path| index.files.contains_key(path)) || overlay.is_some();
    }
    index.revision = match (&index.head, changed) {
        (Some(head), false) => head.clone(),
        _ => {
            let listing = index
                .files
                .iter()
                .map(|(path, content)| format!("{path}\u{1f}{content}"))
                .collect::<Vec<_>>()
                .join("\n");
            format!(
                "worktree:{}",
                &digest("anchor/worktree/v1", &[listing.as_bytes()])[..24]
            )
        }
    };
    index.elapsed_ms = started.elapsed().as_millis();
    Ok(index)
}

/** Build an index from file contents already read (a commit, the staged index, or a candidate
 * patch's workspace), through the same per-file cache as build(); a file not reached before the
 * deadline is listed as pending, never replaced with older facts
 * Input
    - revision: &str - the identity the contents belong to (a commit, "index:DIGEST", ...)
    - texts: BTreeMap<String, String> - repository-relative path to content (unsupported paths are
      skipped)
    - cache: Option<&Path> - cache directory (None: no cache)
    - deadline: Option<Instant> - stop extracting uncached files after this
 * Output
    - Index
*/
pub(crate) fn from_texts(
    revision: &str,
    texts: BTreeMap<String, String>,
    cache: Option<&Path>,
    deadline: Option<Instant>,
) -> Index {
    let started = Instant::now();
    let mut index = Index {
        revision: revision.to_string(),
        ..Index::default()
    };
    for (path, text) in texts {
        if !extract::supported(&path) || path.starts_with(".crane/") {
            continue;
        }
        if text.len() as u64 > MAX_FILE_BYTES {
            continue;
        }
        let content = extract::source_digest(&text);
        let past_deadline = deadline.is_some_and(|deadline| Instant::now() > deadline);
        let (extraction, hit) = if past_deadline {
            let file = cache
                .map(|directory| directory.join(format!("{}.json", cache_key(&path, &content))));
            match file
                .and_then(|file| fs::read(file).ok())
                .and_then(|bytes| serde_json::from_slice::<Cached>(&bytes).ok())
            {
                Some(cached) if cached.content == content && cached.path == path => {
                    (Some(cached.extraction), true)
                }
                _ => {
                    index.pending.push(path.clone());
                    continue;
                }
            }
        } else {
            extract_cached(cache, &path, &text, &content)
        };
        if hit {
            index.cache_hits += 1;
        } else {
            index.cache_misses += 1;
        }
        if let Some(extraction) = extraction {
            index.entities.extend(extraction.entities);
            index.references.extend(extraction.references);
        }
        index.files.insert(path.clone(), content);
        index.texts.insert(path, text);
    }
    index.elapsed_ms = started.elapsed().as_millis();
    index
}

impl Index {
    /** Entities of a file containing a line, smallest first (the most specific first)
     * Input
        - path: &str - file
        - line: usize - 1-based line
     * Output
        - Vec<&Entity>
    */
    pub(crate) fn at(&self, path: &str, line: usize) -> Vec<&Entity> {
        let mut found = self
            .entities
            .iter()
            .filter(|entity| entity.path == path && entity.contains_line(line))
            .collect::<Vec<_>>();
        found.sort_by_key(|entity| (entity.height(), std::cmp::Reverse(entity.start_line)));
        found
    }

    /** Entities with a qualified name (and optionally in a file)
     * Input
        - qualified: &str - qualified name, or path:qualified
     * Output
        - Vec<&Entity>
    */
    pub(crate) fn named(&self, symbol: &str) -> Vec<&Entity> {
        let (path, qualified) = match symbol.rsplit_once(':') {
            Some((path, qualified)) if !path.is_empty() && !qualified.starts_with('/') => {
                (Some(path), qualified)
            }
            _ => (None, symbol),
        };
        self.entities
            .iter()
            .filter(|entity| entity.kind != extract::EntityKind::Test)
            .filter(|entity| {
                path.is_none_or(|path| {
                    entity.path == path || entity.path.ends_with(&format!("/{path}"))
                })
            })
            .filter(|entity| entity.qualified == qualified)
            .collect()
    }

    /** Where an entity is used: references to its name outside its own span and outside the
     * declarations of same-named entities
     * Input
        - entity: &Entity - entity
     * Output
        - Vec<&Span> in path and line order
    */
    pub(crate) fn uses(&self, entity: &Entity) -> Vec<&Span> {
        let mut found = self
            .references
            .iter()
            .filter(|(name, span)| {
                *name == entity.name
                    && !(span.path == entity.path && entity.contains_line(span.start_line))
            })
            // The declaration of another entity with the same name is not a use
            .filter(|(_, span)| {
                !self.entities.iter().any(|other| {
                    other.name == entity.name
                        && other.path == span.path
                        && other.start_line == span.start_line
                })
            })
            .map(|(_, span)| span)
            .collect::<Vec<_>>();
        found.sort();
        found
    }

    /** Tests whose bodies call an entity's name
     * Input
        - entity: &Entity - entity
     * Output
        - Vec<&Entity>
    */
    pub(crate) fn tests_of(&self, entity: &Entity) -> Vec<&Entity> {
        self.entities
            .iter()
            .filter(|test| test.kind == extract::EntityKind::Test)
            .filter(|test| {
                test.facts
                    .iter()
                    .any(|fact| fact.kind == "references" && fact.value == entity.name)
            })
            .collect()
    }

    /** A test by its name
     * Input
        - name: &str - test name
     * Output
        - Option<&Entity>
    */
    pub(crate) fn test_named(&self, name: &str) -> Option<&Entity> {
        self.entities.iter().find(|test| {
            test.kind == extract::EntityKind::Test && (test.name == name || test.signature == name)
        })
    }

    /** The lines of an entity's source, for side-by-side views (read locally, never uploaded)
     * Input
        - entity: &Entity - entity
     * Output
        - String
    */
    pub(crate) fn source(&self, entity: &Entity) -> String {
        self.texts
            .get(&entity.path)
            .map(|text| {
                text.lines()
                    .skip(entity.start_line.saturating_sub(1))
                    .take(entity.height())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default()
    }
}
