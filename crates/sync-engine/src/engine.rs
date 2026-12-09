//! The engine ties together the content store, the index, and this device's identity.
//!
//! `observe(path)` is the single entry point the watcher calls when a file changes: it
//! stores the content and updates the index, bumping the vector clock only when the content
//! actually changed (so re-scans and sync echoes don't inflate the clock).

use crate::index::{FileRecord, Index};
use crate::store::BlobStore;
use crate::vclock::Causality;
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Outcome of observing a path.
#[derive(Debug)]
pub struct Observation {
    pub path: String,
    pub hash: String,
    pub size: u64,
    /// `false` if the content was identical to what we already had indexed.
    pub changed: bool,
}

/// What a peer's record means relative to our local state (drives the sync pull).
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum SyncAction {
    /// We already have this (same content, or our clock is newer/equal).
    Skip,
    /// The peer's version causally supersedes ours — fetch and apply it.
    Fetch,
    /// Concurrent edits on both sides — a true conflict, resolved by `apply_incoming`.
    Conflict,
}

/// Result of applying an incoming record (for sync stats / logging).
#[derive(Debug, PartialEq, Eq)]
pub enum ApplyOutcome {
    /// We already had it; nothing changed.
    Skipped,
    /// The peer's version superseded ours and was applied (materialized or deleted).
    Applied,
    /// Delete-vs-edit conflict; our edit was kept (the edit wins over a delete).
    ConflictKeptLocal,
    /// Edit-vs-edit conflict; both kept — the loser is at `copy`.
    Conflicted { copy: String },
}

pub struct Engine {
    /// Synced tree root; index paths are stored relative to it.
    root: PathBuf,
    /// Where losing versions of conflicts are preserved (`<state>/conflicts`), mirroring the
    /// original path. Outside the synced tree, so they don't clutter it or propagate.
    conflicts_dir: PathBuf,
    store: BlobStore,
    index: Index,
    device_id: String,
    /// Serializes the evaluate→apply critical section so concurrent applies of the same path
    /// (streams are handled in parallel) can't race into a spurious conflict. `apply_incoming`
    /// is fully synchronous, so this is only ever held briefly and never across network I/O.
    apply_lock: std::sync::Mutex<()>,
    /// Wall-clock ms of the last peer record that actually changed our tree (0 = never). Lets the
    /// daemon tell "receiving" apart from idle without the transport having to report back.
    last_applied_ms: AtomicI64,
}

