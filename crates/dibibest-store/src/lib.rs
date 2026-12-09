//! Durable storage for projects (epic #84, issue #92).
//!
//! A project has an append-only log of ops with one total order (`seq`, starting at 1) and, now and then, a
//! snapshot of its resolved state. The store does not interpret an op: the payload is opaque text (JSON) and
//! every row carries the `schema_version` of the shape it was written in, so a later change can migrate old data
//! on purpose instead of guessing.
//!
//! [`Store`] is the seam. [`MemoryStore`] is the reference for behaviour and the double used in tests; the SQLite
//! adapter follows in `sqlite`. Every adapter runs the same cases, see [`contract`].

pub mod contract;
mod memory;
mod sqlite;

pub use memory::MemoryStore;
pub use sqlite::{Options, PauseGuard, Pragmas, SqliteStore, Stats};

/// An op as the caller hands it over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpInput {
    /// Idempotency key, unique per project. A retry with the same key and the same content is not written twice.
    pub key: String,
    /// Who made the op (a person or an agent grant).
    pub actor: String,
    /// The op itself, opaque to the store.
    pub payload: String,
    pub schema_version: u32,
}

/// An op as the log returns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredOp {
    pub seq: u64,
    pub key: String,
    pub actor: String,
    pub payload: String,
    pub schema_version: u32,
    pub created_at_ms: i64,
}

/// The answer to an append.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Appended {
    pub seq: u64,
    /// True when the key was already in the log: nothing was written and `seq` is the number it got then.
    pub duplicate: bool,
}

/// A snapshot of the resolved state of a project at `seq`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub seq: u64,
    pub state: String,
    pub schema_version: u32,
    pub created_at_ms: i64,
}

/// A project as the list returns it. `owner` is the identity that created it (a Gatehouse `sub`, or
/// `local` for projects made by the server itself); `seq` is the length of the op log, `ops` the
/// newest op number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSummary {
    pub id: String,
    pub owner: String,
    pub title: String,
    pub schema_version: u32,
    pub seq: u64,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum StoreError {
    #[error("project not found")]
    NotFound,
    #[error("project already exists")]
    AlreadyExists,
    /// The idempotency key was used before by another actor, or for different content.
    #[error("idempotency key conflict: {0}")]
    KeyConflict(&'static str),
    /// A snapshot that is ahead of the log, or not newer than the latest one.
    #[error("snapshot refused: {0}")]
    SnapshotRefused(&'static str),
    /// Optimistic concurrency (#157): the caller wrote on an old base. The current head is the
    /// cloud seq the client must re-read before writing again.
    #[error("stale base; the project is at {cloud_seq}")]
    StaleBase { cloud_seq: u64 },
    /// The write queue is full. Retryable: nothing was written.
    #[error("store is busy")]
    Busy,
    /// The disk is full. Reads still work; writes are refused until space is freed.
    #[error("disk full")]
    Full,
    #[error("store error: {0}")]
    Io(String),
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Projects, their op log and snapshots. Adapters are shared between threads.
pub trait Store: Send + Sync {
    fn create_project(&self, id: &str, schema_version: u32) -> Result<()>;
    /// Adds an op at the end of the log of the caller's `project`. The returned number is final: the op is durable.
    fn append(&self, owner: &str, project: &str, op: OpInput) -> Result<Appended>;
    /// Like [`Store::append`], but refuses (`StaleBase`) when the project's head is not exactly
    /// `base_seq` — checked and appended in one serialized step, so two writers with the same
    /// base cannot both pass. An op whose idempotency key is already present answers with its
    /// original seq (`duplicate`) regardless of `base_seq`, so a retry never 409s.
    fn append_checked(
        &self,
        owner: &str,
        project: &str,
        base_seq: u64,
        op: OpInput,
    ) -> Result<Appended> {
        let _ = (owner, project, base_seq, op);
        Err(StoreError::Io("append_checked is not implemented".into()))
    }
    /// At most `limit` ops with a sequence number above `after`, in order.
    fn ops_after(
        &self,
        owner: &str,
        project: &str,
        after: u64,
        limit: usize,
    ) -> Result<Vec<StoredOp>>;
    /// The number of the newest op, 0 for an empty log.
    fn latest_seq(&self, owner: &str, project: &str) -> Result<u64>;
    /// Keeps `state` as the snapshot at `seq`. `seq` must not be ahead of the log and must be newer than the
    /// latest snapshot. A snapshot never changes the log.
    fn save_snapshot(
        &self,
        owner: &str,
        project: &str,
        seq: u64,
        state: &str,
        schema_version: u32,
    ) -> Result<()>;
    /// The snapshot with the highest `seq`, if any.
    fn latest_snapshot(&self, owner: &str, project: &str) -> Result<Option<Snapshot>>;
    /// Deletes the project with its whole log and snapshots. `NotFound` for an unknown project or
    /// one owned by someone else.
    fn delete_project(&self, owner: &str, project: &str) -> Result<()>;
    /// The projects of one owner, oldest first.
    fn projects_of(&self, owner: &str) -> Result<Vec<ProjectSummary>>;
    /// True when `owner` may read and write `project`: it exists and is theirs.
    fn owner_is(&self, owner: &str, project: &str) -> bool;
    /// Every snapshot of the project, oldest first (the version boundaries) — metadata only,
    /// without the state blobs.
    fn snapshots_of(&self, owner: &str, project: &str) -> Result<Vec<Snapshot>>;
    /// The newest snapshot at or before `seq`, state included (for replay). `None` before the
    /// first snapshot.
    fn latest_snapshot_at(&self, owner: &str, project: &str, seq: u64) -> Result<Option<Snapshot>>;
    /// Creates a project owned by `owner`, titled `title`. `AlreadyExists` when this owner holds
    /// the id already (another owner's id is a different project).
    fn create_project_for(
        &self,
        id: &str,
        title: &str,
        schema_version: u32,
        owner: &str,
    ) -> Result<()>;
    /// Renames the project (owner-checked). `NotFound` for a foreign or unknown project.
    fn rename_project(&self, owner: &str, project: &str, title: &str) -> Result<()>;
}