impl Engine {
    /// Open (or create) an engine. Durable state lives under `state_dir`; the synced tree
    /// is `root`. Keep `state_dir` outside (or ignored within) `root` to avoid self-echo.
    pub fn open(root: impl AsRef<Path>, state_dir: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        let state_dir = state_dir.as_ref();
        let store = BlobStore::open(state_dir.join("blobs"))?;
        let index = Index::open(state_dir.join("index.sqlite"))?;
        let device_id = index.device_id()?;

        ignore_state_in_git(&root, state_dir); // best-effort; never blocks open

        Ok(Self {
            root,
            conflicts_dir: state_dir.join("conflicts"),
            store,
            index,
            device_id,
            apply_lock: std::sync::Mutex::new(()),
            last_applied_ms: AtomicI64::new(0),
        })
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn index(&self) -> &Index {
        &self.index
    }

    pub fn store(&self) -> &BlobStore {
        &self.store
    }

    /// Path relative to the synced root, forward-slashed for cross-OS stability.
    fn rel(&self, abs: &Path) -> String {
        abs.strip_prefix(&self.root)
            .unwrap_or(abs)
            .to_string_lossy()
            .replace('\\', "/")
    }

    /// Store a file's content (or a symlink's target) and update its index entry. Idempotent for
    /// unchanged content **and** unchanged mode/target — so a bare `chmod +x` or a symlink
    /// retarget still registers as a change and propagates. Uses `symlink_metadata` (lstat) so a
    /// symlink is recorded as a link, never followed and inlined as its target's bytes.
    pub fn observe(&self, abs_path: &Path) -> Result<Observation> {
        let rel = self.rel(abs_path);
        let meta = std::fs::symlink_metadata(abs_path)?;

        if meta.file_type().is_symlink() {
            let target = std::fs::read_link(abs_path)?
                .to_string_lossy()
                .replace('\\', "/");
            let prev = self.index.get(&rel)?;
            let changed = prev.as_ref().map(|p| p.symlink != target).unwrap_or(true);
            if changed {
                let mut vclock = prev.map(|p| p.vclock).unwrap_or_default();
                vclock.increment(&self.device_id);
                self.index.upsert(&FileRecord {
                    path: rel.clone(),
                    hash: String::new(),
                    size: 0,
                    vclock,
                    updated_ms: now_ms(),
                    deleted: false,
                    mode: 0,
                    symlink: target,
                })?;
            }
            return Ok(Observation {
                path: rel,
                hash: String::new(),
                size: 0,
                changed,
            });
        }

        let hash = self.store.put_path(abs_path)?;
        let size = meta.len();
        let mode = mode_of(&meta);

        let prev = self.index.get(&rel)?;
        // Changed if the content, the mode, or the was-a-symlink status differs.
        let changed = prev
            .as_ref()
            .map(|p| p.hash != hash || p.mode != mode || !p.symlink.is_empty())
            .unwrap_or(true);

        if changed {
            let mut vclock = prev.map(|p| p.vclock).unwrap_or_default();
            vclock.increment(&self.device_id);
            self.index.upsert(&FileRecord {
                path: rel.clone(),
                hash: hash.clone(),
                size,
                vclock,
                updated_ms: now_ms(),
                deleted: false,
                mode,
                symlink: String::new(),
            })?;
        }

        Ok(Observation {
            path: rel,
            hash,
            size,
            changed,
        })
    }

    /// Snapshot of every indexed file — what we advertise to a peer.
    pub fn local_records(&self) -> Result<Vec<FileRecord>> {
        self.index.all()
    }

    /// Number of live (non-deleted) files, counted cheaply (no full-row load).
    pub fn file_count(&self) -> Result<usize> {
        self.index.count_live()
    }

    /// Decide what to do with a peer's record, purely from vector clocks (no wall-clock).
    pub fn evaluate(&self, remote: &FileRecord) -> Result<SyncAction> {
        match self.index.get(&remote.path)? {
            None => Ok(SyncAction::Fetch), // never seen this path
            // Identical content AND metadata → nothing to do. Comparing mode + symlink here (not
            // just hash) is what lets a bare `chmod` or a symlink retarget on an already-synced
            // file propagate — both leave the content hash unchanged. Tombstones match too (both
            // "", mode 0, symlink "").
            Some(local)
                if local.hash == remote.hash
                    && local.mode == remote.mode
                    && local.symlink == remote.symlink =>
            {
                Ok(SyncAction::Skip)
            }
            Some(local) => Ok(match remote.vclock.compare(&local.vclock) {
                Causality::After => SyncAction::Fetch,
                Causality::Before | Causality::Equal => SyncAction::Skip,
                Causality::Concurrent => SyncAction::Conflict,
            }),
        }
    }

    /// Record a local deletion as a tombstone (bumping our clock) so it propagates to peers.
    /// Returns the tombstone to push, or `None` if the path wasn't a tracked live file.
    pub fn observe_delete(&self, abs_path: &Path) -> Result<Option<FileRecord>> {
        let rel = self.rel(abs_path);
        match self.index.get(&rel)? {
            Some(prev) if !prev.deleted => {
                let mut vclock = prev.vclock;
                vclock.increment(&self.device_id);
                let tomb = FileRecord {
                    path: rel,
                    hash: String::new(),
                    size: 0,
                    vclock,
                    updated_ms: now_ms(),
                    deleted: true,
                    mode: 0,
                    symlink: String::new(),
                };
                self.index.upsert(&tomb)?;
                Ok(Some(tomb))
            }
            _ => Ok(None), // unknown path or already a tombstone
        }
    }

    /// Apply an incoming peer record with full conflict handling. The single entry point for
    /// both pulls and live pushes. For non-tombstones, the record's content (manifest + chunks)
    /// must already be in the store — the transport fetches any missing chunks first.
    pub fn apply_incoming(&self, remote: &FileRecord) -> Result<ApplyOutcome> {
        // Trust boundary: a peer's path must stay inside the synced tree. Reject absolute paths,
        // `..`, and drive prefixes before any of it reaches the filesystem (materialize/delete).
        ensure_safe_rel(&remote.path)?;
        // Serialize the evaluate→apply sequence against concurrent applies (parallel streams).
        let _apply = self.apply_lock.lock().unwrap();
        let outcome = match self.evaluate(remote)? {
            SyncAction::Skip => ApplyOutcome::Skipped,
            SyncAction::Fetch => {
                self.apply_remote(remote)?;
                ApplyOutcome::Applied
            }
            SyncAction::Conflict => self.resolve_conflict(remote)?,
        };
        if matches!(
            outcome,
            ApplyOutcome::Applied | ApplyOutcome::Conflicted { .. }
        ) {
            self.last_applied_ms.store(now_ms(), Ordering::Relaxed);
        }
        Ok(outcome)
    }

    /// When a peer's change last landed in our tree (unix ms; 0 if never this session).
    pub fn last_applied_ms(&self) -> i64 {
        self.last_applied_ms.load(Ordering::Relaxed)
    }

    /// Apply a record that causally supersedes ours: delete (tombstone) or materialize from the
    /// store, then record the merged clock. The watcher's later `observe()` is a no-op
    /// (content-addressed), which suppresses echo loops.
    pub fn apply_remote(&self, remote: &FileRecord) -> Result<()> {
        let mut vclock = remote.vclock.clone();
        if let Some(local) = self.index.get(&remote.path)? {
            vclock.merge(&local.vclock); // dominate both sides
        }
        let abs = self.root.join(&remote.path);

        if remote.deleted {
            remove_any(&abs);
        } else if !remote.symlink.is_empty() {
            apply_symlink(&abs, &remote.symlink)?;
        } else {
            anyhow::ensure!(
                self.store.has(&remote.hash),
                "content for {} ({}) not in store",
                remote.path,
                remote.hash
            );
            self.store.materialize(&remote.hash, &abs, remote.mode)?;
        }

        // Adopt the peer's record verbatim (hash/size/mode/symlink/deleted) with the merged clock.
        self.index.upsert(&FileRecord {
            vclock,
            updated_ms: now_ms(),
            ..remote.clone()
        })?;
        Ok(())
    }

    /// Resolve a concurrent change. Delete-vs-edit: the edit wins (no data lost). Edit-vs-edit:
    /// keep both — one content wins the path (deterministically, by greater hash), the other is
    /// preserved under `.codrop/conflicts/<path>`. Both peers compute the same outcome, so they
    /// converge without duplicating. Both versions' content must already be in the store.
    fn resolve_conflict(&self, remote: &FileRecord) -> Result<ApplyOutcome> {
        let local = match self.index.get(&remote.path)? {
            Some(l) => l,
            None => {
                self.apply_remote(remote)?;
                return Ok(ApplyOutcome::Applied);
            }
        };
        let mut merged = remote.vclock.clone();
        merged.merge(&local.vclock);

        // delete-vs-edit → the edit wins.
        if local.deleted != remote.deleted {
            if remote.deleted {
                // our edit survives; absorb their clock so it stops re-conflicting.
                self.index.upsert(&FileRecord {
                    vclock: merged,
                    updated_ms: now_ms(),
                    ..local
                })?;
                return Ok(ApplyOutcome::ConflictKeptLocal);
            }
            // their edit resurrects the file over our delete.
            self.apply_remote(remote)?;
            return Ok(ApplyOutcome::Applied);
        }

        // both tombstones (equal hashes would already be Skip) → just merge clocks.
        if local.deleted && remote.deleted {
            self.index.upsert(&FileRecord {
                vclock: merged,
                updated_ms: now_ms(),
                ..local
            })?;
            return Ok(ApplyOutcome::Skipped);
        }

        // Symlink involved (link-vs-link or link-vs-file): no content to keep-both, so the
        // content/conflict-copy path below (which reads from the store) doesn't apply. Pick a
        // deterministic winner — greater (symlink-target, hash) — and apply it; no conflict copy.
        // Both peers compute the same side, so they converge. (Full symlink-vs-file merge
        // semantics are out of scope; this just prevents a wedged sync.)
        if !local.symlink.is_empty() || !remote.symlink.is_empty() {
            let remote_wins = (remote.symlink.as_str(), remote.hash.as_str())
                > (local.symlink.as_str(), local.hash.as_str());
            if remote_wins {
                self.apply_remote(remote)?; // recomputes the same merged clock
                return Ok(ApplyOutcome::Applied);
            }
            self.index.upsert(&FileRecord {
                vclock: merged,
                updated_ms: now_ms(),
                ..local
            })?;
            return Ok(ApplyOutcome::ConflictKeptLocal);
        }

        // both edits, different content → keep both.
        anyhow::ensure!(
            self.store.has(&remote.hash),
            "conflict content for {} not in store",
            remote.path
        );
        let (winner, winner_size, winner_mode, loser, loser_mode) = if remote.hash > local.hash {
            (
                remote.hash.clone(),
                remote.size,
                remote.mode,
                local.hash.clone(),
                local.mode,
            )
        } else {
            (
                local.hash.clone(),
                local.size,
                local.mode,
                remote.hash.clone(),
                remote.mode,
            )
        };

        // winner takes the canonical path with the merged clock.
        self.store
            .materialize(&winner, &self.root.join(&remote.path), winner_mode)?;
        self.index.upsert(&FileRecord {
            path: remote.path.clone(),
            hash: winner,
            size: winner_size,
            vclock: merged,
            updated_ms: now_ms(),
            deleted: false,
            mode: winner_mode,
            symlink: String::new(),
        })?;

        // loser → .codrop/conflicts/<path> (not indexed), preserving folder structure and name.
        let conflict_path = self.conflicts_dir.join(&remote.path);
        self.store.materialize(&loser, &conflict_path, loser_mode)?;

        Ok(ApplyOutcome::Conflicted {
            copy: conflict_path.to_string_lossy().into_owned(),
        })
    }
}

/// Ensure git ignores `state_dir` when it lives inside the synced `root` — i.e. add e.g.
/// `.codrop/` to `<root>/.gitignore`. Idempotent and best-effort (errors are swallowed). Shared
/// by `Engine::open` and the daemon's `id` command so both keep `.codrop` out of git.
pub fn ignore_state_in_git(root: &Path, state_dir: &Path) {
    // Only when the root actually is a git checkout — `.git` is a dir in a normal clone and a
    // file in a worktree. Writing a .gitignore into arbitrary non-git folders (someone's
    // ~/Documents) is litter, not friendliness.
    if !root.join(".git").exists() {
        return;
    }
    if let Ok(rel) = state_dir.strip_prefix(root) {
        let entry = format!("{}/", rel.to_string_lossy().replace('\\', "/"));
        let _ = ensure_gitignore(root, &entry);
    }
}

/// Ensure `<root>/.gitignore` contains `entry` (e.g. `.codrop/`). Idempotent: matches an
/// existing line whether or not it has a trailing slash, and appends with clean newlines.
fn ensure_gitignore(root: &Path, entry: &str) -> Result<()> {
    let path = root.join(".gitignore");
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let needle = entry.trim_end_matches('/');
    if existing
        .lines()
        .any(|l| l.trim().trim_end_matches('/') == needle)
    {
        return Ok(());
    }
    let mut content = existing;
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content.push_str(entry);
    content.push('\n');
    std::fs::write(&path, content)?;
    Ok(())
}

/// Reject a peer-supplied relative path that would escape the synced root — absolute paths,
/// `..` traversal, or a drive/root prefix. Only plain path segments (and `.`) are allowed.
fn ensure_safe_rel(rel: &str) -> Result<()> {
    use std::path::Component;
    anyhow::ensure!(!rel.is_empty(), "empty path from peer");
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            _ => anyhow::bail!("unsafe path from peer: {rel:?}"),
        }
    }
    Ok(())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The permission bits (`st_mode & 0o7777`) to record for a file. `0` on non-unix (no modes to
/// preserve there). Masked so it round-trips: `chmod` ignores the file-type bits, so storing them
/// would make the observed mode never equal the applied mode → a false "changed" echo loop.
#[cfg(unix)]
fn mode_of(meta: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o7777
}
#[cfg(not(unix))]
fn mode_of(_meta: &std::fs::Metadata) -> u32 {
    0
}

/// Remove whatever is at `abs` — regular file, symlink (even dangling), or directory. Uses
/// `symlink_metadata` so a broken symlink is removed as a link rather than missed by `exists()`.
fn remove_any(abs: &Path) {
    match std::fs::symlink_metadata(abs) {
        Ok(m) if m.is_dir() => {
            let _ = std::fs::remove_dir_all(abs);
        }
        Ok(_) => {
            let _ = std::fs::remove_file(abs);
        }
        Err(_) => {}
    }
}

/// Recreate a symlink at `abs` pointing to `target`, replacing anything already there.
#[cfg(unix)]
fn apply_symlink(abs: &Path, target: &str) -> Result<()> {
    if let Some(parent) = abs.parent() {
        std::fs::create_dir_all(parent)?;
    }
    remove_any(abs);
    std::os::unix::fs::symlink(target, abs)?;
    Ok(())
}
#[cfg(not(unix))]
fn apply_symlink(_abs: &Path, _target: &str) -> Result<()> {
    anyhow::bail!("symlinks are only supported on unix");
}
